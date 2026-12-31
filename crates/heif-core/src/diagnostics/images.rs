// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Boxes, Dump, Fields, Result, hex, invalid, text};

impl Dump<'_> {
    fn locations(&mut self, p: &str, v: u8, r: &mut Fields<'_>) -> Result<()> {
        let a = usize::from(r.byte()?);
        let b = usize::from(r.byte()?);
        let id = if v == 2 { 4 } else { 2 };
        let n = r.uint(id)? as usize;
        for _ in 0..self.rows(n) {
            writeln!(self.out, "{p}item ID: {}", r.uint(id)?)?;
            let method = if v == 0 { 0 } else { r.word()? & 15 };
            writeln!(
                self.out,
                "{p}  construction method: {method}\n{p}  data_reference_index: {}\n{p}  base_offset: {}",
                r.word()?,
                r.uint(b >> 4)?
            )?;
            write!(self.out, "{p}  extents: ")?;
            let count = usize::from(r.word()?);
            for i in 0..count {
                let ix = if v == 0 { 0 } else { r.uint(b & 15)? };
                let start = r.uint(a >> 4)?;
                let size = r.uint(a & 15)?;
                if i < self.rows(count) {
                    if ix != 0 {
                        write!(self.out, "{ix}:")?;
                    }
                    write!(self.out, "{start},{size} ")?;
                }
            }
            writeln!(self.out)?;
            self.tail(p, count)?;
        }
        self.tail(p, n)
    }

    fn hevc(&mut self, p: &str, r: &mut Fields<'_>) -> Result<()> {
        writeln!(self.out, "{p}configuration_version: {}", r.byte()?)?;
        let x = r.byte()?;
        writeln!(
            self.out,
            "{p}general_profile_space: {}\n{p}general_tier_flag: {}\n{p}general_profile_idc: {}",
            x >> 6,
            (x >> 5) & 1,
            x & 31
        )?;
        write!(self.out, "{p}general_profile_compatibility_flags: ")?;
        for b in r.take(4)? {
            write!(self.out, "{:04b}.{:04b} ", b >> 4, b & 15)?;
        }
        write!(self.out, "\n{p}general_constraint_indicator_flags: ")?;
        for b in r.take(6)? {
            write!(self.out, "{b:08b} ")?;
        }
        writeln!(
            self.out,
            "\n{p}general_level_idc: {}\n{p}min_spatial_segmentation_idc: {}\n{p}parallelism_type: {}",
            r.byte()?,
            r.word()? & 4095,
            r.byte()? & 3
        )?;
        let chroma = ["monochrome", "4:2:0", "4:2:2", "4:4:4"][usize::from(r.byte()? & 3)];
        writeln!(
            self.out,
            "{p}chroma_format: {chroma}\n{p}bit_depth_luma: {}\n{p}bit_depth_chroma: {}\n{p}avg_frame_rate: {}",
            8 + (r.byte()? & 7),
            8 + (r.byte()? & 7),
            r.word()?
        )?;
        let f = r.byte()?;
        writeln!(
            self.out,
            "{p}constant_frame_rate: {}\n{p}num_temporal_layers: {}\n{p}temporal_id_nested: {}\n{p}length_size: {}",
            f >> 6,
            (f >> 3) & 7,
            (f >> 2) & 1,
            (f & 3) + 1
        )?;
        let n = usize::from(r.byte()?);
        for _ in 0..self.rows(n) {
            let key = r.byte()?;
            writeln!(
                self.out,
                "{p}<array>\n{p}| array_completeness: {}\n{p}| NAL_unit_type: {}",
                (key >> if self.legacy { 6 } else { 7 }) & 1,
                key & 63
            )?;
            let count = usize::from(r.word()?);
            for i in 0..count {
                let len = usize::from(r.word()?);
                let data = r.take(len)?;
                if i < self.rows(count) {
                    writeln!(self.out, "{p}|{} ", hex(data))?;
                }
            }
            self.tail(p, count)?;
        }
        self.tail(p, n)
    }

    pub(super) fn image(
        &mut self,
        p: &str,
        key: &[u8; 4],
        v: u8,
        flags: u32,
        mut r: Fields<'_>,
    ) -> Result<()> {
        let id = if v == 0 { 2 } else { 4 };
        match key {
            b"ftyp" => {
                let major = r.fourcc()?;
                let minor = r.long()?;
                let compatible =
                    r.0.chunks_exact(4)
                        .take(1000)
                        .map(text)
                        .collect::<Vec<_>>()
                        .join(",");
                writeln!(
                    self.out,
                    "{p}major brand: {major}\n{p}minor version: {minor}\n{p}compatible brands: {compatible}"
                )?;
            }
            b"hdlr" => {
                writeln!(
                    self.out,
                    "{p}pre_defined: {}\n{p}handler_type: {}",
                    r.long()?,
                    r.fourcc()?
                )?;
                r.take(12)?;
                writeln!(self.out, "{p}name: {}", r.string()?)?;
            }
            b"pitm" => writeln!(self.out, "{p}item_ID: {}", r.uint(id)?)?,
            b"iloc" => self.locations(p, v, &mut r)?,
            b"infe" => {
                writeln!(
                    self.out,
                    "{p}item_ID: {}\n{p}item_protection_index: {}",
                    r.uint(if v >= 3 { 4 } else { 2 })?,
                    r.word()?
                )?;
                let kind = if v >= 2 {
                    r.fourcc()?
                } else {
                    "mime".to_string()
                };
                writeln!(
                    self.out,
                    "{p}item_type: {kind}\n{p}item_name: {}",
                    r.string()?
                )?;
                if kind == "mime" {
                    writeln!(
                        self.out,
                        "{p}content_type: {}\n{p}content_encoding: {}",
                        r.string()?,
                        r.string()?
                    )?;
                }
                if kind == "uri " {
                    writeln!(self.out, "{p}item uri type: {}", r.string()?)?;
                }
                writeln!(self.out, "{p}hidden item: {}", flags & 1 != 0)?;
            }
            b"ipma" => {
                let n = r.long()? as usize;
                for _ in 0..self.rows(n) {
                    writeln!(self.out, "{p}associations for item ID: {}", r.uint(id)?)?;
                    let width = if flags & 1 == 0 { 1 } else { 2 };
                    let high = 1u64 << (width * 8 - 1);
                    for _ in 0..r.byte()? {
                        let a = r.uint(width)?;
                        writeln!(
                            self.out,
                            "{p}| property index: {} (essential: {})",
                            a & (high - 1),
                            a & high != 0
                        )?;
                    }
                }
                self.tail(p, n)?;
            }
            b"iref" => {
                for b in Boxes::new(r.0).take(self.rows(usize::MAX)) {
                    let b = b.map_err(|_| invalid())?;
                    let mut a = Fields(b.payload);
                    write!(
                        self.out,
                        "{p}reference with type '{}' from ID: {} to IDs: ",
                        text(&b.kind),
                        a.uint(id)?
                    )?;
                    let n = usize::from(a.word()?);
                    for _ in 0..self.rows(n) {
                        write!(self.out, "{} ", a.uint(id)?)?;
                    }
                    writeln!(self.out)?;
                    self.tail(p, n)?;
                }
            }
            b"idat" => writeln!(self.out, "{p}number of data bytes: {}", r.0.len())?,
            b"ispe" => writeln!(
                self.out,
                "{p}image width: {}\n{p}image height: {}",
                r.long()?,
                r.long()?
            )?,
            b"pixi" => {
                let count = usize::from(r.byte()?);
                let widths = r
                    .take(count)?
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                writeln!(self.out, "{p}bits_per_channel: {}", widths.join(","))?;
            }
            b"irot" => writeln!(
                self.out,
                "{p}rotation: {} degrees (CCW)",
                u16::from(r.byte()? & 3) * 90
            )?,
            b"imir" => writeln!(
                self.out,
                "{p}mirror direction: {}",
                if r.byte()? & 1 != 0 {
                    "horizontal"
                } else {
                    "vertical"
                }
            )?,
            b"udes" => {
                for label in ["lang", "name", "description", "tags"] {
                    writeln!(self.out, "{p}{label}: {}", r.string()?)?;
                }
            }
            b"elng" => writeln!(self.out, "{p}extended_language: {}", r.string()?)?,
            b"taic" => {
                let uncertainty = r.uint(8)?;
                let resolution = r.long()?;
                let drift = r.long()? as i32;
                let clock = r.byte()? >> 6;
                let kind = match clock {
                    0 => "unknown",
                    1 => "not synchronized to atomic source",
                    2 => "synchronized to atomic source",
                    _ => "illegal value",
                };
                let uncertainty = if uncertainty == u64::MAX {
                    "unknown".into()
                } else {
                    uncertainty.to_string()
                };
                let drift = if drift == i32::MAX {
                    "undefined".into()
                } else {
                    drift.to_string()
                };
                writeln!(
                    self.out,
                    "{p}time_uncertainty: {uncertainty}\n{p}clock_resolution: {resolution}\n{p}clock_drift_rate: {drift}\n{p}clock_type: {clock} ({kind})"
                )?;
            }
            b"itai" => {
                let ts = r.uint(8)?;
                let flags = r.byte()?;
                writeln!(
                    self.out,
                    "{p}tai_timestamp: {ts}\n{p}synchronization_state: {}\n{p}timestamp_generation_failure: {}\n{p}timestamp_is_modified: {}",
                    flags >> 7,
                    flags >> 6 & 1,
                    flags >> 5 & 1
                )?;
            }
            b"auxC" => {
                writeln!(self.out, "{p}aux type: {}", r.string()?)?;
                writeln!(self.out, "{p}aux subtypes: {}", hex(r.0).trim())?;
            }
            b"prfr" => writeln!(
                self.out,
                "{p}projection_type: {}",
                match r.byte()? & 31 {
                    0 => "equirectangular",
                    1 => "cube-map",
                    _ => "reserved",
                }
            )?,
            b"colr" => {
                let kind = r.fourcc()?;
                writeln!(self.out, "{p}colour_type: {kind}")?;
                if kind == "nclx" {
                    writeln!(
                        self.out,
                        "{p}colour_primaries: {}\n{p}transfer_characteristics: {}\n{p}matrix_coefficients: {}\n{p}full_range_flag: {}",
                        r.word()?,
                        r.word()?,
                        r.word()?,
                        r.byte()? >> 7
                    )?;
                } else {
                    writeln!(self.out, "{p}profile size: {}", r.0.len())?;
                }
            }
            b"hvcC" => self.hevc(p, &mut r)?,
            b"av1C" => {
                let (version, profile, flags, delay) =
                    (r.byte()? & 127, r.byte()?, r.byte()?, r.byte()?);
                writeln!(
                    self.out,
                    "{p}version: {version}\n{p}seq_profile: {}\n{p}seq_level_idx_0: {}",
                    profile >> 5,
                    profile & 31
                )?;
                for (mask, field) in [
                    (64, "high_bitdepth"),
                    (32, "twelve_bit"),
                    (16, "monochrome"),
                    (8, "chroma_subsampling_x"),
                    (4, "chroma_subsampling_y"),
                ] {
                    writeln!(self.out, "{p}{field}: {}", u8::from(flags & mask != 0))?;
                }
                let delay = if delay & 16 == 0 {
                    "not present".into()
                } else {
                    ((delay & 15) + 1).to_string()
                };
                writeln!(
                    self.out,
                    "{p}chroma_sample_position: {}\n{p}initial_presentation_delay: {delay}\n{p}config OBUs:{}",
                    flags & 3,
                    hex(r.0)
                )?;
            }
            b"free" | b"skip" => (),
            _ => {
                for (i, chunk) in r.0.chunks(16).take(16).enumerate() {
                    let label = if i == 0 { "data: " } else { "      " };
                    writeln!(self.out, "{p}{label}{:04x}:{}", 16 * i, hex(chunk))?;
                }
                if r.0.len() > 256 {
                    writeln!(self.out, "{p}  ... {} more bytes", r.0.len() - 256)?;
                }
            }
        }
        Ok(())
    }
}
