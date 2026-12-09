// SPDX-License-Identifier: MIT
//! Public files must not reveal the uploader's file name or the photo's metadata.

use serde_json::json;
use sha2::{Digest, Sha256};

use super::harness::{ADMIN_PW, Client, Opts, block_on, eventually, spawn, thumb_key_of};

/// 800×600 JPEG, left half red / right half blue, with EXIF (orientation 6, artist, GPS
/// marker), XMP and a comment.
fn photo_with_secrets() -> Vec<u8> {
    let img = image::RgbImage::from_fn(800, 600, |x, _| {
        if x < 400 {
            image::Rgb([220, 20, 20])
        } else {
            image::Rgb([20, 20, 220])
        }
    });
    let mut base = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut base, 90)
        .encode_image(&img)
        .unwrap();
    let base = base.into_inner();
    let mut tiff = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x02".to_vec();
    tiff.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]); // orientation 6
    tiff.extend_from_slice(&[0x01, 0x3B, 0, 2, 0, 0, 0, 4]);
    tiff.extend_from_slice(b"Bob\0"); // artist
    tiff.extend_from_slice(&[0, 0, 0, 0]);
    tiff.extend_from_slice(b"GPS 13.7563N 100.5018E");
    let mut out = vec![0xFF, 0xD8];
    for (m, p) in [
        (0xE1u8, tiff),
        (
            0xE1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>home</x:xmpmeta>".to_vec(),
        ),
        (0xFE, b"shot at home".to_vec()),
    ] {
        out.extend_from_slice(&[0xFF, m]);
        out.extend_from_slice(&((p.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&p);
    }
    out.extend_from_slice(&base[2..]);
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn assert_clean(data: &[u8]) {
    for leak in [&b"GPS"[..], b"Bob", b"xmpmeta", b"shot at home"] {
        assert!(
            !contains(data, leak),
            "leaked {:?}",
            String::from_utf8_lossy(leak)
        );
    }
}

#[test]
fn uploads_are_stripped_and_named_publicly() {
    let app = spawn(Opts::default());
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let photo = photo_with_secrets();

    // Dashboard/API upload through the server.
    let up = c
        .upload(
            "api/files",
            "file",
            "Bob at home, Bangkok.jpg",
            "image/jpeg",
            &photo,
            &[],
        )
        .json();
    let name = up["name"].as_str().unwrap().to_string();
    let obj = app.s3.get(&name).unwrap();
    assert_clean(&obj.data);
    assert_eq!(
        obj.content_disposition.as_deref(),
        Some(format!("inline; filename=\"{name}\"").as_str())
    );
    assert!(!obj.content_disposition.unwrap().contains("Bangkok"));
    // Recorded size and hash are those of the cleaned bytes; the private name is kept.
    let row = block_on(app.state.db.file_by_name(name.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(row.size as usize, obj.data.len());
    assert_eq!(
        row.sha256.as_deref(),
        Some(ogari::util::hex(&Sha256::digest(&obj.data)).as_str())
    );
    assert_eq!(row.original, "Bob at home, Bangkok.jpg");
    assert_eq!(up["size"].as_u64().unwrap() as usize, obj.data.len());
    // Pixels survive; the orientation is kept, so the thumbnail comes out upright:
    // rotated 90° the red half is on top.
    assert_eq!(
        image::load_from_memory(&obj.data).unwrap().to_rgb8(),
        image::load_from_memory(&photo).unwrap().to_rgb8()
    );
    let key = thumb_key_of(&app, &name).expect("thumbnail");
    let t = image::load_from_memory(&c.get(&key).body)
        .unwrap()
        .to_rgb8();
    assert_eq!((t.width(), t.height()), (360, 270));
    let px = |x, y| *t.get_pixel(x, y);
    assert!(px(180, 30)[0] > 150 && px(180, 30)[2] < 100, "top is red");
    assert!(
        px(180, 240)[2] > 150 && px(180, 240)[0] < 100,
        "bottom is blue"
    );

    // ShareX / v6 compat path.
    let key = c.post("api/me/keys", json!({ "label": "sx" })).json()["key"]
        .as_str()
        .unwrap()
        .to_string();
    let r = Client::with_key(&app.panel, &key)
        .upload(
            "api/upload",
            "file",
            "IMG_0001.jpg",
            "image/jpeg",
            &photo,
            &[],
        )
        .json();
    let obj = app.s3.get(r["name"].as_str().unwrap()).unwrap();
    assert_clean(&obj.data);
    assert!(
        !obj.content_disposition
            .as_deref()
            .unwrap()
            .contains("IMG_0001")
    );

    // A file that claims to be a JPEG but is broken is refused, not stored as-is.
    let broken = &photo[..60];
    let r = c.upload("api/files", "file", "x.jpg", "image/jpeg", broken, &[]);
    assert_eq!(r.json()["error"]["code"], "bad_image");

    // Direct uploads: the signed download name is the generated one.
    let init = c
        .post(
            "api/files/direct",
            json!({ "name": "Bob at home.jpg", "size": 10, "type": "image/jpeg" }),
        )
        .json();
    let cd = init["headers"]["content-disposition"].as_str().unwrap();
    assert_eq!(
        cd,
        format!("inline; filename=\"{}\"", init["name"].as_str().unwrap())
    );
    assert!(!cd.contains("Bob"));
    assert_eq!(c.get("api/me").json()["stripMetadata"], true);
}

#[test]
fn stripping_can_be_turned_off() {
    let app = spawn(Opts {
        env: vec![("OGARI_STRIP_METADATA", "false".into())],
        ..Opts::default()
    });
    let c = Client::new(&app.panel);
    c.login("admin", ADMIN_PW);
    let photo = photo_with_secrets();
    let up = c
        .upload("api/files", "file", "a.jpg", "image/jpeg", &photo, &[])
        .json();
    let obj = app.s3.get(up["name"].as_str().unwrap()).unwrap();
    assert_eq!(obj.data, photo, "stored byte for byte");
    assert!(eventually(
        || c.get("api/me").json()["stripMetadata"] == false
    ));
}
