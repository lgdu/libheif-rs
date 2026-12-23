// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opt-in support for OPPO's indexed local JPEG gain map. A JPEG in the
//! retained source image or a watermark describes a different rendition.
use super::{
    Error, ImageIndex, IsoGainMapMetadata, MAX_ITEM_BYTES, Reader, Result, children, item_data,
    required, visit_associations,
};

/// A privately indexed, full-colour JPEG gain map for an OPPO HEIC grid.
/// The metadata is translated from the local gain parameters, not a HEIF
/// `tmap`. Each component of the decoded RGB8 map supplies its own gain.
#[derive(Debug)]
pub struct OppoGainMap<'a> {
    /// HEIF bytes through the end of the media data box.
    pub heif: &'a [u8],
    /// Standalone, orientation-aligned, 8-bit 4:4:4 JFIF gain image.
    pub jpeg: &'a [u8],
    pub width: u32,
    pub height: u32,
    /// Common ICC profile associated with the primary grid's HEVC tiles.
    pub icc_profile: &'a [u8],
    pub metadata: IsoGainMapMetadata,
    source: Option<&'a [u8]>,
}

const BAD_INDEX: Error = Error::Invalid("OPPO jxrs directory");
const BAD_IMAGE: Error = Error::Invalid("OPPO JPEG");
const BAD_PARAMS: Error = Error::Invalid("OPPO local gain parameters");
const BAD_EXIF: Error = Error::Invalid("OPPO primary Exif");

impl<'a> ImageIndex<'a> {
    /// Inspect the explicit local OPPO gain-map record. Absence is not a
    /// reason to search arbitrary media or metadata for another JPEG.
    pub fn oppo_gain_map(&self) -> Result<Option<OppoGainMap<'a>>> {
        OppoGainMap::parse(self.file)
    }
}

impl<'a> OppoGainMap<'a> {
    /// Read the two observed OPPO v1 local gain-map layouts.
    /// Requires one untransformed HEVC grid and a half-resolution map.
    /// The APP1 variant uses stored coordinates for unspecified orientation
    /// only when both TIFF and Exif dimensions match the HEIF grid. No JPEG decompression is performed.
    pub fn parse(file: &'a [u8]) -> Result<Option<Self>> {
        let Some(trailer) = Trailer::parse(file)? else {
            return Ok(None);
        };
        // Parse only the ISO BMFF prefix. No item may refer into a
        // diagnostic record, private gain map, source JPEG or directory.
        let index = ImageIndex::parse(trailer.heif)?;
        if index.top_level_images().count() != 1 || index.tmap_pair()?.is_some() {
            return Err(Error::Unsupported("ambiguous OPPO primary"));
        }
        let grid = index.grid()?;
        if !grid.orientation.is_empty()
            || grid.clean_aperture.is_some()
            || grid.has_auxiliary
            || grid
                .tiles
                .iter()
                .any(|t| &t.kind != b"hvc1" || t.has_transform)
        {
            return Err(Error::Unsupported("OPPO grid layout"));
        }
        check_exif(&index, trailer.qti, [grid.width, grid.height])?;
        let icc_profile = common_profile(&index, &grid)?;
        let header = Jpeg::read(trailer.jpeg, true)?;
        if (2 * header.width, 2 * header.height) != (grid.width, grid.height) {
            return Err(Error::Invalid("OPPO gain map dimensions"));
        }
        Ok(Some(Self {
            heif: trailer.heif,
            jpeg: trailer.jpeg,
            width: header.width,
            height: header.height,
            icc_profile,
            metadata: parameters(trailer.info)?,
            source: trailer.source,
        }))
    }

    /// Inspect ISO 21496-1 APP2 metadata from the separate retained
    /// source JPEG. Its pixels may have a different orientation, crop
    /// or processing history. Never apply this record to the HEIF grid.
    pub fn source_metadata(&self) -> Result<Option<IsoGainMapMetadata>> {
        let Some(source) = self.source else {
            return Ok(None);
        };
        let first = Jpeg::read(source, false)?;
        if first.iso.is_none() {
            return Ok(None);
        }
        source_metadata(source, first).map(Some)
    }
}

fn common_profile<'a>(index: &ImageIndex<'a>, grid: &super::Grid<'a>) -> Result<&'a [u8]> {
    let bad = Error::Invalid("OPPO tile ICC profile");
    let mut profile = grid.icc_profile;
    // grid() has already validated each property association. Require one
    // identical colour profile on every tile, including partial edges.
    visit_associations(required(index.meta, b"iprp")?, |id, assoc| {
        if !grid.tiles.iter().any(|t| t.id == id) {
            return Ok(());
        }
        let mut fields = Reader(assoc.fields);
        let mask = (1 << (8 * assoc.bytes - 1)) - 1;
        while !fields.0.is_empty() {
            let key = fields.uint(assoc.bytes)? & mask;
            if key == 0 {
                continue;
            }
            let p = assoc.props.get(key - 1).and_then(|v| *v).ok_or(bad)?;
            if &p.kind == b"colr" && p.payload.starts_with(b"prof") {
                let bytes = &p.payload[4..];
                if bytes.is_empty() || bytes.len() > 65536 || profile.is_some_and(|q| q != bytes) {
                    return Err(bad);
                }
                profile = Some(bytes);
                return Ok(());
            }
        }
        Err(bad)
    })?;
    profile.ok_or(bad)
}

fn check_exif(index: &ImageIndex<'_>, qti: bool, dimensions: [u32; 2]) -> Result<()> {
    let mut ids = index.references().filter(|r| {
        &r.kind == b"cdsc"
            && r.to == index.primary_id()
            && index
                .item(r.from)
                .is_some_and(|i| &i.kind == b"Exif" && !i.protected)
    });
    let id = ids.next().ok_or(BAD_EXIF)?.from;
    if ids.next().is_some() {
        return Err(BAD_EXIF);
    }
    let data = item_data(index.file, index.meta, id as usize, 1 << 20)?;
    // QTI files carry a bare Exif record with normal orientation. The
    // other variant carries a complete APP1 segment followed by other
    // application segments. Bound all TIFF offsets to APP1 alone.
    let tiff = if qti {
        data.strip_prefix(b"\0\0\0\x06Exif\0\0").ok_or(BAD_EXIF)?
    } else {
        let app = data.strip_prefix(b"\0\0\0\x0a\xff\xe1").ok_or(BAD_EXIF)?;
        let len = Reader(app).uint(2)?;
        app.get(2..len)
            .and_then(|v| v.strip_prefix(b"Exif\0\0"))
            .ok_or(BAD_EXIF)?
    };
    let mut r = Reader(tiff.strip_prefix(b"II*\0\x08\0\0\0").ok_or(BAD_EXIF)?);
    let n = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
    let (mut make, mut orientation) = (false, false);
    let (mut dims, mut exif) = ([None; 2], None);
    for _ in 0..n {
        let entry = r.take(12)?;
        let value = u32::from_le_bytes(entry[8..].try_into().unwrap());
        match &entry[..2] {
            b"\x0f\x01" => {
                let len = if qti { 5 } else { 32 };
                let name = tiff
                    .get(value as usize..)
                    .and_then(|v| v.get(..len))
                    .ok_or(BAD_EXIF)?;
                if make
                    || entry[2..8] != [2, 0, len as u8, 0, 0, 0]
                    || !name.starts_with(b"OPPO\0")
                    || name[5..].iter().any(|&b| b != 0)
                {
                    return Err(BAD_EXIF);
                }
                make = true;
            }
            b"\x12\x01" => {
                if orientation || &entry[2..8] != b"\x03\0\x01\0\0\0" || value != u32::from(qti) {
                    return Err(Error::Unsupported("OPPO Exif orientation"));
                }
                orientation = true;
            }
            b"\x00\x01" | b"\x01\x01" if !qti => {
                if &entry[2..8] != b"\x03\0\x01\0\0\0"
                    || value > u16::MAX as u32
                    || dims[entry[0] as usize].replace(value).is_some()
                {
                    return Err(BAD_EXIF);
                }
            }
            b"\x69\x87" if !qti => {
                if &entry[2..8] != b"\x04\0\x01\0\0\0" || exif.is_some() {
                    return Err(BAD_EXIF);
                }
                exif = Some(value as usize);
            }
            _ => {}
        }
    }
    if !make || !orientation {
        return Err(BAD_EXIF);
    }
    if !qti {
        let mut r = Reader(tiff.get(exif.ok_or(BAD_EXIF)?..).ok_or(BAD_EXIF)?);
        let n = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
        let mut pixels = [None; 2];
        for _ in 0..n {
            let entry = r.take(12)?;
            if matches!(&entry[..2], b"\x02\xa0" | b"\x03\xa0") {
                let v = u32::from_le_bytes(entry[8..].try_into().unwrap());
                if &entry[2..8] != b"\x04\0\x01\0\0\0"
                    || pixels[entry[0] as usize - 2].replace(v).is_some()
                {
                    return Err(BAD_EXIF);
                }
            }
        }
        if dims != dimensions.map(Some) || pixels != dims {
            return Err(Error::Invalid("OPPO Exif dimensions"));
        }
    }
    Ok(())
}

struct Trailer<'a> {
    qti: bool,
    heif: &'a [u8],
    jpeg: &'a [u8],
    info: &'a [u8],
    source: Option<&'a [u8]>,
}

// The observed directory uses one canonical ASCII encoding. Reject other
// versions, escaping, duplicate keys and names, and overlapping payloads.
struct Directory<'a>(&'a [u8]);

impl<'a> Directory<'a> {
    fn expect(&mut self, token: &[u8]) -> Result<()> {
        self.0 = self.0.strip_prefix(token).ok_or(BAD_INDEX)?;
        Ok(())
    }

    fn number(&mut self) -> Result<usize> {
        let n = self.0.iter().take_while(|x| x.is_ascii_digit()).count();
        if !(1..=10).contains(&n) || self.0[0] == b'0' {
            return Err(BAD_INDEX);
        }
        let value = std::str::from_utf8(&self.0[..n])
            .map_err(|_| BAD_INDEX)?
            .parse::<u32>()
            .map_err(|_| BAD_INDEX)?;
        self.0 = &self.0[n..];
        Ok(value as usize)
    }

    fn entry(&mut self) -> Result<(&'a [u8], usize, usize)> {
        self.expect(b"{\"length\":")?;
        let len = self.number()?;
        self.expect(b",\"name\":\"")?;
        let n = self.0.iter().position(|&b| b == b'"').ok_or(BAD_INDEX)?;
        let name = &self.0[..n];
        if !(1..=96).contains(&n)
            || !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
        {
            return Err(BAD_INDEX);
        }
        self.0 = &self.0[n..];
        self.expect(b"\",\"offset\":")?;
        let offset = self.number()?;
        self.expect(b",\"version\":1}")?;
        Ok((name, offset, len))
    }
}

impl<'a> Trailer<'a> {
    fn parse(file: &'a [u8]) -> Result<Option<Self>> {
        let Some(footer) = file.last_chunk::<9>() else {
            return Ok(None);
        };
        if &footer[..5] != b"\0jxrs" {
            return Ok(None);
        }
        let size = u32::from_le_bytes(footer[5..].try_into().unwrap()) as usize;
        if !(11..=65536).contains(&size) || file.len() > MAX_ITEM_BYTES {
            return Err(Error::Limit);
        }
        let start = file.len().checked_sub(size).ok_or(BAD_INDEX)?;
        let mut dir = Directory(&file[start..file.len() - 9]);
        dir.expect(b"[")?;
        let mut entries = Vec::new();
        loop {
            if entries.len() >= 128 {
                return Err(Error::Limit);
            }
            let (name, offset, len) = dir.entry()?;
            if entries.iter().any(|&(k, _, _)| k == name) || len > offset || offset > start {
                return Err(BAD_INDEX);
            }
            entries.push((name, offset, len));
            if dir.0 == b"]" {
                break;
            }
            dir.expect(b",")?;
        }
        entries.sort_unstable_by_key(|&(_, offset, _)| offset);
        let (mut jpeg, mut info, mut source) = (None, None, None);
        let mut end = start;
        let mut private = None;
        for (name, offset, len) in entries {
            let begin = start - offset;
            if begin + len != end {
                return Err(BAD_INDEX);
            }
            let data = &file[begin..end];
            match name {
                b"local.uhdr.gainmap.data" => jpeg = Some(data),
                b"local.uhdr.gainmap.info" => info = Some(data),
                b"src.image" => source = Some(data),
                b"private.emptyspace" => private = Some((begin, len)),
                _ => {}
            }
            end = begin;
        }
        if jpeg.is_none() && info.is_none() {
            return Ok(None);
        }
        // The first private block encloses the complete tail as a BMFF
        // box, optionally preceded by one QTI diagnostic box.
        let mut prefix = children(&file[..end]);
        let media = prefix
            .find_map(|v| match v {
                Ok(b) if &b.kind == b"mdat" => Some(Ok(b)),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            })
            .ok_or(BAD_INDEX)??;
        let qti = if let Some(diag) = prefix.next() {
            let diag = diag?;
            if &diag.kind != b"QTI "
                || !diag.payload.starts_with(b"Debug Metadata\0")
                || prefix.next().is_some()
            {
                return Err(BAD_INDEX);
            }
            true
        } else {
            false
        };
        if private != Some((end, 4))
            || file[end..start].get(..4) != Some(&((file.len() - end) as u32).to_be_bytes())
        {
            return Err(BAD_INDEX);
        }
        Ok(Some(Self {
            qti,
            heif: &file[..media.payload_offset + media.payload.len()],
            jpeg: jpeg.ok_or(BAD_INDEX)?,
            info: info.ok_or(BAD_INDEX)?,
            source,
        }))
    }
}

fn parameters(info: &[u8]) -> Result<IsoGainMapMetadata> {
    let mut values = [0f64; 20];
    if info.len() != values.len() * 4 {
        return Err(BAD_PARAMS);
    }
    for (out, bytes) in values.iter_mut().zip(info.chunks_exact(4)) {
        *out = f64::from(f32::from_le_bytes(bytes.try_into().unwrap()));
    }
    let v = values;
    // Only the observed direct SDR-to-HDR profile is supported. The local
    // values are linear ratios, whereas ISO gain and headroom use stops.
    if v[..4] != [1.; 4]
        || !(1.0 < v[17] && v[17] <= 128.)
        || v[4..7] != [v[17]; 3]
        || v[7..10] != [1.; 3]
        || v[10..16] != [0.; 6]
        || v[16] != 1.
        || v[18] != v[17]
        || v[19] != 0.
    {
        return Err(BAD_PARAMS);
    }
    let stops = v[17].log2();
    Ok(IsoGainMapMetadata {
        channels: 3,
        use_base_colour_space: true,
        base_hdr_headroom: 0.,
        alternate_hdr_headroom: stops,
        gain_map_min: [0.; 3],
        gain_map_max: [stops; 3],
        gamma: [1.; 3],
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
    })
}

struct Jpeg<'a> {
    width: u32,
    height: u32,
    iso: Option<&'a [u8]>,
    mpf: Option<(usize, &'a [u8])>,
}

impl<'a> Jpeg<'a> {
    // Length-delimited baseline JPEG header, never a substring search.
    // The codec remains responsible for decoding the entropy-coded scan.
    fn read(data: &'a [u8], local: bool) -> Result<Self> {
        if !data.ends_with(b"\xff\xd9") {
            return Err(BAD_IMAGE);
        }
        let mut r = Reader(data.strip_prefix(b"\xff\xd8").ok_or(BAD_IMAGE)?);
        let mut header = Self {
            width: 0,
            height: 0,
            iso: None,
            mpf: None,
        };
        let mut jfif = false;
        for _ in 0..64 {
            let tag = r.uint(2)?;
            let len = r.uint(2)?.checked_sub(2).ok_or(BAD_IMAGE)?;
            let payload = r.take(len)?;
            match tag {
                0xffe0 if !jfif && payload.starts_with(b"JFIF\0") => jfif = true,
                0xffc0 if header.width == 0 => {
                    let mut frame = Reader(payload);
                    if frame.uint(1)? != 8 {
                        return Err(BAD_IMAGE);
                    }
                    header.height = frame.uint(2)? as u32;
                    header.width = frame.uint(2)? as u32;
                    if header.width == 0
                        || header.height == 0
                        || (local && frame.0 != b"\x03\x01\x11\0\x02\x11\x01\x03\x11\x01")
                    {
                        return Err(BAD_IMAGE);
                    }
                }
                0xffdb | 0xffc4 => {}
                0xffe1 if !local => {}
                0xffe2 if !local => {
                    if let Some(iso) = payload.strip_prefix(b"urn:iso:std:iso:ts:21496:-1\0") {
                        if header.iso.replace(iso).is_some() {
                            return Err(BAD_IMAGE);
                        }
                    } else if let Some(mpf) = payload.strip_prefix(b"MPF\0") {
                        let start = data.len() - r.0.len() - mpf.len();
                        if header.mpf.replace((start, mpf)).is_some() {
                            return Err(BAD_IMAGE);
                        }
                    }
                }
                0xffda if jfif && header.width != 0 && r.0.len() > 2 => {
                    if local && payload != b"\x03\x01\0\x02\x11\x03\x11\0\x3f\0" {
                        return Err(BAD_IMAGE);
                    }
                    return Ok(header);
                }
                _ => return Err(BAD_IMAGE),
            }
        }
        Err(Error::Limit)
    }
}

// Constrain the retained-source parser to the big-endian, two-image MPF
// directory with three tags and a 32-byte MP entry table used in this profile.
fn source_metadata(src: &[u8], first: Jpeg<'_>) -> Result<IsoGainMapMetadata> {
    let (base, mpf) = first.mpf.ok_or(BAD_IMAGE)?;
    const IFD: &[u8] = b"MM\0*\0\0\0\x08\0\x03\
        \xb0\0\0\x07\0\0\0\x040100\
        \xb0\x01\0\x04\0\0\0\x01\0\0\0\x02\
        \xb0\x02\0\x07\0\0\0\x20\0\0\0\x32\0\0\0\0";
    if first.iso != Some(&[0; 4]) || mpf.len() != 82 || !mpf.starts_with(IFD) {
        return Err(BAD_IMAGE);
    }
    let mut entries = Reader(&mpf[50..]);
    entries.take(4)?;
    let split = entries.uint(4)?;
    if entries.uint(4)? != 0 {
        return Err(BAD_IMAGE);
    }
    entries.take(8)?;
    let len = entries.uint(4)?;
    let relative = entries.uint(4)?;
    if split.checked_sub(base) != Some(relative)
        || src.len().checked_sub(split) != Some(len)
        || !src[..split].ends_with(b"\xff\xd9")
    {
        return Err(BAD_IMAGE);
    }
    let second = Jpeg::read(&src[split..], false)?;
    if second.mpf.is_some() || (2 * second.width, 2 * second.height) != (first.width, first.height)
    {
        return Err(BAD_IMAGE);
    }
    let iso = second.iso.ok_or(BAD_IMAGE)?;
    // JPEG omits the HEIF item-version byte.
    if !matches!(iso.len(), 61 | 141) {
        return Err(BAD_IMAGE);
    }
    let mut payload = [0u8; 142];
    payload[1..=iso.len()].copy_from_slice(iso);
    IsoGainMapMetadata::parse_tmap(&payload[..=iso.len()])
}
