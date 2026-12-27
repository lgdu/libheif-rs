// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

fn budget(line: i32, strict: bool, tile: Option<(u32, u32)>, ok: bool) {
    let c = Context::new();
    let e = c.read(&fixture("overlay", &[line]));
    if line == 338 && e.code != 0 {
        assert_eq!(e.subcode, heif_suberror_Security_limit_exceeded);
        return;
    }
    check(e);
    let opt = Options::new();
    // SAFETY: owned decoding options.
    unsafe { (*opt.0).strict_decoding = strict.into() };
    let out = c
        .try_handle(None)
        .and_then(|h| h.decode(NATIVE, tile, Some(&opt)));
    if ok {
        out.unwrap();
    } else {
        assert_eq!(
            out.unwrap_err().subcode,
            heif_suberror_Security_limit_exceeded
        );
    }
}
#[test]
fn overlay_amplification_324_depth() {
    budget(324, false, None, false)
}
#[test]
fn overlay_amplification_338_inputs() {
    budget(338, false, None, false)
}
#[test]
fn overlay_amplification_362_shallow() {
    budget(362, false, None, true)
}
#[test]
fn overlay_amplification_380_crop() {
    for strict in [false, true] {
        budget(380, strict, None, false);
        detail(385, strict);
    }
}
#[test]
fn overlay_amplification_397_small() {
    budget(397, true, None, true)
}
#[test]
fn overlay_amplification_408_one() {
    budget(408, true, None, true)
}
#[test]
fn overlay_amplification_420_repeat() {
    budget(420, true, None, true)
}
#[test]
fn overlay_amplification_439_big_tile() {
    budget(439, false, Some((3, 5)), false)
}
#[test]
fn overlay_amplification_451_small_tile() {
    budget(451, true, Some((3, 5)), true)
}
#[test]
fn overlay_amplification_462_last_tile() {
    budget(462, true, Some((15, 15)), true)
}

type Layers<'a> = &'a [(i32, i32)];
fn offset(
    w: i32,
    h: i32,
    layers: Layers,
    long: bool,
    bits: i32,
    second: i32,
    reverse: bool,
) -> Context {
    let mut args = [0i32; 15];
    args[..5].copy_from_slice(&[w, h, long as i32, bits, layers.len() as i32]);
    for (chunk, &(x, y)) in args[5..14].chunks_exact_mut(3).zip(layers) {
        chunk.copy_from_slice(&[x, y, i32::from(second != 0 && ((x == 0) == reverse))]);
    }
    args[14] = second;
    Context::from(&fixture("offset", &args))
}
fn source_index(x: usize, y: usize, layers: Layers) -> Option<usize> {
    layers.iter().rev().find_map(|&(dx, dy)| {
        let (x, y) = (x as i32 - dx, y as i32 - dy);
        if (0..8).contains(&x) && (0..8).contains(&y) {
            Some((y * 8 + x) as usize)
        } else {
            None
        }
    })
}
fn composited(c: &Context, id: u32, n: usize, layers: Layers) {
    let base = c
        .try_handle(Some(id))
        .unwrap()
        .decode(RGB, None, None)
        .unwrap();
    let source = base.plane(heif_channel_interleaved, 8, 8, 3);
    let out = c.primary().decode(RGB, None, None).unwrap();
    let pixels = out.plane(heif_channel_interleaved, n, n, 3);
    for (i, pixel) in pixels.chunks_exact(3).enumerate() {
        let expected = match source_index(i % n, i / n, layers) {
            Some(j) => &source[j * 3..j * 3 + 3],
            None => &[255, 255, 255][..],
        };
        assert_eq!(pixel, expected, "pixel {i} layers {layers:?}");
    }
}
fn offsets(n: i32, layers: Layers) {
    for long in [false, true] {
        composited(
            &offset(n, n, layers, long, 8, 0, false),
            1,
            n as usize,
            layers,
        )
    }
}
#[test]
fn overlay_offsets_431_half() {
    for l in [(-4, -4), (-6, -2), (0, -5)] {
        offsets(8, &[l]);
    }
}
#[test]
fn overlay_offsets_438_small() {
    for l in [(-2, -3), (-1, 0)] {
        offsets(8, &[l]);
    }
}
#[test]
fn overlay_offsets_444_positive() {
    for l in [(5, 6), (7, 7)] {
        offsets(8, &[l]);
    }
}
#[test]
fn overlay_offsets_449_outside() {
    for (n, l) in [(8, (-8, 0)), (8, (0, 8)), (4, (-8, -8)), (4, (4, 0))] {
        offsets(n, &[l]);
    }
}
#[test]
fn overlay_offsets_456_smaller() {
    for d in [0, -2, -4] {
        offsets(4, &[(d, d)]);
    }
}
#[test]
fn overlay_offsets_462_reuse() {
    for n in [8, 4] {
        offsets(n, &[(0, 0), (-4, -4)])
    }
    offsets(8, &[(-4, -4), (0, 0)]);
    offsets(8, &[(0, 0), (2, 2), (-6, -6)]);
}
#[test]
fn overlay_offsets_471_write_twice() {
    let c = Context::new();
    let base = c.mask();
    let ids = [base.id(); 2];
    let mut offsets = [0, 0, -4, -4];
    let bg = [65535; 4];
    let mut p = null_mut();
    // SAFETY: the two image IDs share a live handle. Both coordinate pairs
    // and the background are valid for the duration of the call.
    unsafe {
        check(heif_context_add_overlay_image(
            c.0,
            8,
            8,
            2,
            ids.as_ptr(),
            offsets.as_mut_ptr(),
            bg.as_ptr(),
            &mut p,
        ));
        let h = Handle(p);
        check(heif_context_set_primary_image(c.0, h.0));
    }
    composited(&c.write(), ids[0], 8, &[(0, 0), (-4, -4)]);
}
fn wide(c: &Context, w: usize, h: usize, expected: impl Fn(usize, usize) -> u16) {
    let handle = c.primary();
    // SAFETY: verify the count before requesting the IDs.
    unsafe {
        assert_eq!(heif_image_handle_get_luma_bits_per_pixel(handle.0), 16);
        assert_eq!(heif_image_handle_get_chroma_bits_per_pixel(handle.0), 16);
        assert_eq!(heif_image_handle_get_number_of_components(handle.0), 3);
        let mut ids = [0; 3];
        heif_image_handle_get_used_component_ids(handle.0, ids.as_mut_ptr());
        for id in ids {
            assert_eq!(
                heif_image_handle_get_component_bits_per_pixel(handle.0, id),
                16
            )
        }
    }
    let image = handle.decode(PLANAR, None, None).unwrap();
    for chan in CHANNELS {
        // SAFETY: live image.
        assert_eq!(
            unsafe { heif_image_get_bits_per_pixel_range(image.0, chan) },
            16
        );
        for (i, b) in image.plane(chan, w, h, 2).chunks_exact(2).enumerate() {
            assert_eq!(u16::from_ne_bytes([b[0], b[1]]), expected(i % w, i / w));
        }
    }
}
#[test]
fn overlay_offsets_624_wide() {
    for layers in [&[(0, 0)][..], &[(3, 2)], &[(-3, -2)], &[(2, 2), (-4, 5)]] {
        for long in [true, false] {
            let c = offset(10, 9, layers, long, 16, 0, false);
            let base = c
                .try_handle(Some(1))
                .unwrap()
                .decode(PLANAR, None, None)
                .unwrap();
            assert_eq!(
                &base.plane(heif_channel_R, 8, 8, 2)[2..4],
                &1300u16.to_ne_bytes()
            );
            wide(&c, 10, 9, |x, y| {
                source_index(x, y, layers).map_or(65535, |i| i as u16 * 1000 + 300)
            });
        }
    }
}
#[test]
fn overlay_offsets_682_mixed() {
    let positions = &[(0, 0), (4, 0)];
    for reverse in [false, true] {
        let (a, b) = if reverse { (8, 16) } else { (16, 8) };
        let c = offset(8, 8, positions, false, a, b, reverse);
        wide(&c, 8, 8, |x, y| {
            let i = (8 * y + x % 4) as u16;
            match (x < 4, reverse) {
                (true, true) => 65000 - i * 700,
                (true, false) => i * 1000 + 300,
                (false, true) => i * 257,
                (false, false) => (255 - 2 * i) * 257,
            }
        });
        detail(if reverse { 712 } else { 683 }, "promote");
    }
    let c = offset(8, 8, positions, false, 8, 16, false);
    assert_eq!(
        c.primary().decode(RGB, None, None).unwrap_err().code,
        heif_error_Unsupported_feature
    );
    detail(748, "reject");
}

fn tiled(line: i32, rotate: bool, variant: bool) -> Context {
    Context::from(&fixture("tile", &[line, rotate.into(), variant.into()]))
}
fn layout(h: &Handle, count: u32, size: u32) {
    let t = h.tiling(false);
    assert_eq!(
        (t.num_columns, t.num_rows, t.tile_width, t.tile_height),
        (count, count, size, size)
    );
    if count == 1 {
        assert_eq!((t.image_width, t.image_height), (4, 4));
    }
}
fn pixels(img: &Image, origin: (usize, usize), n: usize, rot: bool, alpha: usize) {
    // SAFETY: presence checked before accessing the optional plane.
    assert_eq!(
        unsafe { heif_image_has_channel(img.0, heif_channel_Alpha) },
        i32::from(alpha != 0)
    );
    for (c, channel) in CHANNELS.into_iter().chain([heif_channel_Alpha]).enumerate() {
        if c == 3 && alpha == 0 {
            continue;
        }
        for (i, &p) in img.plane(channel, n, n, 1).iter().enumerate() {
            let (x, y) = (origin.0 + i % n, origin.1 + i / n);
            let (x, y) = if rot { (3 - x, 3 - y) } else { (x, y) };
            let value = if c == 3 {
                200 + (y * alpha / 4) * alpha + x * alpha / 4
            } else {
                (c + 1) * 50 + y * 4 + x
            };
            assert_eq!(usize::from(p), value);
        }
    }
}
fn quarters(h: &Handle, rot: bool, alpha: usize) {
    layout(h, 2, 2);
    for y in 0..2 {
        for x in 0..2 {
            let tile = h.decode(PLANAR, Some((x, y)), None).unwrap();
            pixels(&tile, (x as usize * 2, y as usize * 2), 2, rot, alpha);
        }
    }
    pixels(
        &h.decode(PLANAR, None, None).unwrap(),
        (0, 0),
        4,
        rot,
        alpha,
    );
}
#[test]
fn tiling_combined_images_790_same() {
    for rot in [false, true] {
        for half in [false, true] {
            let c = tiled(790, rot, half);
            quarters(&c.primary(), rot, if half { 2 } else { 4 });
        }
    }
}
#[test]
fn tiling_combined_images_839_different() {
    for rot in [false, true] {
        for color in [false, true] {
            let c = tiled(839, rot, color);
            let h = c.primary();
            layout(&h, 1, 4);
            for ignore in [false, true] {
                let o = Options::new();
                // SAFETY: test owns options.
                unsafe { (*o.0).ignore_transformations = ignore.into() };
                pixels(
                    &h.decode(PLANAR, Some((0, 0)), Some(&o)).unwrap(),
                    (0, 0),
                    4,
                    rot && !ignore,
                    4,
                );
                for pos in [(0, 1), (1, 0)] {
                    assert_eq!(
                        h.decode(PLANAR, Some(pos), Some(&o)).unwrap_err().code,
                        heif_error_Usage_error
                    )
                }
            }
            pixels(&h.decode(PLANAR, None, None).unwrap(), (0, 0), 4, rot, 4);
        }
    }
}
#[test]
fn tiling_combined_images_899_clap() {
    let c = tiled(899, false, true);
    let h = c.primary();
    layout(&h, 1, 4);
    pixels(
        &h.decode(PLANAR, Some((0, 0)), None).unwrap(),
        (0, 0),
        4,
        false,
        4,
    );
    pixels(&h.decode(PLANAR, None, None).unwrap(), (1, 1), 2, false, 4);
}
#[test]
fn tiling_combined_images_934_iden() {
    let c = tiled(934, false, false);
    let h = c.primary();
    layout(&h, 1, 4);
    for pos in [Some((0, 0)), None] {
        pixels(&h.decode(PLANAR, pos, None).unwrap(), (0, 0), 4, false, 0);
    }
}
#[test]
fn tiling_combined_images_964_grid() {
    let c = tiled(964, false, false);
    quarters(&c.primary(), false, 4);
}
#[test]
fn tiling_combined_images_999_overlay() {
    for rot in [false, true] {
        let c = tiled(999, rot, false);
        let h = c.primary();
        let t = h.tiling(false);
        assert_eq!(
            (t.num_columns, t.num_rows, t.tile_width, t.tile_height),
            (1, 1, 6, 4)
        );
        let (w, height) = if rot { (4, 6) } else { (6, 4) };
        let all = h.decode(PLANAR, None, None).unwrap();
        let tile = h.decode(PLANAR, Some((0, 0)), None).unwrap();
        for (k, chan) in CHANNELS.into_iter().enumerate() {
            let a = all.plane(chan, w, height, 1);
            assert_eq!(a, tile.plane(chan, w, height, 1));
            if !rot {
                for (i, &v) in a.iter().enumerate() {
                    let x = i % w;
                    let y = i / w;
                    assert_eq!(
                        v as usize,
                        (k + 1) * 50 + y * 4 + if x >= 2 { x - 2 } else { x }
                    );
                }
            }
        }
        for ignore in [0, 1] {
            let o = Options::new();
            // SAFETY: test owns options.
            unsafe { (*o.0).ignore_transformations = ignore };
            assert_eq!(
                h.decode(PLANAR, Some((1, 0)), Some(&o)).unwrap_err().code,
                heif_error_Usage_error
            );
        }
    }
}
