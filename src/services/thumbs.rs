// SPDX-License-Identifier: MIT
//! Thumbnails: a bounded single-worker queue (memory stays flat), built-in decoding for
//! common images, optional ffmpeg for video/avif/heic, a backfill for old files and a
//! relocation between storages.
//!
//! Thumbnails are 360×270 (the tile's 4:3 shape) progressive 4:2:0 JPEGs keyed
//! `thumbs/<name>.t2-<tag>.jpg` (a fresh tag per generation, so caches never go stale),
//! stored either locally (`DATA_DIR/thumbs`, served by the panel; the default) or in the
//! bucket (served from `OGARI_PUBLIC_URL`), per `OGARI_THUMB_STORAGE`. Each row records
//! its own key and location; older `thumbs/<name>.jpg` thumbnails keep working.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use actix_web::web;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, Rgb, RgbImage};
use tokio::sync::mpsc;

use super::{IMMUTABLE, State};
use crate::config::Config;
use crate::domain::content_type::{ffmpeg_thumbnail, native_thumbnail};
pub use crate::domain::thumb::{ThumbStore, legacy_thumb_key};
use crate::domain::thumb::{is_current, local_file_name, new_thumb_key};
use crate::error::AppResult;
use crate::storage::s3::{Bucket, ObjectMeta, S3Error};

/// Thumbnail size: the tile's 4:3 shape at 2× a 180 px tile.
pub const THUMB_W: u32 = 360;
pub const THUMB_H: u32 = 270;
const QUALITY: u8 = 72;

/// A fresh, never-reused key for a new thumbnail of `name`.
pub fn fresh_key(name: &str) -> String {
    new_thumb_key(name, &crate::util::random_alnum(6, false))
}

/// Where the worker reads the original from.
pub enum ThumbSource {
    /// A local copy the worker deletes when done (proxied uploads).
    Local(PathBuf),
    /// An object in the bucket (direct uploads); downloaded to a temp file first.
    Bucket(String),
}

/// One thumbnail to make.
pub struct ThumbJob {
    pub name: String,
    /// Key to store it under (from [`fresh_key`]).
    pub key: String,
    pub source: ThumbSource,
    pub content_type: String,
}

impl ThumbJob {
    fn discard(&self) {
        if let ThumbSource::Local(p) = &self.source {
            let _ = std::fs::remove_file(p);
        }
    }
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
            job.discard();
            return false;
        };
        match tx.try_send(job) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(j) | mpsc::error::TrySendError::Closed(j)) => {
                log::warn!("thumbnail queue full; skipping {}", j.name);
                j.discard();
                false
            }
        }
    }
}

/// Public URL of a thumbnail.
pub fn url(cfg: &Config, key: &str, store: ThumbStore) -> String {
    match store {
        ThumbStore::S3 => cfg.file_url(key),
        ThumbStore::Local => cfg.base_url.join(key),
    }
}

/// Local path for a `thumbs/<file>.jpg` key, if the key is well-formed and safe.
pub fn local_path(cfg: &Config, key: &str) -> Option<PathBuf> {
    let name = key.strip_prefix("thumbs/")?.strip_suffix(".jpg")?;
    local_file_name(name).map(|f| cfg.thumb_dir().join(f))
}

/// Store rendered JPEG bytes under `key` in `store`.
pub fn save(
    cfg: &Config,
    bucket: &Bucket,
    key: &str,
    bytes: &[u8],
    store: ThumbStore,
) -> Result<(), S3Error> {
    match store {
        ThumbStore::S3 => {
            let meta = ObjectMeta {
                content_type: "image/jpeg".into(),
                cache_control: Some(IMMUTABLE.into()),
                content_disposition: None,
            };
            bucket.put_bytes(key, bytes, &meta)?;
        }
        ThumbStore::Local => {
            let io = |e: std::io::Error| S3Error::new(0, "io", e.to_string());
            let path = local_path(cfg, key)
                .ok_or_else(|| S3Error::new(0, "io", format!("unsafe thumbnail key {key}")))?;
            std::fs::create_dir_all(cfg.thumb_dir()).map_err(io)?;
            // Write then rename, so a reader never sees half a file.
            let tmp = cfg
                .thumb_dir()
                .join(format!(".tmp-{}", crate::util::random_alnum(12, false)));
            std::fs::write(&tmp, bytes).map_err(io)?;
            if let Err(e) = std::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(io(e));
            }
        }
    }
    Ok(())
}

/// Delete a thumbnail; a missing one counts as deleted.
pub fn remove(cfg: &Config, bucket: &Bucket, key: &str, store: ThumbStore) -> Result<(), S3Error> {
    match store {
        ThumbStore::S3 => bucket.delete(key),
        ThumbStore::Local => match local_path(cfg, key).map(std::fs::remove_file) {
            None | Some(Ok(())) => Ok(()),
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Some(Err(e)) => Err(S3Error::new(0, "io", e.to_string())),
        },
    }
}

/// Fetch an object to a temp file, render, store. Used by the worker and backfill.
fn render_from_bucket(
    cfg: &Config,
    bucket: &Bucket,
    object_key: &str,
    content_type: &str,
) -> Result<Vec<u8>, String> {
    let tmp = cfg
        .tmp_dir()
        .join(format!("th-{}", crate::util::random_alnum(12, false)));
    let r = (|| {
        std::fs::create_dir_all(cfg.tmp_dir()).map_err(|e| e.to_string())?;
        bucket
            .get_to_file(object_key, &tmp, cfg.max_upload_bytes)
            .map_err(|e| e.to_string())?;
        render(cfg, &tmp, content_type)
    })();
    let _ = std::fs::remove_file(&tmp);
    r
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
    let store = state.cfg.thumb_storage;
    let made = web::block(move || {
        let out = match &job.source {
            ThumbSource::Local(p) => {
                let r = render(&cfg, p, &job.content_type);
                let _ = std::fs::remove_file(p);
                r
            }
            ThumbSource::Bucket(key) => render_from_bucket(&cfg, &bucket, key, &job.content_type),
        };
        let bytes = out.map_err(|e| S3Error::new(0, "render", e))?;
        save(&cfg, &bucket, &job.key, &bytes, store).map(|()| job.key)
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
    let previous = state.db.file_by_name(name.clone()).await?;
    if !state
        .db
        .file_set_thumb(name.clone(), Some((key.clone(), store)))
        .await?
    {
        // The file was deleted while we worked: don't leave a dangling thumbnail.
        let (cfg, bucket) = (state.cfg.clone(), state.bucket.clone());
        web::block(move || remove(&cfg, &bucket, &key, store)).await??;
        return Ok(());
    }
    // A regenerated thumbnail replaces an older one: remove (and purge) that copy.
    if let Some(f) = previous {
        retire(state, f.thumb_key, f.thumb_store, &key).await;
    }
    Ok(())
}

/// Delete a thumbnail that was just replaced by `new_key` (no-op if it is the same).
async fn retire(state: &State, old: Option<String>, store: Option<ThumbStore>, new_key: &str) {
    let (Some(old), Some(store)) = (old, store) else {
        return;
    };
    if old == new_key {
        return;
    }
    let (cfg, bucket, k) = (state.cfg.clone(), state.bucket.clone(), old.clone());
    match web::block(move || remove(&cfg, &bucket, &k, store)).await {
        Ok(Ok(())) => {
            if store == ThumbStore::S3 {
                state.purge_later(vec![state.cfg.file_url(&old)]);
            }
        }
        Ok(Err(e)) => log::warn!("could not delete old thumbnail {old}: {e}"),
        Err(e) => log::warn!("could not delete old thumbnail {old}: {e}"),
    }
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
        // ffmpeg only extracts a frame; crop and encoding are shared with images.
        let frame = render_ffmpeg(ff, source)?;
        let r = render_native(&frame, cfg.thumb_max_alloc);
        let _ = std::fs::remove_file(&frame);
        r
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
    // Honour the EXIF orientation, so phone photos are thumbnailed upright.
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    encode_jpeg(&crop_to_tile(&img))
}

/// Centre-crop to 4:3 and scale down to 360×270. Smaller images are only cropped,
/// never upscaled.
fn crop_to_tile(img: &DynamicImage) -> DynamicImage {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let (cw, ch) = if u64::from(w) * 3 > u64::from(h) * 4 {
        ((h * 4 / 3).clamp(1, w), h)
    } else {
        (w, (w * 3 / 4).clamp(1, h))
    };
    let cropped = img.crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch);
    if cw > THUMB_W {
        cropped.resize_exact(THUMB_W, THUMB_H, FilterType::Triangle)
    } else {
        cropped
    }
}

/// Flatten transparency onto white and encode as a progressive 4:2:0 JPEG with
/// optimized Huffman tables.
fn encode_jpeg(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let rgba = img.to_rgba8();
    let rgb = RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y);
        let a = u32::from(p[3]);
        let blend = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
        Rgb([blend(p[0]), blend(p[1]), blend(p[2])])
    });
    let (w, h) = (
        u16::try_from(rgb.width()).map_err(|_| "thumbnail too wide")?,
        u16::try_from(rgb.height()).map_err(|_| "thumbnail too tall")?,
    );
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, QUALITY);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    enc.set_progressive(true);
    enc.set_optimized_huffman_tables(true);
    enc.encode(rgb.as_raw(), w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Extract one frame as PNG (at most 960 px, never upscaled); returns its path.
fn render_ffmpeg(ffmpeg: &Path, source: &Path) -> Result<PathBuf, String> {
    let out = source.with_extension("frame.png");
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
                "scale='min(960,iw)':'min(960,ih)':force_original_aspect_ratio=decrease",
                "-update",
                "1",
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
        if status.is_some_and(|s| s.success()) && std::fs::metadata(&out).is_ok_and(|m| m.len() > 0)
        {
            return Ok(out);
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

/// Generate thumbnails for files that have none (imported or adopted files). With
/// `rebuild`, also remake thumbnails of an older format version (new key, then the old
/// copy is deleted, so an interrupted run is safe to repeat).
pub async fn backfill(
    state: &State,
    user_id: Option<i64>,
    rebuild: bool,
    dry_run: bool,
) -> AppResult<BackfillReport> {
    let mut rep = BackfillReport::default();
    let files = state.db.files_for_thumbs(user_id, rebuild).await?;
    let store = state.cfg.thumb_storage;
    for f in files {
        if f.thumb_key.as_deref().is_some_and(is_current) {
            continue;
        }
        if !wanted(&state.cfg, &f.content_type) {
            rep.skipped += 1;
            continue;
        }
        if dry_run {
            println!("would thumbnail {} ({})", f.name, store.as_str());
            rep.made += 1;
            continue;
        }
        let (cfg, bucket) = (state.cfg.clone(), state.bucket.clone());
        let (key, ct) = (f.object_key.clone(), f.content_type.clone());
        let tk = fresh_key(&f.name);
        let k2 = tk.clone();
        let res = web::block(move || {
            let bytes = render_from_bucket(&cfg, &bucket, &key, &ct)?;
            save(&cfg, &bucket, &k2, &bytes, store).map_err(|e| e.to_string())
        })
        .await?;
        match res {
            Ok(()) => {
                state
                    .db
                    .file_set_thumb(f.name.clone(), Some((tk.clone(), store)))
                    .await?;
                retire(state, f.thumb_key.clone(), f.thumb_store, &tk).await;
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

/// Summary of a relocation run.
#[derive(Debug, Default)]
pub struct RelocateReport {
    pub moved: usize,
    pub already: usize,
    pub failed: usize,
}

/// Move every thumbnail to `to`. Per file: copy, update the row, then delete the old
/// copy — so an interrupted run is safe to repeat.
pub async fn relocate(state: &State, to: ThumbStore, dry_run: bool) -> AppResult<RelocateReport> {
    let mut rep = RelocateReport::default();
    for row in state.db.file_objects().await? {
        let (Some(key), Some(from)) = (row.thumb_key.clone(), row.thumb_store) else {
            continue;
        };
        if from == to {
            rep.already += 1;
            continue;
        }
        if dry_run {
            println!("would move {key} {} -> {}", from.as_str(), to.as_str());
            rep.moved += 1;
            continue;
        }
        // Same key in the new place (the URL changes with the location anyway).
        let (cfg, bucket, name, k) = (
            state.cfg.clone(),
            state.bucket.clone(),
            key.clone(),
            key.clone(),
        );
        let copied = web::block(move || {
            let bytes = match from {
                ThumbStore::Local => local_path(&cfg, &k)
                    .ok_or_else(|| "unsafe key".to_string())
                    .and_then(|p| std::fs::read(p).map_err(|e| e.to_string()))?,
                ThumbStore::S3 => {
                    let tmp = cfg
                        .tmp_dir()
                        .join(format!("mv-{}", crate::util::random_alnum(12, false)));
                    std::fs::create_dir_all(cfg.tmp_dir()).map_err(|e| e.to_string())?;
                    let r = bucket
                        .get_to_file(&k, &tmp, 64 << 20)
                        .map_err(|e| e.to_string())
                        .and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string()));
                    let _ = std::fs::remove_file(&tmp);
                    r?
                }
            };
            save(&cfg, &bucket, &name, &bytes, to)
                .map(|()| name)
                .map_err(|e| e.to_string())
        })
        .await?;
        let new_key = match copied {
            Ok(k) => k,
            Err(e) => {
                println!("could not move {key}: {e}");
                rep.failed += 1;
                continue;
            }
        };
        if !state
            .db
            .file_set_thumb(row.name.clone(), Some((new_key, to)))
            .await?
        {
            continue; // file deleted meanwhile; reconcile cleans up the copy
        }
        let (cfg, bucket, k) = (state.cfg.clone(), state.bucket.clone(), key.clone());
        if let Err(e) = web::block(move || remove(&cfg, &bucket, &k, from)).await? {
            println!("moved {key} but could not delete the old copy: {e}");
        }
        if from == ThumbStore::S3 {
            state.purge_later(vec![state.cfg.file_url(&key)]);
        }
        rep.moved += 1;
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
        assert_eq!(
            (back.width(), back.height()),
            (THUMB_W, THUMB_H),
            "4:3 crop"
        );
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert!(
            jpg.windows(2).any(|w| w == [0xFF, 0xC2]),
            "progressive (SOF2)"
        );
        // Portrait and tiny sources: cropped to 4:3, never upscaled.
        let tall = dir.join("tall.png");
        image::RgbImage::from_pixel(300, 900, Rgb([9, 9, 9]))
            .save(&tall)
            .unwrap();
        let t = image::load_from_memory(&render_native(&tall, 256 << 20).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (300, 225));
        let tiny = dir.join("tiny.png");
        image::RgbImage::from_pixel(40, 30, Rgb([9, 9, 9]))
            .save(&tiny)
            .unwrap();
        let t = image::load_from_memory(&render_native(&tiny, 256 << 20).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (40, 30));
        // a non-image is rejected cleanly
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(render_native(&bad, 256 << 20).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn thumbnails_follow_exif_orientation() {
        let dir =
            std::env::temp_dir().join(format!("ogari-or-{}", crate::util::random_alnum(8, false)));
        std::fs::create_dir_all(&dir).unwrap();
        // 64×48 source with orientation 6 (rotate 90°): upright it is 48×64 → crop 48×36.
        let src = dir.join("o.jpg");
        std::fs::write(&src, crate::services::metadata::tests::sensitive_jpeg(6)).unwrap();
        let t = image::load_from_memory(&render_native(&src, 256 << 20).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (48, 36));
        std::fs::write(&src, crate::services::metadata::tests::sensitive_jpeg(1)).unwrap();
        let t = image::load_from_memory(&render_native(&src, 256 << 20).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (64, 48));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The new encoder must beat the old one (320 px, q80, no subsampling) on a
    /// photo-like image while storing more pixels.
    #[test]
    fn thumbnails_are_lighter_than_before() {
        let photo = DynamicImage::ImageRgb8(image::RgbImage::from_fn(1600, 1200, |x, y| {
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) % 37;
            Rgb([
                ((x / 7 + n) % 256) as u8,
                ((y / 5 + n) % 256) as u8,
                (((x + y) / 9) % 256) as u8,
            ])
        }));
        let mut old = std::io::Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut old, 80)
            .encode_image(&photo.thumbnail(320, 320).to_rgb8())
            .unwrap();
        let new = encode_jpeg(&crop_to_tile(&photo)).unwrap();
        let old = old.into_inner();
        println!(
            "old {} bytes (320×240), new {} bytes (360×270)",
            old.len(),
            new.len()
        );
        assert!(new.len() < old.len(), "old {} new {}", old.len(), new.len());
    }
}
