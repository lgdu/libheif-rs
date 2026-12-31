// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

const OFF: u32 = heif_metadata_compression_off;
const DEFLATE: u32 = heif_metadata_compression_deflate;
const PAYLOAD: &[u8] = b"roundtrip data";
const URI: &CStr = c"urn:example:test";
const MIME: &CStr = c"text/plain";

impl Context {
    fn add_item(&self, kind: &str) -> u32 {
        let mut id = 0;
        let p = PAYLOAD.as_ptr().cast();
        let n = PAYLOAD.len() as i32;
        // SAFETY: payload and all C strings outlive the synchronous calls.
        check(unsafe {
            match kind {
                "mime" => heif_context_add_mime_item(self.0, MIME.as_ptr(), OFF, p, n, &mut id),
                "deflate" => {
                    heif_context_add_mime_item(self.0, MIME.as_ptr(), DEFLATE, p, n, &mut id)
                }
                "uri" => heif_context_add_uri_item(self.0, URI.as_ptr(), p, n, &mut id),
                "identity" | "x-unknown-coding" | "" => heif_context_add_precompressed_mime_item(
                    self.0,
                    MIME.as_ptr(),
                    CString::new(kind).unwrap().as_ptr(),
                    p,
                    n,
                    &mut id,
                ),
                _ => heif_context_add_item(
                    self.0,
                    CString::new(kind).unwrap().as_ptr(),
                    p,
                    n,
                    &mut id,
                ),
            }
        });
        id
    }
    fn data(&self, id: u32, raw: bool) -> (u32, Vec<u8>) {
        let mut compression = OFF;
        let mut n = 0;
        let mut data = null_mut();
        // SAFETY: copy the returned data before the matching deallocator.
        unsafe {
            let format = if raw {
                &mut compression as *mut u32
            } else {
                null_mut()
            };
            check(heif_item_get_item_data(
                self.0, id, format, &mut data, &mut n,
            ));
            assert!(!data.is_null());
            let bytes = slice::from_raw_parts(data, n).to_vec();
            heif_release_item_data(self.0, &mut data);
            (compression, bytes)
        }
    }
    fn ids(&self) -> Vec<u32> {
        // SAFETY: supply exactly the queried number of writable slots.
        unsafe {
            let n = heif_context_get_number_of_items(self.0);
            assert!(n >= 0);
            let mut ids = vec![0; n as usize];
            assert_eq!(
                heif_context_get_list_of_item_IDs(self.0, ids.as_mut_ptr(), n),
                n
            );
            ids.sort();
            ids
        }
    }
    fn kind(&self, id: u32) -> [u8; 4] {
        // SAFETY: query while the context is alive.
        unsafe { heif_item_get_item_type(self.0, id) }.to_be_bytes()
    }
}
#[test]
fn item_writing_61_ids() {
    let c = Context::new();
    for (i, (kind, fourcc)) in [
        ("mime", b"mime"),
        ("test", b"test"),
        ("", b"mime"),
        ("uri", b"uri "),
    ]
    .into_iter()
    .enumerate()
    {
        let id = c.add_item(kind);
        assert_eq!(id, i as u32 + 1);
        assert_eq!(c.kind(id), *fourcc);
    }
    assert_eq!(c.ids(), [1, 2, 3, 4]);
    // SAFETY: optional output ID may be omitted.
    unsafe {
        assert_eq!(
            string(heif_item_get_uri_item_uri_type(c.0, 4)),
            "urn:example:test"
        );
        check(heif_context_add_mime_item(
            c.0,
            MIME.as_ptr(),
            OFF,
            PAYLOAD.as_ptr().cast(),
            PAYLOAD.len() as i32,
            null_mut(),
        ));
        assert_eq!(heif_context_get_number_of_items(c.0), 5);
    }
}
#[test]
fn item_writing_117_arguments() {
    let c = Context::new();
    let mut id = 0;
    let p = PAYLOAD.as_ptr().cast();
    // SAFETY: these are the original API argument-validation cases. The backing
    // allocation covers all provided positive sizes; no invalid address is used.
    unsafe {
        for (key, data, n) in [(false, p, 4), (true, p, -1), (true, null(), 4)] {
            for e in [
                heif_context_add_mime_item(
                    c.0,
                    if key { MIME.as_ptr() } else { null() },
                    OFF,
                    data,
                    n,
                    &mut id,
                ),
                heif_context_add_item(
                    c.0,
                    if key { c"test".as_ptr() } else { null() },
                    data,
                    n,
                    &mut id,
                ),
                heif_context_add_precompressed_mime_item(
                    c.0,
                    if key { MIME.as_ptr() } else { null() },
                    c"".as_ptr(),
                    data,
                    n,
                    &mut id,
                ),
                heif_context_add_uri_item(
                    c.0,
                    if key { URI.as_ptr() } else { null() },
                    data,
                    n,
                    &mut id,
                ),
            ] {
                assert_eq!(e.code, heif_error_Usage_error);
            }
        }
        assert_eq!(
            heif_context_add_item(c.0, c"toolong".as_ptr(), p, 4, &mut id).code,
            heif_error_Usage_error
        );
        assert_eq!(
            heif_context_add_precompressed_mime_item(c.0, MIME.as_ptr(), null(), p, 4, &mut id)
                .code,
            heif_error_Usage_error
        );
        assert_eq!(heif_context_get_number_of_items(c.0), 0);
        check(heif_context_add_item(
            c.0,
            c"test".as_ptr(),
            null(),
            0,
            &mut id,
        ));
    }
    assert_eq!(c.ids(), [id]);
    assert!(c.data(id, false).1.is_empty());
}
#[test]
fn item_writing_172_read_back() {
    let c = Context::new();
    let mime = c.add_item("mime");
    assert_eq!(c.data(mime, true), (OFF, PAYLOAD.to_vec()));
    for kind in ["test", "uri", "identity"] {
        assert_eq!(c.data(c.add_item(kind), false).1, PAYLOAD);
    }
    // SAFETY: live document and valid string-returning queries.
    unsafe {
        assert_eq!(
            string(heif_item_get_mime_item_content_type(c.0, mime)),
            "text/plain"
        );
        if heif_metadata_compression_method_supported(DEFLATE) != 0 {
            let id = c.add_item("deflate");
            assert_eq!(
                string(heif_item_get_mime_item_content_encoding(c.0, id)),
                "deflate"
            );
            assert_eq!(c.data(id, false).1, PAYLOAD);
            let (compression, v) = c.data(id, true);
            assert_eq!(compression, DEFLATE);
            assert_ne!(v, PAYLOAD);
        } else {
            let before = c.ids();
            assert_ne!(
                heif_context_add_mime_item(
                    c.0,
                    MIME.as_ptr(),
                    DEFLATE,
                    PAYLOAD.as_ptr().cast(),
                    PAYLOAD.len() as i32,
                    null_mut()
                )
                .code,
                0
            );
            assert_eq!(before, c.ids());
        }
    }
}
#[test]
fn item_writing_225_add_to_loaded() {
    let c = Context::open("rainbow-451x461.heic");
    let before = c.ids();
    assert!(!before.is_empty());
    let kinds = before.iter().map(|&i| c.kind(i)).collect::<Vec<_>>();
    let ids = ["mime", "uri", "test"].map(|s| c.add_item(s));
    assert_eq!(
        ids.into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    for i in ids {
        assert!(!before.contains(&i));
        assert_eq!(c.data(i, false).1, PAYLOAD);
    }
    assert_eq!(c.ids().len(), before.len() + 3);
    for (&id, k) in before.iter().zip(kinds) {
        assert_eq!(c.kind(id), k);
    }
    assert_eq!(c.primary().size().0, 451);
    // libheif 1.23.7 rejects writing a read context. Check the Rust
    // extension by reopening all three items and the original primary.
    if std::env::var("P162_PROVIDER").unwrap() == "rust" {
        let loaded = c.write();
        assert_eq!(loaded.primary().size(), c.primary().size());
        assert_eq!(loaded.ids(), c.ids());
        for id in ids {
            assert_eq!(loaded.data(id, false).1, PAYLOAD);
        }
    } else {
        // SAFETY: static file path within a private test directory.
        let e = unsafe { heif_context_write_to_file(c.0, c"loaded.heif".as_ptr()) };
        assert_eq!(e.code, heif_error_Unsupported_feature);
    }
}
#[test]
fn item_writing_283_serialize() {
    let c = Context::new();
    let primary = c
        .encode(&Image::rgb(), &c.encoder(heif_compression_HEVC))
        .id();
    let [m, u, g, i, o] =
        ["mime", "uri", "test", "identity", "x-unknown-coding"].map(|s| c.add_item(s));
    let r = c.write();
    assert_eq!(r.ids().len(), 6);
    for (id, kind) in [(m, b"mime"), (u, b"uri "), (g, b"test"), (i, b"mime")] {
        assert_eq!(r.kind(id), *kind);
        assert_eq!(r.data(id, false).1, PAYLOAD);
    }
    // SAFETY: the returned C strings are consumed before the context is freed.
    unsafe {
        assert_eq!(
            string(heif_item_get_mime_item_content_type(r.0, m)),
            "text/plain"
        );
        assert_eq!(
            string(heif_item_get_uri_item_uri_type(r.0, u)),
            "urn:example:test"
        );
        for (id, format) in [(m, ""), (i, "identity"), (o, "x-unknown-coding")] {
            assert_eq!(
                string(heif_item_get_mime_item_content_encoding(r.0, id)),
                format
            );
        }
        assert_eq!(
            r.data(o, true),
            (heif_metadata_compression_unknown, PAYLOAD.to_vec())
        );
        let mut p = null_mut();
        let mut n = 0;
        assert_ne!(
            heif_item_get_item_data(r.0, o, null_mut(), &mut p, &mut n).code,
            0
        );
        assert!(p.is_null());
    }
    let h = r.primary();
    assert_eq!(h.id(), primary);
    assert_eq!(h.size().0, 1024);
    assert_eq!(h.decode(NATIVE, None, None).unwrap().size().0, 1024);
}
#[test]
fn item_writing_377_no_image() {
    for kind in ["mime", "test"] {
        let c = Context::new();
        c.add_item(kind);
        // SAFETY: static path, fresh context.
        assert_eq!(
            unsafe { heif_context_write_to_file(c.0, c"out.heif".as_ptr()) }.code,
            heif_error_Usage_error
        );
    }
}

fn property(
    c: &Context,
    id: u32,
    kind: &[u8; 4],
    body: &[u8],
    uuid: Option<&[u8; 16]>,
) -> Result<u32, heif_error> {
    let mut pid = 0;
    // SAFETY: input property data is borrowed until the synchronous call returns.
    let e = unsafe {
        heif_item_add_raw_property(
            c.0,
            id,
            u32::from_be_bytes(*kind),
            uuid.map_or(null(), |v| v.as_ptr()),
            body.as_ptr(),
            body.len(),
            0,
            &mut pid,
        )
    };
    if e.code == 0 {
        Ok(pid)
    } else {
        Err(e)
    }
}
fn read_property(c: &Context, id: u32, pid: u32, expected: &[u8]) {
    let mut n = 0;
    // SAFETY: exact-size allocation follows the size query.
    unsafe {
        check(heif_item_get_property_raw_size(c.0, id, pid, &mut n));
        assert_eq!(n, expected.len());
        let mut v = vec![0; n];
        check(heif_item_get_property_raw_data(
            c.0,
            id,
            pid,
            v.as_mut_ptr(),
        ));
        assert_eq!(v, expected);
    }
}
#[test]
fn item_properties_42_independent_ids() {
    let c = Context::new();
    let mut ids = [0; 2];
    // SAFETY: two distinct item outputs.
    unsafe {
        for out in &mut ids {
            check(heif_context_add_item(
                c.0,
                c"mime".as_ptr(),
                PAYLOAD.as_ptr().cast(),
                4,
                out,
            ));
        }
        let [a, b] = ids;
        assert_eq!(property(&c, b, b"prp2", b"body2", None).unwrap(), 1);
        assert_eq!(property(&c, a, b"prp1", b"body1", None).unwrap(), 1);
        let mut v = [0; 8];
        assert_eq!(
            heif_item_get_properties_of_type(c.0, a, 0, v.as_mut_ptr(), 8),
            1
        );
        assert_eq!(v[0], 1);
        read_property(&c, a, 1, b"body1");
        read_property(&c, b, 1, b"body2");
        let mut n = 0;
        assert_eq!(
            heif_item_get_property_raw_size(c.0, a, 2, &mut n).code,
            heif_error_Usage_error
        );
    }
}
#[test]
fn item_properties_120_thumb() {
    let c = Context::new();
    let enc = c.encoder(heif_compression_HEVC);
    let image = Image::rgb();
    let h = c.encode(&image, &enc);
    let id = h.id();
    let mut thumb = null_mut();
    // SAFETY: owned encoder, image and handle, distinct thumbnail output.
    let before = unsafe {
        check(heif_context_encode_thumbnail(
            c.0,
            image.0,
            h.0,
            enc.0,
            null(),
            16,
            &mut thumb,
        ));
        heif_item_get_properties_of_type(c.0, id, 0, null_mut(), 0)
    };
    assert!(!thumb.is_null() && before > 0);
    let _thumb = Handle(thumb);
    let pid = property(&c, id, b"prpx", b"body", None).unwrap();
    assert_eq!(pid, before as u32 + 1);
    read_property(&c, id, pid, b"body");
}
#[test]
fn item_properties_179_readonly() {
    let c = Context::new();
    c.encode(&Image::rgb(), &c.encoder(heif_compression_HEVC));
    let r = c.write();
    assert_eq!(
        property(&r, r.primary().id(), b"prpy", b"data", None)
            .unwrap_err()
            .code,
        heif_error_Unsupported_feature
    );
}
#[test]
fn extended_type_37_uuid() {
    let c = Context::new();
    let id = c
        .encode(&Image::rgb(), &c.encoder(heif_compression_HEVC))
        .id();
    let uuid = [
        0x13, 0x7a, 0x17, 0x42, 0x75, 0xac, 0x47, 0x47, 0x82, 0xbc, 0x65, 0x95, 0x76, 0xe8, 0x67,
        0x5b,
    ];
    let data = [0, 0, 0, 1, 0xfa, 0xde, 0x99, 4];
    let pid = property(&c, id, b"uuid", &data, Some(&uuid)).unwrap();
    assert_eq!(pid, 4);
    let r = c.write();
    for obj in [&c, &r] {
        let mut out = [0; 16];
        // SAFETY: full UUID buffer.
        check(unsafe { heif_item_get_property_uuid_type(obj.0, id, pid, out.as_mut_ptr()) });
        assert_eq!(out, uuid);
        read_property(obj, id, pid, &data);
    }
}
