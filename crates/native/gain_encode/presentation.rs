// SPDX-License-Identifier: LGPL-3.0-or-later
//! Render the two independently tagged renditions, including partial grid tiles.
use super::*;
use crate::{
    IsoHdrOptions, IsoRgbaRendition, decode_preferred_iso_rgba,
    decode_preferred_iso_rgba_with_options,
};
use heif_core::{
    Boxes, ContentLightLevel, HdrMetadata,
    IsoRendition::{Alternate, Base},
    IsoRenditionProperties, MasteringDisplayColourVolume,
};

fn srgb() -> Vec<u8> {
    let mut data = crate::icc_fixture::linear_profile()[..296].to_vec();
    data[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    data.copy_within(284..296, 68);
    for tag in data[180..216].chunks_exact_mut(12) {
        tag[11] = 32;
    }
    data.extend(b"para\0\0\0\0\0\x03\0\0");
    for value in [2.4_f64, 1. / 1.055, 0.055 / 1.055, 1. / 12.92, 0.04045] {
        data.extend(((65536. * value).round() as i32).to_be_bytes());
    }
    let size = data.len() as u32;
    data[..4].copy_from_slice(&size.to_be_bytes());
    data
}

fn light() -> HdrMetadata {
    HdrMetadata {
        content_light_level: Some(ContentLightLevel {
            max_content_light_level: 1065,
            max_pic_average_light_level: 311,
        }),
        mastering_display_colour_volume: Some(MasteringDisplayColourVolume {
            display_primaries_x: [8500, 6550, 35400],
            display_primaries_y: [39850, 2300, 14600],
            white_point_x: 15635,
            white_point_y: 16450,
            max_display_mastering_luminance: 10_000_000,
            min_display_mastering_luminance: 50,
        }),
    }
}

fn mdat(data: &[u8]) -> &[u8] {
    Boxes::new(data)
        .map(Result::unwrap)
        .find(|b| &b.kind == b"mdat")
        .unwrap()
        .payload
}

fn save(label: &str, data: &[u8]) {
    if let Some(root) = std::env::var_os("HEIF_P20_PRESENTATION_OUTPUT") {
        let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
        std::fs::write(
            std::path::Path::new(&root).join(format!("{label}.{ext}")),
            data,
        )
        .unwrap();
    }
}

#[path = "display_card.rs"]
mod display_card;

fn check_selected(file: &[u8], choice: heif_core::IsoRendition) {
    for threads in [1, 4] {
        let options = IsoHdrOptions {
            threads,
            display_headroom_stops: (threads == 4).then_some(1.0),
            ..Default::default()
        };
        let decoded = if threads == 1 {
            decode_preferred_iso_rgba(file)
        } else {
            decode_preferred_iso_rgba_with_options(file, options)
        }
        .unwrap();
        match decoded {
            IsoRgbaRendition::Base {
                image,
                premultiplied,
            } => {
                assert_eq!(choice, Base);
                let (reference, prem) = decode_wide_rgba(file, WideFormat::RgbaLe).unwrap();
                assert_eq!(premultiplied, prem);
                assert_eq!(image.bit_depth, reference.bit_depth);
                assert_eq!(image.source_color, reference.source_color);
                assert_eq!(
                    (image.width, image.height),
                    (reference.width, reference.height)
                );
                assert!(image.bytes == reference.bytes);
            }
            IsoRgbaRendition::Alternate(image) => {
                assert_eq!(choice, Alternate);
                let reference = crate::decode_iso_hdr_rgba_with_options(file, options).unwrap();
                assert_eq!(image.headroom, reference.headroom);
                assert_eq!(
                    (image.width, image.height),
                    (reference.width, reference.height)
                );
                assert!(image.rgba16_le == reference.rgba16_le);
            }
        }
    }
}

#[test]
fn display_choice_does_not_change_any_packets_or_coverage() {
    let (width, height) = (132, 130);
    let count = (width * height) as usize;
    let rgb = (0..3 * count)
        .map(|i| (i * 13 + i / 457) as u8)
        .collect::<Vec<_>>();
    let plane = (0..count)
        .map(|i| (i * 17 + i / 41) as u8)
        .collect::<Vec<_>>();
    let coverage = IsoAlphaInput {
        samples: &plane,
        bit_depth: 8,
        mode: AlphaMode::Premultiplied,
    };
    let input = gain(&plane[..count / 4], 66, 65, false);
    let base = IsoBase::Sdr {
        rgb: &rgb,
        width,
        height,
    };
    let profile = srgb();
    let presentation = IsoPresentation {
        base: IsoRenditionProperties {
            icc_profile: Some(&profile),
            ..Default::default()
        },
        alternate: IsoRenditionProperties {
            hdr: light(),
            ..Default::default()
        },
        preferred: Some(Alternate),
    };
    let grids = IsoGridOptions {
        gain_tile_size: (64, 64),
        alpha_tile_size: Some((64, 64)),
        base_transforms: &[],
        gain_transforms: &[],
    };
    for (name, tile, alpha, layout) in [
        ("flat", None, None, None),
        ("grid", Some((128, 128)), None, None),
        ("covered", Some((128, 128)), Some(coverage), Some(grids)),
    ] {
        let opts = IsoEncodeOptions {
            tile_size: tile,
            ..lossless()
        };
        let encode = |props| {
            encode_iso_gain_map_with_presentation(base, input, alpha, opts, layout, 1, props)
                .unwrap()
        };
        let old = if let Some(grids) = layout {
            encode_iso_gain_map_grids(base, input, alpha, opts, grids, 1).unwrap()
        } else {
            encode_iso_gain_map(base, input, opts).unwrap()
        };
        assert!(old == encode(IsoPresentation::default()));
        let index = ImageIndex::parse(&old).unwrap();
        assert_eq!(
            index.preferred_iso_rendition().unwrap(),
            if cfg!(heif_av1) { Alternate } else { Base }
        );
        for (s, choice) in [("base", Base), ("alternate", Alternate)] {
            let info = IsoPresentation {
                preferred: Some(choice),
                ..presentation
            };
            let out = encode(info);
            save(&format!("{name}-{s}"), &out);
            assert!(mdat(&old) == mdat(&out));
            let idx = ImageIndex::parse(&out).unwrap();
            assert_eq!(idx.primary_id(), index.primary_id());
            assert_eq!(idx.preferred_iso_rendition().unwrap(), choice);
            check_selected(&out, choice);
            assert_eq!(idx.iso_presentation().unwrap(), Some(info));
            let map = idx.iso_gain_map().unwrap().unwrap();
            assert_eq!(map.alternate_color, Some(opts.alternate));
            assert_eq!(map.alternate_icc_profile, None);
            for item in idx.items() {
                if item.id != idx.primary_id() && item.id != map.tmap_id {
                    assert_eq!(
                        idx.rendition_properties(item.id).unwrap(),
                        IsoRenditionProperties::default()
                    );
                }
            }
            assert_eq!(decode_iso_gain_map(&out).unwrap().samples, input.samples);
            if alpha.is_some() {
                let expected = decode_iso_hdr_rgba(&old).unwrap();
                let result = decode_iso_hdr_rgba_with_threads(&out, 2).unwrap();
                assert!(expected.rgba16_le == result.rgba16_le);
            } else {
                assert!(
                    decode_iso_hdr(&old).unwrap().rgb16_le
                        == decode_iso_hdr(&out).unwrap().rgb16_le
                );
            }
        }
    }
}

#[test]
fn reverse_maps_put_the_profile_on_the_alternate() {
    let (width, height) = (132u32, 130u32);
    let n = (width * height) as usize;
    let image = HdrImage {
        width,
        height,
        headroom: 4.,
        rgb16_le: (0..n * 3)
            .flat_map(|i| ((i * 461) as u16).to_le_bytes())
            .collect(),
    };
    let icc = srgb();
    let info = IsoPresentation {
        base: IsoRenditionProperties {
            hdr: light(),
            ..Default::default()
        },
        alternate: IsoRenditionProperties {
            icc_profile: Some(&icc),
            ..Default::default()
        },
        preferred: Some(Alternate),
    };
    let texture = (0..n / 4).map(|i| (i * 23) as u8).collect::<Vec<_>>();
    let input = gain(&texture, 66, 65, true);
    for (name, transfer) in [("pq", HdrTransfer::Pq), ("hlg", HdrTransfer::Hlg)] {
        let base = IsoBase::Hdr {
            image: &image,
            source: HdrPrimaries::Bt2020,
            transfer,
        };
        let options = IsoEncodeOptions {
            tile_size: Some((128, 128)),
            alternate: heif_pixels::ENCODE_COLOR,
            threads: 2,
            ..lossless()
        };
        let grids = IsoGridOptions {
            gain_tile_size: (64, 64),
            alpha_tile_size: None,
            base_transforms: &[],
            gain_transforms: &[],
        };
        let file =
            encode_iso_gain_map_with_presentation(base, input, None, options, Some(grids), 2, info)
                .unwrap();
        save(name, &file);
        check_selected(&file, Alternate);
        let index = ImageIndex::parse(&file).unwrap();
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(index.iso_presentation().unwrap(), Some(info));
        assert_eq!(map.alternate_icc_profile, Some(icc.as_slice()));
        assert_eq!(map.alternate_color, Some(options.alternate));
        assert_eq!(HdrPrimaries::from_tmap(&map).unwrap(), HdrPrimaries::Srgb);
        let untagged = encode_iso_gain_map_grids(base, input, None, options, grids, 2).unwrap();
        assert!(mdat(&file) == mdat(&untagged));
        assert!(
            decode_iso_hdr(&file).unwrap().rgb16_le == decode_iso_hdr(&untagged).unwrap().rgb16_le
        );
    }
}

#[test]
fn duplicate_profiles_reuse_one_box_and_bad_preferences_are_not_guessed() {
    let base = IsoBase::Sdr {
        width: 64,
        height: 64,
        rgb: &[92; 64 * 64 * 3],
    };
    let map = gain(&[0; 64 * 64], 64, 64, false);
    let encode = |profile| {
        let same = IsoRenditionProperties {
            icc_profile: Some(profile),
            hdr: light(),
        };
        let info = IsoPresentation {
            base: same,
            alternate: same,
            preferred: Some(Alternate),
        };
        encode_iso_gain_map_with_presentation(base, map, None, lossless(), None, 1, info)
    };
    assert!(encode(&[0; 128]).is_err());
    let profile = srgb();
    let out = encode(&profile).unwrap();
    for field in [b"prof", b"clli", b"mdcv"] {
        assert_eq!(out.windows(4).filter(|p| p == field).count(), 1);
    }
    let idx = ImageIndex::parse(&out).unwrap();
    let info = idx.iso_presentation().unwrap().unwrap();
    assert_eq!(info.base, info.alternate);
    assert_eq!(info.base.icc_profile, Some(profile.as_slice()));
    let mut bad = out.clone();
    let group = bad.windows(4).position(|v| v == b"altr").unwrap();
    bad[group + 16..group + 20].copy_from_slice(&idx.primary_id().to_be_bytes());
    assert!(decode_preferred_iso_rgba(&bad).is_err());
    assert!(
        ImageIndex::parse(&bad)
            .unwrap()
            .preferred_iso_rendition()
            .is_err()
    );
    assert!(
        ImageIndex::parse(&bad)
            .unwrap()
            .iso_gain_map()
            .unwrap()
            .is_some()
    );
    bad = out;
    let brand = bad.windows(4).position(|v| v == b"tmap").unwrap();
    bad[brand..brand + 4].copy_from_slice(b"mif1");
    check_selected(&bad, Base);
    assert_eq!(
        ImageIndex::parse(&bad)
            .unwrap()
            .preferred_iso_rendition()
            .unwrap(),
        Base
    );
}

#[test]
fn choice_handles_plain_stills_and_does_not_mask_alternate_errors() {
    let rgb = [91; 64 * 64 * 3];
    let plain = crate::encode_lossless(&rgb, 64, 64).unwrap();
    check_selected(&plain, Base);
    let options = IsoHdrOptions {
        threads: 0,
        ..Default::default()
    };
    assert!(decode_preferred_iso_rgba_with_options(&plain, options).is_err());
    let file = encode_iso_gain_map_with_presentation(
        IsoBase::Sdr {
            width: 64,
            height: 64,
            rgb: &rgb,
        },
        gain(&[0; 64 * 64], 64, 64, false),
        None,
        lossless(),
        None,
        1,
        IsoPresentation {
            preferred: Some(Alternate),
            ..Default::default()
        },
    )
    .unwrap();
    let options = IsoHdrOptions {
        display_headroom_stops: Some(f64::NAN),
        ..Default::default()
    };
    assert!(decode_preferred_iso_rgba_with_options(&file, options).is_err());
    assert!(decode_wide_rgba(&file, WideFormat::RgbaLe).is_ok());
}

#[test]
fn p214_distinct_matrix_and_lut_profiles_on_both_renditions() {
    let (w, h) = (128, 128);
    let rgb: Vec<_> = (0..w * h * 3).map(|i| (i * 139 + i / 307) as u8).collect();
    let base = IsoBase::Sdr {
        width: w,
        height: h,
        rgb: &rgb,
    };
    let map = gain(&[128; 64 * 64], 64, 64, false);
    let matrix = srgb();
    let lut = crate::icc_fixture::v4(false, true);
    let mut options = lossless();
    options.tile_size = Some((64, 64));
    let mut last = None;
    for (i, (primary, alternate)) in [(&matrix, &lut), (&lut, &matrix)].into_iter().enumerate() {
        for (j, preferred) in [Base, Alternate].into_iter().enumerate() {
            let info = IsoPresentation {
                base: IsoRenditionProperties {
                    icc_profile: Some(primary),
                    ..Default::default()
                },
                alternate: IsoRenditionProperties {
                    icc_profile: Some(alternate),
                    ..Default::default()
                },
                preferred: Some(preferred),
            };
            let file =
                encode_iso_gain_map_with_presentation(base, map, None, options, None, 1, info)
                    .unwrap();
            let idx = ImageIndex::parse(&file).unwrap();
            assert_eq!(idx.iso_presentation().unwrap(), Some(info));
            assert_eq!(idx.preferred_iso_rendition().unwrap(), preferred);
            if let Some(bytes) = &last {
                assert_eq!(mdat(&file), bytes);
            }
            last = Some(mdat(&file).to_vec());
            if let Some(dir) = std::env::var_os("HEIF_P214_ICC_OUTPUT") {
                let dir = std::path::Path::new(&dir);
                let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
                std::fs::write(dir.join(format!("{ext}-{i}-{j}.{ext}")), &file).unwrap();
                std::fs::write(dir.join(format!("{ext}-{i}.icc")), primary).unwrap();
            }
            if i == 1 && j == 0 {
                assert!(matches!(
                    crate::decode_icc_bt2020_with_threads(&file, 1),
                    Err(crate::DecodeError::Unsupported(
                        "explicit NCLX with ICC LUT"
                    ))
                ));
                // LUTs describe the whole transform, so make primaries
                // and transfer unspecified while retaining the YCbCr matrix.
                let mut input = file;
                let at = input.windows(4).position(|b| b == b"nclx").unwrap();
                input[at + 4..at + 8].copy_from_slice(&[0, 2, 0, 2]);
                if let Some(dir) = std::env::var_os("HEIF_P214_ICC_OUTPUT") {
                    let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
                    let control = std::path::Path::new(&dir).join(format!("unspecified.{ext}"));
                    std::fs::write(control, &input).unwrap();
                }
                let default = crate::decode_icc_bt2020_with_threads(&input, 1).unwrap();
                let mut previous = None;
                use crate::IccIntent::*;
                for intent in [Perceptual, RelativeColorimetric, Saturation] {
                    let render =
                        |n| crate::decode_icc_bt2020_with_intent(&input, n, intent).unwrap();
                    let one = render(1);
                    assert!(one.rgb16_le == render(4).rgb16_le);
                    if let Some(ref bytes) = previous {
                        assert!(&one.rgb16_le != bytes);
                    } else {
                        assert!(one.rgb16_le == default.rgb16_le);
                    }
                    previous = Some(one.rgb16_le);
                }
            }
        }
    }
}

#[test]
fn p219_separate_light_and_mastering_metadata_by_rendition() {
    let rgb = [0, 109, 235].repeat(64 * 64);
    let base = IsoBase::Sdr {
        rgb: &rgb,
        width: 64,
        height: 64,
    };
    let samples = [191; 32 * 32];
    let input = gain(&samples, 32, 32, false);
    let mut alt = light();
    let level = alt.content_light_level.as_mut().unwrap();
    level.max_content_light_level += 1;
    level.max_pic_average_light_level += 1;
    let mastering = alt.mastering_display_colour_volume.as_mut().unwrap();
    mastering.max_display_mastering_luminance += 1;
    mastering.min_display_mastering_luminance += 1;
    mastering.white_point_x += 1;
    mastering.white_point_y += 1;
    let encode = |primaries, hdr| {
        let opts = IsoEncodeOptions {
            alternate: Nclx {
                primaries,
                ..lossless().alternate
            },
            ..lossless()
        };
        let props = IsoPresentation {
            base: IsoRenditionProperties {
                hdr: light(),
                ..Default::default()
            },
            alternate: IsoRenditionProperties {
                hdr,
                ..Default::default()
            },
            preferred: Some(Alternate),
        };
        encode_iso_gain_map_with_presentation(base, input, None, opts, None, 1, props)
    };
    // CICP 11 uses cinema white, unlike 12. XYZ (10) is not RGB.
    let cinema = encode(11, alt).unwrap();
    let index = ImageIndex::parse(&cinema).unwrap();
    let map = index.iso_gain_map().unwrap().unwrap();
    assert_eq!(
        crate::RgbPrimaries::from_tmap(&map).unwrap(),
        crate::RgbPrimaries::DCI_P3
    );
    assert!(crate::HdrPrimaries::from_tmap(&map).is_err());
    assert!(matches!(
        encode(10, alt),
        Err(Invalid("gain range or alternate primaries"))
    ));
    let mut first = None;
    for (name, hdr) in [("distinct", alt), ("missing", HdrMetadata::default())] {
        let file = encode(12, hdr).unwrap();
        let index = ImageIndex::parse(&file).unwrap();
        let map = index.iso_gain_map().unwrap().unwrap();
        assert_eq!(map.alternate_color.unwrap().primaries, 12);
        assert_eq!(index.hdr_metadata(index.primary_id()).unwrap(), light());
        assert_eq!(index.hdr_metadata(map.tmap_id).unwrap(), hdr);
        assert_eq!(index.rendition_properties(map.tmap_id).unwrap().hdr, hdr);
        assert!(mdat(&file) == first.get_or_insert_with(|| mdat(&file).to_vec()).as_slice());
        if let Some(root) = std::env::var_os("HEIF_P219_COLOUR_OUTPUT") {
            let ext = if cfg!(heif_av1) { "avif" } else { "heic" };
            std::fs::write(
                std::path::Path::new(&root).join(format!("{name}.{ext}")),
                file,
            )
            .unwrap();
        }
    }
}
