// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    SequenceConfig as Config, SequenceDescriptions, SequencePlays, SequenceWriter, VisualHandler,
};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage};

pub fn image(format: Format, w: u32, h: u32, index: u32) -> PlanarImage {
    let mut bytes = Vec::new();
    for i in 0..format.plane_count() as u32 {
        let (width, height) = if i == 0 {
            (w, h)
        } else {
            (
                w.div_ceil(format.chroma_divisor() as u32),
                h.div_ceil(format.chroma_divisor_y() as u32),
            )
        };
        for y in 0..height {
            for x in 0..width {
                bytes.push(if i > 0 {
                    70 + (i * 37 + x * 3 + y * 2 + index * 9) % 110
                } else {
                    (3 * x + 5 * y + index * 51) % 256
                } as u8);
            }
        }
    }
    PlanarImage {
        format,
        width: w,
        height: h,
        bytes,
        source_color: ENCODE_COLOR,
    }
}

// Ten HEVC frames, two independent JPEG descriptions, then return to the
// original HEVC entry. All three runs must start without stale pictures.
pub fn mixed(reorder: bool, broken: bool) -> Vec<u8> {
    switch(reorder, broken, false)
}

pub fn hidden() -> Vec<u8> {
    switch(false, false, true)
}

fn switch(reorder: bool, broken: bool, hide_reference: bool) -> Vec<u8> {
    let opts = heif_heic::SequenceEncodingOptions {
        color: EncodeMode::Lossless,
        ..Default::default()
    };
    let mut e = if reorder {
        heif_heic::SequenceEncoder::with_b_frames(opts, 2)
    } else {
        heif_heic::SequenceEncoder::new(opts)
    }
    .unwrap();
    for i in 0..10 {
        e.push_frame(&image(Format::I420, 64, 64, i), None, 40)
            .unwrap();
    }
    let bytes = e.finish().unwrap();
    let t = heif_core::HeicTrack::parse(&bytes).unwrap();
    if reorder {
        assert!(t.samples().iter().any(|s| s.pts != s.dts));
    }
    let mut writer =
        SequenceWriter::new(64, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR).unwrap();
    let mut indices = Vec::new();
    let jpeg = heif_jpeg::encode_packet(&image(Format::I420, 64, 64, 10), 85).unwrap();
    let next = heif_jpeg::encode_packet(&image(Format::I420, 64, 64, 11), 60).unwrap();
    let (prefix, body) = next.split_at(heif_jpeg::inspect(&next).unwrap().scan);
    for start in [0, 12] {
        for (i, s) in t.samples().iter().enumerate() {
            if hide_reference && i == 4 {
                assert_eq!(t.output_index(i), Some(i));
                writer
                    .push_non_output_sample(s.bytes, s.duration, s.is_sync)
                    .unwrap();
            } else {
                writer
                    .push_sample_at(
                        s.bytes,
                        s.duration,
                        s.is_sync,
                        start + t.output_index(i).unwrap(),
                    )
                    .unwrap();
            }
            indices.push(1);
        }
        if start == 0 {
            writer
                .push_sample(
                    if broken {
                        &jpeg[..jpeg.len() - 2]
                    } else {
                        &jpeg
                    },
                    27,
                    true,
                )
                .unwrap();
            writer.push_sample(body, 53, true).unwrap();
            indices.extend([2, 3]);
        }
    }
    writer
        .finish_with_descriptions(
            SequenceDescriptions {
                configs: &[
                    Config::Heic(t.hevc_config),
                    Config::Jpeg(&[]),
                    Config::Jpeg(prefix),
                ],
                indices: &indices,
            },
            None,
            None,
        )
        .unwrap()
}

pub fn switched_jpeg(video: bool) -> Vec<u8> {
    let mut w = SequenceWriter::new(96, 64, 1000, SequencePlays::Finite(2), ENCODE_COLOR).unwrap();
    let mut headers = Vec::new();
    for (i, width) in [64, 96, 64].into_iter().enumerate() {
        let jpeg = heif_jpeg::encode_packet(
            &image(Format::I420, width, 64, i as u32),
            if width == 64 { 90 } else { 50 },
        )
        .unwrap();
        let (prefix, body) = jpeg.split_at(heif_jpeg::inspect(&jpeg).unwrap().scan);
        headers.push(prefix.to_vec());
        w.push_sample(body, [100, 250, 400][i], true).unwrap();
    }
    assert_eq!(headers[0], headers[2]);
    w.finish_with_handler(
        if video {
            VisualHandler::Video
        } else {
            VisualHandler::Picture
        },
        SequenceDescriptions {
            configs: &[
                Config::JpegSized(&headers[0], 64, 64),
                Config::JpegSized(&headers[1], 96, 64),
            ],
            indices: &[1, 2, 1],
        },
        None,
        None,
    )
    .unwrap()
}
