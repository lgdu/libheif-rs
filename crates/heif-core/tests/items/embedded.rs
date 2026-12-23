// SPDX-License-Identifier: LGPL-3.0-or-later
use super::atom;
use heif_core::{ImageIndex, OppoGainMap};

fn primary() -> Vec<u8> {
    // One 4x4 HEVC tile with its own profile. Both the grid descriptor
    // and the Exif record linked by cdsc live in idat.
    let exif = b"\0\0\0\x06Exif\0\0II*\0\x08\0\0\0\x02\0\
        \x0f\x01\x02\0\x05\0\0\0\x26\0\0\0\
        \x12\x01\x03\0\x01\0\0\0\x01\0\0\0\0\0\0\0OPPO\0";
    with_exif(exif)
}

fn with_exif(exif: &[u8]) -> Vec<u8> {
    let mut iinf = vec![0, 0, 0, 0, 0, 3];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, 3];
    for (i, kind, offset, len) in [
        (1, b"grid", 0, 8),
        (2, b"hvc1", 8, 1),
        (3, b"Exif", 9, exif.len() as u8),
    ] {
        iinf.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(i != 1), 0, i, 0, 0], kind, &[0]],
        ));
        iloc.extend([0, i, 0, 1, 0, 0, 0, 1, 0, 0, 0, offset, 0, 0, 0, len]);
    }
    let ipco = atom(
        b"ipco",
        &[
            &atom(
                b"ispe",
                &[&[0; 4], &4u32.to_be_bytes(), &4u32.to_be_bytes()],
            ),
            &atom(b"hvcC", &[&[1; 23]]),
            &atom(b"colr", &[b"profprofile"]),
        ],
    );
    let ipma = atom(
        b"ipma",
        &[&[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 1, 1, 0, 2, 3, 1, 2, 3]],
    );
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&iinf]),
            &atom(b"iloc", &[&iloc]),
            &atom(
                b"iref",
                &[
                    &[0; 4],
                    &atom(b"dimg", &[&[0, 1, 0, 1, 0, 2]]),
                    &atom(b"cdsc", &[&[0, 3, 0, 1, 0, 1]]),
                ],
            ),
            &atom(b"iprp", &[&ipco, &ipma]),
            &atom(b"idat", &[&[0, 0, 0, 0, 0, 4, 0, 4, 1], exif]),
        ],
    );
    [
        atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]),
        meta,
        atom(b"mdat", &[]),
    ]
    .concat()
}

fn trailer(items: &[(&str, &[u8])]) -> Vec<u8> {
    let mut data = primary();
    data.extend(atom(b"QTI ", &[b"Debug Metadata\0"]));
    append_private(data, items)
}

fn append_private(mut data: Vec<u8>, items: &[(&str, &[u8])]) -> Vec<u8> {
    let start = data.len();
    let mut entries = vec![("private.emptyspace", &[0u8; 4][..])];
    entries.extend_from_slice(items);
    let mut offset: usize = entries.iter().map(|(_, b)| b.len()).sum();
    let mut index = vec![];
    for (name, bytes) in entries {
        data.extend(bytes);
        index.push(format!(
            "{{\"length\":{},\"name\":\"{name}\",\"offset\":{offset},\"version\":1}}",
            bytes.len()
        ));
        offset -= bytes.len();
    }
    let index = format!("[{}]\0jxrs", index.join(","));
    data.extend(index.as_bytes());
    data.extend(((index.len() + 4) as u32).to_le_bytes());
    let size = (data.len() - start) as u32;
    data[start..start + 4].copy_from_slice(&size.to_be_bytes());
    data
}

const LOCAL: &str = "local.uhdr.gainmap.data";
const INFO: &str = "local.uhdr.gainmap.info";
const ISO: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
fn params() -> Vec<u8> {
    [
        1f32, 1., 1., 1., 4., 4., 4., 1., 1., 1., 0., 0., 0., 0., 0., 0., 1., 4., 4., 0.,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect()
}

// Synthetic baseline headers only. Entropy decoding is the adapter's job.
fn marker(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![255, tag];
    bytes.extend(((payload.len() + 2) as u16).to_be_bytes());
    bytes.extend(payload);
    bytes
}

fn image(size: u8, extra: &[u8]) -> Vec<u8> {
    let mut jpeg = vec![255, 216];
    jpeg.extend(extra);
    jpeg.extend(marker(0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
    jpeg.extend(marker(
        0xc0,
        &[8, 0, size, 0, size, 3, 1, 17, 0, 2, 17, 1, 3, 17, 1],
    ));
    jpeg.extend(marker(0xda, &[3, 1, 0, 2, 17, 3, 17, 0, 63, 0]));
    jpeg.extend([64, 255, 217]);
    jpeg
}

fn source() -> Vec<u8> {
    let mut iso = [ISO, &[0, 0, 0, 0, 64]].concat();
    for v in [0u32, 1, 3, 1, 0, 1, 3, 1, 1, 1, 0, 1, 0, 1] {
        iso.extend(v.to_be_bytes());
    }
    let second = image(4, &marker(0xe2, &iso));
    let mut mpf = b"MPF\0MM\0*\0\0\0\x08\0\x03\
        \xb0\0\0\x07\0\0\0\x040100\
        \xb0\x01\0\x04\0\0\0\x01\0\0\0\x02\
        \xb0\x02\0\x07\0\0\0\x20\0\0\0\x32\0\0\0\0"
        .to_vec();
    mpf.resize(86, 0);
    let app = marker(0xe2, &[ISO, &[0; 4]].concat());
    let base = 2 + app.len() + 8;
    let split = (image(8, &[]).len() + app.len() + mpf.len() + 4) as u32;
    mpf[58..62].copy_from_slice(&split.to_be_bytes());
    mpf[74..78].copy_from_slice(&(second.len() as u32).to_be_bytes());
    mpf[78..82].copy_from_slice(&(split - base as u32).to_be_bytes());
    [image(8, &[app, marker(0xe2, &mpf)].concat()), second].concat()
}

#[test]
fn local_jpeg_selection_is_independent_of_source_and_watermark() {
    let src = source();
    let data = image(2, &[]);
    let info = params();
    let f = trailer(&[
        ("watermark.master.params", &src),
        (INFO, &info),
        ("src.image", &src),
        (LOCAL, &data),
    ]);
    let index = ImageIndex::parse(&f).unwrap();
    assert!(index.iso_gain_map().unwrap().is_none());
    let map = index.oppo_gain_map().unwrap().unwrap();
    assert_eq!(map.heif, primary());
    assert_eq!(map.jpeg, data);
    assert_eq!((map.width, map.height), (2, 2));
    assert_eq!(map.icc_profile, b"profile");
    assert_eq!(map.metadata.channels, 3);
    assert_eq!(map.metadata.gain_map_max, [2.; 3]);
    let original = map.source_metadata().unwrap().unwrap();
    assert_eq!(original.channels, 1);
    assert_eq!(original.gain_map_max, [3.; 3]);
    assert!(OppoGainMap::parse(&primary()).unwrap().is_none());
    assert!(
        OppoGainMap::parse(&trailer(&[("src.image", &src)]))
            .unwrap()
            .is_none()
    );
    let mut broken = src;
    let i = broken.windows(4).position(|s| s == b"MPF\0").unwrap();
    broken[i + 81] ^= 1;
    let f = trailer(&[(LOCAL, &data), (INFO, &info), ("src.image", &broken)]);
    let map = OppoGainMap::parse(&f).unwrap().unwrap();
    assert!(map.source_metadata().is_err());
    assert_eq!(map.jpeg, data);
}

#[test]
fn invalid_gains_or_jpeg_cannot_fall_back_to_another_image() {
    let good = image(2, &[]);
    let info = params();
    for bad in [
        image(4, &[]),
        image(2, &marker(0xe1, b"Exif\0\0")),
        good[..good.len() - 1].to_vec(),
        source(),
    ] {
        assert!(
            OppoGainMap::parse(&trailer(&[
                (INFO, &info),
                (LOCAL, &bad),
                ("src.image", &good)
            ]))
            .is_err()
        );
    }
    for i in 0..20 {
        let mut malformed = info.clone();
        malformed[4 * i..4 * i + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(OppoGainMap::parse(&trailer(&[(LOCAL, &good), (INFO, &malformed)])).is_err());
    }
    for entries in [
        vec![(LOCAL, &good[..])],
        vec![(INFO, &info[..])],
        vec![(INFO, &info[..79]), (LOCAL, &good[..])],
        vec![(INFO, &info[..]), (LOCAL, &good[..]), (LOCAL, &good[..])],
    ] {
        assert!(OppoGainMap::parse(&trailer(&entries)).is_err());
    }
}

#[test]
fn reject_invalid_index_ranges_exif_and_mislabelled_blocks() {
    let valid = trailer(&[(LOCAL, &image(2, &[])), (INFO, &params())]);
    for (needle, off) in [
        (&b"OPPO\0"[..], 0),
        (b"\x12\x01\x03\0\x01\0\0\0\x01\0\0\0", 8),
        (b"\"offset\":80,", 10),
        (b"\"length\":80,", 10),
        (b"\"version\":1", 10),
        (b"QTI ", 0),
        (b"private.emptyspace", 1),
        (b"local.uhdr.gainmap.data", 0),
        (b"\xff\xc0\0\x11\x08", 11),
    ] {
        let mut f = valid.clone();
        let i = f.windows(needle.len()).position(|s| s == needle).unwrap();
        f[i + off] ^= 1;
        assert!(OppoGainMap::parse(&f).is_err(), "{needle:?}");
    }
    for n in [0, 8, 9, 10, 11, 65536, 65537, u32::MAX] {
        let mut f = valid.clone();
        f.last_chunk_mut::<4>()
            .unwrap()
            .copy_from_slice(&n.to_le_bytes());
        assert!(OppoGainMap::parse(&f).is_err());
    }
}

fn app1_exif() -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0\x05\0".to_vec();
    let entry = |tag: u16, ty: u16, n: u32, value: u32| {
        [
            tag.to_le_bytes().as_slice(),
            &ty.to_le_bytes(),
            &n.to_le_bytes(),
            &value.to_le_bytes(),
        ]
        .concat()
    };
    tiff.extend(entry(256, 3, 1, 4));
    tiff.extend(entry(257, 3, 1, 4));
    tiff.extend(entry(271, 2, 32, 104));
    tiff.extend(entry(274, 3, 1, 0));
    tiff.extend(entry(0x8769, 4, 1, 74));
    tiff.extend([0; 4]);
    tiff.extend([2, 0]);
    tiff.extend(entry(0xa002, 4, 1, 4));
    tiff.extend(entry(0xa003, 4, 1, 4));
    tiff.extend([0; 4]);
    tiff.extend(b"OPPO");
    tiff.extend([0; 28]);
    let app = marker(0xe1, &[&b"Exif\0\0"[..], &tiff].concat());
    [&10u32.to_be_bytes()[..], &app].concat()
}

#[test]
fn unspecified_orientation_only_for_matching_app1_and_grid_dimensions() {
    let exif = app1_exif();
    let map = image(2, &[]);
    let info = params();
    let src = image(4, &[]);
    let items = [
        (LOCAL, map.as_slice()),
        (INFO, info.as_slice()),
        ("src.image", src.as_slice()),
    ];
    let file = append_private(with_exif(&exif), &items);
    let gain = OppoGainMap::parse(&file).unwrap().unwrap();
    assert_eq!(gain.jpeg, map);
    assert!(gain.source_metadata().unwrap().is_none());
    for offset in [10 + 8, 22 + 8, 46 + 8, 58 + 8, 76 + 8, 88 + 8, 109] {
        let mut bad = exif.clone();
        bad[14 + offset] ^= 1;
        assert!(OppoGainMap::parse(&append_private(with_exif(&bad), &items)).is_err());
    }
    // TIFF offsets cannot point into following APP segments.
    let mut short = exif.clone();
    short[7] -= 1;
    assert!(OppoGainMap::parse(&append_private(with_exif(&short), &items)).is_err());
    let mut with_qti = with_exif(&exif);
    with_qti.extend(atom(b"QTI ", &[b"Debug Metadata\0"]));
    assert!(OppoGainMap::parse(&append_private(with_qti, &items)).is_err());
    assert!(OppoGainMap::parse(&append_private(primary(), &items)).is_err());
}
