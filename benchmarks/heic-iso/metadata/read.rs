// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{ImageIndex, MasteringDisplayColourVolume};
use std::io::{self, Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    if std::env::args().nth(1).as_deref() == Some("vectors") {
        for n in 0..=u16::MAX {
            let raw = MasteringDisplayColourVolume {
                display_primaries_x: [n, 5, 37_000],
                display_primaries_y: [n, 5, 42_000],
                white_point_x: n,
                white_point_y: n,
                max_display_mastering_luminance: match n {
                    0 => 49_999,
                    1 => 50_000,
                    2 => 100_000_000,
                    3 => 100_000_001,
                    4 => u32::MAX,
                    _ => u32::from(n) * 1525,
                },
                min_display_mastering_luminance: u32::from(n),
            };
            let d = raw.decode();
            for f in d
                .display_primaries_x
                .into_iter()
                .chain(d.display_primaries_y)
                .chain([d.white_point_x, d.white_point_y])
            {
                out.write_all(&f.to_ne_bytes())?;
            }
            out.write_all(&d.max_display_mastering_luminance.to_ne_bytes())?;
            out.write_all(&d.min_display_mastering_luminance.to_ne_bytes())?;
        }
    } else {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        let index = ImageIndex::parse(&bytes)?;
        let m = index.hdr_metadata(index.primary_id())?;
        let c = m.content_light_level;
        let v = m.mastering_display_colour_volume;
        write!(out, "{} {}", u8::from(c.is_some()), u8::from(v.is_some()))?;
        if let Some(c) = c {
            write!(
                out,
                " {} {}",
                c.max_content_light_level, c.max_pic_average_light_level
            )?;
        }
        if let Some(v) = v {
            for x in v
                .display_primaries_x
                .into_iter()
                .chain(v.display_primaries_y)
                .chain([v.white_point_x, v.white_point_y])
            {
                write!(out, " {x}")?;
            }
            write!(
                out,
                " {} {}",
                v.max_display_mastering_luminance, v.min_display_mastering_luminance
            )?;
        }
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
