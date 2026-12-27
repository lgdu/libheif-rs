// SPDX-License-Identifier: LGPL-3.0-or-later
//! Per-frame visual properties follow the active physical sample entry.
//! Decoder warnings are local to one output frame, even on a repeated pass.
use super::*;
use crate::{
    limits::Limits,
    options::Settings,
    profiles::{Display, Profiles},
    warnings::{self, Warning},
};
use heif_core::{Boxes, MixedTrack, Nclx};
pub(super) struct Frame {
    pub(super) color: Option<Nclx>,
    icc: Option<(u32, Vec<u8>)>,
    display: Display,
    warnings: Vec<Warning>,
}

impl Frame {
    pub(super) fn read(
        track: &MixedTrack,
        index: usize,
        signal: Option<Nclx>,
        settings: &Settings,
        limits: Limits,
    ) -> Result<Self, Error> {
        let mut tags = Profiles::default();
        for b in Boxes::new(track.sample_properties(index).ok_or(BAD)?) {
            let b = b.map_err(Failure::from)?;
            tags.read(&b.kind, b.payload);
        }
        let mut warnings = Vec::new();
        if let (Some(color), Some(signal)) = (&mut tags.nclx, signal) {
            if warnings::conflicts(*color, signal) {
                warnings.push(Warning::mismatch("Sequence sample entry takes precedence"));
                if settings.autocorrect && signal.full_range && !color.full_range {
                    warnings.push(Warning::mismatch("Autocorrecting full-range flag to ON"));
                    color.full_range = true;
                }
            }
        }
        let icc = if let Some((kind, bytes)) = tags.icc {
            if [
                u64::from(limits.max_color_profile_size),
                limits.max_memory_block_size,
                limits.max_total_memory,
            ]
            .into_iter()
            .any(|n| n != 0 && bytes.len() as u64 > n)
            {
                return Err(Failure::Limit.into());
            }
            let mut copy = Vec::new();
            copy.try_reserve_exact(bytes.len())
                .map_err(|_| Failure::Memory)?;
            copy.extend_from_slice(bytes);
            Some((kind, copy))
        } else {
            None
        };
        Ok(Self {
            color: tags.nclx,
            icc,
            display: tags.display,
            warnings,
        })
    }

    pub(super) fn apply(self, image: &mut Image) {
        if self.icc.is_some() {
            image.profiles.icc = self.icc;
        }
        image.profiles.display = self.display;
        image.warnings.extend(self.warnings);
    }
}

#[cfg(test)]
mod upstream {
    use super::*;
    use heif_core::{
        AvifTrack, SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter,
    };
    use heif_pixels::{Format, PlanarImage};
    fn add(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend(((body.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
    }

    // Like the upstream fixture builder, edit sample descriptions only.
    // mdat precedes moov so no media offsets change.
    fn properties(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for b in Boxes::new(data) {
            let b = b.unwrap();
            let p = b.payload;
            match &b.kind {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                    add(&mut out, &b.kind, &properties(p))
                }
                b"stsd" => {
                    let mut stsd = p[..8].to_vec();
                    for (i, e) in Boxes::new(&p[8..]).enumerate() {
                        let e = e.unwrap();
                        let mut row = e.payload.to_vec();
                        add(&mut row, b"colr", b"nclx\0\x09\0\x10\0\x09\0");
                        add(&mut row, b"colr", b"prof\x01\x02\x03\x04\x05");
                        let mult = 1 + i as u16;
                        add(
                            &mut row,
                            b"clli",
                            &[(1000 * mult).to_be_bytes(), (400 * mult).to_be_bytes()].concat(),
                        );
                        let mut mdcv = vec![0; 16];
                        mdcv.extend(10000000u32.to_be_bytes());
                        mdcv.extend(50u32.to_be_bytes());
                        add(&mut row, b"mdcv", &mdcv);
                        add(
                            &mut row,
                            b"pasp",
                            &[4u32.to_be_bytes(), 3u32.to_be_bytes()].concat(),
                        );
                        add(&mut stsd, &e.kind, &row);
                    }
                    add(&mut out, &b.kind, &stsd);
                }
                _ => add(&mut out, &b.kind, p),
            }
        }
        out
    }

    fn sequence(track: &AvifTrack, descriptions: usize) -> Vec<u8> {
        let mut writer =
            SequenceWriter::with_optional_color(64, 64, 1000, SequencePlays::Finite(1), None)
                .unwrap();
        for s in track.samples() {
            writer.push_sample(s.bytes, 1, true).unwrap();
        }
        let configs = [SequenceConfig::Avif(track.av1_config); 2];
        let indexed = SequenceDescriptions {
            configs: &configs[..descriptions.max(1)],
            indices: if descriptions == 2 { &[1, 2, 2] } else { &[] },
        };
        let plain = writer
            .finish_with_descriptions(indexed, None, None)
            .unwrap();
        if descriptions == 0 {
            plain
        } else {
            properties(&plain)
        }
    }

    #[test]
    fn upstream_sequence_color_per_frame() {
        let mut encoder = heif_avif::SequenceEncoder::new(heif_avif::SequenceEncodingOptions {
            keyframe_interval: 1,
            ..Default::default()
        })
        .unwrap();
        let mut source = PlanarImage {
            width: 64,
            height: 64,
            source_color: Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 6,
                full_range: true,
            },
            format: Format::I444,
            bytes: vec![128; 64 * 64 * 3],
        };
        source.bytes[..64 * 64].fill(64);
        for _ in 0..3 {
            encoder.push_frame(&source, None, 1).unwrap();
        }
        let file = encoder.finish().unwrap();
        let track = AvifTrack::parse(&file).unwrap();
        for n in 0..=2 {
            let file = sequence(&track, n);
            for rgb in [false, true] {
                for correct in [false, true] {
                    let context = crate::context::Context::test_open(file.clone(), 0);
                    let slot = heif_context_get_track(Some(&context), 0);
                    assert!(!slot.is_null());
                    // SAFETY: fresh track owned by this test.
                    let mut handle = unsafe { Box::from_raw(slot) };
                    let options = crate::options::Options {
                        ignore_sequence_editlist: 1,
                        output_image_nclx_profile_passthrough: 1,
                        autocorrect_broken_input: correct.into(),
                        ..Default::default()
                    };
                    let (space, chroma) = if rgb { (1, 3) } else { (99, 99) };
                    for i in 0..=3 {
                        let mut image = std::ptr::null_mut();
                        // SAFETY: live track, default pointer fields and fresh output slot.
                        let e = unsafe {
                            heif_track_decode_next_image(
                                Some(&mut handle),
                                Some(&mut image),
                                space,
                                chroma,
                                &options,
                            )
                        };
                        if i == 3 {
                            assert_eq!(e.code, 13);
                            break;
                        }
                        assert_eq!(e.code, 0, "{n} {rgb} {correct} {i}");
                        assert!(!image.is_null());
                        // SAFETY: fresh image returned by the successful call.
                        let mut image = unsafe { Box::from_raw(image) };
                        let mut warnings = [crate::heif_error_success; 3];
                        // SAFETY: writable array has exactly three slots.
                        let count = unsafe {
                            crate::warnings::heif_image_get_decoding_warnings(
                                &mut *image,
                                0,
                                warnings.as_mut_ptr(),
                                3,
                            )
                        };
                        assert_eq!(count, if n > 0 { 1 + i32::from(correct) } else { 0 });
                        assert!(warnings[..count as usize].iter().all(|w| w.subcode == 152));
                        let d = image.profiles.display;
                        if n == 0 {
                            assert!(
                                image.profiles.icc.is_none()
                                    && d.clli.is_none()
                                    && d.mdcv.is_none()
                            );
                            assert_eq!(d.pasp.unwrap_or((1, 1)), (1, 1));
                            continue;
                        }
                        if rgb {
                            let y = image.plane(3).unwrap().0[0];
                            assert!(y.abs_diff(if correct { 64 } else { 56 }) <= 1, "{y}");
                        } else {
                            assert_eq!(
                                image.profiles.nclx,
                                Some(Nclx {
                                    primaries: 9,
                                    transfer: 16,
                                    matrix: 9,
                                    full_range: correct
                                })
                            );
                        }
                        assert_eq!(image.profiles.icc.as_ref().unwrap().1, [1, 2, 3, 4, 5]);
                        assert_eq!(d.pasp, Some((4, 3)));
                        let clli = d.clli.unwrap();
                        let k = if n == 2 && i > 0 { 2 } else { 1 };
                        assert_eq!(
                            (
                                clli.max_content_light_level,
                                clli.max_pic_average_light_level
                            ),
                            (1000 * k, 400 * k)
                        );
                        let mdcv = d.mdcv.unwrap();
                        assert_eq!(
                            (
                                mdcv.max_display_mastering_luminance,
                                mdcv.min_display_mastering_luminance
                            ),
                            (10000000, 50)
                        );
                    }
                    eprintln!("p173 417={n} 422={rgb} 423={correct}");
                }
            }
        }
    }
}
