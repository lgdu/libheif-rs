// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared AVIF fixtures for HDR integration tests and reference comparisons.
use heif_avif::{
    EncodeMode::Lossless, Format, HdrImage, HdrPrimaries, HdrTransfer, PlanarImage,
    encode_hdr_with_threads, encode_lossless, encode_planar,
};
use heif_core::{IsoGainMapMetadata, Nclx, PrimaryItem};

pub fn atom(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let payload = parts.concat();
    let size = (payload.len() + 8) as u32;
    [&size.to_be_bytes()[..], kind, &payload].concat()
}

// Item 1 is the primary. Item 3 applies item 2 to it. If present, alpha
// grid 4 takes its left and right tiles from items 5 and 6, respectively.
pub type Item<'a> = (&'a [u8; 4], &'a [u8], &'a [u8]);

pub fn document(items: &[Item<'_>], ipco: &[u8], prem: bool) -> Vec<u8> {
    let mut refs = atom(b"dimg", &[&[0, 3, 0, 2, 0, 1, 0, 2]]);
    if items.len() == 6 {
        refs.extend(atom(b"dimg", &[&[0, 4, 0, 2, 0, 5, 0, 6]]));
        refs.extend(atom(b"auxl", &[&[0, 4, 0, 1, 0, 1]]));
        if prem {
            refs.extend(atom(b"prem", &[&[0, 1, 0, 1, 0, 4]]));
        }
    }
    assemble(items, ipco, &refs)
}

pub fn assemble(items: &[Item<'_>], ipco: &[u8], refs: &[u8]) -> Vec<u8> {
    assemble_with_groups(items, ipco, refs, &[])
}

pub(super) fn assemble_with_groups(
    items: &[Item<'_>],
    ipco: &[u8],
    refs: &[u8],
    groups: &[u8],
) -> Vec<u8> {
    let count = items.len() as u8;
    let mut iinf = vec![0, 0, 0, 0, 0, count];
    let mut iloc = vec![1, 0, 0, 0, 0x44, 0, 0, count];
    let mut ipma = vec![0, 0, 0, 0, 0, 0, 0, count];
    let mut idat = Vec::new();
    for (id, &(kind, data, props)) in (1u8..).zip(items) {
        let hidden = !matches!(id, 1 | 3);
        iinf.extend(atom(
            b"infe",
            &[&[2, 0, 0, hidden as u8, 0, id, 0, 0], kind, &[0]],
        ));
        iloc.extend([0, id, 0, 1, 0, 0, 0, 1]);
        iloc.extend((idat.len() as u32).to_be_bytes());
        iloc.extend((data.len() as u32).to_be_bytes());
        idat.extend_from_slice(data);
        ipma.extend([0, id, props.len() as u8]);
        ipma.extend_from_slice(props);
    }
    let meta = atom(
        b"meta",
        &[
            &[0; 4],
            &atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
            &atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]),
            &atom(b"iinf", &[&iinf]),
            &atom(b"iloc", &[&iloc]),
            &atom(b"iref", &[&[0; 4], refs]),
            &atom(b"iprp", &[ipco, &atom(b"ipma", &[&ipma])]),
            groups,
            &atom(b"idat", &[&idat]),
        ],
    );
    [atom(b"ftyp", &[b"avif\0\0\0\0mif1aviftmap"]), meta].concat()
}

pub fn mask(right: bool, depth: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    for y in 0..64u16 {
        for x in 0..64u16 {
            let code = y * 128 + u16::from(right) * 64 + x;
            if depth > 8 {
                bytes.extend((code % (1 << depth)).to_le_bytes());
            } else {
                bytes.push(code as u8);
            }
        }
    }
    let image = PlanarImage {
        width: 64,
        height: 64,
        bytes,
        format: match depth {
            8 => Format::I400,
            10 => Format::I400p10,
            12 => Format::I400p12,
            _ => panic!("unexpected alpha depth"),
        },
        source_color: Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true,
        },
    };
    encode_planar(&image, Lossless).unwrap()
}

// The public encoder requires matching aspect ratios and opaque inputs.
// Reuse its lossless AV1 packets and assemble the extra associations here.
pub fn fixtures(pq: bool, alpha_depth: u8) -> [Vec<u8>; 3] {
    fixtures_with_transfer(pq.then_some(HdrTransfer::Pq), alpha_depth)
}

/// Write an opaque, straight and associated file using the same samples.
/// The associated file deliberately includes over-range colour at low
/// coverage to exercise saturation and the transparent zero case.
pub fn fixtures_with_transfer(transfer: Option<HdrTransfer>, alpha_depth: u8) -> [Vec<u8>; 3] {
    let hdr = transfer.is_some();
    let depth = if hdr { 10 } else { 8 };
    let base = if let Some(transfer) = transfer {
        let image = HdrImage {
            width: 128,
            height: 64,
            headroom: 4.,
            rgb16_le: 8192u16.to_le_bytes().repeat(128 * 64 * 3),
        };
        encode_hdr_with_threads(&image, HdrPrimaries::Bt2020, transfer, Lossless, 1).unwrap()
    } else {
        encode_lossless(&[144; 128 * 64 * 3], 128, 64).unwrap()
    };
    let samples: Vec<_> = (0..54 * 28)
        .flat_map(|i| [(i % 54 * 4) as u8, (i / 54 * 8) as u8, 128])
        .collect();
    let gain = encode_lossless(&samples, 54, 28).unwrap();
    let files = [
        base,
        gain,
        mask(false, alpha_depth),
        mask(true, alpha_depth),
    ];
    let [base, gain, left, right] = files.each_ref().map(|v| PrimaryItem::parse(v).unwrap());
    assert_eq!(left.av1_config, right.av1_config);
    let tmap = IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: if hdr { 2. } else { 0. },
        alternate_hdr_headroom: if hdr { 0. } else { 2. },
        gain_map_min: [0.; 3],
        gain_map_max: [1.; 3],
        gamma: [1.; 3],
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
    }
    .to_tmap()
    .unwrap();
    let ispe = |w, h| atom(b"ispe", &[&[0; 4], &[0, 0, 0, w, 0, 0, 0, h]]);
    let config = |item: &PrimaryItem<'_>| atom(b"av1C", &[item.av1_config.unwrap()]);
    let rgb = b"nclx\0\x01\0\x0d\0\0\x80";
    let base_color = match transfer {
        None => rgb,
        Some(HdrTransfer::Pq) => b"nclx\0\x09\0\x10\0\x09\0",
        Some(HdrTransfer::Hlg) => b"nclx\0\x09\0\x12\0\x09\0",
    };
    let ipco = atom(
        b"ipco",
        &[
            &ispe(128, 64),
            &ispe(54, 28),
            &ispe(64, 64),
            &config(&base),
            &config(&gain),
            &config(&left),
            &atom(b"colr", &[base_color]),
            &atom(b"colr", &[rgb]),
            &atom(b"pixi", &[&[0; 4], &[3, depth, depth, depth]]),
            &atom(b"pixi", &[&[0; 4], &[3, 8, 8, 8]]),
            &atom(b"pixi", &[&[0; 4], &[1, alpha_depth]]),
            &atom(
                b"auxC",
                &[b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"],
            ),
        ],
    );
    let items: [Item; 6] = [
        (b"av01", &base.data, &[1, 0x84, 7, 9]),
        (b"av01", &gain.data, &[2, 0x85, 8, 10]),
        (b"tmap", &tmap, &[1, 8, 10]),
        (b"grid", &[0, 0, 0, 1, 0, 128, 0, 64], &[1, 11, 0x8c]),
        (b"av01", &left.data, &[3, 0x86, 11]),
        (b"av01", &right.data, &[3, 0x86, 11]),
    ];
    [
        document(&items[..3], &ipco, false),
        document(&items, &ipco, false),
        document(&items, &ipco, true),
    ]
}
