// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compatibility for untransformed, single-track msf1 movies. This path is
//! opt-in at the C boundary. Keep the ordinary Rust parser strict.
use super::{
    Boxes, Error, FileType, Result, SequenceLimits, SequenceMovie, clock, header,
    read_track_with_header, required,
};

// Decode through the regular versioned header readers. Work only on a
// stack copy of the header, never the file, chunk offsets or payload.
fn header_copy<'a>(src: &[u8], dst: &'a mut [u8], matrix: usize) -> Result<&'a mut [u8]> {
    let data = dst
        .get_mut(..src.len())
        .ok_or(Error::Invalid("header size"))?;
    data.copy_from_slice(src);
    let fields = data.get_mut(matrix..matrix + 36).ok_or(Error::Truncated)?;
    if fields.iter().any(|&value| value != 0) {
        return Err(Error::Unsupported("sequence matrix"));
    }
    fields[0..4].copy_from_slice(&65536u32.to_be_bytes());
    fields[16..20].copy_from_slice(&65536u32.to_be_bytes());
    fields[32..36].copy_from_slice(&(1u32 << 30).to_be_bytes());
    Ok(data)
}

impl<'a> SequenceMovie<'a> {
    /// C client compatibility for movies whose movie and track matrices
    /// both omit the identity transform. Never discard a nonzero matrix.
    #[doc(hidden)]
    pub fn parse_for_libheif(file: &'a [u8]) -> Result<Self> {
        let strict = Self::parse(file);
        if !matches!(strict, Err(Error::Unsupported("sequence matrix")))
            || FileType::parse(file)
                .map_err(|_| Error::Invalid("sequence ftyp"))?
                .major_brand
                != *b"msf1"
        {
            return strict;
        }
        let mut media = Vec::new();
        for entry in Boxes::new(file) {
            let b = entry?;
            match &b.kind {
                b"mdat" if media.len() < 1024 => {
                    media.push(b.payload_offset..b.payload_offset + b.payload.len())
                }
                b"mdat" | b"moof" | b"meta" => return strict,
                _ => {}
            }
        }
        if media.is_empty() {
            return strict;
        }
        let moov = required(file, b"moov")?;
        let trak = required(moov, b"trak")?;
        let mvhd = required(moov, b"mvhd")?;
        let tkhd = required(trak, b"tkhd")?;
        let wide = tkhd.first() == Some(&1);
        let mut mvbuf = [0; 112];
        let mut tkbuf = [0; 96];
        let mv = header_copy(
            mvhd,
            &mut mvbuf,
            if mvhd.first() == Some(&1) { 48 } else { 36 },
        )?;
        let (timescale, duration) = clock(mv, true, false)?;
        let tk = header_copy(tkhd, &mut tkbuf, if wide { 52 } else { 40 })?;
        // In a single-track movie the presentation length is the movie
        // length, including edit-list repeats. These use the same units.
        let field = if wide {
            &mut tk[28..36]
        } else {
            &mut tk[20..24]
        };
        let implicit_duration = field.iter().all(|&byte| byte == 0);
        if implicit_duration {
            if wide {
                field.copy_from_slice(&duration.to_be_bytes());
            } else {
                let d = if duration == u64::MAX {
                    u32::MAX
                } else {
                    u32::try_from(duration).map_err(|_| Error::Limit)?
                };
                field.copy_from_slice(&d.to_be_bytes());
            }
        }
        let h = header(tk, false)?;
        if h.length != duration {
            return Err(Error::Invalid("movie duration"));
        }
        let mut track = read_track_with_header(trak, false, h, true)?;
        if !matches!(&track.handler, b"meta" | b"pict" | b"vide") {
            return strict;
        }
        track.local()?;
        SequenceLimits::default().check(track.table, &mut 0)?;
        if &track.handler == b"meta"
            && track.entries.len() == 1
            && &track.entries[0].kind == b"urim"
            && track.references.is_empty()
            && super::optional(trak, b"edts")?.is_none()
        {
            if let Some((count, ticks)) =
                super::super::cursor::legacy_metadata_timing(file, &media, track.table)?
            {
                // Some writers filled both clocks with the number of
                // packets. Preserve mvhd for clients, but use the validated
                // stts durations when walking unedited physical media.
                if ticks != track.duration {
                    if !implicit_duration
                        || timescale != track.timescale
                        || duration != count as u64
                        || track.duration != duration
                    {
                        return Err(Error::Invalid("media duration or sample count"));
                    }
                    track.duration = ticks;
                }
                track.shared_metadata = true;
            }
        }
        let movie = Self {
            timescale,
            duration,
            file,
            media,
            tracks: vec![track],
        };
        movie.check_links()?;
        // An absent dinf must never enable non-local or partially overlapping
        // sample ranges. Check all packets before publishing this movie.
        movie.sample_iter(movie.tracks[0].id)?;
        Ok(movie)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MetadataSample, SequenceMuxer};

    fn offset(file: &[u8], kind: &[u8; 4]) -> usize {
        file.windows(4).position(|bytes| bytes == kind).unwrap() + 4
    }

    fn movie(tracks: usize) -> Vec<u8> {
        let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
        for _ in 0..tracks {
            mux.add_uri_track(
                "urn:sample",
                1000,
                &[MetadataSample {
                    duration: 1,
                    bytes: b"data",
                }],
            )
            .unwrap();
        }
        let mut file = mux.finish().unwrap();
        for (kind, pos) in [(b"mvhd", 36), (b"tkhd", 40)] {
            let start = offset(&file, kind);
            let wide = file[start] == 1;
            let at = start + pos + if wide { 12 } else { 0 };
            file[at..at + 36].fill(0);
            if kind == b"tkhd" {
                let range = if wide { 28..36 } else { 20..24 };
                file[start..][range].fill(0);
            }
        }
        file
    }

    #[test]
    fn empty_matrices_preserve_strict_parser_and_borrowed_media() {
        let data = movie(1);
        assert!(matches!(
            SequenceMovie::parse(&data),
            Err(Error::Unsupported("sequence matrix"))
        ));
        let parsed = SequenceMovie::parse_for_libheif(&data).unwrap();
        let id = parsed.tracks()[0].id;
        let samples = parsed.samples(id).unwrap();
        assert_eq!(samples[0].bytes, b"data");
        assert!(data.as_ptr_range().contains(&samples[0].bytes.as_ptr()));
        assert_eq!(parsed.tracks()[0].track_duration, parsed.duration);
    }

    #[test]
    fn legacy_read_requires_an_unambiguous_local_single_track() {
        assert!(SequenceMovie::parse_for_libheif(&movie(2)).is_err());
        let original = movie(1);
        for (kind, index, byte) in [
            (b"mvhd", 36, 1),
            (b"tkhd", 40, 1),
            (b"ftyp", 0, b'a'),
            (b"url ", 3, 0),
            (b"urim", 7, 2),
        ] {
            let mut file = original.clone();
            let start = offset(&file, kind);
            let wide = (kind == b"mvhd" || kind == b"tkhd") && file[start] == 1;
            file[start + index + if wide { 12 } else { 0 }] = byte;
            assert!(SequenceMovie::parse_for_libheif(&file).is_err(), "{kind:?}");
        }
        let mut data = original.clone();
        let dinf = offset(&data, b"dinf");
        data[dinf - 4..dinf].copy_from_slice(b"free");
        let movie = SequenceMovie::parse_for_libheif(&data).unwrap();
        assert_eq!(
            movie.samples(movie.tracks()[0].id).unwrap()[0].bytes,
            b"data"
        );
        let mdat = offset(&data, b"mdat");
        data[mdat - 4..mdat].copy_from_slice(b"free");
        assert!(SequenceMovie::parse_for_libheif(&data).is_err());
    }
}
