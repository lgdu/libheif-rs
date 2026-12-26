// SPDX-License-Identifier: LGPL-3.0-or-later
//! Supplemental build only. libheif 1.23.7 with the pinned headers leaves
//! these controls disabled unless the OpenJPH version macros are supplied.
#![cfg(feature = "openjph")]
mod support;

use heif_core::PrimaryItem;
use heif_j2k::{Format, J2kParameters};
use std::{env, fs, path::PathBuf, process::Command};

#[test]
#[ignore = "requires J2K_EXTENDED_REFERENCE with the conditional OpenJPH controls enabled"]
fn upstream_p1111_openjph_tile_parts() {
    let reference =
        PathBuf::from(env::var_os("J2K_EXTENDED_REFERENCE").expect("supplemental j2k-reference"))
            .canonicalize()
            .unwrap();
    let dir = env::temp_dir().join(format!("j2k-tile-part-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let src = support::image(Format::I444);
    fs::write(dir.join("raw"), &src.bytes).unwrap();
    // Four tiles, four resolutions per tile, three components. OpenJPH
    // promotes RLCP component splits to both and drops CPRL resolution splits.
    for (order, expected) in [("RLCP", [4, 16, 48, 48]), ("CPRL", [4, 4, 12, 12])] {
        for tlm in ["0", "1"] {
            for (parts, count) in ["none", "resolution", "component", "both"]
                .into_iter()
                .zip(expected)
            {
                let mut p = J2kParameters::openjph_with_tile_parts();
                let mut oracle = Command::new(&reference);
                oracle.current_dir(&dir).args([
                    "encode",
                    "still",
                    "ht",
                    "128",
                    "96",
                    "3",
                    "8",
                    "parameters",
                    "out.heif",
                ]);
                for (name, value) in [
                    ("lossless", "1"),
                    ("tile_size", "64,48"),
                    ("num_decompositions", "3"),
                    ("progression_order", order),
                    ("tlm_marker", tlm),
                    ("tilepart_division", parts),
                    ("codestream_comment", "oj-extra"),
                ] {
                    p.set(name, value).unwrap();
                    oracle.args([name, value]);
                }
                let output = oracle.output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let upstream = fs::read(dir.join("out.heif")).unwrap();
                let rust = p.encode_planar(&src).unwrap();
                let a = PrimaryItem::parse(&upstream).unwrap().data;
                let b = PrimaryItem::parse(&rust).unwrap().data;
                assert!(a == b, "{order} TLM={tlm} {parts}");
                let markers = support::marker_counts(&b);
                assert_eq!(markers[0x55], usize::from(tlm == "1"));
                assert_eq!(markers[0x90], count);
                assert!(b.windows(8).any(|w| w == b"oj-extra"));
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
