// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pair two canonical single-image files without re-encoding their payloads.
use crate::ItemError::{Invalid, Limit, Unsupported};
use crate::boxes::{Reader, Result};

const MAX_BYTES: usize = 256 << 20;
const HANDLER: &[u8] = b"\0\0\0\0\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0";
const PRIMARY: &[u8] = b"\0\0\0\0\0\x01";
const AV1_ALPHA: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0";
const HEVC_ALPHA: &[u8] = b"urn:mpeg:hevc:2015:auxid:1\0";

// Accept only the layout emitted by SingleImage. In particular, skipping an
// unrecognised box or silently dropping a property could change the result.
fn expect(r: &mut Reader<'_>, bytes: &[u8]) -> Result<()> {
    if r.take(bytes.len())? != bytes {
        return Err(Unsupported("single image layout"));
    }
    Ok(())
}

fn child<'a>(r: &mut Reader<'a>, kind: &[u8; 4]) -> Result<&'a [u8]> {
    let size = r.uint(4)?.checked_sub(8).ok_or(Invalid("box size"))?;
    expect(r, kind)?;
    r.take(size)
}

fn check_config(config: &[u8], av1: bool, chroma: u8) -> Result<()> {
    if av1 {
        let (profile, flags) = match chroma {
            0 => (0, 0x1c),
            1 => (0, 0x0c),
            _ => (1, 0x02),
        };
        if !matches!(config, [0x81, level, format, 0] if level >> 5 == profile && *format == flags)
        {
            return Err(Invalid("av1C format"));
        }
    } else {
        let mut r = Reader(config);
        let header = r.take(23)?;
        if header[0] != 1
            || header[16..19] != [0xfc | chroma, 0xf8, 0xf8]
            || header[21] & 3 != 3
            || header[22] != 3
        {
            return Err(Invalid("hvcC format"));
        }
        for kind in 32..=34 {
            expect(&mut r, &[0x40 | kind, 0, 1])?;
            let len = r.uint(2)?;
            if !r.take(len)?.starts_with(&[kind << 1, 1]) {
                return Err(Invalid("HEVC parameter set"));
            }
        }
        r.end()?;
    }
    Ok(())
}

// SingleImage pads to the right and bottom and places the clean aperture
// at the upper-left. No other transforms are accepted.
fn dimensions(ispe: &[u8], clap: Option<&[u8]>) -> Result<(u32, u32)> {
    let mut r = Reader(ispe);
    expect(&mut r, &[0; 4])?;
    let w = r.uint(4)? as u32;
    let h = r.uint(4)? as u32;
    r.end()?;
    if w == 0 || h == 0 || w.max(h) > i32::MAX as u32 {
        return Err(Invalid("image dimensions"));
    }
    let Some(clap) = clap else {
        return Ok((w, h));
    };
    let mut r = Reader(clap);
    let width = r.uint(4)? as u32;
    expect(&mut r, &1u32.to_be_bytes())?;
    let height = r.uint(4)? as u32;
    for field in [1, width.wrapping_sub(w), 2, height.wrapping_sub(h), 2] {
        expect(&mut r, &field.to_be_bytes())?;
    }
    r.end()?;
    if width == 0 || height == 0 || width > w || height > h || (width, height) == (w, h) {
        return Err(Invalid("image aperture"));
    }
    Ok((width, height))
}

struct Source<'a> {
    ftyp: &'a [u8],
    kind: [u8; 4],
    ipco: &'a [u8],
    associations: &'a [u8],
    config: &'a [u8],
    ispe_index: u8,
    ispe: &'a [u8],
    clap: Option<&'a [u8]>,
    packet: &'a [u8],
}

impl<'a> Source<'a> {
    fn parse(file: &'a [u8], alpha: bool) -> Result<Self> {
        if file.len() > MAX_BYTES {
            return Err(Limit);
        }
        let mut root = Reader(file);
        let ftyp = child(&mut root, b"ftyp")?;
        let mut meta = Reader(child(&mut root, b"meta")?);
        let packet = child(&mut root, b"mdat")?;
        root.end()?;
        if packet.is_empty() {
            return Err(Invalid("empty image packet"));
        }
        expect(&mut meta, &[0; 4])?;
        if child(&mut meta, b"hdlr")? != HANDLER {
            return Err(Unsupported("image handler"));
        }
        let mut loc = Reader(child(&mut meta, b"iloc")?);
        expect(&mut loc, &[0, 0, 0, 0, 0x44, 0x40, 0, 1, 0, 1, 0, 0])?;
        expect(
            &mut loc,
            &((file.len() - packet.len()) as u32).to_be_bytes(),
        )?;
        expect(&mut loc, &[0, 1, 0, 0, 0, 0])?;
        expect(&mut loc, &(packet.len() as u32).to_be_bytes())?;
        loc.end()?;
        let mut info = Reader(child(&mut meta, b"iinf")?);
        expect(&mut info, &[0, 0, 0, 0, 0, 1])?;
        let mut entry = Reader(child(&mut info, b"infe")?);
        info.end()?;
        expect(&mut entry, &[2, 0, 0, 0, 0, 1, 0, 0])?;
        let kind = entry.fourcc()?;
        if entry.0 != [0] || child(&mut meta, b"pitm")? != PRIMARY {
            return Err(Unsupported("single image entry"));
        }
        let mut iprp = Reader(child(&mut meta, b"iprp")?);
        meta.end()?;
        let ipco = child(&mut iprp, b"ipco")?;
        let mut ipma = Reader(child(&mut iprp, b"ipma")?);
        iprp.end()?;

        let av1 = &kind == b"av01";
        if !av1 && &kind != b"hvc1" {
            return Err(Unsupported("alpha codec"));
        }
        let mut props = Reader(ipco);
        let config = child(&mut props, if av1 { b"av1C" } else { b"hvcC" })?;
        let has_profile = props.0.get(4..8) == Some(b"colr");
        let chroma = if alpha {
            0
        } else if has_profile {
            3
        } else {
            1
        };
        check_config(config, av1, chroma)?;
        if alpha || has_profile {
            // A monochrome input's temporary NCLX is not a colour profile
            // of the resulting auxiliary. Only the colour item's is kept.
            let matrix = if alpha { 6 } else { 0 };
            if child(&mut props, b"colr")? != [b'n', b'c', b'l', b'x', 0, 1, 0, 13, 0, matrix, 128]
            {
                return Err(Unsupported("alpha pair colour profile"));
            }
        }
        let ispe = child(&mut props, b"ispe")?;
        let clap = if !av1 && props.0.get(4..8) == Some(b"clap") {
            Some(child(&mut props, b"clap")?)
        } else {
            None
        };
        let (w, h) = dimensions(ispe, clap)?;
        let expected_brand: &[u8] = if av1 {
            b"avif\0\0\0\0mif1avifmiaf"
        } else if chroma != 1 {
            b"heix\0\0\0\0mif1heixmiaf"
        } else if (w | h) & 1 == 0 {
            b"heic\0\0\0\0mif1heicmiaf"
        } else {
            b"heic\0\0\0\0mif1heic"
        };
        if ftyp != expected_brand {
            return Err(Unsupported("single image brand"));
        }
        let depths: &[u8] = if alpha {
            &[0, 0, 0, 0, 1, 8]
        } else {
            &[0, 0, 0, 0, 3, 8, 8, 8]
        };
        if child(&mut props, b"pixi")? != depths {
            return Err(Invalid("alpha pair pixel depths"));
        }
        props.end()?;

        expect(&mut ipma, &[0, 0, 0, 0, 0, 0, 0, 1, 0, 1])?;
        let associations = ipma.0;
        let ispe_index = 2 + u8::from(has_profile);
        let count = ispe_index + 1 + u8::from(clap.is_some());
        expect(&mut ipma, &[count, 0x81])?;
        if has_profile {
            expect(&mut ipma, &[2])?;
        }
        expect(&mut ipma, &[ispe_index, count])?;
        if clap.is_some() {
            expect(&mut ipma, &[0x80 | (ispe_index + 1)])?;
        }
        ipma.end()?;
        Ok(Self {
            ftyp,
            kind,
            ipco,
            associations,
            config,
            ispe_index,
            ispe,
            clap,
            packet,
        })
    }
}

fn atom(out: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let pos = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    body(out);
    let size = (out.len() - pos) as u32;
    out[pos..pos + 4].copy_from_slice(&size.to_be_bytes());
}

/// Combine a colour image and a full-range, 8-bit monochrome opacity plane.
/// Inputs must use the exact single-image layout of this crate's RGB8 or
/// lossless GBR and monochrome encoders, with the same codec, dimensions
/// and crop. The auxiliary plane's temporary 1/13/6 profile is removed.
/// This checks the container and configuration records, not coded pixels.
/// Set `premultiplied` only if the colour samples were already multiplied
/// by opacity. No samples are changed. The output is limited to 256 MiB.
pub fn mux_alpha(color_file: &[u8], alpha_file: &[u8], premultiplied: bool) -> Result<Vec<u8>> {
    let color = Source::parse(color_file, false)?;
    let alpha = Source::parse(alpha_file, true)?;
    if color.kind != alpha.kind || color.ispe != alpha.ispe || color.clap != alpha.clap {
        return Err(Invalid("alpha pair layout"));
    }
    let av1 = &color.kind == b"av01";
    let urn = if av1 { AV1_ALPHA } else { HEVC_ALPHA };
    let crop = u8::from(color.clap.is_some());
    // Added iloc record, infe, configuration header, pixi, auxC header,
    // ipma record and iref, with one extra association for a shared clap.
    let added = 18
        + 21
        + 8
        + 14
        + 12
        + 7
        + 26
        + usize::from(crop)
        + 14 * usize::from(premultiplied)
        + urn.len()
        + alpha.config.len()
        + alpha.packet.len();
    let size = color_file.len() + added;
    if size > MAX_BYTES {
        return Err(Limit);
    }
    let start = size - color.packet.len() - alpha.packet.len();
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(|_| Limit)?;
    atom(&mut out, b"ftyp", |out| out.extend_from_slice(color.ftyp));
    atom(&mut out, b"meta", |out| {
        out.extend_from_slice(&[0; 4]);
        atom(out, b"hdlr", |out| out.extend_from_slice(HANDLER));
        atom(out, b"iloc", |out| {
            out.extend_from_slice(&[0, 0, 0, 0, 0x44, 0x40, 0, 2]);
            let mut offset = start;
            for (id, packet) in [(1, color.packet), (2, alpha.packet)] {
                out.extend_from_slice(&[0, id, 0, 0]);
                out.extend_from_slice(&(offset as u32).to_be_bytes());
                out.extend_from_slice(&[0, 1, 0, 0, 0, 0]);
                out.extend_from_slice(&(packet.len() as u32).to_be_bytes());
                offset += packet.len();
            }
        });
        atom(out, b"iinf", |out| {
            out.extend_from_slice(&[0, 0, 0, 0, 0, 2]);
            for id in [1, 2] {
                atom(out, b"infe", |out| {
                    out.extend_from_slice(&[2, 0, 0, 0, 0, id, 0, 0]);
                    out.extend_from_slice(&color.kind);
                    out.push(0);
                });
            }
        });
        atom(out, b"pitm", |out| out.extend_from_slice(PRIMARY));
        atom(out, b"iprp", |out| {
            atom(out, b"ipco", |out| {
                out.extend_from_slice(color.ipco);
                atom(out, if av1 { b"av1C" } else { b"hvcC" }, |out| {
                    out.extend_from_slice(alpha.config)
                });
                atom(out, b"pixi", |out| {
                    out.extend_from_slice(&[0, 0, 0, 0, 1, 8])
                });
                atom(out, b"auxC", |out| {
                    out.extend_from_slice(&[0; 4]);
                    out.extend_from_slice(urn);
                });
            });
            atom(out, b"ipma", |out| {
                out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 2, 0, 1]);
                out.extend_from_slice(color.associations);
                let config = color.associations[0] + 1;
                out.extend_from_slice(&[
                    0,
                    2,
                    4 + crop,
                    0x80 | config,
                    color.ispe_index,
                    config + 1,
                    0x80 | (config + 2),
                ]);
                if crop != 0 {
                    out.push(0x80 | (color.ispe_index + 1));
                }
            });
        });
        atom(out, b"iref", |out| {
            out.extend_from_slice(&[0; 4]);
            atom(out, b"auxl", |out| {
                out.extend_from_slice(&[0, 2, 0, 1, 0, 1])
            });
            if premultiplied {
                atom(out, b"prem", |out| {
                    out.extend_from_slice(&[0, 1, 0, 1, 0, 2])
                });
            }
        });
    });
    atom(&mut out, b"mdat", |out| {
        out.extend_from_slice(color.packet);
        out.extend_from_slice(alpha.packet);
    });
    debug_assert_eq!(out.len(), size);
    Ok(out)
}
