// SPDX-License-Identifier: LGPL-3.0-or-later
//! Three neutral patches for checking rendition selection on physical displays.
use super::*;

const WIDTH: usize = 768;
const HEIGHT: usize = 512;
const STEPS: [u8; 3] = [0, 128, 255];

fn encode_card(rgb: &[u8], choice: heif_core::IsoRendition, levels: [u8; 3]) -> Vec<u8> {
    let samples: Vec<_> = (0..WIDTH * HEIGHT / 4)
        .map(|i| levels[i % (WIDTH / 2) / 128])
        .collect();
    let mut input = gain(&samples, (WIDTH / 2) as u32, (HEIGHT / 2) as u32, false);
    input.metadata.base_offset = [0.; 3];
    let file = encode_iso_gain_map_with_presentation(
        IsoBase::Sdr {
            width: WIDTH as u32,
            height: HEIGHT as u32,
            rgb,
        },
        input,
        None,
        IsoEncodeOptions::default(),
        None,
        1,
        IsoPresentation {
            preferred: Some(choice),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        ImageIndex::parse(&file)
            .unwrap()
            .preferred_iso_rendition()
            .unwrap(),
        choice
    );
    assert!(decode_iso_gain_map(&file).unwrap().samples == samples);
    file
}

fn verify_patches(file: &[u8], levels: [u8; 3]) {
    let decoded = crate::decode(file).unwrap();
    for stops in [0., 1., 2.] {
        let options = IsoHdrOptions {
            display_headroom_stops: Some(stops),
            ..Default::default()
        };
        let IsoRgbaRendition::Alternate(image) =
            decode_preferred_iso_rgba_with_options(file, options).unwrap()
        else {
            panic!("expected a rendered alternate");
        };
        assert_eq!(image.headroom, stops.exp2() as f32);
        for (lane, code) in levels.into_iter().enumerate() {
            // Check a 64x64 area well inside each 160x160 neutral patch.
            // Evaluate sRGB and the ISO gain equation without the renderer.
            let factor = (f64::from(code) * stops / 255.).exp2();
            for y in 224..288 {
                for x in 96..160 {
                    let i = y * WIDTH + lane * 256 + x;
                    let pixel = &image.rgba16_le[i * 8..i * 8 + 8];
                    for c in 0..3 {
                        let gray = f64::from(decoded.rgb[3 * i + c]);
                        assert!((gray - 188.).abs() <= 2.);
                        let linear = ((gray / 255. + 0.055) / 1.055).powf(2.4);
                        let reference = linear * factor * 65535. / stops.exp2();
                        let actual = le(&pixel[2 * c..]);
                        assert!((f64::from(actual) - reference).abs() <= 1.);
                    }
                    assert_eq!(le(&pixel[6..]), 65535);
                }
            }
        }
    }
}

#[test]
fn independent_display_controls() {
    let mut rgb = vec![0; WIDTH * HEIGHT * 3];
    for y in 176..336 {
        for lane in 0..3 {
            let first = (y * WIDTH + lane * 256 + 48) * 3;
            rgb[first..first + 160 * 3].fill(188);
        }
    }
    let base = encode_card(&rgb, Base, STEPS);
    let active = encode_card(&rgb, Alternate, STEPS);
    let zero = encode_card(&rgb, Alternate, [0; 3]);
    // Only the altr ordering changes between the first two controls.
    assert!(mdat(&base) == mdat(&active));
    assert!(crate::decode(&base).unwrap().rgb == crate::decode(&zero).unwrap().rgb);
    check_selected(&base, Base);
    verify_patches(&active, STEPS);
    verify_patches(&zero, [0; 3]);
    save("card-base", &base);
    save("card-active", &active);
    save("card-zero", &zero);
}
