// SPDX-License-Identifier: LGPL-3.0-or-later
//! Streaming box diagnostics. Sizes include the wire header. A full box
//! also counts its version and flags in the reported header size.
//! Media payloads are never decoded or printed.
use crate::Boxes;
use std::io::{self, Result, Write};
mod images;
mod movie;

/// Print HEIF metadata and movie structure in wire order. The default
/// view abbreviates long sample tables, property lists and byte values.
/// Set 'full' to include all table rows. Unknown box data remains bounded.
/// An invalid field or an output failure stops the walk with an error.
pub fn dump_boxes(file: &[u8], out: &mut impl Write, full: bool) -> Result<()> {
    if file.get(8..12) == Some(b"mif3") {
        if let Ok(text) = crate::mini::dump(file) {
            return out.write_all(text.as_bytes());
        }
    }
    let mut dump = Dump {
        out,
        full,
        legacy: false,
    };
    dump.tree(file, 0, *b"root")
}

/// Reproduce the v1.23.7 presentation of HEVC array headers in C dumps.
/// The general Rust dump reads the high bit defined by ISO/IEC 14496-15.
#[doc(hidden)]
pub fn dump_boxes_for_libheif(file: &[u8], out: &mut impl Write) -> Result<()> {
    Dump {
        out,
        full: false,
        legacy: true,
    }
    .tree(file, 0, *b"root")?;
    // libheif appends derived-image payloads to the structural dump. Keep
    // the same directory and per-item bounds as ordinary checked reads.
    let Ok(index) = crate::ImageIndex::parse_for_libheif(file) else {
        return Ok(());
    };
    let mut heading = false;
    for item in index.items() {
        let id = item.id;
        if !matches!(&item.kind, b"grid" | b"iovl") {
            continue;
        }
        let Ok(((w, h), _, _)) = index.directory_geometry(id) else {
            continue;
        };
        let mut start = |name: &str| -> Result<()> {
            if !heading {
                writeln!(out, "\n=== Item Data ===")?;
                heading = true;
            }
            writeln!(out, "\nitem ID {id} ({name}):")
        };
        if &item.kind == b"grid" {
            if let Ok((rows, cols, _)) = index.grid_inputs(id) {
                start("grid")?;
                writeln!(
                    out,
                    "  rows: {rows}\n  columns: {cols}\n  output width: {w}\n  output height: {h}"
                )?;
            }
        } else if let (Ok(([r, g, b, a], layers)), Ok(bytes)) = (
            index.overlay_placements(id),
            index.raw_item_data(id, 18 + 8 * crate::MAX_OVERLAY_LAYERS),
        ) {
            let [version, flags, ..] = bytes.as_ref() else {
                continue;
            };
            start("iovl")?;
            writeln!(
                out,
                "  version: {version}\n  flags: {flags}\n  background color: {r};{g};{b};{a}\n  canvas size: {w}x{h}"
            )?;
            write!(out, "  offsets: ")?;
            for layer in layers {
                write!(out, "{};{} ", layer.x, layer.y)?;
            }
            writeln!(out)?;
        }
    }
    Ok(())
}

struct Dump<'a> {
    legacy: bool,
    out: &'a mut dyn Write,
    full: bool,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid HEIF box field")
}

struct Fields<'a>(&'a [u8]);
impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (v, rest) = self.0.split_at_checked(n).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(v)
    }
    fn uint(&mut self, n: usize) -> Result<u64> {
        let mut b = [0; 8];
        if n > 8 {
            return Err(invalid());
        }
        b[8 - n..].copy_from_slice(self.take(n)?);
        Ok(u64::from_be_bytes(b))
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(self.uint(2)? as u16)
    }
    fn long(&mut self) -> Result<u32> {
        Ok(self.uint(4)? as u32)
    }
    fn fourcc(&mut self) -> Result<String> {
        Ok(text(self.take(4)?))
    }
    fn string(&mut self) -> Result<String> {
        let n = self
            .0
            .iter()
            .position(|b| *b == 0)
            .map_or(self.0.len(), |i| i + 1);
        let p = self.take(n)?;
        Ok(text(p.strip_suffix(&[0]).unwrap_or(p)))
    }
}
fn text(p: &[u8]) -> String {
    let n = p.len().min(1024);
    let mut s = String::from_utf8_lossy(&p[..n]).replace(['\r', '\n'], " ");
    if n < p.len() {
        s.push_str("...");
    }
    s
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for b in bytes.iter().take(1024) {
        let _ = write!(s, " {b:02x}");
    }
    if bytes.len() > 1024 {
        s.push_str(" ...");
    }
    s
}

#[derive(Clone, Copy)]
struct Layout {
    title: &'static str,
    full: bool,
    versioned: bool,
}

fn layout(kind: &[u8; 4]) -> Layout {
    let (title, full, versioned) = match kind {
        b"ftyp" => ("File Type", false, false),
        b"meta" => ("Metadata", true, false),
        b"hdlr" => ("Handler Reference", true, false),
        b"pitm" => ("Primary Item", true, false),
        b"iloc" => ("Item Location", true, false),
        b"iinf" => ("Item Information", true, false),
        b"infe" => ("Item Info Entry", true, false),
        b"iprp" => ("Item Properties", false, false),
        b"ipco" => ("Item Property Container", false, false),
        b"ipma" => ("Item Property Association", true, false),
        b"iref" => ("Item Reference", true, false),
        b"idat" => ("Item Data", false, false),
        b"ispe" => ("Image Spatial Extents", true, false),
        b"pixi" => ("Pixel Information", true, false),
        b"irot" => ("Image Rotation", false, false),
        b"imir" => ("Image Mirroring", false, false),
        b"auxC" => ("Image Properties for Auxiliary Images", true, false),
        b"udes" => ("User Description", true, false),
        b"elng" => ("Extended language", true, false),
        b"taic" => ("TAI Clock Information", true, false),
        b"itai" => ("Item TAI Timestamp", true, false),
        b"hvcC" => ("HEVC Configuration Item", false, false),
        b"prfr" => ("Projection Format", true, false),
        b"moov" => ("Movie", false, false),
        b"mvhd" => ("Movie Header", true, true),
        b"trak" => ("Track", false, false),
        b"tkhd" => ("Track Header", true, true),
        b"mdia" => ("Media", false, false),
        b"mdhd" => ("Media Header", true, true),
        b"minf" => ("Media Information", false, false),
        b"vmhd" => ("Video Media Header", true, true),
        b"dinf" => ("Data Information", false, false),
        b"dref" => ("Data Reference", true, false),
        b"url " => ("Data Entry URL", true, false),
        b"stbl" => ("Sample Table", false, false),
        b"stsd" => ("Sample Description", true, true),
        b"stts" => ("Decoding Time to Sample", true, true),
        b"ctts" => ("Composition Time to Sample", true, true),
        b"stss" => ("Sync Sample", true, true),
        b"stsc" => ("Sample to Chunk", true, true),
        b"stsz" => ("Sample Size", true, true),
        b"stco" | b"co64" => ("Sample Offset", true, true),
        b"sdtp" => ("Sample Dependency Type", true, true),
        b"edts" => ("Edit", false, false),
        b"elst" => ("Edit List", true, true),
        b"mvex" => ("Movie Extends", false, false),
        b"trex" => ("Track Extends", true, true),
        b"moof" => ("Movie Fragment", false, false),
        b"mfhd" => ("Movie Fragment Header", true, true),
        b"traf" => ("Track Fragment", false, false),
        b"tfhd" => ("Track Fragment Header", true, true),
        b"tfdt" => ("Track Fragment Decode Time", true, true),
        b"trun" => ("Track Run", true, true),
        _ => ("", false, false),
    };
    Layout {
        title,
        full,
        versioned,
    }
}

impl Dump<'_> {
    fn rows(&self, n: usize) -> usize {
        if self.full { n } else { n.min(64) }
    }
    fn tail(&mut self, indent: &str, n: usize) -> Result<()> {
        let left = n - self.rows(n);
        if left > 0 {
            writeln!(self.out, "{indent}  ... {left} more")?;
        }
        Ok(())
    }

    fn tree(&mut self, bytes: &[u8], depth: usize, parent: [u8; 4]) -> Result<()> {
        if depth > 24 {
            return Err(invalid());
        }
        let indent = "| ".repeat(depth);
        let mut end = 0;
        let mut seen = 0usize;
        for entry in Boxes::new(bytes) {
            let b = entry.map_err(|_| invalid())?;
            let header = b.payload_offset - end;
            end = b.payload_offset + b.payload.len();
            if &b.kind == b"mdat" {
                continue;
            }
            if !self.full && seen == 256 {
                writeln!(self.out, "{indent}... more boxes")?;
                break;
            }
            if seen > 0 {
                writeln!(self.out, "{indent}")?;
            }
            if &parent == b"ipco" {
                writeln!(self.out, "{indent}index: {}", seen + 1)?;
            }
            if &parent == b"stsd" {
                writeln!(self.out, "{}[{seen}]", "| ".repeat(depth - 1))?;
            }
            seen += 1;
            let layout = layout(&b.kind);
            let mut r = Fields(b.payload);
            let mut size = header;
            let (version, flags) = if layout.full {
                size += 4;
                (r.byte()?, r.uint(3)? as u32)
            } else {
                (0, 0)
            };
            let name = if &b.kind == b"uuid" {
                size += 16;
                let id = u128::from_be_bytes(r.take(16)?.try_into().unwrap());
                let s = format!("{id:032x}");
                format!(
                    "{}-{}-{}-{}-{}",
                    &s[..8],
                    &s[8..12],
                    &s[12..16],
                    &s[16..20],
                    &s[20..]
                )
            } else {
                text(&b.kind)
            };
            write!(self.out, "{indent}Box: {name} -----")?;
            if !layout.title.is_empty() {
                write!(self.out, " ({})", layout.title)?;
            }
            writeln!(
                self.out,
                "\n{indent}size: {}   (header size: {size})",
                header + b.payload.len()
            )?;
            if layout.versioned {
                writeln!(
                    self.out,
                    "{indent}version: {version}\n{indent}flags: {flags}"
                )?;
            }
            let key = &b.kind;
            match key {
                b"meta" | b"iprp" | b"ipco" | b"j2kH" | b"grpl" | b"moov" | b"trak" | b"mdia"
                | b"minf" | b"dinf" | b"stbl" | b"edts" | b"mvex" | b"moof" | b"traf" | b"tref" => {
                    self.tree(r.0, depth + 1, b.kind)?
                }
                b"dref" | b"iinf" | b"stsd" => {
                    r.take(if key == b"iinf" && version == 0 { 2 } else { 4 })?;
                    self.tree(r.0, depth + 1, b.kind)?;
                }
                b"av01" | b"hvc1" | b"hev1" | b"avc1" | b"avc3" | b"jpeg" | b"vvc1" | b"vvi1"
                    if &parent == b"stsd" =>
                {
                    self.visual(&indent, &mut r)?;
                    self.tree(r.0, depth + 1, b.kind)?;
                }
                b"mvhd" | b"mdhd" | b"tkhd" | b"vmhd" | b"url " | b"stts" | b"ctts" | b"stsc"
                | b"stss" | b"stsz" | b"stco" | b"co64" | b"elst" | b"sdtp" | b"trun" | b"tfhd"
                | b"tfdt" | b"mfhd" | b"trex" => self.movie(&indent, key, version, flags, r)?,
                _ => self.image(&indent, key, version, flags, r)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::Writer as BoxesWriter;

    #[test]
    fn full_header_sizes_and_signed_run_fields() {
        let mut bytes = BoxesWriter(Vec::new());
        let trun = bytes.start(b"trun");
        for value in [0x01000801, 1, (-100_i32) as u32, (-47_i32) as u32] {
            bytes.u32(value);
        }
        bytes.end(trun);
        let mut text = Vec::new();
        dump_boxes(&bytes.0, &mut text, false).unwrap();
        let s = String::from_utf8(text).unwrap();
        assert!(s.contains("size: 24   (header size: 12)"));
        assert!(s.contains("data offset: -100"));
        assert!(s.contains("[0] composition offset=-47"));
        let mut tiny = &mut [0; 12][..];
        assert!(dump_boxes(&bytes.0, &mut tiny, false).is_err());
    }

    #[test]
    fn full_and_legacy_hevc_headers_are_distinct() {
        for (key, rust, c) in [(0xa0, 1, 0), (0x60, 0, 1)] {
            let mut cfg = vec![0; 23];
            cfg[22] = 1;
            cfg.extend([key, 0, 0]);
            let mut data = BoxesWriter(Vec::new());
            data.leaf(b"hvcC", &cfg);
            let mut out = Vec::new();
            dump_boxes(&data.0, &mut out, false).unwrap();
            assert!(
                String::from_utf8(out)
                    .unwrap()
                    .contains(&format!("array_completeness: {rust}"))
            );
            let mut out = Vec::new();
            dump_boxes_for_libheif(&data.0, &mut out).unwrap();
            assert!(
                String::from_utf8(out)
                    .unwrap()
                    .contains(&format!("array_completeness: {c}"))
            );
            for n in 0..cfg.len() {
                let mut data = BoxesWriter(Vec::new());
                data.leaf(b"hvcC", &cfg[..n]);
                assert!(dump_boxes(&data.0, &mut Vec::new(), false).is_err());
            }
        }
    }
}
