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
