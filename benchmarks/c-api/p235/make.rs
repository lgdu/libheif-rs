// SPDX-License-Identifier: LGPL-3.0-or-later
//! Deterministic planes, elementary streams and a short two-sample animation.
use heif_core::{ImageIndex, SequencePlays};
use heif_pixels::{ENCODE_COLOR, EncodeMode, Format, PlanarImage, PlanarInfo};
use std::fs;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn image(width: u32, height: u32, format: Format, seed: u16) -> PlanarImage {
    let bytes = PlanarInfo::required_bytes(width, height, format).unwrap();
    let mut pixels = Vec::with_capacity(bytes);
    let scale = 1u32 << format.bit_depth();
    let step = format.bytes_per_sample();
    for i in 0..bytes / step {
        let a = i as u32;
        let sample = ((a % width) * 13 + (a / width) * 37 + u32::from(seed) * 29 + a / 19) % scale;
        pixels.extend_from_slice(&(sample as u16).to_le_bytes()[..step]);
    }
    PlanarImage {
        width,
        height,
        format,
        bytes: pixels,
        source_color: ENCODE_COLOR,
    }
}

fn make() -> Result<()> {
    use Format::*;
    for (name, format, w, h) in [
        ("g8", I400, 64, 64),
        ("g8b", I400, 64, 64),
        ("g10", I400p10, 64, 64),
        ("g12", I400p12, 64, 64),
        ("420", I420, 64, 64),
        ("420b", I420, 64, 64),
        ("420h", I420p10, 64, 64),
        ("422", I422, 64, 64),
        ("444h", I444p10, 64, 64),
        ("g128", I400, 128, 128),
        ("g256", I400, 256, 256),
    ] {
        let raster = image(w, h, format, if name.ends_with('b') { 6 } else { 1 });
        fs::write(format!("{name}.yuv"), &raster.bytes)?;
        for codec in ["heic", "avif"] {
            let data = if codec == "heic" {
                heif_heic::encode_planar(&raster, EncodeMode::Lossless)?
            } else {
                heif_avif::encode_planar(&raster, EncodeMode::Lossless)?
            };
            let prefix = format!("{name}.{codec}");
            let index = ImageIndex::parse(&data)?;
            let item = index.resolve(index.primary_id())?;
            assert_eq!((item.width, item.height), (w, h));
            fs::write(
                format!("{prefix}.config"),
                item.hevc_config.or(item.av1_config).unwrap(),
            )?;
            fs::write(format!("{prefix}.packet"), &item.data)?;
            fs::write(prefix, data)?;
        }
    }
    macro_rules! short {
        ($codec:ident,$extension:literal) => {{
            let mut encoder = $codec::SequenceEncoder::new($codec::SequenceEncodingOptions {
                color: EncodeMode::Lossless,
                alpha: EncodeMode::Lossless,
                timescale: 1000,
                threads: 1,
                keyframe_interval: 1,
                plays: SequencePlays::Finite(1),
            })?;
            for (seed, time) in [(2, 47), (3, 71)] {
                encoder.push_frame(&image(64, 64, I420, seed), None, time)?;
            }
            let original = encoder.finish()?;
            let movie = heif_core::SequenceMovie::parse(&original)?;
            fs::write(concat!("fragments.", $extension), movie.to_fragmented(1)?)?;
            fs::write(concat!("short.", $extension), original)?;
        }};
    }
    let model = calibration();
    fs::write("nonlinear.sei", model.to_aux_subtype()?)?;
    short!(heif_heic, "heic");
    short!(heif_avif, "avif");
    pool_inputs()
}

fn calibration() -> heif_core::DepthRepresentation {
    heif_core::DepthRepresentation {
        kind: heif_core::DepthType::NonuniformDisparity,
        z_near: Some(0.25),
        z_far: Some(64.0),
        d_min: Some(-2.0),
        d_max: Some(30.0),
        disparity_reference_view: Some(7),
        nonlinear_model: vec![1, 3, 7],
    }
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => make(),
        Some("volume") => volume(),
        Some("unlinked") => {
            let data = fs::read("base.bin")?;
            let index = ImageIndex::parse(&data)?;
            assert!(index.region_item(3).is_err());
            assert!(index.region_item_for_libheif(3)?.regions.len() >= 2);
            Ok(())
        }
        Some("strict") => {
            let data = fs::read("hidden.bin")?;
            assert!(ImageIndex::parse(&data).is_err());
            let dir = ImageIndex::parse_for_libheif(&data)?;
            dir.resolve(dir.primary_id())?;
            assert!(dir.resolve(82).is_err());
            Ok(())
        }
        Some("edit") => {
            let data = fs::read("base.bin")?;
            let w = heif_core::RegionWriter::new(&data)?;
            let file = w.write_with_property(1, *b"pasp", &[0, 0, 0, 4, 0, 0, 0, 3], false)?;
            fs::write("edited.bin", file)?;
            Ok(())
        }
        Some("depth") => {
            let data = fs::read("base.bin")?;
            let dir = ImageIndex::parse(&data)?;
            for id in [2, 3] {
                assert_eq!(dir.depth_image_id(id)?, Some(5));
                assert_eq!(dir.depth_representation(id)?, Some(calibration()));
            }
            Ok(())
        }
        Some("repack" | "shared" | "display" | "movie" | "masters" | "pyramid") => {
            edit(&std::env::args().nth(1).unwrap())
        }
        _ => Err("unexpected test".into()),
    }
}

#[derive(Default)]
struct Segments {
    bytes: Vec<u8>,
    calls: usize,
    fail: bool,
}
impl std::io::Write for Segments {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.calls += 1;
        if self.calls == 2 {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        if self.fail && self.calls == 4 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        let n = data.len().min(7);
        self.bytes.extend(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn edit(op: &str) -> Result<()> {
    let data = fs::read("base.bin")?;
    let mut w = heif_core::RegionWriter::new(&data)?;
    let mut output = Vec::new();
    match op {
        "repack" => {}
        "shared" => {
            w.set_primary_image(3)?;
            assert!(w.set_primary_image(2).is_err());
            for invalid in [
                vec![(2, 3)],
                vec![(2, 0)],
                vec![(2, 65536)],
                vec![(2, 9)],
                vec![(2, 11), (2, 22)],
                vec![(4, 77)],
            ] {
                assert!(w.write_with_item_ids(&invalid).is_err());
            }
            output = w.write_with_item_ids(&[(1, 3), (2, 112), (3, 1)])?;
        }
        "pyramid" => output = w.write_with_item_ids(&[(1, 6), (6, 1), (3, 126)])?,
        "masters" => {
            w.set_primary_image(3)?;
            assert!(w.set_primary_image(1).is_err());
            let index = ImageIndex::parse(&data)?;
            let brand = if &index.item(3).unwrap().kind == b"av01" {
                *b"avif"
            } else {
                *b"heic"
            };
            w.set_file_type(heif_core::FileType::new(brand, 0, &[*b"mif1", brand])?)?;
            w.add_compatible_brand(*b"mif1")?;
        }
        "display" => {
            let dir = ImageIndex::parse(&data)?;
            let mut mdcv = dir.associated_properties(1)?[3].payload.to_vec();
            mdcv[16..20].copy_from_slice(&7_000_000u32.to_be_bytes());
            w.edit_display_property(1, 4, Some(&mdcv))?;
            w.edit_display_property(1, 5, None)?;
            w.edit_display_property(1, 6, None)?;
            assert!(w.edit_display_property(1, 0, None).is_err());
            assert!(w.edit_display_property(1, 1, None).is_err());
            assert!(w.edit_display_property(1, 4, Some(&mdcv[..16])).is_err());
            assert!(w.edit_display_property(1, 6, Some(&[1; 8])).is_err());
            assert!(w.edit_display_property(3, 4, None).is_err());
        }
        "movie" => {
            assert!(w.write_with_item_ids(&[(1, 2)]).is_err());
            for brand in [*b"q235", *b"q235", *b"s235"] {
                w.add_compatible_brand(brand)?;
            }
            let mut broken = Segments {
                fail: true,
                ..Default::default()
            };
            assert_eq!(
                w.write_to(&mut broken).unwrap_err().kind(),
                std::io::ErrorKind::BrokenPipe
            );
            assert_eq!(broken.bytes.len(), 14);
            let mut sink = Segments::default();
            w.write_to(&mut sink)?;
            w.write_to(fs::File::create("direct.bin")?)?;
            assert!(sink.calls > 20);
            assert_eq!(fs::read("direct.bin")?, sink.bytes);
            assert_eq!(sink.bytes, w.write()?);
            let movie = heif_core::SequenceMovie::parse(&data)?;
            let copy = heif_core::SequenceMovie::parse(&sink.bytes)?;
            for t in movie.tracks() {
                let a = movie.samples(t.id)?;
                let b = copy.samples(t.id)?;
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b.iter()) {
                    assert_eq!(a.bytes, b.bytes);
                }
            }
            output = sink.bytes;
        }
        _ => unreachable!(),
    }
    if output.is_empty() {
        output = w.write()?;
    }
    fs::write("edited.bin", output)?;
    Ok(())
}

fn volume() -> Result<()> {
    let bytes = fs::read("base.bin")?;
    let index = ImageIndex::parse(&bytes)?;
    let layout = index.tiled_layout(1)?;
    let dims = &layout.extra_dimensions;
    let first = index.tiled_item(1, 0, 0)?;
    let zeros = vec![0; dims.len()];
    assert_eq!(first.data, index.tiled_item_at(1, 0, 0, &zeros)?.data);
    let axes = dims.iter().map(|v| v - 1).collect::<Vec<_>>();
    let last = index.tiled_item_at(1, 1, 1, &axes)?;
    assert_ne!(first.data, last.data);
    let n = layout.tile_count()?;
    assert_eq!(n, 4 * dims.iter().product::<u32>());
    for k in 0..n {
        let mut coordinate = k / 4;
        let coords = dims
            .iter()
            .map(|&v| {
                let c = coordinate % v;
                coordinate /= v;
                c
            })
            .collect::<Vec<_>>();
        let selected = index.tiled_item_at(1, k % 2, (k / 2) % 2, &coords)?;
        let expected = if k == n - 1 || k % 7 == 2 {
            &last.data
        } else {
            &first.data
        };
        assert_eq!(selected.data, *expected);
    }
    assert!(
        index
            .tiled_item_at(1, 0, 0, &vec![0; dims.len() + 1])
            .is_err()
    );
    if !dims.is_empty() {
        assert!(index.tiled_item_at(1, 0, 0, &[]).is_err());
        assert!(index.tiled_item_at(1, 0, 0, dims).is_err());
    }
    let mut edit = heif_core::RegionWriter::new(&bytes)?;
    edit.replace_tile(1, &[(0, 0)], &last)?;
    let out = edit.write()?;
    let changed = ImageIndex::parse(&out)?;
    assert_eq!(changed.tiled_item(1, 0, 0)?.data, last.data);
    for k in 1..n {
        let mut coordinate = k / 4;
        let coords = dims
            .iter()
            .map(|&v| {
                let c = coordinate % v;
                coordinate /= v;
                c
            })
            .collect::<Vec<_>>();
        assert_eq!(
            changed.tiled_item_at(1, k % 2, (k / 2) % 2, &coords)?.data,
            index.tiled_item_at(1, k % 2, (k / 2) % 2, &coords)?.data
        );
    }
    fs::write("edited.bin", out)?;
    Ok(())
}

// Three independent runs for each lane. The two descriptions can use the
// same codec throughout, or flip between HEVC and AV1 in opposite phases.
fn pool_inputs() -> Result<()> {
    use heif_core::{SequenceConfig, SequenceDescriptions, SequenceWriter};
    let colors = [fs::read("420.heic.config")?, fs::read("420.avif.config")?];
    let alpha = [fs::read("g8.heic.config")?, fs::read("g8.avif.config")?];
    for (name, c, a) in [
        ("h", [1; 6], [1; 6]),
        ("a", [2; 6], [2; 6]),
        ("ha", [1; 6], [2; 6]),
        ("ah", [2; 6], [1; 6]),
        ("flip", [1, 1, 2, 2, 1, 1], [2, 2, 1, 1, 2, 2]),
        ("swap", [2, 2, 1, 1, 2, 2], [1, 1, 2, 2, 1, 1]),
    ] {
        let mut mux =
            SequenceWriter::with_optional_color(64, 64, 1000, SequencePlays::Finite(1), None)?;
        for i in 0..6 {
            let suffix = if i % 2 == 0 { "" } else { "b" };
            let codec = |v: u32| if v == 1 { "heic" } else { "avif" };
            let pixels = fs::read(format!("420{suffix}.{}.packet", codec(c[i])))?;
            let mask = fs::read(format!("g8{suffix}.{}.packet", codec(a[i])))?;
            mux.push_sample(&pixels, 37 + i as u32, true)?;
            mux.push_alpha(&mask, true)?;
        }
        let cc = [
            SequenceConfig::Heic(&colors[0]),
            SequenceConfig::Avif(&colors[1]),
        ];
        let ac = [
            SequenceConfig::Heic(&alpha[0]),
            SequenceConfig::Avif(&alpha[1]),
        ];
        let single = |idx: &[u32]| idx.iter().all(|&i| i == idx[0]);
        let main = if single(&c) {
            SequenceDescriptions::single(&cc[c[0] as usize - 1])
        } else {
            SequenceDescriptions {
                configs: &cc,
                indices: &c,
            }
        };
        let aux = if single(&a) {
            SequenceDescriptions::single(&ac[a[0] as usize - 1])
        } else {
            SequenceDescriptions {
                configs: &ac,
                indices: &a,
            }
        };
        let file = mux.finish_with_descriptions(main, Some(aux), None)?;
        fs::write(format!("pool-{name}.heif"), file)?;
    }
    Ok(())
}
