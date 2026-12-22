// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pair two canonical single-image files without re-encoding their payloads.
use crate::ItemError::{Invalid, Limit, Unsupported};
use crate::boxes::{Reader, Result};
use crate::{BoxView, Boxes};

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
    chroma: u8,
    visible: (u32, u32),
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
            return Err(Unsupported("image pair codec"));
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
                return Err(Unsupported("image pair colour profile"));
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
            return Err(Invalid("image pair pixel depths"));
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
            chroma,
            visible: (w, h),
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
/// This checks the container and configuration records without decoding.
/// Set `premultiplied` only if the colour samples were already multiplied
/// by opacity. No samples are changed. The output is limited to 256 MiB.
pub fn mux_alpha(color_file: &[u8], alpha_file: &[u8], premultiplied: bool) -> Result<Vec<u8>> {
    mux_pair(color_file, alpha_file, Pair::Alpha(premultiplied))
}

/// Combine two independently encoded RGB8 images. The first file becomes
/// item 1, the second item 2. Select one of these IDs as the primary image.
/// Both files must use this crate's single-image layout, the same codec,
/// and the same sampling (lossy 4:2:0 or lossless GBR). Encoded dimensions,
/// apertures and payloads are preserved. Output is limited to 256 MiB.
pub fn mux_collection(first_file: &[u8], second_file: &[u8], primary_id: u32) -> Result<Vec<u8>> {
    if !matches!(primary_id, 1 | 2) {
        return Err(Invalid("primary image id"));
    }
    mux_pair(first_file, second_file, Pair::Collection(primary_id as u8))
}

/// Attach an already encoded thumbnail (item 2) to a primary image (item 1).
/// Both visible dimensions must be strictly smaller. The caller supplies the
/// thumbnail pixels. Input layouts and limits are as for [`mux_collection`].
pub fn mux_thumbnail(color_file: &[u8], thumb_file: &[u8]) -> Result<Vec<u8>> {
    mux_pair(color_file, thumb_file, Pair::Thumbnail)
}

#[derive(Clone, Copy)]
enum Pair {
    Alpha(bool),
    Collection(u8),
    Thumbnail,
}

// The first property table is retained verbatim. Each canonical input has
// at most five properties (config, optional colr, ispe, optional clap, pixi).
// New properties are appended in box order. Associations have their own
// order and carry essential flags, so remap those indices separately.
struct Extra<'a> {
    properties: [Option<BoxView<'a>>; 5],
    associations: [u8; 6],
}

impl<'a> Extra<'a> {
    fn merge(first: &Source<'_>, second: &Source<'a>, alpha: bool) -> Result<Self> {
        let mut properties = [None; 5];
        let mut indices = [0u8; 6];
        let mut last = first.associations[0];
        for (pos, prop) in Boxes::new(second.ipco).enumerate() {
            let prop = prop?;
            if alpha && &prop.kind == b"colr" {
                continue;
            }
            let mut shared = None;
            for (index, other) in Boxes::new(first.ipco).enumerate() {
                let other = other?;
                if prop.kind == other.kind && prop.payload == other.payload {
                    shared = Some(index as u8 + 1);
                    break;
                }
            }
            indices[pos + 1] = shared.unwrap_or_else(|| {
                properties[pos] = Some(prop);
                last += 1;
                last
            });
        }
        let mut associations = [0u8; 6];
        let mut n = 0;
        for &entry in &second.associations[1..] {
            let old = entry & 0x7f;
            if alpha && old == 2 {
                continue; // temporary monochrome colr
            }
            n += 1;
            associations[n] = (entry & 0x80) | indices[old as usize];
            if alpha && old == second.associations[0] {
                // Essential auxC follows pixi in association order, before clap.
                n += 1;
                associations[n] = 0x80 | (last + 1);
            }
        }
        associations[0] = n as u8;
        Ok(Self {
            properties,
            associations,
        })
    }

    fn associations(&self) -> &[u8] {
        &self.associations[..=self.associations[0] as usize]
    }
}

fn mux_pair(first_file: &[u8], second_file: &[u8], pair: Pair) -> Result<Vec<u8>> {
    let alpha = matches!(pair, Pair::Alpha(_));
    let first = Source::parse(first_file, false)?;
    let second = Source::parse(second_file, alpha)?;
    if first.kind != second.kind || (!alpha && first.chroma != second.chroma) {
        return Err(Invalid("image pair layout"));
    }
    let primary = match pair {
        Pair::Alpha(_) => {
            if first.ispe != second.ispe || first.clap != second.clap {
                return Err(Invalid("alpha pair layout"));
            }
            1
        }
        Pair::Thumbnail => {
            if second.visible.0 >= first.visible.0 || second.visible.1 >= first.visible.1 {
                return Err(Invalid("thumbnail dimensions"));
            }
            1
        }
        Pair::Collection(id) => id,
    };
    // libheif derives compatible brands from the selected primary. In
    // particular, odd 4:2:0 HEIC dimensions affect the miaf brand.
    let ftyp = if primary == 1 {
        first.ftyp
    } else {
        second.ftyp
    };
    let extra = Extra::merge(&first, &second, alpha)?;
    let urn = if &first.kind == b"av01" {
        AV1_ALPHA
    } else {
        HEVC_ALPHA
    };
    let reference_size = match pair {
        Pair::Collection(_) => 0,
        Pair::Thumbnail => 26,
        Pair::Alpha(premultiplied) => 26 + 14 * usize::from(premultiplied),
    };
    let properties_size: usize = extra
        .properties
        .iter()
        .flatten()
        .map(|p| 8 + p.payload.len())
        .sum();
    // New iloc record, infe, properties, ipma record, references and data.
    let size = first_file.len() - first.ftyp.len()
        + ftyp.len()
        + 18
        + 21
        + properties_size
        + if alpha { 12 + urn.len() } else { 0 }
        + 2
        + extra.associations().len()
        + reference_size
        + second.packet.len();
    if size > MAX_BYTES {
        return Err(Limit);
    }
    let start = size - first.packet.len() - second.packet.len();
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(|_| Limit)?;
    atom(&mut out, b"ftyp", |out| out.extend_from_slice(ftyp));
    atom(&mut out, b"meta", |out| {
        out.extend_from_slice(&[0; 4]);
        atom(out, b"hdlr", |out| out.extend_from_slice(HANDLER));
        atom(out, b"iloc", |out| {
            out.extend_from_slice(&[0, 0, 0, 0, 0x44, 0x40, 0, 2]);
            let mut offset = start;
            for (id, packet) in [(1, first.packet), (2, second.packet)] {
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
                    out.extend_from_slice(&first.kind);
                    out.push(0);
                });
            }
        });
        atom(out, b"pitm", |out| {
            out.extend_from_slice(&[0, 0, 0, 0, 0, primary])
        });
        atom(out, b"iprp", |out| {
            atom(out, b"ipco", |out| {
                out.extend_from_slice(first.ipco);
                for property in extra.properties.iter().flatten() {
                    atom(out, &property.kind, |out| {
                        out.extend_from_slice(property.payload)
                    });
                }
                if alpha {
                    atom(out, b"auxC", |out| {
                        out.extend_from_slice(&[0; 4]);
                        out.extend_from_slice(urn);
                    });
                }
            });
            atom(out, b"ipma", |out| {
                out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 2, 0, 1]);
                out.extend_from_slice(first.associations);
                out.extend_from_slice(&[0, 2]);
                out.extend_from_slice(extra.associations());
            });
        });
        if reference_size != 0 {
            atom(out, b"iref", |out| {
                out.extend_from_slice(&[0; 4]);
                atom(out, if alpha { b"auxl" } else { b"thmb" }, |out| {
                    out.extend_from_slice(&[0, 2, 0, 1, 0, 1])
                });
                if matches!(pair, Pair::Alpha(true)) {
                    atom(out, b"prem", |out| {
                        out.extend_from_slice(&[0, 1, 0, 1, 0, 2])
                    });
                }
            });
        }
    });
    atom(&mut out, b"mdat", |out| {
        out.extend_from_slice(first.packet);
        out.extend_from_slice(second.packet);
    });
    debug_assert_eq!(out.len(), size);
    Ok(out)
}
