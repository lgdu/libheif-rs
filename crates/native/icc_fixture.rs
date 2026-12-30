// SPDX-License-Identifier: LGPL-3.0-or-later
//! Minimal synthetic sRGB primaries and D50 white for pixel tests.
pub(super) fn linear_profile() -> [u8; 308] {
    let mut data = [0u8; 308];
    data[..4].copy_from_slice(&308u32.to_be_bytes());
    data[12..24].copy_from_slice(b"mntrRGB XYZ ");
    data[36..40].copy_from_slice(b"acsp");
    data[131] = 7;
    for (i, key) in [
        b"rXYZ", b"gXYZ", b"bXYZ", b"wtpt", b"rTRC", b"gTRC", b"bTRC",
    ]
    .into_iter()
    .enumerate()
    {
        let p = 132 + 12 * i;
        let address = 216 + 20 * i.min(4) as u32;
        data[p..p + 4].copy_from_slice(key);
        data[p + 4..p + 8].copy_from_slice(&address.to_be_bytes());
        data[p + 11] = if i < 4 { 20 } else { 12 };
    }
    for (tag, xyz) in data[216..296].chunks_exact_mut(20).zip([
        [0.436041_f64, 0.222485, 0.013920],
        [0.385113, 0.716905, 0.097067],
        [0.143046, 0.060610, 0.713913],
        [0.9642, 1., 0.8249],
    ]) {
        tag[..4].copy_from_slice(b"XYZ ");
        for (word, v) in tag[8..].chunks_exact_mut(4).zip(xyz) {
            word.copy_from_slice(&((65536. * v).round() as i32).to_be_bytes());
        }
    }
    data[296..300].copy_from_slice(b"curv");
    data
}

/// Synthetic ICC v4 display profile with three distinct rendering intents.
/// Rectangular CLUTs, mixed precision curves and nonzero affine offsets
/// make an incorrect stage order detectable even on neutral inputs.
pub(super) fn v4(lab: bool, wide: bool) -> Vec<u8> {
    fn offset(tag: &mut [u8], at: usize) {
        let value = (tag.len() as u32).to_be_bytes();
        tag[at..at + 4].copy_from_slice(&value);
    }
    fn curves(tag: &mut Vec<u8>, at: usize, gamma: u16) {
        offset(tag, at);
        for g in [gamma, gamma + 32, gamma + 64] {
            tag.extend(b"curv\0\0\0\0\0\0\0\x01");
            tag.extend(g.to_be_bytes());
            tag.extend([0; 2]);
        }
    }

    let mut data = vec![0; 132 + 6 * 12];
    data[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    data[12..20].copy_from_slice(b"mntrRGB ");
    data[20..24].copy_from_slice(if lab { b"Lab " } else { b"XYZ " });
    data[36..40].copy_from_slice(b"acsp");
    data[68..80].copy_from_slice(&linear_profile()[284..296]);
    data[131] = 6;
    for (i, sig) in [b"A2B0", b"A2B1", b"A2B2", b"B2A0", b"B2A1", b"B2A2"]
        .into_iter()
        .enumerate()
    {
        let mut tag = vec![0; 32];
        tag[..4].copy_from_slice(if i < 3 { b"mAB " } else { b"mBA " });
        tag[8..10].copy_from_slice(&[3, 3]);
        curves(&mut tag, 12, 256);
        offset(&mut tag, 16);
        for v in [
            0.625_f64, 0.125, 0., 0., 0.75, 0.125, 0.125, 0., 0.5, 0.03125, 0.0625, 0.09375,
        ] {
            tag.extend(((65536. * v).round() as i32).to_be_bytes());
        }
        curves(&mut tag, 20, 288);
        curves(&mut tag, 28, 320 + 32 * (i % 3) as u16);
        offset(&mut tag, 24);
        tag.extend([2, 3, 4]);
        tag.extend([0; 13]);
        tag.extend([if wide { 2 } else { 1 }, 0, 0, 0]);
        for x in 0..2 {
            for y in 0..3 {
                for z in 0..4 {
                    for v in [
                        16 + 174 * x + 6 * y,
                        32 + 96 * y + 2 * x * z,
                        24 + 65 * z + 7 * x * y,
                    ] {
                        if wide {
                            tag.extend((v as u16 * 257).to_be_bytes());
                        } else {
                            tag.push(v as u8);
                        }
                    }
                }
            }
        }
        let start = 132 + 12 * i;
        data[start..start + 4].copy_from_slice(sig);
        offset(&mut data, start + 4);
        data[start + 8..start + 12].copy_from_slice(&(tag.len() as u32).to_be_bytes());
        data.extend(tag);
    }
    offset(&mut data, 0);
    data
}
