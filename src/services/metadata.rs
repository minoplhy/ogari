// SPDX-License-Identifier: MIT
//! Lossless removal of image metadata (EXIF, XMP, IPTC, comments, text chunks) from
//! JPEG, PNG and WebP, so public files don't carry GPS positions, device serials,
//! timestamps or author names.
//!
//! Only container metadata is touched: compressed image data is copied byte for byte.
//! Two things are kept on purpose: the **orientation** (rewritten as a minimal EXIF
//! block holding just that tag, so photos don't turn sideways) and the **ICC colour
//! profile** (so colours don't shift). Everything is streamed, so huge files never sit
//! in memory. Formats are recognised by their magic bytes; other files are left alone.
//!
//! `web/js/core/strip.js` does the same in the browser for direct uploads and must stay
//! byte-identical in its output.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Image formats we can clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Webp,
}

/// The file claims to be a JPEG/PNG/WebP but its structure is broken.
#[derive(Debug)]
pub struct BadImage(pub String);

impl std::fmt::Display for BadImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn bad(msg: impl Into<String>) -> BadImage {
    BadImage(msg.into())
}

impl From<io::Error> for BadImage {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            bad("the image ends unexpectedly")
        } else {
            bad(format!("i/o error: {e}"))
        }
    }
}

/// Recognise a format from the first bytes of a file.
pub fn detect(head: &[u8]) -> Option<Kind> {
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Kind::Jpeg)
    } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Kind::Png)
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some(Kind::Webp)
    } else {
        None
    }
}

/// Strip `src` into `dst`. Returns `Ok(None)` (and writes nothing) when `src` is not a
/// format we handle.
pub fn strip_file(src: &Path, dst: &Path) -> Result<Option<Kind>, BadImage> {
    let mut f = File::open(src)?;
    let mut head = [0u8; 12];
    let n = read_up_to(&mut f, &mut head)?;
    let Some(kind) = detect(&head[..n]) else {
        return Ok(None);
    };
    f.seek(SeekFrom::Start(0))?;
    let mut out = BufWriter::new(File::create(dst)?);
    match kind {
        Kind::Jpeg => strip_jpeg(&mut BufReader::new(f), &mut out)?,
        Kind::Png => strip_png(&mut BufReader::new(f), &mut out)?,
        Kind::Webp => strip_webp(&mut f, &mut out)?,
    }
    out.flush()?;
    Ok(Some(kind))
}

/// In-memory variant (tests, small buffers).
pub fn strip_bytes(data: &[u8]) -> Result<Option<Vec<u8>>, BadImage> {
    let Some(kind) = detect(data) else {
        return Ok(None);
    };
    let mut out = Vec::new();
    match kind {
        Kind::Jpeg => strip_jpeg(&mut io::Cursor::new(data), &mut out)?,
        Kind::Png => strip_png(&mut io::Cursor::new(data), &mut out)?,
        Kind::Webp => strip_webp(&mut io::Cursor::new(data), &mut out)?,
    }
    Ok(Some(out))
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

// --- EXIF orientation ---------------------------------------------------------------

/// Read the Orientation tag (0x0112) from a TIFF structure (the body of an EXIF block).
/// Anything odd yields 1 ("normal"): a weird EXIF must never fail an upload.
pub fn exif_orientation(tiff: &[u8]) -> u16 {
    let tiff = tiff.strip_prefix(b"Exif\0\0").unwrap_or(tiff);
    let le = match tiff.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return 1,
    };
    let u16_at = |i: usize| {
        tiff.get(i..i + 2).map(|b| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        })
    };
    let u32_at = |i: usize| {
        tiff.get(i..i + 4).map(|b| {
            let a = [b[0], b[1], b[2], b[3]];
            if le {
                u32::from_le_bytes(a)
            } else {
                u32::from_be_bytes(a)
            }
        })
    };
    if u16_at(2) != Some(42) {
        return 1;
    }
    let Some(ifd) = u32_at(4).map(|o| o as usize) else {
        return 1;
    };
    let Some(count) = u16_at(ifd) else {
        return 1;
    };
    for i in 0..usize::from(count.min(512)) {
        let e = ifd + 2 + i * 12;
        if u16_at(e) == Some(0x0112) && u16_at(e + 2) == Some(3) {
            // Only the eight defined orientations; anything else means "normal".
            return u16_at(e + 8).filter(|v| (1..=8).contains(v)).unwrap_or(1);
        }
    }
    1
}

/// A minimal big-endian TIFF block holding only the Orientation tag.
pub fn minimal_tiff(orientation: u16) -> Vec<u8> {
    let mut t = Vec::with_capacity(26);
    t.extend_from_slice(b"MM\0\x2a"); // byte order + magic
    t.extend_from_slice(&8u32.to_be_bytes()); // IFD0 offset
    t.extend_from_slice(&1u16.to_be_bytes()); // one entry
    t.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
    t.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    t.extend_from_slice(&1u32.to_be_bytes()); // count
    t.extend_from_slice(&orientation.to_be_bytes());
    t.extend_from_slice(&[0, 0]); // value padding
    t.extend_from_slice(&0u32.to_be_bytes()); // no next IFD
    t
}

// --- JPEG ---------------------------------------------------------------------------

/// Headers before the image data are small; refuse absurd ones.
const MAX_JPEG_HEADERS: usize = 32 << 20;

fn strip_jpeg(r: &mut impl Read, w: &mut impl Write) -> Result<(), BadImage> {
    let mut soi = [0u8; 2];
    r.read_exact(&mut soi)?;
    if soi != [0xFF, 0xD8] {
        return Err(bad("not a JPEG"));
    }
    let mut orientation = 1;
    let mut app0: Option<Vec<u8>> = None; // JFIF stays first
    let mut kept: Vec<u8> = Vec::new(); // other segments, in order
    loop {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)?;
        if b[0] != 0xFF {
            return Err(bad("JPEG marker expected"));
        }
        let mut m = 0xFF;
        while m == 0xFF {
            r.read_exact(&mut b)?;
            m = b[0];
        }
        match m {
            0x00 => return Err(bad("invalid JPEG marker")),
            0xD9 => {
                // EOI before any image data
                kept.extend_from_slice(&[0xFF, 0xD9]);
                break;
            }
            0x01 | 0xD0..=0xD7 => {
                kept.extend_from_slice(&[0xFF, m]);
                continue;
            }
            _ => {}
        }
        let mut lb = [0u8; 2];
        r.read_exact(&mut lb)?;
        let len = usize::from(u16::from_be_bytes(lb));
        if len < 2 {
            return Err(bad("invalid JPEG segment length"));
        }
        let mut payload = vec![0u8; len - 2];
        r.read_exact(&mut payload)?;
        let keep = match m {
            0xE0 => payload.starts_with(b"JFIF\0") || payload.starts_with(b"JFXX\0"),
            0xE1 => {
                if payload.starts_with(b"Exif\0\0") {
                    orientation = exif_orientation(&payload);
                }
                false
            }
            0xE2 => payload.starts_with(b"ICC_PROFILE\0"),
            0xEE => payload.starts_with(b"Adobe"),
            0xE3..=0xED | 0xEF | 0xFE => false,
            _ => true,
        };
        if keep {
            let seg = if m == 0xE0 && app0.is_none() {
                app0.insert(Vec::new())
            } else {
                &mut kept
            };
            seg.extend_from_slice(&[0xFF, m]);
            seg.extend_from_slice(&lb);
            seg.extend_from_slice(&payload);
        }
        if kept.len() > MAX_JPEG_HEADERS {
            return Err(bad("JPEG headers too large"));
        }
        if m == 0xDA {
            break; // start of scan: the rest is image data
        }
    }
    w.write_all(&[0xFF, 0xD8])?;
    if let Some(a) = &app0 {
        w.write_all(a)?;
    }
    if orientation != 1 {
        let mut body = b"Exif\0\0".to_vec();
        body.extend_from_slice(&minimal_tiff(orientation));
        w.write_all(&[0xFF, 0xE1])?;
        w.write_all(&((body.len() + 2) as u16).to_be_bytes())?;
        w.write_all(&body)?;
    }
    w.write_all(&kept)?;
    io::copy(r, w)?;
    Ok(())
}

// --- PNG ----------------------------------------------------------------------------

const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for p in parts {
        for &b in *p {
            c = CRC_TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn png_chunk(w: &mut impl Write, kind: [u8; 4], data: &[u8]) -> io::Result<()> {
    w.write_all(&(data.len() as u32).to_be_bytes())?;
    w.write_all(&kind)?;
    w.write_all(data)?;
    w.write_all(&crc32(&[&kind, data]).to_be_bytes())
}

/// Metadata chunks are read into memory; refuse absurd ones.
const MAX_PNG_META_CHUNK: u32 = 16 << 20;

fn strip_png(r: &mut impl Read, w: &mut impl Write) -> Result<(), BadImage> {
    let mut sig = [0u8; 8];
    r.read_exact(&mut sig)?;
    if &sig != b"\x89PNG\r\n\x1a\n" {
        return Err(bad("not a PNG"));
    }
    w.write_all(&sig)?;
    let mut orientation = 1;
    let mut wrote_exif = false;
    loop {
        let mut hdr = [0u8; 8];
        r.read_exact(&mut hdr)?;
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        if len > 0x7FFF_FFFF || !kind.iter().all(u8::is_ascii_alphabetic) {
            return Err(bad("invalid PNG chunk"));
        }
        let drop = matches!(&kind, b"eXIf" | b"tEXt" | b"zTXt" | b"iTXt" | b"tIME");
        if drop {
            if &kind == b"eXIf" {
                if len > MAX_PNG_META_CHUNK {
                    return Err(bad("PNG eXIf chunk too large"));
                }
                let mut data = vec![0u8; len as usize];
                r.read_exact(&mut data)?;
                orientation = exif_orientation(&data);
                io::copy(&mut r.by_ref().take(4), &mut io::sink())?;
            } else {
                let skipped = io::copy(&mut r.by_ref().take(u64::from(len) + 4), &mut io::sink())?;
                if skipped != u64::from(len) + 4 {
                    return Err(bad("the image ends unexpectedly"));
                }
            }
            continue;
        }
        // eXIf must come before the image data.
        if (&kind == b"IDAT" || &kind == b"IEND") && orientation != 1 && !wrote_exif {
            png_chunk(w, *b"eXIf", &minimal_tiff(orientation))?;
            wrote_exif = true;
        }
        w.write_all(&hdr)?;
        let copied = io::copy(&mut r.by_ref().take(u64::from(len) + 4), w)?;
        if copied != u64::from(len) + 4 {
            return Err(bad("the image ends unexpectedly"));
        }
        if &kind == b"IEND" {
            return Ok(()); // anything after IEND is dropped
        }
    }
}

// --- WebP ---------------------------------------------------------------------------

const VP8X_EXIF: u8 = 0x08;
const VP8X_XMP: u8 = 0x04;

struct Chunk {
    fourcc: [u8; 4],
    offset: u64, // start of data
    size: u32,
}

fn strip_webp<R: Read + Seek>(r: &mut R, w: &mut impl Write) -> Result<(), BadImage> {
    let mut hdr = [0u8; 12];
    r.read_exact(&mut hdr)?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WEBP" {
        return Err(bad("not a WebP"));
    }
    let riff_end = 8 + u64::from(u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]));
    let file_len = r.seek(SeekFrom::End(0))?;
    let end = riff_end.min(file_len);
    // Pass 1: chunk table.
    let mut chunks = Vec::new();
    let mut pos = 12u64;
    while pos + 8 <= end {
        r.seek(SeekFrom::Start(pos))?;
        let mut ch = [0u8; 8];
        r.read_exact(&mut ch)?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
        let data = pos + 8;
        if data + u64::from(size) > end {
            return Err(bad("WebP chunk runs past the end"));
        }
        chunks.push(Chunk {
            fourcc: [ch[0], ch[1], ch[2], ch[3]],
            offset: data,
            size,
        });
        pos = data + u64::from(size) + u64::from(size & 1);
    }
    if chunks.is_empty() {
        return Err(bad("empty WebP"));
    }
    let mut orientation = 1;
    for c in chunks.iter().filter(|c| &c.fourcc == b"EXIF") {
        if c.size > MAX_PNG_META_CHUNK {
            return Err(bad("WebP EXIF chunk too large"));
        }
        let mut data = vec![0u8; c.size as usize];
        r.seek(SeekFrom::Start(c.offset))?;
        r.read_exact(&mut data)?;
        orientation = exif_orientation(&data);
    }
    let has_vp8x = chunks.iter().any(|c| &c.fourcc == b"VP8X");
    let exif_out = (orientation != 1 && has_vp8x).then(|| minimal_tiff(orientation));
    let kept: Vec<&Chunk> = chunks
        .iter()
        .filter(|c| &c.fourcc != b"EXIF" && &c.fourcc != b"XMP ")
        .collect();
    let padded = |n: u64| 8 + n + (n & 1);
    let mut riff_size = 4u64 + kept.iter().map(|c| padded(u64::from(c.size))).sum::<u64>();
    if let Some(e) = &exif_out {
        riff_size += padded(e.len() as u64);
    }
    let riff_size = u32::try_from(riff_size).map_err(|_| bad("WebP too large"))?;
    // Pass 2: write.
    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WEBP")?;
    for c in kept {
        w.write_all(&c.fourcc)?;
        w.write_all(&c.size.to_le_bytes())?;
        r.seek(SeekFrom::Start(c.offset))?;
        if &c.fourcc == b"VP8X" && c.size >= 1 {
            let mut data = vec![0u8; c.size as usize];
            r.read_exact(&mut data)?;
            data[0] &= !(VP8X_EXIF | VP8X_XMP);
            if exif_out.is_some() {
                data[0] |= VP8X_EXIF;
            }
            w.write_all(&data)?;
        } else {
            let copied = io::copy(&mut r.by_ref().take(u64::from(c.size)), w)?;
            if copied != u64::from(c.size) {
                return Err(bad("the image ends unexpectedly"));
            }
        }
        if c.size & 1 == 1 {
            w.write_all(&[0])?;
        }
    }
    if let Some(e) = exif_out {
        w.write_all(b"EXIF")?;
        w.write_all(&(e.len() as u32).to_le_bytes())?;
        w.write_all(&e)?;
        if e.len() & 1 == 1 {
            w.write_all(&[0])?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A big-endian TIFF with Orientation, a GPS IFD pointer and an Artist string.
    pub fn sensitive_tiff(orientation: u16) -> Vec<u8> {
        let mut t = Vec::new();
        t.extend_from_slice(b"MM\0\x2a");
        t.extend_from_slice(&8u32.to_be_bytes());
        t.extend_from_slice(&3u16.to_be_bytes());
        // Orientation
        t.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]);
        t.extend_from_slice(&orientation.to_be_bytes());
        t.extend_from_slice(&[0, 0]);
        // Artist (ASCII, 4 bytes inline)
        t.extend_from_slice(&[0x01, 0x3B, 0, 2, 0, 0, 0, 4]);
        t.extend_from_slice(b"Bob\0");
        // GPSInfo IFD pointer (just has to be recognisable)
        t.extend_from_slice(&[0x88, 0x25, 0, 4, 0, 0, 0, 1, 0, 0, 0, 50]);
        t.extend_from_slice(&0u32.to_be_bytes());
        t.extend_from_slice(b"GPS-LAT-13.7563N-LON-100.5018E");
        t
    }

    fn jpeg_pixels() -> Vec<u8> {
        let img =
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 3, y as u8 * 5, 90]));
        let mut out = io::Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&img)
            .unwrap();
        out.into_inner()
    }

    /// Insert segments right after SOI.
    pub fn jpeg_with(segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let base = jpeg_pixels();
        let mut out = vec![0xFF, 0xD8];
        for (m, payload) in segments {
            out.extend_from_slice(&[0xFF, *m]);
            out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(payload);
        }
        out.extend_from_slice(&base[2..]);
        out
    }

    pub fn sensitive_jpeg(orientation: u16) -> Vec<u8> {
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&sensitive_tiff(orientation));
        let mut icc = b"ICC_PROFILE\0\x01\x01".to_vec();
        icc.extend_from_slice(b"fake-profile-bytes");
        jpeg_with(&[
            (0xE1, exif),
            (
                0xE1,
                b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>GPS secret</x:xmpmeta>".to_vec(),
            ),
            (0xED, b"Photoshop 3.0\0IPTC-city-Bangkok".to_vec()),
            (0xFE, b"comment: taken at home".to_vec()),
            (0xE2, icc),
        ])
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn jpeg_strips_everything_but_orientation_and_icc() {
        let src = sensitive_jpeg(6);
        let out = strip_bytes(&src).unwrap().unwrap();
        for leak in [
            &b"GPS"[..],
            b"Bob",
            b"xmpmeta",
            b"Bangkok",
            b"comment",
            b"Photoshop",
        ] {
            assert!(
                !contains(&out, leak),
                "leaked {:?}",
                String::from_utf8_lossy(leak)
            );
        }
        assert!(contains(&out, b"ICC_PROFILE\0"), "colour profile kept");
        assert_eq!(
            exif_orientation(&out[out.windows(6).position(|w| w == b"Exif\0\0").unwrap()..]),
            6
        );
        // pixels unchanged
        let a = image::load_from_memory(&src).unwrap().to_rgb8();
        let b = image::load_from_memory(&out).unwrap().to_rgb8();
        assert_eq!(a, b);
        // already clean → stable, orientation 1 → no EXIF at all
        assert_eq!(strip_bytes(&out).unwrap().unwrap(), out);
        let plain = strip_bytes(&sensitive_jpeg(1)).unwrap().unwrap();
        assert!(!contains(&plain, b"Exif"));
    }

    #[test]
    fn jpeg_errors_and_non_images() {
        let src = sensitive_jpeg(1);
        assert!(strip_bytes(&src[..40]).is_err(), "truncated in the headers");
        assert!(strip_bytes(b"not an image at all").unwrap().is_none());
        assert!(strip_bytes(&[0xFF, 0xD8, 0xFF, 0x00, 0x00]).is_err());
    }

    pub fn sensitive_png(orientation: u16) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let mut base = io::Cursor::new(Vec::new());
        img.write_to(&mut base, image::ImageFormat::Png).unwrap();
        let base = base.into_inner();
        // after signature + IHDR (8 + 25 bytes)
        let (head, rest) = base.split_at(33);
        let mut out = head.to_vec();
        png_chunk(&mut out, *b"iCCP", b"profile\0\0fake").unwrap();
        png_chunk(&mut out, *b"tEXt", b"Author\0Bob").unwrap();
        png_chunk(&mut out, *b"eXIf", &sensitive_tiff(orientation)).unwrap();
        png_chunk(&mut out, *b"tIME", &[7, 0xE9, 12, 9, 10, 0, 0]).unwrap();
        out.extend_from_slice(rest);
        out.extend_from_slice(b"trailing secret");
        out
    }

    #[test]
    fn png_strips_text_and_exif() {
        let src = sensitive_png(8);
        let out = strip_bytes(&src).unwrap().unwrap();
        for leak in [&b"Bob"[..], b"GPS", b"tIME", b"tEXt", b"trailing"] {
            assert!(
                !contains(&out, leak),
                "leaked {:?}",
                String::from_utf8_lossy(leak)
            );
        }
        assert!(contains(&out, b"iCCP"));
        let pos = out.windows(4).position(|w| w == b"eXIf").unwrap();
        assert_eq!(exif_orientation(&out[pos + 4..]), 8);
        let a = image::load_from_memory(&src).unwrap().to_rgba8();
        let b = image::load_from_memory(&out).unwrap().to_rgba8();
        assert_eq!(a, b);
    }

    fn push(chunks: &mut Vec<u8>, cc: [u8; 4], d: &[u8]) {
        chunks.extend_from_slice(&cc);
        chunks.extend_from_slice(&(d.len() as u32).to_le_bytes());
        chunks.extend_from_slice(d);
        if d.len() % 2 == 1 {
            chunks.push(0);
        }
    }

    pub fn sensitive_webp(orientation: u16) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([9, 8, 7, 255]));
        let mut base = io::Cursor::new(Vec::new());
        img.write_to(&mut base, image::ImageFormat::WebP).unwrap();
        let base = base.into_inner();
        // base is a simple-format lossless WebP: RIFF size WEBP VP8L…; wrap in VP8X
        let lossless = &base[12..];
        let mut canvas = vec![VP8X_EXIF | VP8X_XMP, 0, 0, 0];
        canvas.extend_from_slice(&[7, 0, 0, 7, 0, 0]); // canvas 8×8 (minus one, 24-bit LE)
        let mut chunks = Vec::new();
        push(&mut chunks, *b"VP8X", &canvas);
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&sensitive_tiff(orientation));
        chunks.extend_from_slice(lossless); // already a complete VP8L chunk
        push(&mut chunks, *b"EXIF", &exif);
        push(&mut chunks, *b"XMP ", b"<x:xmpmeta>GPS secret</x:xmpmeta>");
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&((chunks.len() + 4) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(&chunks);
        out
    }

    #[test]
    fn webp_strips_exif_and_xmp_and_fixes_headers() {
        let src = sensitive_webp(3);
        assert!(image::load_from_memory(&src).is_ok(), "fixture decodes");
        let out = strip_bytes(&src).unwrap().unwrap();
        for leak in [&b"GPS"[..], b"Bob", b"XMP "] {
            assert!(
                !contains(&out, leak),
                "leaked {:?}",
                String::from_utf8_lossy(leak)
            );
        }
        let riff = u32::from_le_bytes([out[4], out[5], out[6], out[7]]) as usize;
        assert_eq!(riff + 8, out.len(), "RIFF size matches");
        let flags = out[20];
        assert_eq!(flags & VP8X_XMP, 0);
        assert_eq!(flags & VP8X_EXIF, VP8X_EXIF, "orientation kept");
        let pos = out.windows(4).position(|w| w == b"EXIF").unwrap();
        assert_eq!(exif_orientation(&out[pos + 8..]), 3);
        let a = image::load_from_memory(&src).unwrap().to_rgba8();
        let b = image::load_from_memory(&out).unwrap().to_rgba8();
        assert_eq!(a, b);
        // orientation 1: no EXIF chunk, flag cleared
        let out1 = strip_bytes(&sensitive_webp(1)).unwrap().unwrap();
        assert!(!contains(&out1, b"EXIF"));
        assert_eq!(out1[20] & VP8X_EXIF, 0);
    }

    #[test]
    fn minimal_tiff_round_trips() {
        for o in 1..=8 {
            assert_eq!(exif_orientation(&minimal_tiff(o)), o);
        }
        assert_eq!(exif_orientation(b"garbage"), 1);
    }
}
