// SPDX-License-Identifier: MIT
// Lossless removal of image metadata (EXIF, XMP, IPTC, comments, text chunks) from JPEG,
// PNG and WebP in the browser, before a direct upload. Orientation is kept as a minimal
// EXIF block and the ICC colour profile is kept. A port of src/services/metadata.rs:
// the output must stay byte-identical to the server's.
'use strict';
(() => {
  const te = (s) => new TextEncoder().encode(s);
  const eq = (b, off, s) => { const t = te(s); if (off + t.length > b.length) return false; for (let i = 0; i < t.length; i++) if (b[off + i] !== t[i]) return false; return true; };
  const bad = (m) => { const e = new Error(m); e.badImage = true; return e; };

  function detect(b) {
    if (b.length >= 3 && b[0] === 0xFF && b[1] === 0xD8 && b[2] === 0xFF) return 'jpeg';
    if (b.length >= 8 && b[0] === 0x89 && eq(b, 1, 'PNG\r\n\x1a\n')) return 'png';
    if (b.length >= 12 && eq(b, 0, 'RIFF') && eq(b, 8, 'WEBP')) return 'webp';
    return null;
  }

  function exifOrientation(t) {
    if (eq(t, 0, 'Exif\0\0')) t = t.subarray(6);
    let le;
    if (eq(t, 0, 'II')) le = true; else if (eq(t, 0, 'MM')) le = false; else return 1;
    const u16 = (i) => (i + 2 > t.length ? null : le ? t[i] | (t[i + 1] << 8) : (t[i] << 8) | t[i + 1]);
    const u32 = (i) => (i + 4 > t.length ? null : le
      ? (t[i] | (t[i + 1] << 8) | (t[i + 2] << 16) | (t[i + 3] << 24)) >>> 0
      : ((t[i] << 24) | (t[i + 1] << 16) | (t[i + 2] << 8) | t[i + 3]) >>> 0);
    if (u16(2) !== 42) return 1;
    const ifd = u32(4); if (ifd === null) return 1;
    const count = u16(ifd); if (count === null) return 1;
    for (let i = 0; i < Math.min(count, 512); i++) {
      const e = ifd + 2 + i * 12;
      if (u16(e) === 0x0112 && u16(e + 2) === 3) { const v = u16(e + 8); return v >= 1 && v <= 8 ? v : 1; }
    }
    return 1;
  }

  function minimalTiff(o) {
    return new Uint8Array([0x4D, 0x4D, 0, 0x2A, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, o >> 8, o & 0xFF, 0, 0, 0, 0, 0, 0]);
  }

  class Out {
    constructor() { this.parts = []; this.len = 0; }
    push(u8) { this.parts.push(u8); this.len += u8.length; }
    bytes(arr) { this.push(new Uint8Array(arr)); }
    done() { const o = new Uint8Array(this.len); let p = 0; for (const x of this.parts) { o.set(x, p); p += x.length; } return o; }
  }

  function stripJpeg(b) {
    if (b[0] !== 0xFF || b[1] !== 0xD8) throw bad('not a JPEG');
    let p = 2, orientation = 1, app0 = null;
    const kept = new Out();
    const need = (n) => { if (p + n > b.length) throw bad('the image ends unexpectedly'); };
    for (;;) {
      need(1);
      if (b[p++] !== 0xFF) throw bad('JPEG marker expected');
      let m = 0xFF;
      while (m === 0xFF) { need(1); m = b[p++]; }
      if (m === 0x00) throw bad('invalid JPEG marker');
      if (m === 0xD9) { kept.bytes([0xFF, 0xD9]); break; }
      if (m === 0x01 || (m >= 0xD0 && m <= 0xD7)) { kept.bytes([0xFF, m]); continue; }
      need(2);
      const len = (b[p] << 8) | b[p + 1];
      if (len < 2) throw bad('invalid JPEG segment length');
      const lenBytes = b.subarray(p, p + 2);
      p += 2;
      need(len - 2);
      const payload = b.subarray(p, p + len - 2);
      p += len - 2;
      let keep;
      if (m === 0xE0) keep = eq(payload, 0, 'JFIF\0') || eq(payload, 0, 'JFXX\0');
      else if (m === 0xE1) { if (eq(payload, 0, 'Exif\0\0')) orientation = exifOrientation(payload); keep = false; }
      else if (m === 0xE2) keep = eq(payload, 0, 'ICC_PROFILE\0');
      else if (m === 0xEE) keep = eq(payload, 0, 'Adobe');
      else if ((m >= 0xE3 && m <= 0xED) || m === 0xEF || m === 0xFE) keep = false;
      else keep = true;
      if (keep) {
        const seg = new Out();
        seg.bytes([0xFF, m]); seg.push(lenBytes); seg.push(payload);
        if (m === 0xE0 && app0 === null) app0 = seg.done(); else kept.push(seg.done());
      }
      if (m === 0xDA) break;
    }
    const out = new Out();
    out.bytes([0xFF, 0xD8]);
    if (app0) out.push(app0);
    if (orientation !== 1) {
      const t = minimalTiff(orientation);
      const n = 6 + t.length + 2;
      out.bytes([0xFF, 0xE1, n >> 8, n & 0xFF]);
      out.push(te('Exif\0\0'));
      out.push(t);
    }
    out.push(kept.done());
    out.push(b.subarray(p));
    return out.done();
  }

  const CRC = (() => {
    const t = new Uint32Array(256);
    for (let n = 0; n < 256; n++) { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320 ^ (c >>> 1) : c >>> 1; t[n] = c >>> 0; }
    return t;
  })();
  function crc32(parts) {
    let c = 0xFFFFFFFF;
    for (const p of parts) for (let i = 0; i < p.length; i++) c = CRC[(c ^ p[i]) & 0xFF] ^ (c >>> 8);
    return (c ^ 0xFFFFFFFF) >>> 0;
  }
  const be32 = (n) => [(n >>> 24) & 0xFF, (n >>> 16) & 0xFF, (n >>> 8) & 0xFF, n & 0xFF];
  const le32 = (n) => [n & 0xFF, (n >>> 8) & 0xFF, (n >>> 16) & 0xFF, (n >>> 24) & 0xFF];

  function stripPng(b) {
    if (b.length < 8 || b[0] !== 0x89 || !eq(b, 1, 'PNG\r\n\x1a\n')) throw bad('not a PNG');
    const out = new Out();
    out.push(b.subarray(0, 8));
    let p = 8, orientation = 1, wroteExif = false;
    for (;;) {
      if (p + 8 > b.length) throw bad('the image ends unexpectedly');
      const len = ((b[p] << 24) | (b[p + 1] << 16) | (b[p + 2] << 8) | b[p + 3]) >>> 0;
      const kind = String.fromCharCode(b[p + 4], b[p + 5], b[p + 6], b[p + 7]);
      if (len > 0x7FFFFFFF || !/^[A-Za-z]{4}$/.test(kind)) throw bad('invalid PNG chunk');
      const end = p + 8 + len + 4;
      if (end > b.length) throw bad('the image ends unexpectedly');
      if (['eXIf', 'tEXt', 'zTXt', 'iTXt', 'tIME'].includes(kind)) {
        if (kind === 'eXIf') orientation = exifOrientation(b.subarray(p + 8, p + 8 + len));
        p = end;
        continue;
      }
      if ((kind === 'IDAT' || kind === 'IEND') && orientation !== 1 && !wroteExif) {
        const t = minimalTiff(orientation);
        out.bytes(be32(t.length)); out.push(te('eXIf')); out.push(t);
        out.bytes(be32(crc32([te('eXIf'), t])));
        wroteExif = true;
      }
      out.push(b.subarray(p, end));
      p = end;
      if (kind === 'IEND') return out.done();
    }
  }

  function stripWebp(b) {
    if (!eq(b, 0, 'RIFF') || !eq(b, 8, 'WEBP')) throw bad('not a WebP');
    const riffEnd = 8 + ((b[4] | (b[5] << 8) | (b[6] << 16) | (b[7] << 24)) >>> 0);
    const end = Math.min(riffEnd, b.length);
    const chunks = [];
    let p = 12;
    while (p + 8 <= end) {
      const size = (b[p + 4] | (b[p + 5] << 8) | (b[p + 6] << 16) | (b[p + 7] << 24)) >>> 0;
      const data = p + 8;
      if (data + size > end) throw bad('WebP chunk runs past the end');
      chunks.push({ cc: String.fromCharCode(b[p], b[p + 1], b[p + 2], b[p + 3]), data, size });
      p = data + size + (size & 1);
    }
    if (!chunks.length) throw bad('empty WebP');
    let orientation = 1;
    for (const c of chunks) if (c.cc === 'EXIF') orientation = exifOrientation(b.subarray(c.data, c.data + c.size));
    const hasVp8x = chunks.some((c) => c.cc === 'VP8X');
    const exif = orientation !== 1 && hasVp8x ? minimalTiff(orientation) : null;
    const kept = chunks.filter((c) => c.cc !== 'EXIF' && c.cc !== 'XMP ');
    const padded = (n) => 8 + n + (n & 1);
    let riff = 4 + kept.reduce((a, c) => a + padded(c.size), 0) + (exif ? padded(exif.length) : 0);
    if (riff > 0xFFFFFFFF) throw bad('WebP too large');
    const out = new Out();
    out.push(te('RIFF')); out.bytes(le32(riff)); out.push(te('WEBP'));
    for (const c of kept) {
      out.push(te(c.cc)); out.bytes(le32(c.size));
      if (c.cc === 'VP8X' && c.size >= 1) {
        const d = b.slice(c.data, c.data + c.size);
        d[0] &= ~(0x08 | 0x04);
        if (exif) d[0] |= 0x08;
        out.push(d);
      } else {
        out.push(b.subarray(c.data, c.data + c.size));
      }
      if (c.size & 1) out.bytes([0]);
    }
    if (exif) {
      out.push(te('EXIF')); out.bytes(le32(exif.length)); out.push(exif);
      if (exif.length & 1) out.bytes([0]);
    }
    return out.done();
  }

  // Returns the cleaned bytes, or null when the data is not JPEG/PNG/WebP.
  // Throws (err.badImage) when it claims to be one but is broken.
  function strip(bytes) {
    const kind = detect(bytes);
    if (!kind) return null;
    return kind === 'jpeg' ? stripJpeg(bytes) : kind === 'png' ? stripPng(bytes) : stripWebp(bytes);
  }

  globalThis.OGARI_STRIP = { strip, detect };
})();
