// SPDX-License-Identifier: LGPL-3.0-or-later
//! Diagnostic rendering matching the property dumps in libheif 1.23.7.
use super::{Configuration, Interleave, Property, SampleFormat, Sampling, UncompressedBox};
use std::fmt;

fn profile(f: &mut fmt::Formatter<'_>, p: [u8; 4]) -> fmt::Result {
    let number = u32::from_be_bytes(p);
    if number == 0 {
        writeln!(f, "profile: 0")
    } else {
        writeln!(f, "profile: {number} ({})", String::from_utf8_lossy(&p))
    }
}

fn config(f: &mut fmt::Formatter<'_>, c: &Configuration) -> fmt::Result {
    profile(f, c.profile)?;
    for channel in &c.components {
        let format = match channel.format {
            SampleFormat::Unsigned => "unsigned",
            SampleFormat::Signed => "signed",
            SampleFormat::Float => "float",
            SampleFormat::Complex => "complex",
        };
        writeln!(f, "component_index: {}", channel.index)?;
        writeln!(f, "| component_bit_depth: {}", channel.depth)?;
        writeln!(f, "| component_format: {format}")?;
        writeln!(f, "| component_align_size: {}", channel.align)?;
    }
    let sampling = match c.sampling {
        Sampling::Full => "no subsampling",
        Sampling::Yuv422 => "4:2:2",
        Sampling::Yuv420 => "4:2:0",
        Sampling::Yuv411 => "4:1:1",
    };
    let interleave = match c.interleave {
        Interleave::Component => "component",
        Interleave::Pixel => "pixel",
        Interleave::Mixed => "mixed",
        Interleave::Row => "row",
        Interleave::TileComponent => "tile-component",
        Interleave::MultiY => "multi-y",
    };
    writeln!(f, "sampling_type: {sampling}")?;
    writeln!(f, "interleave_type: {interleave}")?;
    writeln!(f, "block_size: {}", c.block_size)?;
    writeln!(f, "components_little_endian: {}", u8::from(c.little_endian))?;
    writeln!(f, "block_pad_lsb: {}", u8::from(c.block_pad_lsb))?;
    writeln!(
        f,
        "block_little_endian: {}",
        u8::from(c.block_little_endian)
    )?;
    writeln!(f, "block_reversed: {}", u8::from(c.block_reversed))?;
    writeln!(f, "pad_unknown: {}", u8::from(c.pad_unknown))?;
    writeln!(f, "pixel_size: {}", c.pixel_size)?;
    writeln!(f, "row_align_size: {}", c.row_align)?;
    writeln!(f, "tile_align_size: {}", c.tile_align)?;
    writeln!(f, "num_tile_cols: {}", c.columns)?;
    writeln!(f, "num_tile_rows: {}", c.rows)
}

fn sensor(f: &mut fmt::Formatter<'_>, ids: &[u32]) -> fmt::Result {
    writeln!(f, "version: 0\nflags: 0\ncomponent_count: {}", ids.len())?;
    for (i, id) in ids.iter().enumerate() {
        writeln!(f, "  component_index[{i}]: {id}")?;
    }
    Ok(())
}

impl fmt::Display for UncompressedBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Property::*;
        writeln!(
            f,
            "Box: {} -----",
            String::from_utf8_lossy(&self.data.kind())
        )?;
        writeln!(
            f,
            "size: {}   (header size: {})",
            self.size, self.header_size
        )?;
        match &self.data {
            Definitions(defs) => {
                for def in defs {
                    writeln!(f, "component_type: {def}")?;
                    if let Some(uri) = &def.uri {
                        writeln!(f, "| component_type_uri: {uri}")?;
                    }
                }
            }
            Configuration(c) => config(f, c)?,
            ShortProfile(p) => profile(f, *p)?,
            Compression { codec, unit_type } => {
                writeln!(f, "compression_type: {}", String::from_utf8_lossy(codec))?;
                writeln!(f, "compressed_entity_type: {unit_type}")?;
            }
            Units(units) => {
                writeln!(f, "num_compressed_units: {}", units.len())?;
                for u in units {
                    writeln!(f, "unit_offset: {}, unit_size: {}", u.offset, u.size)?;
                }
            }
            ChromaLocation(loc) => {
                const DESCRIPTIONS: [&str; 7] = [
                    "h=0,   v=0.5",
                    "h=0.5, v=0.5",
                    "h=0,   v=0",
                    "h=0.5, v=0",
                    "h=0,   v=1",
                    "h=0.5, v=1",
                    "Cr:0,0 / Cb:1,0",
                ];
                write!(f, "version: 0\nflags: 0\nchroma_location: {loc}")?;
                if let Some(text) = DESCRIPTIONS.get(usize::from(*loc)) {
                    write!(f, " ({text})")?;
                }
                writeln!(f)?;
            }
            Polarization {
                ids,
                width,
                height,
                angles,
            } => {
                sensor(f, ids)?;
                writeln!(f, "pattern_width: {width}\npattern_height: {height}")?;
                let cols = usize::from(*width).max(1);
                for (i, &bits) in angles.iter().enumerate() {
                    write!(f, "  [{},{}]: ", i % cols, i / cols)?;
                    if bits == u32::MAX {
                        writeln!(f, "no filter")?;
                    } else {
                        writeln!(f, "{} degrees", f32::from_bits(bits))?;
                    }
                }
            }
            BadPixels {
                ids,
                applied,
                rows,
                columns,
                pixels,
            } => {
                sensor(f, ids)?;
                writeln!(f, "correction_applied: {}", u8::from(*applied))?;
                for (label, values) in [("row", rows), ("column", columns)] {
                    writeln!(f, "num_bad_{label}s: {}", values.len())?;
                    for (i, v) in values.iter().enumerate() {
                        writeln!(f, "  bad_{label}[{i}]: {v}")?;
                    }
                }
                writeln!(f, "num_bad_pixels: {}", pixels.len())?;
                for (i, [row, col]) in pixels.iter().enumerate() {
                    writeln!(f, "  bad_pixel[{i}]: row={row}, column={col}")?;
                }
            }
            NonUniformity {
                ids,
                applied,
                width,
                height,
                gains,
                offsets,
            } => {
                sensor(f, ids)?;
                writeln!(f, "nuc_is_applied: {}", u8::from(*applied))?;
                writeln!(f, "image_width: {width}\nimage_height: {height}")?;
                writeln!(f, "nuc_gains: {} values", gains.len())?;
                writeln!(f, "nuc_offsets: {} values", offsets.len())?;
            }
        }
        Ok(())
    }
}
