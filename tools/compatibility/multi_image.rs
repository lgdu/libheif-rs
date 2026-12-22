// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by both codec integration tests. Only this separate C process links
// libheif. The Rust decoder receives the exact bytes that libheif reopened.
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
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let directory = root.join("target/libheif-bench");
        let program = directory.join(format!(
            "multi-image-{CONTAINER}-{suite}-{}",
            std::process::id()
        ));
        let status = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .current_dir(&directory)
            .args(["-std=c11", "-Wall", "-Wextra", "-Iinstall/include"])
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

fn compare(input: &mut &[u8], file: &[u8], id: u32, primary: bool) {
    assert_eq!(number(input), id);
    let (w, h) = (number(input), number(input));
    let expected = take(input, (w * h * 3) as usize);
    let image = codec::decode_item(file, id).unwrap();
    assert_eq!((image.width, image.height), (w, h));
    assert!(
        image.rgb == expected,
        "RGB8 differs for {CONTAINER} item {id}"
    );
    let size = w * h + 2 * w.div_ceil(2) * h.div_ceil(2);
    let planes = take(input, size as usize);
    let native = codec::decode_item_planar(file, id).unwrap();
    assert_eq!((native.width, native.height), (w, h));
    assert_eq!(native.format, codec::Format::I420);
    assert_eq!(native.source_color, image.source_color);
    assert!(
        native.bytes == planes,
        "I420 differs for {CONTAINER} item {id}"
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
            "I420 differs for the default primary"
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
        compare(input, file, id, id == primary);
        let thumbnails: Vec<_> = index.thumbnails(id).collect();
        assert_eq!(thumbnails.len(), number(input) as usize);
        for thumb in thumbnails {
            let item = index.item(thumb).unwrap();
            assert!(item.is_thumbnail && !item.is_top_level());
            compare(input, file, thumb, false);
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
    let reopened = reference.run("switched", &switched);
    let input = &mut reopened.as_slice();
    assert_eq!(number(input) as usize, switched.len());
    assert!(take(input, switched.len()) == switched);
    assert_eq!(number(input), top[0]);
    assert!(*input == records, "IDs, thumbnails or pixels changed");
    compare(input, &switched, top[0], true);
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
    use codec::EncodeMode::{Lossless, Lossy};

    let reference = Reference::build("rgba-encode");
    for mode in [Lossy(80), Lossless] {
        for name in ["straight", "premultiplied"] {
            let premultiplied = name == "premultiplied";
            let suffix = if mode == Lossless { "-lossless" } else { "" };
            let data = reference.run(&format!("{name}{suffix}"), &[]);
            let original = rgba(&data, premultiplied);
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
                "{CONTAINER} {name} {mode:?}: libheif {} B, Rust {} B, differing pixels RGB {rgb}, alpha {alpha}",
                original.file.len(),
                encoded.len()
            );
            assert_eq!((rgb, alpha), (0, 0));
            if mode == Lossless {
                assert!(actual.decoded == original.source, "lossless RGBA changed");
            }
            assert_eq!(encoded.len(), original.file.len());
            assert!(encoded == original.file, "RGBA files differ");
        }
    }
}
