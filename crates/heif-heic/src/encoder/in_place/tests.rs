// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, Format, GROUP_ROWS, GROUP_THRESHOLD, Layout, capacity, expand};
use heif_pixels::prepare_planar;

#[test]
fn grouped_validation_restores_bad_samples_and_replicates_edges() {
    // Straddle one and two 64-row groups, keeping each odd frame just above
    // 8 MiB. Only 4:2:2 keeps the chroma pitch unchanged during expansion.
    for (format, w, h) in [
        (Format::I422p10, 33301, 63),
        (Format::I444p12, 22201, 65),
        (Format::I444p10, 11019, 127),
        (Format::I422p12, 16517, 129),
    ] {
        let layout = Layout::new(w, h, format);
        assert!(layout.len > GROUP_THRESHOLD);
        let padded = (w + 1, h + 1);
        let limit = 1u16 << format.bit_depth();
        let pattern: Vec<_> = (0..limit).flat_map(u16::to_le_bytes).collect();
        let mut original = pattern.repeat(layout.len.div_ceil(pattern.len()));
        original.truncate(layout.len);
        let mut data = Vec::with_capacity(capacity(padded.0, padded.1, format));
        data.extend_from_slice(&original);
        let allocation = (data.as_ptr(), data.capacity());

        // Corrupt exactly one high byte in the first Y, middle U or last V
        // sample, then on either side of the first luma group boundary.
        let middle_u = layout.y_pitch * layout.y_rows + layout.uv_pitch * layout.uv_rows / 2;
        let mut offsets = vec![1, middle_u | 1, layout.len - 1];
        if layout.y_rows > GROUP_ROWS {
            let boundary = layout.y_pitch * GROUP_ROWS;
            offsets.extend([boundary - 1, boundary + 1]);
        }
        for offset in offsets {
            let bad_bit = (limit >> 8) as u8;
            original[offset] ^= bad_bit;
            data[offset] ^= bad_bit;
            assert_eq!(
                expand(&mut data, w, h, format, padded),
                Err(EncodeError::Invalid("planar samples")),
                "{format:?} byte {offset}"
            );
            assert_eq!((data.as_ptr(), data.capacity()), allocation);
            assert!(
                data == original,
                "failed to restore {format:?} byte {offset}"
            );
            original[offset] ^= bad_bit;
            data[offset] ^= bad_bit;
        }

        let expected = prepare_planar(&original, w, h, format, padded.0, padded.1).unwrap();
        expand(&mut data, w, h, format, padded).unwrap();
        assert_eq!((data.as_ptr(), data.capacity()), allocation);
        assert!(data == expected.as_ref(), "wrong padding for {format:?}");
    }
}
