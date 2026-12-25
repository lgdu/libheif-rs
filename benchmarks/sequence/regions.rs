// SPDX-License-Identifier: LGPL-3.0-or-later
fn regions(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{GridTransform::*, ImageIndex, MaskImage, Region::*, RegionItem, RegionWriter};
    let path = &args[3];
    if args[1] == "regions-write" {
        let bits = args[4].parse::<u8>()?;
        let mode = args[5].parse::<u8>()?;
        let mut input = std::io::stdin().lock();
        let mut bytes = vec![0; 6144];
        input.read_exact(&mut bytes)?;
        let image = PlanarImage {
            width: 64,
            height: 64,
            format: Format::I420,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        };
        let src = codec::encode_planar(&image, EncodeMode::Lossless)?;
        let mut ops = vec![];
        if mode >= 12 {
            ops.push(Crop {
                left: 6,
                top: 8,
                width: 48,
                height: 42,
            })
        }
        if mode % 4 != 0 {
            ops.push(Rotate(mode % 4))
        }
        if mode / 4 % 3 != 0 {
            ops.push(Mirror(mode / 4 % 3 - 1))
        }
        if mode >= 24 {
            ops.reverse()
        }
        let coded = args[6] != "mski";
        let file = if coded {
            let format = match (args[6].as_str(), bits) {
                ("mono", 8) => Format::I400,
                ("mono", 10) => Format::I400p10,
                ("mono", 12) => Format::I400p12,
                ("420", 8) => Format::I420,
                ("420", 10) => Format::I420p10,
                ("420", 12) => Format::I420p12,
                _ => return Err("mask format".into()),
            };
            let mut bytes = vec![0; codec::PlanarInfo::required_bytes(64, 64, format).unwrap()];
            input.read_exact(&mut bytes)?;
            let encoded = codec::encode_planar(
                &PlanarImage {
                    format,
                    bytes,
                    ..image
                },
                EncodeMode::Lossless,
            )?;
            heif_core::mux_images(&[&src, &encoded], 1)?
        } else {
            heif_core::mux_image_with_transforms(&src, None, false, &ops)?
        };
        let mut w = RegionWriter::new(&file)?;
        let mask = |bits: u8| MaskImage {
            width: 13,
            height: 3,
            bits,
            bytes: (0..39 * bits as usize / 8)
                .map(|i| (i * 37 + 11) as u8)
                .collect(),
        };
        let id = if coded { 2 } else { w.add_mask(mask(bits))? };
        w.add_regions(
            &[1],
            &RegionItem {
                reference_size: (32, 16),
                regions: vec![
                    Point((7, 5)),
                    Rectangle {
                        origin: (-2, 3),
                        size: (10, 7),
                    },
                    Ellipse {
                        center: (5, 9),
                        radii: (4, 2),
                    },
                    Polygon(vec![(3, 6), (10, 1), (-4, 9)]),
                    InlineMask {
                        origin: (2, 1),
                        size: (5, 3),
                        data: vec![0x83, 0x62],
                    },
                    ReferencedMask {
                        origin: (-1, 4),
                        size: (0, 0),
                        item_id: id,
                    },
                    heif_core::Region::inline_mask((6, 2), (11, 4), &mask(8))?,
                    Polyline(vec![(2, 7), (8, 6)]),
                ],
            },
        )?;
        w.add_regions(
            &[1],
            &RegionItem {
                reference_size: (64, 64),
                regions: vec![Point((-40000, 70000))],
            },
        )?;
        std::fs::write(path, w.write()?)?;
        return Ok(());
    }
    let data = std::fs::read(path)?;
    let idx = ImageIndex::parse(&data)?;
    assert_eq!(
        idx.top_level_images().map(|i| i.id).collect::<Vec<_>>(),
        [1]
    );
    let mut out = std::io::stdout().lock();
    let p = codec::decode_item_planar(&data, 1)?;
    writeln!(out, "{} {}", p.width, p.height)?;
    out.write_all(&p.bytes[..(p.width * p.height) as usize])?;
    for id in idx.region_item_ids(1) {
        let a = idx.region_item(id)?;
        let (w, h) = a.reference_size;
        writeln!(out, "{id} {w} {h} {}", a.regions.len())?;
        let t = if args[6] == "legacy" {
            idx.libheif_region_transform(1, a.reference_size)?
        } else {
            idx.region_transform(1, a.reference_size)?
        };
        for r in &a.regions {
            match r {
                Point((x, y)) => {
                    let (u, v) = t.point((*x, *y));
                    writeln!(out, "0 {x} {y} {u} {v}")?;
                }
                Rectangle { origin: p, size: s }
                | Ellipse {
                    center: p,
                    radii: s,
                } => {
                    let k = if matches!(r, Rectangle { .. }) { 1 } else { 2 };
                    let (u, v) = t.point(*p);
                    let (a, b) = t.extent(*s);
                    writeln!(out, "{k} {} {} {} {} {u} {v} {a} {b}", p.0, p.1, s.0, s.1)?;
                }
                Polygon(pts) | Polyline(pts) => {
                    write!(
                        out,
                        "{} {}",
                        if matches!(r, Polygon(_)) { 3 } else { 6 },
                        pts.len()
                    )?;
                    for &(x, y) in pts {
                        let (u, v) = t.point((x, y));
                        write!(out, " {x} {y} {u} {v}")?;
                    }
                    writeln!(out)?;
                }
                InlineMask {
                    origin: (x, y),
                    size: (w, h),
                    ..
                }
                | ReferencedMask {
                    origin: (x, y),
                    size: (w, h),
                    ..
                } => {
                    match r {
                        InlineMask { data, .. } => {
                            writeln!(out, "5 {x} {y} {w} {h} {}", data.len())?;
                            out.write_all(data)?;
                        }
                        ReferencedMask { item_id, .. } => {
                            writeln!(out, "4 {x} {y} {w} {h} {item_id}")?
                        }
                        _ => unreachable!(),
                    }
                    let mask = codec::decode_region_mask(&data, r)?;
                    writeln!(out, "{} {} {}", mask.width, mask.height, mask.bits)?;
                    out.write_all(&mask.bytes)?;
                }
            }
        }
    }
    Ok(())
}
