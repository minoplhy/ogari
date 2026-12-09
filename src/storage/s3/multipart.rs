// SPDX-License-Identifier: MIT
//! Multipart upload without `ListParts`: part `ETags` are collected as parts complete
//! (by OGARI itself, or by the browser for direct uploads, which sends them back).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::client::{Body, Bucket, ObjectMeta};
use super::{S3Error, xml};

const MAX_PARTS: u64 = 10_000;

/// Part size actually used: at least `requested`, large enough for ≤ 10 000 parts.
pub fn effective_part_size(len: u64, requested: u64) -> u64 {
    requested.max(len.div_ceil(MAX_PARTS)).max(5 * 1024 * 1024)
}

impl Bucket {
    /// Start a multipart upload that a browser will fill; returns the upload id.
    pub fn create_multipart(&self, rel: &str, meta: &ObjectMeta) -> Result<String, S3Error> {
        self.mpu_create(&self.full_key(rel), meta)
    }

    /// Presigned `UploadPart` URL for part `number` of exactly `len` bytes.
    pub fn presign_part(
        &self,
        rel: &str,
        upload_id: &str,
        number: u32,
        len: u64,
        ttl_secs: u64,
    ) -> String {
        let q = [
            ("partNumber".to_string(), number.to_string()),
            ("uploadId".to_string(), upload_id.to_string()),
        ];
        let h = vec![("content-length".to_string(), len.to_string())];
        self.presign("PUT", &self.full_key(rel), &q, h, ttl_secs)
    }

    /// Complete a multipart upload with the part `ETags` the uploader collected.
    pub fn complete_multipart(
        &self,
        rel: &str,
        upload_id: &str,
        etags: &[(u32, String)],
    ) -> Result<(), S3Error> {
        self.mpu_complete(&self.full_key(rel), upload_id, etags)
    }

    /// Abort a multipart upload; aborting an unknown upload succeeds.
    pub fn abort_multipart(&self, rel: &str, upload_id: &str) -> Result<(), S3Error> {
        match self.mpu_abort(&self.full_key(rel), upload_id) {
            Err(e) if e.status == 404 => Ok(()),
            r => r,
        }
    }

    /// Upload a local file in parts; any failure aborts the upload so no hidden
    /// half-uploaded parts are left billing in the bucket.
    pub fn put_file_multipart(
        &self,
        rel: &str,
        path: &Path,
        len: u64,
        part_size: u64,
        meta: &ObjectMeta,
    ) -> Result<(), S3Error> {
        let full = self.full_key(rel);
        let upload_id = self.mpu_create(&full, meta)?;
        let result = self.mpu_send_parts(
            &full,
            &upload_id,
            path,
            len,
            effective_part_size(len, part_size),
        );
        if let Err(e) = &result {
            log::warn!("multipart upload of {rel} failed ({e}); aborting");
            if let Err(abort) = self.mpu_abort(&full, &upload_id) {
                log::error!("could not abort multipart upload {upload_id}: {abort}");
            }
        }
        result
    }

    fn mpu_create(&self, full: &str, meta: &ObjectMeta) -> Result<String, S3Error> {
        let q = [("uploads".to_string(), String::new())];
        let mut h = vec![("content-type".to_string(), meta.content_type.clone())];
        if let Some(c) = &meta.cache_control {
            h.push(("cache-control".into(), c.clone()));
        }
        if let Some(d) = &meta.content_disposition {
            h.push(("content-disposition".into(), d.clone()));
        }
        let text = self
            .send("POST", full, &q, h, Body::Empty)?
            .into_string()
            .unwrap_or_default();
        xml::text(&text, "UploadId")
            .ok_or_else(|| S3Error::new(200, "NoUploadId", "missing UploadId"))
    }

    fn mpu_send_parts(
        &self,
        full: &str,
        upload_id: &str,
        path: &Path,
        len: u64,
        part: u64,
    ) -> Result<(), S3Error> {
        let io = |e: std::io::Error| S3Error::new(0, "io", e.to_string());
        let mut etags = Vec::new();
        let mut offset = 0u64;
        let mut number = 1u32;
        while offset < len || (len == 0 && number == 1) {
            let this = part.min(len - offset);
            let mut f = std::fs::File::open(path).map_err(io)?;
            f.seek(SeekFrom::Start(offset)).map_err(io)?;
            let q = [
                ("partNumber".to_string(), number.to_string()),
                ("uploadId".to_string(), upload_id.to_string()),
            ];
            let r = self.send(
                "PUT",
                full,
                &q,
                Vec::new(),
                Body::Reader(Box::new(f.take(this)), this),
            )?;
            let etag = r.header("etag").map(str::to_string).ok_or_else(|| {
                S3Error::new(200, "NoETag", format!("part {number} returned no ETag"))
            })?;
            etags.push((number, etag));
            offset += this;
            number += 1;
            if len == 0 {
                break;
            }
        }
        self.mpu_complete(full, upload_id, &etags)
    }

    fn mpu_complete(
        &self,
        full: &str,
        upload_id: &str,
        etags: &[(u32, String)],
    ) -> Result<(), S3Error> {
        let mut body = String::from("<CompleteMultipartUpload>");
        for (n, e) in etags {
            body.push_str(&format!(
                "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
                xml::escape(e)
            ));
        }
        body.push_str("</CompleteMultipartUpload>");
        let q = [("uploadId".to_string(), upload_id.to_string())];
        let h = vec![("content-type".to_string(), "application/xml".to_string())];
        let text = self
            .send("POST", full, &q, h, Body::Bytes(body.as_bytes()))?
            .into_string()
            .unwrap_or_default();
        // S3 may report a failed completion with HTTP 200 and an <Error> body.
        if text.contains("<Error>") {
            return Err(S3Error::new(
                200,
                xml::text(&text, "Code").unwrap_or_default(),
                xml::text(&text, "Message").unwrap_or_default(),
            ));
        }
        Ok(())
    }

    fn mpu_abort(&self, full: &str, upload_id: &str) -> Result<(), S3Error> {
        let q = [("uploadId".to_string(), upload_id.to_string())];
        self.send("DELETE", full, &q, Vec::new(), Body::Empty)
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_sizes() {
        let mb = 1024 * 1024;
        assert_eq!(effective_part_size(1000 * mb, 100 * mb), 100 * mb);
        assert_eq!(effective_part_size(10, 1), 5 * mb);
        // 2 TB with 100 MB parts would need 20 000 parts → grows
        assert!(
            effective_part_size(2_000_000 * mb, 100 * mb).saturating_mul(MAX_PARTS)
                >= 2_000_000 * mb
        );
    }
}
