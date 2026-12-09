// SPDX-License-Identifier: MIT
//! Thumbnails: a bounded single-worker queue (memory stays flat), built-in decoding for
//! common images, optional ffmpeg for video/avif/heic, and a backfill for old files.
//! Thumbnails are JPEGs at `thumbs/<name>.jpg`, served from the CDN like files.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use actix_web::web;
use image::{ImageReader, Limits, Rgb, RgbImage};
use tokio::sync::mpsc;

use super::{IMMUTABLE, State};
use crate::config::Config;
use crate::domain::content_type::{ffmpeg_thumbnail, native_thumbnail};
use crate::error::AppResult;
use crate::storage::s3::{Bucket, ObjectMeta, S3Error};

const SIZE: u32 = 320;

/// One thumbnail to make. `source` is a local copy that the worker deletes.
pub struct ThumbJob {
    pub name: String,
    pub source: PathBuf,
    pub content_type: String,
}

/// Sender side of the thumbnail queue. A disabled queue drops every job.
#[derive(Clone, Default)]
pub struct ThumbQueue {
    tx: Option<mpsc::Sender<ThumbJob>>,
}

impl ThumbQueue {
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<ThumbJob>) {
        let (tx, rx) = mpsc::channel(capacity);
        (Self { tx: Some(tx) }, rx)
    }

    pub fn disabled() -> Self {
        Self { tx: None }
    }

    /// Queue a job; when the queue is full or disabled the source is removed and
    /// `false` returned (`ogari thumbs backfill` can catch up later).
    pub fn try_enqueue(&self, job: ThumbJob) -> bool {
        let Some(tx) = &self.tx else {
            let _ = std::fs::remove_file(&job.source);
            return false;
        };
        match tx.try_send(job) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(j) | mpsc::error::TrySendError::Closed(j)) => {
                log::warn!("thumbnail queue full; skipping {}", j.name);
                let _ = std::fs::remove_file(&j.source);
                false
            }
        }
    }
}

pub fn thumb_key(name: &str) -> String {
    format!("thumbs/{name}.jpg")
}

/// Whether this instance can and should thumbnail this type.
pub fn wanted(cfg: &Config, content_type: &str) -> bool {
    cfg.thumbnails
        && (native_thumbnail(content_type)
            || (cfg.ffmpeg_path.is_some() && ffmpeg_thumbnail(content_type)))
}

/// Run the worker on the current async runtime.
pub fn spawn_worker(state: State, mut rx: mpsc::Receiver<ThumbJob>) {
    actix_web::rt::spawn(async move {
        while let Some(job) = rx.recv().await {
            let name = job.name.clone();
            if let Err(e) = process(&state, job).await {
                log::warn!("thumbnail for {name} failed: {e}");
            }
        }
    });
}

async fn process(state: &State, job: ThumbJob) -> AppResult<()> {
    let cfg = state.cfg.clone();
    let bucket = state.bucket.clone();
    let name = job.name.clone();
    let made = web::block(move || {
        let out = render(&cfg, &job.source, &job.content_type);
        let _ = std::fs::remove_file(&job.source);
        let bytes = out.map_err(|e| S3Error::new(0, "render", e))?;
        upload(&bucket, &job.name, &bytes)
    })
    .await?;
    let key = match made {
        Ok(k) => k,
        Err(e) if e.code == "render" => {
            log::info!("no thumbnail for {name}: {}", e.message);
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    if !state
        .db
        .file_set_thumb(name.clone(), Some(key.clone()))
        .await?
    {
        // The file was deleted while we worked: don't leave a dangling thumbnail.
        let bucket = state.bucket.clone();
        web::block(move || bucket.delete(&key)).await??;
    }
    Ok(())
}

/// Upload rendered JPEG bytes; returns the thumbnail key.
pub fn upload(bucket: &Bucket, name: &str, bytes: &[u8]) -> Result<String, S3Error> {
    let key = thumb_key(name);
    let meta = ObjectMeta {
        content_type: "image/jpeg".into(),
        cache_control: Some(IMMUTABLE.into()),
        content_disposition: None,
    };
    bucket.put_bytes(&key, bytes, &meta)?;
    Ok(key)
}

/// Render a JPEG thumbnail for a local file.
pub fn render(cfg: &Config, source: &Path, content_type: &str) -> Result<Vec<u8>, String> {
    if native_thumbnail(content_type) {
        render_native(source, cfg.thumb_max_alloc)
    } else if let Some(ff) = cfg
        .ffmpeg_path
        .as_deref()
        .filter(|_| ffmpeg_thumbnail(content_type))
    {
        render_ffmpeg(ff, source)
    } else {
        Err(format!("type {content_type} is not thumbnailable here"))
    }
}

fn render_native(source: &Path, max_alloc: u64) -> Result<Vec<u8>, String> {
    let mut reader = ImageReader::open(source)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(max_alloc);
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?;
    encode_jpeg(&img.thumbnail(SIZE, SIZE))
}

/// Flatten transparency onto white and encode as JPEG q80.
fn encode_jpeg(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let rgba = img.to_rgba8();
    let rgb = RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y);
        let a = u32::from(p[3]);
        let blend = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
        Rgb([blend(p[0]), blend(p[1]), blend(p[2])])
    });
    let mut buf = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 80)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    Ok(buf.into_inner())
}

fn render_ffmpeg(ffmpeg: &Path, source: &Path) -> Result<Vec<u8>, String> {
    let out = source.with_extension("thumb.jpg");
    for seek in ["1", "0"] {
        let _ = std::fs::remove_file(&out);
        let mut child = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-ss",
                seek,
                "-i",
            ])
            .arg(source)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "scale=320:320:force_original_aspect_ratio=decrease",
                "-q:v",
                "4",
            ])
            .arg(&out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(s);
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if status.is_some_and(|s| s.success())
            && let Ok(bytes) = std::fs::read(&out)
            && !bytes.is_empty()
        {
            let _ = std::fs::remove_file(&out);
            return Ok(bytes);
        }
    }
    let _ = std::fs::remove_file(&out);
    Err("ffmpeg could not extract a frame".into())
}

/// Summary of a backfill run.
#[derive(Debug, Default)]
pub struct BackfillReport {
    pub made: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Generate thumbnails for files that have none (imported or adopted files).
pub async fn backfill(
    state: &State,
    user_id: Option<i64>,
    dry_run: bool,
) -> AppResult<BackfillReport> {
    let mut rep = BackfillReport::default();
    let files = state.db.files_needing_thumbs(user_id).await?;
    std::fs::create_dir_all(state.cfg.tmp_dir())?;
    for f in files {
        if !wanted(&state.cfg, &f.content_type) {
            rep.skipped += 1;
            continue;
        }
        if dry_run {
            println!("would thumbnail {}", f.name);
            rep.made += 1;
            continue;
        }
        let cfg = state.cfg.clone();
        let bucket = state.bucket.clone();
        let (key, name, ct) = (f.object_key.clone(), f.name.clone(), f.content_type.clone());
        let res = web::block(move || {
            let tmp = cfg
                .tmp_dir()
                .join(format!("bf-{}", crate::util::random_alnum(12, false)));
            let r = (|| {
                bucket
                    .get_to_file(&key, &tmp, cfg.max_upload_bytes)
                    .map_err(|e| e.to_string())?;
                let bytes = render(&cfg, &tmp, &ct)?;
                upload(&bucket, &name, &bytes).map_err(|e| e.to_string())
            })();
            let _ = std::fs::remove_file(&tmp);
            r
        })
        .await?;
        match res {
            Ok(tk) => {
                state.db.file_set_thumb(f.name.clone(), Some(tk)).await?;
                println!("thumbnail made for {}", f.name);
                rep.made += 1;
            }
            Err(e) => {
                println!("thumbnail failed for {}: {e}", f.name);
                rep.failed += 1;
            }
        }
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_png_with_alpha_to_jpeg() {
        let dir =
            std::env::temp_dir().join(format!("ogari-th-{}", crate::util::random_alnum(8, false)));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.png");
        let img = image::RgbaImage::from_fn(800, 400, |x, _| {
            image::Rgba([(x % 255) as u8, 10, 200, 128])
        });
        img.save(&src).unwrap();
        let jpg = render_native(&src, 256 << 20).unwrap();
        let back = image::load_from_memory(&jpg).unwrap();
        assert_eq!((back.width(), back.height()), (320, 160));
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        // a non-image is rejected cleanly
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(render_native(&bad, 256 << 20).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
