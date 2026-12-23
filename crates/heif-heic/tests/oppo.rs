// SPDX-License-Identifier: LGPL-3.0-or-later
#![cfg(all(feature = "encode", feature = "oppo"))]

use heif_core::{ImageIndex, PrimaryItem};
use heif_heic::{
    DecodeError, decode, decode_iso_hdr, decode_oppo_gain_map, decode_oppo_gain_map_with_threads,
    decode_oppo_hdr, decode_oppo_hdr_with_threads, encode,
};

fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = (len as u32).to_be_bytes().to_vec();
    out.extend(kind);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

// The three TRC tags share a single sRGB type-3 curve at byte 168.
fn profile() -> Vec<u8> {
    let mut p = vec![0; 128];
    p[..4].copy_from_slice(&200u32.to_be_bytes());
    p[16..20].copy_from_slice(b"RGB ");
    p[36..40].copy_from_slice(b"acsp");
    p.extend(3u32.to_be_bytes());
    for tag in [b"rTRC", b"gTRC", b"bTRC"] {
        p.extend(tag);
        p.extend(168u32.to_be_bytes());
        p.extend(32u32.to_be_bytes());
    }
    p.extend(b"para\0\0\0\0\0\x03\0\0");
    for v in [0x26666u32, 0xf2a7, 0xd59, 0x13d0, 0xa5b] {
        p.extend(v.to_be_bytes());
    }
    p
}

// Uniform 4:4:4 MCUs. DC coefficients 0, +32, -32 and a chroma quantizer of 8
// give constant YCbCr (128, 160, 96), hence distinct R, G and B gains.
fn gain_jpeg(side: u16) -> Vec<u8> {
    let mut out = vec![255, 216];
    let mut marker = |tag, bytes: &[u8]| {
        out.extend([255, tag]);
        out.extend(((bytes.len() + 2) as u16).to_be_bytes());
        out.extend(bytes);
    };
    marker(0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    for table in [0, 1] {
        let mut q = [8; 65];
        q[0] = table;
        marker(0xdb, &q);
    }
    let [hi, lo] = side.to_be_bytes();
    marker(0xc0, &[8, hi, lo, hi, lo, 3, 1, 17, 0, 2, 17, 1, 3, 17, 1]);
    // The first chroma DC differences have category 6. Subsequent
    // blocks repeat their predecessors using category 0 (code 10).
    for (id, symbol) in [(0, 0), (1, 6), (16, 0), (17, 0)] {
        let mut h = [0; 18];
        h[0] = id;
        h[1] = 1;
        h[17] = symbol;
        if id == 1 {
            h[2] = 1;
            marker(0xc4, &[h.as_slice(), &[0]].concat());
        } else {
            marker(0xc4, &h);
        }
    }
    marker(0xda, &[3, 1, 0, 2, 17, 3, 17, 0, 63, 0]);
    // 00 | 0 100000 0 | 0 011111 0, followed by 00 | 10 0 | 10 0
    // per repeated MCU. The final byte has six one-bits of padding.
    let blocks = usize::from(side.div_ceil(8)).pow(2);
    out.extend([0x10, 0x0f]);
    if blocks == 1 {
        out.push(0xbf);
    } else {
        out.push(0x89);
        out.extend(std::iter::repeat_n(0x09, blocks - 2));
        out.push(0x3f);
    }
    out.extend([255, 217]);
    out
}

fn fixture(side: u16, tile_side: u16) -> Vec<u8> {
    let count = side.div_ceil(tile_side);
    let n = count as u8 - 1;
    let [hi, lo] = side.to_be_bytes();
    let size = u32::from(tile_side);
    let encoded = encode(
        &vec![128; usize::from(tile_side).pow(2) * 3],
        size,
        size,
        96,
    )
    .unwrap();
    let tile = PrimaryItem::parse(&encoded).unwrap();
    let exif = b"\0\0\0\x06Exif\0\0II*\0\x08\0\0\0\x02\0\
        \x0f\x01\x02\0\x05\0\0\0\x26\0\0\0\
        \x12\x01\x03\0\x01\0\0\0\x01\0\0\0\0\0\0\0OPPO\0";
    let mut iinf = vec![0, 0, 0, 0, 0, 3];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, 3];
    let mut idat = Vec::new();
    for (i, kind, data) in [
        (1, b"grid", &[0, 0, n, n, hi, lo, hi, lo][..]),
        (2, b"hvc1", &tile.data),
        (3, b"Exif", exif),
    ] {
        iinf.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(i != 1), 0, i, 0, 0], kind, &[0]],
        ));
        iloc.extend([0, i, 0, 1, 0, 0, 0, 1]);
        iloc.extend((idat.len() as u32).to_be_bytes());
        iloc.extend((data.len() as u32).to_be_bytes());
        idat.extend_from_slice(data);
    }
    let ispe = |n: u32| atom(b"ispe", &[&[0; 4], &n.to_be_bytes(), &n.to_be_bytes()]);
    let ipco = atom(
        b"ipco",
        &[
            &ispe(u32::from(side)),
            &ispe(size),
            &atom(b"hvcC", &[tile.hevc_config.unwrap()]),
            &atom(b"colr", &[b"prof", &profile()]),
        ],
    );
    let ipma = atom(
        b"ipma",
        &[&[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 1, 1, 0, 2, 3, 2, 0x83, 4]],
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
                    &atom(
                        b"dimg",
                        &[
                            &[0, 1],
                            &(count * count).to_be_bytes(),
                            &[0, 2].repeat(usize::from(count).pow(2)),
                        ],
                    ),
                    &atom(b"cdsc", &[&[0, 3, 0, 1, 0, 1]]),
                ],
            ),
            &atom(b"iprp", &[&ipco, &ipma]),
            &atom(b"idat", &[&idat]),
        ],
    );
    let mut file = [
        atom(b"ftyp", &[b"heic\0\0\0\0mif1heic"]),
        meta,
        atom(b"mdat", &[]),
        atom(b"QTI ", &[b"Debug Metadata\0"]),
    ]
    .concat();

    let info: Vec<_> = [
        1f32, 1., 1., 1., 4., 4., 4., 1., 1., 1., 0., 0., 0., 0., 0., 0., 1., 4., 4., 0.,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    let blocks = [
        ("private.emptyspace", vec![0; 4]),
        ("local.uhdr.gainmap.data", gain_jpeg(side / 2)),
        ("local.uhdr.gainmap.info", info),
    ];
    let start = file.len();
    let mut offset: usize = blocks.iter().map(|(_, b)| b.len()).sum();
    let mut entries = Vec::new();
    for (name, block) in blocks {
        let length = block.len();
        entries.push(format!(
            r#"{{"length":{length},"name":"{name}","offset":{offset},"version":1}}"#
        ));
        file.extend(block);
        offset -= length;
    }
    let index = format!("[{}]\0jxrs", entries.join(","));
    file.extend(index.as_bytes());
    file.extend(((index.len() + 4) as u32).to_le_bytes());
    let size = (file.len() - start) as u32;
    file[start..start + 4].copy_from_slice(&size.to_be_bytes());
    file
}

#[test]
fn local_jpeg_applies_each_channel_without_an_iso_tmap() {
    let file = fixture(16, 64);
    assert!(
        ImageIndex::parse(&file)
            .unwrap()
            .iso_gain_map()
            .unwrap()
            .is_none()
    );
    assert_eq!(
        decode_iso_hdr(&file).unwrap_err(),
        DecodeError::Unsupported("missing ISO tmap")
    );
    let gain = decode_oppo_gain_map(&file).unwrap();
    let samples = [83, 140, 185];
    assert_eq!((gain.width, gain.height, gain.headroom), (8, 8, 4.0));
    assert_eq!(gain.rgb, samples.repeat(64));
    assert_eq!(
        gain.rgb,
        decode_oppo_gain_map_with_threads(&file, 4).unwrap().rgb
    );
    let hdr = decode_oppo_hdr(&file).unwrap();
    assert_eq!((hdr.width, hdr.height, hdr.headroom), (16, 16, 4.0));
    assert_eq!(
        hdr.rgb16_le,
        decode_oppo_hdr_with_threads(&file, 4).unwrap().rgb16_le
    );

    // Use the decoded base so x265 rounding cannot affect this reference.
    let base = decode(&file).unwrap();
    assert_eq!(hdr.rgb16_le.len(), 16 * 16 * 6);
    for (i, word) in hdr.rgb16_le.chunks_exact(2).enumerate() {
        let x = f64::from(base.rgb[i]) / 255.;
        let linear = ((x + 0.055) / 1.055).powf(2.4);
        let factor = 4f64.powf(f64::from(samples[i % 3]) / 255.);
        let expected = (linear * factor * 65535. / 4.).round() as u16;
        let value = u16::from_le_bytes([word[0], word[1]]);
        assert!(
            value.abs_diff(expected) <= 1,
            "sample {i}: {value} vs {expected}"
        );
    }
}

#[test]
fn parallel_grid_releases_only_completed_gain_rows() {
    // A partial final worker group and a short final gain band. At
    // 512 columns, 170-row bands leave two rows. At 661 columns,
    // 132-row bands leave a single row shared by both boundaries.
    for side in [1024, 1322] {
        let file = fixture(side, 224);
        let size = u32::from(side);
        let reference = decode_oppo_hdr(&file).unwrap();
        let first = &reference.rgb16_le[..6];
        assert!(first.iter().any(|&c| c != 0));
        assert!(reference.rgb16_le.chunks_exact(6).all(|p| p == first));
        for n in [2, 3, 4, 8] {
            let actual = decode_oppo_hdr_with_threads(&file, n).unwrap();
            assert_eq!((actual.width, actual.height), (size, size));
            assert!(
                actual.rgb16_le == reference.rgb16_le,
                "mismatch at size {size} with {n} workers"
            );
        }
    }
}
