// SPDX-License-Identifier: LGPL-3.0-or-later
// Small, self-contained avis or msf1 file with three samples in two disjoint
// chunks, different media/movie clocks and unequal frame durations.
fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (payload.len() as u32 + 8).to_be_bytes();
    [&size[..], kind, payload].concat()
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_be_bytes()).collect()
}

pub fn file(samples: [&[u8]; 3], config: &[u8], wide: bool, fixed: bool) -> Vec<u8> {
    visual(samples, config, wide, fixed, b"av01")
}

pub fn visual(
    samples: [&[u8]; 3],
    config: &[u8],
    wide: bool,
    fixed: bool,
    codec: &[u8; 4],
) -> Vec<u8> {
    let (brand, config_box) = match codec {
        b"av01" => (b"avis\0\0\0\0avis", b"av1C"),
        b"hvc1" => (b"msf1\0\0\0\0hevc", b"hvcC"),
        _ => unreachable!(),
    };
    let mut file = atom(b"ftyp", brand);
    let start = file.len() as u32 + 8;
    file.extend(atom(b"mdat", &[samples[0], samples[1]].concat()));
    file.extend(atom(b"free", &[0; 4]));
    let last = file.len() as u32 + 8;
    file.extend(atom(b"mdat", samples[2]));

    let matrix = words(&[65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]);
    let mut mvhd = words(&[0, 0, 0, 1000, 1000, 65536, 0, 0, 0]);
    mvhd.extend(&matrix);
    mvhd.extend(words(&[0, 0, 0, 0, 0, 0, 3]));
    let mut tkhd = words(&[1, 0, 0, 2, 0, 1000, 0, 0, 0, 0]);
    tkhd.extend(&matrix);
    tkhd.extend(words(&[16 << 16, 16 << 16]));

    let mut entry = vec![0; 78];
    entry[7] = 1;
    entry[25] = 16;
    entry[27] = 16;
    entry[41] = 1;
    entry[75] = 24;
    entry[76..].fill(255);
    entry.extend(atom(config_box, config));
    entry.extend(atom(b"colr", b"nclx\0\x01\0\x0d\0\x06\x80"));
    let mut stsd = words(&[0, 1]);
    stsd.extend(atom(codec, &entry));
    let mut table = atom(b"stsd", &stsd);
    table.extend(atom(b"stts", &words(&[0, 2, 2, 3, 1, 5])));
    table.extend(atom(b"stsc", &words(&[0, 2, 1, 2, 1, 2, 1, 1])));
    let lengths = samples.map(|s| s.len() as u32);
    let sizes = if fixed {
        assert_eq!(lengths, [lengths[0]; 3]);
        words(&[0, lengths[0], 3])
    } else {
        table.extend(atom(b"stss", &words(&[0, 1, 1])));
        words(&[0, 0, 3, lengths[0], lengths[1], lengths[2]])
    };
    table.extend(atom(b"stsz", &sizes));
    if wide {
        table.extend(atom(b"co64", &words(&[0, 2, 0, start, 0, last])));
    } else {
        table.extend(atom(b"stco", &words(&[0, 2, start, last])));
    }
    let mut dref = words(&[0, 1]);
    dref.extend(atom(b"url ", &words(&[1])));
    let mut minf = atom(b"vmhd", &words(&[1, 0, 0]));
    minf.extend(atom(b"dinf", &atom(b"dref", &dref)));
    minf.extend(atom(b"stbl", &table));
    let mut mdia = atom(b"mdhd", &words(&[0, 0, 0, 11, 11, 0]));
    let mut handler = vec![0; 25];
    handler[8..12].copy_from_slice(b"pict");
    mdia.extend(atom(b"hdlr", &handler));
    mdia.extend(atom(b"minf", &minf));
    let mut track = atom(b"tkhd", &tkhd);
    track.extend(atom(
        b"edts",
        &atom(b"elst", &words(&[0, 1, 1000, 0, 65536])),
    ));
    track.extend(atom(b"mdia", &mdia));
    let mut movie = atom(b"mvhd", &mvhd);
    movie.extend(atom(b"trak", &track));
    file.extend(atom(b"moov", &movie));
    file
}

fn field(file: &[u8], name: &[u8; 4]) -> usize {
    file.windows(4).position(|v| v == name).unwrap() + 4
}

pub fn repeat(file: &mut [u8], length: u32) {
    for (name, offset, value) in [
        (b"mvhd", 16, length),
        (b"tkhd", 20, length),
        (b"elst", 0, 1),
    ] {
        let locations: Vec<_> = file
            .windows(4)
            .enumerate()
            .filter(|(_, s)| *s == name)
            .map(|(i, _)| i + 4 + offset)
            .collect();
        for pos in locations {
            file[pos..pos + 4].copy_from_slice(&value.to_be_bytes());
        }
    }
}

// Build a separate image stream and place the auxiliary before its
// master. This exercises binding by ID even when file order is reversed.
pub fn aux(base: Vec<u8>, id: u32, kind: &str, packets: [&[u8]; 3]) -> Vec<u8> {
    let aux = file(packets, &[0x81, 0, 0x1c, 0], false, false);
    attach(
        base,
        id,
        &format!("urn:mpeg:mpegB:cicp:systems:auxiliary:{kind}"),
        &aux,
    )
}

pub fn attach(mut base: Vec<u8>, id: u32, urn: &str, aux: &[u8]) -> Vec<u8> {
    let moov = field(&base, b"moov") - 8;
    let mut movie = base.split_off(moov);
    let media = &aux[20..field(aux, b"moov") - 8];
    let mut track = aux[field(aux, b"trak") - 8..].to_vec();
    let handler = field(&track, b"hdlr") + 8;
    track[handler..handler + 4].copy_from_slice(b"auxv");
    let tkhd = field(&track, b"tkhd") + 12;
    track[tkhd..tkhd + 4].copy_from_slice(&id.to_be_bytes());
    let offsets = field(&track, b"stco") + 8;
    for pos in [offsets, offsets + 4] {
        let old = u32::from_be_bytes(track[pos..pos + 4].try_into().unwrap());
        track[pos..pos + 4].copy_from_slice(&(old + moov as u32 - 20).to_be_bytes());
    }
    base.extend(media);
    let urn = format!("{urn}\0");
    let auxi = atom(b"auxi", &[&[0; 4][..], urn.as_bytes()].concat());
    let insert = field(&track, b"colr") + 11;
    let entry = field(&track, b"stsd") + 8;
    let ancestors = [b"stsd", b"stbl", b"minf", b"mdia"].map(|name| field(&track, name) - 8);
    for pos in std::iter::once(entry).chain(ancestors) {
        let size = u32::from_be_bytes(track[pos..pos + 4].try_into().unwrap());
        track[pos..pos + 4].copy_from_slice(&(size + auxi.len() as u32).to_be_bytes());
    }
    track.splice(insert..insert, auxi);
    track.extend(atom(b"tref", &atom(b"auxl", &words(&[2]))));
    let size = track.len() as u32;
    track[..4].copy_from_slice(&size.to_be_bytes());
    let insert = field(&movie, b"trak") - 8;
    movie.splice(insert..insert, track);
    let size = movie.len() as u32;
    movie[..4].copy_from_slice(&size.to_be_bytes());
    base.extend(movie);
    base
}

// Absence of stss declares every sample sync, including inter frames.
pub fn all_sync(file: &mut [u8], track_order: usize) {
    let pos = file
        .windows(4)
        .enumerate()
        .filter(|(_, name)| *name == b"stss")
        .nth(track_order)
        .unwrap()
        .0;
    file[pos..pos + 4].copy_from_slice(b"free");
}

// Replace every visual edit list, keeping mdat before moov. Use an exact
// 11 Hz movie clock so edits can begin or end inside the three VFR samples.
pub fn edits(mut file: Vec<u8>, entries: &[(u32, i32)], wide: bool, plays: u32) -> Vec<u8> {
    let duration = entries.iter().map(|e| e.0).sum::<u32>() * plays;
    let mvhd = field(&file, b"mvhd");
    file[mvhd + 12..mvhd + 20].copy_from_slice(&words(&[11, duration]));
    let flags = (u32::from(wide) << 24) | u32::from(plays > 1);
    let mut elst = words(&[flags, entries.len() as u32]);
    for &(duration, time) in entries {
        if wide {
            elst.extend(u64::from(duration).to_be_bytes());
            elst.extend(i64::from(time).to_be_bytes());
        } else {
            elst.extend(duration.to_be_bytes());
            elst.extend(time.to_be_bytes());
        }
        elst.extend(65536u32.to_be_bytes());
    }
    let edts = atom(b"edts", &atom(b"elst", &elst));
    let moov = field(&file, b"moov") - 8;
    let tracks = file
        .windows(4)
        .enumerate()
        .filter(|(_, name)| *name == b"trak")
        .map(|(pos, _)| pos - 4)
        .collect::<Vec<_>>();
    for offset in tracks.into_iter().rev() {
        let track = &mut file[offset..];
        let tkhd = field(track, b"tkhd") + 20;
        track[tkhd..tkhd + 4].copy_from_slice(&duration.to_be_bytes());
        let size = u32::from_be_bytes(track[..4].try_into().unwrap()) as usize;
        let start = offset + field(track, b"edts") - 8;
        let end = start + 36;
        track[..4].copy_from_slice(&((size + edts.len() - 36) as u32).to_be_bytes());
        file.splice(start..end, edts.iter().copied());
    }
    let size = (file.len() - moov) as u32;
    file[moov..moov + 4].copy_from_slice(&size.to_be_bytes());
    file
}
