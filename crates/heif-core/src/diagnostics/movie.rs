// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Dump, Fields, Result, invalid, text};

impl Dump<'_> {
    pub(super) fn visual(&mut self, p: &str, r: &mut Fields<'_>) -> Result<()> {
        r.take(6)?;
        writeln!(self.out, "{p}data reference index: {}", r.word()?)?;
        r.take(16)?;
        writeln!(
            self.out,
            "{p}width: {}\n{p}height: {}",
            r.word()?,
            r.word()?
        )?;
        for axis in ["horiz.", "vert."] {
            writeln!(
                self.out,
                "{p}{axis} resolution: {}",
                f64::from(r.long()?) / 65536.
            )?;
        }
        r.take(4)?;
        writeln!(self.out, "{p}frame count: {}", r.word()?)?;
        let name = r.take(32)?;
        let n = usize::from(name[0]).min(31);
        writeln!(
            self.out,
            "{p}compressorname: {}\n{p}depth: {}",
            text(&name[1..1 + n]),
            r.word()?
        )?;
        r.take(2)?;
        Ok(())
    }

    fn times(
        &mut self,
        p: &str,
        key: &[u8; 4],
        v: u8,
        flags: u32,
        r: &mut Fields<'_>,
    ) -> Result<()> {
        let n = if v == 1 { 8 } else { 4 };
        if key == b"tkhd" {
            for (bit, label) in ["enabled", "in movie", "in preview", "size is aspect ratio"]
                .into_iter()
                .enumerate()
            {
                let state = if flags & (1 << bit) != 0 { "yes" } else { "no" };
                writeln!(self.out, "{p}track {label}: {state}")?;
            }
        }
        writeln!(
            self.out,
            "{p}creation time:     {}\n{p}modification time: {}",
            r.uint(n)?,
            r.uint(n)?
        )?;
        if key == b"tkhd" {
            writeln!(self.out, "{p}track ID: {}", r.long()?)?;
            r.take(4)?;
        } else {
            writeln!(self.out, "{p}timescale: {}", r.long()?)?;
        }
        writeln!(self.out, "{p}duration: {}", r.uint(n)?)?;
        match key {
            b"mdhd" => {
                let lang = r.word()?;
                let mut letters = String::new();
                for i in [10, 5, 0] {
                    letters.push(char::from(96 + ((lang >> i) & 31) as u8));
                }
                return writeln!(self.out, "{p}language: {letters}");
            }
            b"mvhd" => writeln!(
                self.out,
                "{p}rate: {}",
                f64::from(r.long()? as i32) / 65536.
            )?,
            _ => {
                r.take(8)?;
                writeln!(
                    self.out,
                    "{p}layer: {}\n{p}alternate_group: {}",
                    r.word()? as i16,
                    r.word()? as i16
                )?;
            }
        }
        writeln!(
            self.out,
            "{p}volume: {}",
            f64::from(r.word()? as i16) / 256.
        )?;
        r.take(if key == b"mvhd" { 10 } else { 2 })?;
        writeln!(self.out, "{p}matrix:")?;
        for _ in 0..3 {
            write!(self.out, "{p}  ")?;
            for col in 0..3 {
                let scale = if col == 2 { 1073741824. } else { 65536. };
                write!(self.out, "{} ", f64::from(r.long()? as i32) / scale)?;
            }
            writeln!(self.out)?;
        }
        if key == b"mvhd" {
            r.take(24)?;
            writeln!(self.out, "{p}next_track_ID: {}", r.long()?)
        } else {
            writeln!(
                self.out,
                "{p}width: {}\n{p}height: {}",
                f64::from(r.long()?) / 65536.,
                f64::from(r.long()?) / 65536.
            )
        }
    }

    pub(super) fn movie(
        &mut self,
        p: &str,
        key: &[u8; 4],
        v: u8,
        flags: u32,
        mut r: Fields<'_>,
    ) -> Result<()> {
        let wide = if v == 1 { 8 } else { 4 };
        let n = match key {
            b"mdhd" | b"tkhd" | b"mvhd" => return self.times(p, key, v, flags, &mut r),
            b"vmhd" => {
                let mode = r.word()?;
                let desc = if mode == 0 { " (copy)" } else { "" };
                return writeln!(
                    self.out,
                    "{p}graphics mode: {mode}{desc}\n{p}op color: {}; {}; {}",
                    r.word()?,
                    r.word()?,
                    r.word()?
                );
            }
            b"url " => return writeln!(self.out, "{p}location: {}", r.string()?),
            b"mfhd" => return writeln!(self.out, "{p}sequence number: {}", r.long()?),
            b"tfdt" => return writeln!(self.out, "{p}base media decode time: {}", r.uint(wide)?),
            b"trex" | b"tfhd" => {
                writeln!(self.out, "{p}track ID: {}", r.long()?)?;
                if key == b"tfhd" && flags & 1 != 0 {
                    writeln!(self.out, "{p}base data offset: {}", r.uint(8)?)?;
                }
                for (mask, field) in [
                    (2, "sample description index"),
                    (8, "default sample duration"),
                    (16, "default sample size"),
                    (32, "default sample flags"),
                ] {
                    if key == b"trex" || flags & mask != 0 {
                        writeln!(self.out, "{p}{field}: {}", r.long()?)?;
                    }
                }
                return Ok(());
            }
            b"trun" => {
                let n = r.long()? as usize;
                writeln!(self.out, "{p}sample count: {n}")?;
                if flags & 1 != 0 {
                    writeln!(self.out, "{p}data offset: {}", r.long()? as i32)?;
                }
                if flags & 4 != 0 {
                    writeln!(self.out, "{p}first sample flags: {}", r.long()?)?;
                }
                // A run entirely inherited from trex/tfhd has no per-sample data.
                if flags & 0xf00 == 0 {
                    return Ok(());
                }
                n
            }
            b"sdtp" => r.0.len(),
            b"stsz" => {
                let size = r.long()?;
                let count = r.long()?;
                writeln!(self.out, "{p}sample count: {count}")?;
                if size != 0 {
                    return writeln!(self.out, "{p}sample size: {size}");
                }
                count as usize
            }
            _ => r.long()? as usize,
        };
        for i in 0..self.rows(n) {
            match key {
                b"sdtp" => {
                    let b = r.byte()?;
                    writeln!(
                        self.out,
                        "{p}  [{i}] is_leading: {}, depends_on: {}, is_depended_on: {}, has_redundancy: {}",
                        b >> 6,
                        (b >> 4) & 3,
                        (b >> 2) & 3,
                        b & 3
                    )?;
                }
                b"trun" => {
                    write!(self.out, "{p}[{i}]")?;
                    for (mask, field) in [
                        (0x100, "duration"),
                        (0x200, "size"),
                        (0x400, "flags"),
                        (0x800, "composition offset"),
                    ] {
                        if flags & mask != 0 {
                            let raw = r.long()?;
                            let value = if mask == 0x800 && v == 1 {
                                i64::from(raw as i32)
                            } else {
                                i64::from(raw)
                            };
                            write!(self.out, " {field}={value}")?;
                        }
                    }
                    writeln!(self.out)?;
                }
                b"stts" => writeln!(
                    self.out,
                    "{p}[{i}] : cnt={}, delta={}",
                    r.long()?,
                    r.long()?
                )?,
                b"ctts" => {
                    let (count, raw) = (r.long()?, r.long()?);
                    let offset = if v == 1 {
                        i64::from(raw as i32)
                    } else {
                        i64::from(raw)
                    };
                    writeln!(self.out, "{p}[{i}] : cnt={count}, offset={offset}")?;
                }
                b"stsc" => writeln!(
                    self.out,
                    "{p}[{i}]\n{p}  first chunk: {}\n{p}  samples per chunk: {}\n{p}  sample description index: {}",
                    r.long()?,
                    r.long()?,
                    r.long()?
                )?,
                b"stsz" | b"stss" => writeln!(self.out, "{p}[{i}] : {}", r.long()?)?,
                b"stco" | b"co64" => writeln!(
                    self.out,
                    "{p}[{i}] : 0x{:x}",
                    r.uint(if key == b"stco" { 4 } else { 8 })?
                )?,
                b"elst" => {
                    let length = r.uint(wide)?;
                    let raw = r.uint(wide)?;
                    let start = if wide == 4 {
                        i64::from(raw as i32)
                    } else {
                        raw as i64
                    };
                    let rate = f64::from(r.long()? as i32) / 65536.;
                    writeln!(
                        self.out,
                        "{p}[{i}] duration={length} media time={start} rate={rate}"
                    )?;
                }
                _ => return Err(invalid()),
            }
        }
        self.tail(p, n)
    }
}
