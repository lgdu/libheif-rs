// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by both codec integration tests. Only this separate C process links
// libheif. The Rust decoder receives the exact bytes that libheif reopened.
#[cfg(feature = "encode")]
use heif_core::ImageCollection;
use heif_core::ImageIndex;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Reference(PathBuf);

impl Drop for Reference {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Reference {
    fn build(suite: &str) -> Self {
        Self::build_for(suite, 129, 97)
    }

    fn build_for(suite: &str, width: u32, height: u32) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let directory = root.join("target/libheif-bench");
        let program = directory.join(format!(
            "multi-image-{CONTAINER}-{suite}-{}",
            std::process::id()
        ));
        let status = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .current_dir(&directory)
            .args(["-std=c11", "-Wall", "-Wextra", "-Iinstall/include"])
            .arg(format!("-DRGBA_WIDTH={width}"))
            .arg(format!("-DRGBA_HEIGHT={height}"))
            .arg(root.join("tools/compatibility/multi_image.c"))
            .args([
                "-Linstall/lib",
                "-Wl,-rpath,$ORIGIN/install/lib",
                "-lheif",
                "-o",
            ])
            .arg(&program)
            .status()
            .expect("run benchmarks/libheif/build.sh first");
        assert!(status.success(), "failed to compile the libheif reference");
        Self(program)
    }

    fn run(&self, mode: &str, input: &[u8]) -> Vec<u8> {
        let result = Command::new(&self.0)
            .args([CONTAINER, mode])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = result.expect("run the libheif reference");
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> &'a [u8] {
    let (bytes, remaining) = input.split_at(size);
    *input = remaining;
    bytes
}

fn number(input: &mut &[u8]) -> u32 {
    u32::from_be_bytes(take(input, 4).try_into().unwrap())
}

fn compare(input: &mut &[u8], file: &[u8], id: u32, primary: bool, format: codec::Format) {
    assert_eq!(number(input), id);
    let (w, h) = (number(input), number(input));
    let expected = take(input, (w * h * 3) as usize);
    let image = codec::decode_item(file, id).unwrap();
    assert_eq!((image.width, image.height), (w, h));
    assert!(
        image.rgb == expected,
        "RGB8 differs for {CONTAINER} item {id}"
    );
    let size = codec::PlanarInfo::required_bytes(w, h, format).unwrap();
    let planes = take(input, size);
    let native = codec::decode_item_planar(file, id).unwrap();
    assert_eq!((native.width, native.height), (w, h));
    assert_eq!(native.format, format);
    assert_eq!(native.source_color, image.source_color);
    assert!(
        native.bytes == planes,
        "{format:?} differs for {CONTAINER} item {id}"
    );
    if primary {
        let image = codec::decode(file).unwrap();
        assert_eq!((image.width, image.height), (w, h));
        assert!(
            image.rgb == expected,
            "RGB8 differs for the default primary"
        );
        let native = codec::decode_planar(file).unwrap();
        assert!(
            native.bytes == planes,
            "{format:?} differs for the default primary"
        );
    }
}

#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn static_image_ids_primary_and_thumbnail_match_libheif() {
    let reference = Reference::build("collection");
    let data = reference.run("collection", &[]);
    let input = &mut data.as_slice();
    let length = number(input) as usize;
    let file = take(input, length);
    let primary = number(input);
    let records = *input;
    let index = ImageIndex::parse(file).unwrap();
    assert_eq!(index.primary_id(), primary);
    assert_eq!(index.primary().unwrap().id, primary);
    let top: Vec<_> = index.top_level_images().map(|item| item.id).collect();
    assert_eq!(top.len(), 2);
    assert_eq!(top[1], primary);
    assert_eq!(index.images().count(), 3);
    for &id in &top {
        compare(input, file, id, id == primary, codec::Format::I420);
        let thumbnails: Vec<_> = index.thumbnails(id).collect();
        assert_eq!(thumbnails.len(), number(input) as usize);
        for thumb in thumbnails {
            let item = index.item(thumb).unwrap();
            assert!(item.is_thumbnail && !item.is_top_level());
            compare(input, file, thumb, false, codec::Format::I420);
        }
    }
    assert!(input.is_empty(), "unverified libheif bytes");
    assert!(codec::decode_item(file, u32::MAX).is_err());

    // The pinned encoder writes a version-0 pitm for these small IDs.
    let switched = index.file_with_primary(top[0]).unwrap();
    let pitm = file.windows(4).position(|b| b == b"pitm").unwrap();
    assert_eq!(file[pitm + 4], 0);
    let mut expected = file.to_vec();
    expected[pitm + 8..pitm + 10].copy_from_slice(&u16::try_from(top[0]).unwrap().to_be_bytes());
    assert!(switched == expected, "only the primary ID should change");
    assert_eq!(ImageIndex::parse(&switched).unwrap().primary_id(), top[0]);
    // Rebuilding the canonical collection normalizes ftyp to the selected
    // primary while keeping the pixels and thumbnail relationships intact.
    let normalized = heif_core::ImageCollection::from_file(&switched)
        .unwrap()
        .write()
        .unwrap();
    let check = reference.run("switched", &normalized);
    let mut cursor = check.as_slice();
    let size = number(&mut cursor) as usize;
    assert!(take(&mut cursor, size) == normalized);
    assert_eq!(number(&mut cursor), top[0]);
    assert!(cursor == records);
    let reopened = reference.run("switched", &switched);
    let input = &mut reopened.as_slice();
    assert_eq!(number(input) as usize, switched.len());
    assert!(take(input, switched.len()) == switched);
    assert_eq!(number(input), top[0]);
    assert!(*input == records, "IDs, thumbnails or pixels changed");
    compare(input, &switched, top[0], true, codec::Format::I420);
}

struct Rgba<'a> {
    file: &'a [u8],
    width: u32,
    height: u32,
    decoded: &'a [u8],
    source: &'a [u8],
}

fn rgba(data: &[u8], premultiplied: bool) -> Rgba<'_> {
    let input = &mut &data[..];
    let length = number(input) as usize;
    let file = take(input, length);
    let (width, height, flag) = (number(input), number(input), number(input));
    assert_eq!(flag, u32::from(premultiplied));
    let decoded = take(input, (width * height * 4) as usize);
    let image = codec::decode_rgba(file).unwrap();
    assert_eq!((image.width, image.height), (width, height));
    assert_eq!(image.premultiplied, premultiplied);
    assert!(
        image.rgba == decoded,
        "RGBA decoders disagree for {CONTAINER}"
    );
    Rgba {
        file,
        width,
        height,
        decoded,
        source: input,
    }
}

#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn rgba_and_premultiplication_match_libheif() {
    let reference = Reference::build("rgba-decode");
    for mode in ["straight", "premultiplied"] {
        let data = reference.run(mode, &[]);
        let image = rgba(&data, mode == "premultiplied");
        assert_eq!((image.width, image.height), (129, 97));
        assert_eq!(image.source.len(), image.decoded.len());
        assert!(
            ImageIndex::parse(image.file)
                .unwrap()
                .primary()
                .unwrap()
                .has_auxiliary
        );
        for pixels in [image.source, image.decoded] {
            assert!(pixels.chunks_exact(4).any(|p| p[3] == 0));
            assert!(pixels.chunks_exact(4).any(|p| p[3] == 255));
            assert!(pixels.chunks_exact(4).any(|p| (1..255).contains(&p[3])));
        }
    }
}

#[cfg(feature = "encode")]
#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn rgba_encoding_matches_libheif() {
    // Include tiny fully transparent images, coding-unit boundaries and
    // odd dimensions with both partially transparent and opaque pixels.
    for (width, height) in [
        (1, 1),
        (5, 3),
        (31, 64),
        (64, 64),
        (65, 67),
        (127, 65),
        (128, 96),
        (129, 97),
        (254, 159),
        (321, 241),
    ] {
        check_rgba_size(width, height);
    }
}

#[cfg(feature = "encode")]
fn check_rgba_size(width: u32, height: u32) {
    use codec::EncodeMode::{Lossless, Lossy};

    let reference = Reference::build_for("rgba-encode", width, height);
    for mode in [Lossy(80), Lossless] {
        for name in ["straight", "premultiplied"] {
            let premultiplied = name == "premultiplied";
            let suffix = if mode == Lossless { "-lossless" } else { "" };
            let data = reference.run(&format!("{name}{suffix}"), &[]);
            let original = rgba(&data, premultiplied);
            assert_eq!((original.width, original.height), (width, height));
            assert_eq!(original.source.len(), original.decoded.len());
            let encoded = codec::encode_rgba(
                original.source,
                original.width,
                original.height,
                mode,
                premultiplied,
            )
            .unwrap();
            // Reopen each file in both decoders, including the auxiliary image.
            let data = reference.run(&format!("read-{name}"), &encoded);
            let actual = rgba(&data, premultiplied);
            assert!(actual.source.is_empty() && actual.file == encoded);
            assert_eq!(
                (actual.width, actual.height),
                (original.width, original.height)
            );
            let mut rgb = 0;
            let mut alpha = 0;
            for (a, b) in original
                .decoded
                .chunks_exact(4)
                .zip(actual.decoded.chunks_exact(4))
            {
                rgb += usize::from(a[..3] != b[..3]);
                alpha += usize::from(a[3] != b[3]);
            }
            eprintln!(
                "{CONTAINER} {width}x{height} {name} {mode:?}: libheif {} B, Rust {} B, differing pixels RGB {rgb}, alpha {alpha}",
                original.file.len(),
                encoded.len()
            );
            assert_eq!((rgb, alpha), (0, 0));
            if mode == Lossless {
                assert!(actual.decoded == original.source, "lossless RGBA changed");
            }
            assert_eq!(encoded.len(), original.file.len());
            assert!(encoded == original.file, "RGBA files differ");
            reopen(original.file);
        }
    }
}

#[cfg(feature = "encode")]
fn pattern(w: u32, h: u32, seed: u32) -> codec::Image {
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[
                (x + 91 * seed) as u8,
                (2 * y + 31 * seed) as u8,
                ((x / 8 + y / 8 + seed) % 2 * 255) as u8,
            ]);
        }
    }
    codec::Image {
        width: w,
        height: h,
        rgb,
        source_color: heif_pixels::ENCODE_COLOR,
    }
}

#[cfg(feature = "encode")]
#[test]
fn lossless_thumbnail_and_pair_preserve_source_pixels() {
    use codec::{EncodeMode::Lossless, encode_with_thumbnail};
    let image = pattern(131, 99, 0);
    let single = encode_with_thumbnail(&image, Lossless, 131).unwrap();
    assert!(
        ImageIndex::parse(&single)
            .unwrap()
            .thumbnails(1)
            .next()
            .is_none()
    );
    let thumb = encode_with_thumbnail(&image, Lossless, 71).unwrap();
    assert_eq!(codec::decode(&thumb).unwrap().rgb, image.rgb);
    assert_eq!(
        codec::decode_item(&thumb, 2).unwrap().rgb,
        image.thumbnail(71).unwrap().unwrap().rgb
    );
    let second = pattern(67, 49, 1);
    let other = codec::encode_lossless(&second.rgb, 67, 49).unwrap();
    let pair = heif_core::mux_collection(&single, &other, 2).unwrap();
    assert_eq!(codec::decode(&pair).unwrap().rgb, second.rgb);
    assert_eq!(codec::decode_item(&pair, 1).unwrap().rgb, image.rgb);
}

#[cfg(feature = "encode")]
#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn write_collection_and_thumbnail_match_libheif() {
    let reference = Reference::build("pair");
    let first = pattern(192, 144, 0);
    let second = pattern(129, 97, 1);
    let single =
        |image: &codec::Image| codec::encode(&image.rgb, image.width, image.height, 80).unwrap();
    let pair = heif_core::mux_collection(&single(&first), &single(&second), 2).unwrap();
    let thumb = codec::encode_with_thumbnail(&first, codec::EncodeMode::Lossy(80), 97).unwrap();
    check_collection(&reference, "pair", &pair, codec::Format::I420, 2, 2);
    check_collection(&reference, "thumb", &thumb, codec::Format::I420, 1, 1);
}

#[cfg(feature = "encode")]
fn reopen(file: &[u8]) -> ImageCollection<'_> {
    let graph = ImageCollection::from_file(file).unwrap();
    assert!(
        graph.write().unwrap() == file,
        "collection changed on rewrite"
    );
    graph
}

#[cfg(feature = "encode")]
fn encoded_patterns(format: codec::Format, count: usize) -> Vec<Vec<u8>> {
    let sizes = [(192, 144), (129, 97), (64, 64), (82, 74), (129, 97)];
    sizes[..count]
        .iter()
        .enumerate()
        .map(|(seed, &(w, h))| {
            let image = pattern(w, h, seed as u32);
            if format == codec::Format::I444 {
                codec::encode_lossless(&image.rgb, w, h).unwrap()
            } else {
                codec::encode(&image.rgb, w, h, 80).unwrap()
            }
        })
        .collect()
}

#[cfg(feature = "encode")]
#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn write_multiple_images_matches_libheif() {
    use codec::Format::{I420, I444};
    let reference = Reference::build("images");
    for (format, suffix) in [(I420, ""), (I444, "-lossless")] {
        let singles = encoded_patterns(format, 5);
        let files: Vec<_> = singles.iter().map(Vec::as_slice).collect();
        for (name, count, primary) in [("three", 3, 2), ("five", 5, 4)] {
            let file = heif_core::mux_images(&files[..count], primary).unwrap();
            check_collection(
                &reference,
                &format!("{name}{suffix}"),
                &file,
                format,
                count as u32,
                primary,
            );
        }
    }
}

#[cfg(feature = "encode")]
#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn assign_detach_and_rebind_thumbnails_match_libheif() {
    use codec::Format::{I420, I444};
    let reference = Reference::build("thumbnails");
    for (format, suffix) in [(I420, ""), (I444, "-lossless")] {
        let singles = encoded_patterns(format, 4);
        let files: Vec<_> = singles.iter().map(Vec::as_slice).collect();
        let mut graph = ImageCollection::new(&files, 2).unwrap();
        graph.set_thumbnail(3, 2).unwrap();
        graph.set_thumbnail(4, 2).unwrap();
        let pair = graph.write().unwrap();
        check_collection(
            &reference,
            &format!("two-thumbs{suffix}"),
            &pair,
            format,
            2,
            2,
        );

        // ID 3 becomes visible again; ID 4 is moved to the new primary.
        let mut graph = reopen(&pair);
        graph.detach(3).unwrap();
        graph.set_thumbnail(4, 1).unwrap();
        graph.set_primary(1).unwrap();
        let rebound = graph.write().unwrap();
        check_collection(
            &reference,
            &format!("rebound{suffix}"),
            &rebound,
            format,
            3,
            1,
        );
        reopen(&rebound);
    }
}

#[cfg(feature = "encode")]
#[test]
#[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
fn libheif_reopens_a_thousand_images_with_primary_999() {
    let reference = Reference::build("inventory");
    let color = [17u8, 137, 245].repeat(64 * 64);
    let single = codec::encode_lossless(&color, 64, 64).unwrap();
    let file = heif_core::mux_images(&[single.as_slice(); 1000], 999).unwrap();
    assert!(file.len() < 1 << 20);
    let index = ImageIndex::parse(&file).unwrap();
    assert_eq!(index.primary_id(), 999);
    assert!(index.top_level_images().map(|i| i.id).eq(1..=1000));
    let data = reference.run("read-inventory", &file);
    let input = &mut data.as_slice();
    assert_eq!(number(input) as usize, file.len());
    assert!(take(input, file.len()) == file);
    assert_eq!(number(input), 999);
    compare(input, &file, 999, true, codec::Format::I444);
    assert!(input.is_empty());
    assert!(codec::decode_item(&file, 999).unwrap().rgb == color);
}

#[cfg(feature = "encode")]
fn check_collection(
    reference: &Reference,
    name: &str,
    file: &[u8],
    format: codec::Format,
    count: u32,
    primary: u32,
) {
    // libheif independently encodes the sources and then reopens both files.
    let original = reference.run(name, &[]);
    let actual = reference.run(&format!("read-{name}"), file);
    let mut original = original.as_slice();
    let mut actual = actual.as_slice();
    let expected_len = number(&mut original) as usize;
    let expected = take(&mut original, expected_len);
    assert_eq!(number(&mut actual) as usize, file.len());
    assert!(take(&mut actual, file.len()) == file);
    assert!(
        original == actual,
        "{CONTAINER} {name} pixel, ID or thumbnail difference"
    );
    let index = ImageIndex::parse(file).unwrap();
    assert_eq!(number(&mut actual), primary);
    assert_eq!(index.primary_id(), primary);
    assert!(index.top_level_images().map(|i| i.id).eq(1..=count));
    for id in 1..=count {
        compare(&mut actual, file, id, id == primary, format);
        assert_eq!(index.thumbnails(id).count(), number(&mut actual) as usize);
        for child in index.thumbnails(id) {
            compare(&mut actual, file, child, false, format);
        }
    }
    assert!(actual.is_empty());
    assert_eq!(file.len(), expected_len, "{CONTAINER} {name} file size");
    if file != expected {
        let byte = file.iter().zip(expected).position(|(a, b)| a != b).unwrap();
        panic!("{CONTAINER} {name} files differ at byte {byte}");
    }
}

#[cfg(feature = "encode")]
mod linked {
    use super::*;
    use codec::{EncodeMode::Lossless, Format, PlanarImage, WideFormat};

    const W: u32 = 129;
    const H: u32 = 97;
    const THUMB: u32 = 3;
    // Depth deliberately precedes alpha. Taking the first auxiliary as the
    // opacity channel would select both the wrong size and the wrong depth.
    const LAYER: u32 = 4;
    const ALPHA: u32 = 5;

    #[derive(Clone, Copy)]
    enum Layer {
        Depth(u32),
        Custom(u32),
    }
    use Layer::{Custom, Depth};

    impl Layer {
        fn urn(self) -> &'static [u8] {
            match (CONTAINER, self) {
                ("avif", Depth(_)) => b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth",
                ("heic", Depth(_)) => b"urn:mpeg:hevc:2015:auxid:2",
                ("avif", Custom(_)) => b"urn:example:custom:channel:auxiliary:sample",
                ("heic", Custom(_)) => b"urn:example:custom:channel",
                _ => unreachable!(),
            }
        }
    }

    fn opacity(i: u32) -> u8 {
        (i * 37) as u8
    }

    fn plane(id: u32) -> PlanarImage {
        let (width, height, format, bytes) = match id {
            ALPHA => (W, H, Format::I400, (0..W * H).map(opacity).collect()),
            LAYER => (
                65,
                67,
                Format::I400p10,
                (0..65 * 67)
                    .flat_map(|i| (((i * 41) & 1023) as u16).to_le_bytes())
                    .collect(),
            ),
            _ => unreachable!(),
        };
        PlanarImage {
            width,
            height,
            format,
            source_color: heif_pixels::ENCODE_COLOR,
            bytes,
        }
    }

    fn color(id: u32) -> codec::Image {
        let mut image = pattern(W, H, id);
        if id == 2 {
            for (pixel, alpha) in image.rgb.chunks_exact_mut(3).zip((0..W * H).map(opacity)) {
                for c in pixel {
                    *c = ((u16::from(*c) * u16::from(alpha) + 127) / 255) as u8;
                }
            }
        }
        image
    }

    #[test]
    #[ignore = "requires benchmarks/libheif/build.sh and a C compiler"]
    fn alpha_depth_and_thumbnail_links_match_libheif() {
        let reference = Reference::build("auxiliaries");
        let singles = [
            codec::encode_lossless(&color(1).rgb, W, H).unwrap(),
            codec::encode_lossless(&color(2).rgb, W, H).unwrap(),
            codec::encode_lossless(&pattern(64, 64, THUMB).rgb, 64, 64).unwrap(),
            codec::encode_planar(&plane(LAYER), Lossless).unwrap(),
            codec::encode_planar(&plane(ALPHA), Lossless).unwrap(),
        ];
        let files = singles.each_ref().map(Vec::as_slice);
        let mut graph = ImageCollection::new(&files, 1).unwrap();
        graph.set_thumbnail(THUMB, 2).unwrap();
        graph.set_alpha(ALPHA, 2, true).unwrap();
        graph.set_depth(LAYER, 2).unwrap();
        let original = graph.write().unwrap();
        check_links(&reference, &original, 2, Depth(2));

        // A same-length URN replacement leaves all box sizes and offsets
        // intact. Exercise read-only handling of a custom auxiliary type.
        let mut custom = original.clone();
        let urn = Depth(2).urn();
        let pos = custom.windows(urn.len()).position(|s| s == urn).unwrap();
        custom[pos..pos + urn.len()].copy_from_slice(Custom(2).urn());
        check_links(&reference, &custom, 2, Custom(2));
        assert!(ImageCollection::from_file(&custom).is_err());

        // Reattach opacity as straight alpha on the primary. Depth alone
        // must not make the second image transparent or premultiplied.
        let mut graph = reopen(&original);
        graph.detach(ALPHA).unwrap();
        graph.set_alpha(ALPHA, 1, false).unwrap();
        let split = graph.write().unwrap();
        check_links(&reference, &split, 1, Depth(2));
        let mut graph = reopen(&split);
        graph.set_depth(LAYER, 1).unwrap();
        let joined = graph.write().unwrap();
        check_links(&reference, &joined, 1, Depth(1));
        let mut graph = reopen(&joined);
        for child in [THUMB, LAYER, ALPHA] {
            graph.detach(child).unwrap();
        }
        assert!(graph.write().unwrap() == heif_core::mux_images(&files, 1).unwrap());
    }

    fn check_links(reference: &Reference, file: &[u8], alpha_for: u32, layer: Layer) {
        let data = reference.run("read-auxiliaries", file);
        let input = &mut data.as_slice();
        assert_eq!(number(input) as usize, file.len());
        assert!(take(input, file.len()) == file);
        let index = ImageIndex::parse(file).unwrap();
        assert_eq!(number(input), 1);
        assert_eq!(index.primary_id(), 1);
        assert!(index.images().map(|i| i.id).eq(1..=5));
        assert!(index.top_level_images().map(|i| i.id).eq([1, 2]));
        for id in [1, 2] {
            let alpha = (id == alpha_for).then_some(ALPHA);
            let depth = matches!(layer, Depth(master) if master == id).then_some(LAYER);
            let custom = matches!(layer, Custom(master) if master == id).then_some(LAYER);
            assert_eq!(number(input), id);
            assert_eq!(index.alpha_image_id(id).unwrap(), alpha);
            assert_eq!(index.depth_image_id(id).unwrap(), depth);
            assert_eq!(number(input), u32::from(alpha.is_some()));
            check_rgba(input, file, id, alpha.is_some());

            let thumb = (id == 2).then_some(THUMB);
            assert!(index.thumbnails(id).eq(thumb));
            assert_eq!(number(input), u32::from(thumb.is_some()));
            if let Some(thumb) = thumb {
                compare(input, file, thumb, false, Format::I444);
            }
            assert_eq!(number(input), depth.unwrap_or(0));
            let decoded = codec::decode_depth(file, id);
            if let Some(child) = depth {
                let image = decoded.unwrap();
                let source = plane(child);
                assert_eq!((image.width, image.height), (source.width, source.height));
                assert_eq!(image.format, source.format);
                assert!(image.bytes == source.bytes);
            } else {
                assert!(decoded.is_err());
            }

            // No filter, omit alpha, omit depth, omit both.
            let all: Vec<_> = index.auxiliary_images(id).collect();
            let others = index.other_auxiliary_images(id).unwrap();
            assert!(
                all.iter()
                    .copied()
                    .eq(depth.or(custom).into_iter().chain(alpha))
            );
            assert!(others.iter().copied().eq(custom));
            assert_eq!(number(input) as usize, all.len());
            for &child in &all {
                assert_eq!(number(input), child);
                let expected: &[u8] = match (CONTAINER, child) {
                    ("avif", ALPHA) => b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
                    ("heic", ALPHA) => b"urn:mpeg:hevc:2015:auxid:1",
                    (_, LAYER) => layer.urn(),
                    _ => unreachable!(),
                };
                assert_eq!(index.auxiliary_type(child).unwrap(), expected);
                check_auxiliary(input, file, child, expected);
            }
            for omit in [alpha, depth] {
                let ids: Vec<_> = all.iter().copied().filter(|&v| Some(v) != omit).collect();
                assert_eq!(number(input) as usize, ids.len());
                for child in ids {
                    assert_eq!(number(input), child);
                }
            }
            assert_eq!(number(input) as usize, others.len());
            for child in others {
                assert_eq!(number(input), child);
            }
        }
        assert!(input.is_empty());
    }

    fn check_auxiliary(input: &mut &[u8], file: &[u8], id: u32, urn: &[u8]) {
        assert_eq!(number(input) as usize, urn.len());
        assert_eq!(take(input, urn.len()), urn);
        let source = plane(id);
        assert_eq!(
            (number(input), number(input)),
            (source.width, source.height)
        );
        assert_eq!(number(input), u32::from(source.format.bit_depth()));
        let samples = take(input, source.bytes.len());
        assert!(
            samples == source.bytes,
            "{CONTAINER} auxiliary {id} changed"
        );
        let image = codec::decode_item_planar(file, id).unwrap();
        assert_eq!((image.width, image.height), (source.width, source.height));
        assert_eq!(image.format, source.format);
        assert!(image.bytes == samples, "{CONTAINER} auxiliary {id} differs");
    }

    fn check_rgba(input: &mut &[u8], file: &[u8], id: u32, has_alpha: bool) {
        let premultiplied = has_alpha && id == 2;
        let image = codec::decode_item_rgba(file, id).unwrap();
        assert_eq!((image.width, image.height), (W, H));
        assert_eq!(image.premultiplied, premultiplied);
        assert_eq!(
            (number(input), number(input), number(input)),
            (W, H, u32::from(premultiplied))
        );
        let pixels = take(input, (W * H * 4) as usize);
        assert!(image.rgba == pixels, "{CONTAINER} master {id} RGBA differs");
        if id == 1 {
            assert!(codec::decode_rgba(file).unwrap().rgba == pixels);
        }
        for format in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
            let (wide, flag) = codec::decode_item_wide_rgba_with_precision(
                file,
                id,
                format,
                codec::AlphaPrecision::Libheif,
            )
            .unwrap();
            assert_eq!(flag, premultiplied);
            assert_eq!((wide.width, wide.height, wide.bit_depth), (W, H, 10));
            assert_eq!(wide.format, format);
            assert!(
                wide.bytes == take(input, (W * H * 8) as usize),
                "{CONTAINER} master {id} {format:?} differs"
            );
        }
        for (i, (rgba, rgb)) in pixels
            .chunks_exact(4)
            .zip(color(id).rgb.chunks_exact(3))
            .enumerate()
        {
            assert_eq!(&rgba[..3], rgb);
            assert_eq!(rgba[3], if has_alpha { opacity(i as u32) } else { 255 });
        }
        let native = codec::decode_item_planar_with_alpha(file, id);
        if has_alpha {
            let native = native.unwrap();
            assert_eq!(native.premultiplied, premultiplied);
            assert!(native.alpha == plane(ALPHA).bytes);
        } else {
            assert!(native.is_err());
        }
    }
}
