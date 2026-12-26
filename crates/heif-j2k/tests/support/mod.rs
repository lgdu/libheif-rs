// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_j2k::{Format, PlanarImage};
use heif_pixels::{ENCODE_COLOR, PlanarInfo};

pub fn image(format: Format) -> PlanarImage {
    let (width, height) = (128, 96);
    let n = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut bytes = Vec::with_capacity(n);
    for i in 0..n / format.bytes_per_sample() {
        let v = ((i * 37 + i / 17 * 31) % (1 << format.bit_depth())) as u16;
        bytes.extend_from_slice(&v.to_le_bytes()[..format.bytes_per_sample()]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes,
        source_color: ENCODE_COLOR,
    }
}

/// Count main-header markers and tile parts in the OpenJPH test streams.
/// Skip entropy-coded bytes via Psot. A byte search can mistake tile data
/// for TLM or COM markers.
#[cfg(feature = "openjph")]
pub fn marker_counts(mut data: &[u8]) -> [usize; 256] {
    let mut counts = [0; 256];
    while !data.is_empty() {
        assert_eq!(data[0], 0xff);
        let marker = data[1];
        counts[marker as usize] += 1;
        let size = match marker {
            0x4f | 0xd9 => 2,                                                     // SOC, EOC
            0x90 => u32::from_be_bytes(data[6..10].try_into().unwrap()) as usize, // SOT
            _ => 2 + usize::from(u16::from_be_bytes([data[2], data[3]])),
        };
        assert!((2..=data.len()).contains(&size));
        data = &data[size..];
    }
    counts
}
