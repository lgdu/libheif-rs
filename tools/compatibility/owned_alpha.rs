// SPDX-License-Identifier: LGPL-3.0-or-later
#[test]
fn high_depth_owned_planes_match_native_rows_after_decoder_release() {
    for (format, width, height, mode) in owned_cases() {
        let generate = |count: usize| {
            (0..count / 2)
                .flat_map(|i| ((i * 17 % (1 << format.bit_depth())) as u16).to_le_bytes())
                .collect::<Vec<_>>()
        };
        let input = PlanarImage {
            format,
            width,
            height,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes: generate(PlanarInfo::required_bytes(width, height, format).unwrap()),
        };
        let mask = generate((width * height * 2) as usize);
        let mut options = AlphaOptions::new(mode);
        options.threads = Some(1);
        let file = codec::encode_planar_with_alpha(&input, &mask, options).unwrap();
        let decoded = codec::decode_planar_with_alpha(&file).unwrap();
        let threaded = codec::decode_planar_with_alpha_and_threads(&file, 2).unwrap();
        same_bytes(&decoded.color.bytes, &threaded.color.bytes, "threaded color");
        same_bytes(&decoded.alpha, &threaded.alpha, "threaded alpha");
        let mut yuv = vec![0; input.bytes.len()];
        let mut alpha = vec![0; mask.len()];
        let (info, prem) =
            codec::decode_planar_with_alpha_into_and_threads(&file, &mut yuv, &mut alpha, 2)
                .unwrap();
        assert_eq!(decoded.premultiplied, prem);
        assert_eq!(decoded.color.source_color, info.source_color);
        assert_eq!(
            (info.width, info.height, info.format),
            (width, height, format)
        );
        same_bytes(&decoded.color.bytes, &yuv, "owned color");
        same_bytes(&decoded.alpha, &alpha, "owned alpha");
    }
}
