// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[test]
fn p223_forward_independent_coverage_and_packet_writer() {
    const W: usize = 132;
    const H: usize = 128;
    const A: usize = 151;
    const B: usize = 77;
    let rgb = [30, 99, 233].repeat(W * H);
    let base = IsoBase::Sdr {
        rgb: &rgb,
        width: W as u32,
        height: H as u32,
    };
    let texture = vec![77; 66 * 64];
    let gain = gain(&texture, 66, 64, false);
    let alpha: Vec<_> = (0..A * B).map(|i| (i * 13) as u8).collect();
    let mut mask = IsoAlphaGrid {
        plane: IsoAlphaInput {
            samples: &alpha,
            bit_depth: 8,
            mode: AlphaMode::Straight,
        },
        size: (A as u32, B as u32),
        transforms: &[Rotate(2)],
    };
    let options = IsoEncodeOptions {
        tile_size: Some((128, 64)),
        ..lossless()
    };
    let grids = IsoGridOptions {
        base_transforms: &[],
        gain_transforms: &[],
        gain_tile_size: (64, 64),
        alpha_tile_size: Some((64, 64)),
    };
    let write = |mask: IsoAlphaGrid<'_>, grids| {
        mask.encode_iso_gain_map(base, gain, options, grids, 1, Default::default())
    };
    let packets = grid((W as u32, H as u32), (128, 64), &rgb, Samples::Rgb);
    let map = grid((66, 64), (64, 64), &texture, Samples::Gray);
    let coverage = grid(mask.size, (64, 64), &alpha, Samples::Gray);
    let (base, map, a) = (
        packets.layer(&[]),
        map.layer(&[]),
        coverage.layer(mask.transforms),
    );
    // Changing display dimensions requires opting in to scaled alpha.
    assert!(
        base.finish_iso(
            map,
            Some((a, false)),
            &gain.metadata,
            options.alternate,
            Default::default()
        )
        .is_err()
    );
    let file = base
        .finish_iso_with_scaled_alpha(
            map,
            (a, false),
            &gain.metadata,
            options.alternate,
            Default::default(),
        )
        .unwrap();
    let verify = |file: &[u8], prem: bool| {
        let index = ImageIndex::parse(file).unwrap();
        assert!(index.derived_primary_with_alpha().is_err());
        let (_, mask, flag) = index.derived_primary_graphs().unwrap();
        assert_eq!(mask.unwrap().root().display_size, (A as u32, B as u32));
        assert_eq!(flag, prem);
        let out = decode_rgba(file).unwrap();
        let decoder = crate::GridDecoder::new(file, true).unwrap();
        assert_eq!(decoder.tiling().visible_size(), (W as u32, H as u32));
        let whole = decoder.decode_visible_tile_rgba(0, 0).unwrap();
        assert!(whole.rgba == out.rgba);
        let native = decoder.decode_tile_planar_with_alpha(0, 0).unwrap();
        assert_eq!(native.alpha.len(), W * H);
        assert!(decoder.decode_tile_planar_with_alpha(1, 0).is_err());
        assert_eq!(
            (out.width, out.height, out.premultiplied),
            (W as u32, H as u32, prem)
        );
        let hdr = decode_iso_hdr_rgba(file).unwrap();
        for (i, p) in out.rgba.chunks_exact(4).enumerate() {
            let idx = i / W * B / H * A + i % W * A / W;
            let code = alpha[alpha.len() - 1 - idx];
            assert_eq!(p[3], code);
            assert_eq!(le(&hdr.rgba16_le[i * 8 + 6..]), u16::from(code) * 257);
            for (c, &v) in p[..3].iter().enumerate() {
                let expected = u16::from(rgb[c]);
                assert_eq!(
                    u16::from(v),
                    if prem {
                        (expected * u16::from(code) + 127) / 255
                    } else {
                        expected
                    }
                );
            }
        }
    };
    verify(&file, false);
    verify(&write(mask, grids).unwrap(), false);
    mask.plane.mode = AlphaMode::Premultiplied;
    verify(&write(mask, grids).unwrap(), true);
    assert!(
        write(
            mask,
            IsoGridOptions {
                alpha_tile_size: None,
                ..grids
            }
        )
        .is_err()
    );
    mask.plane.samples = &alpha[..alpha.len() - 1];
    assert!(write(mask, grids).is_err());
    mask.plane.samples = &alpha;
    mask.transforms = &[Crop {
        left: 1,
        top: 0,
        width: A as u32,
        height: B as u32,
    }];
    assert!(write(mask, grids).is_err());
}
