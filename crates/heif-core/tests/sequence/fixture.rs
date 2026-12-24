// SPDX-License-Identifier: LGPL-3.0-or-later
// Small, self-contained avis file with three samples in two disjoint
// chunks, different media/movie clocks and unequal frame durations.
fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (payload.len() as u32 + 8).to_be_bytes();
    [&size[..], kind, payload].concat()
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|n| n.to_be_bytes()).collect()
}

pub fn file(samples: [&[u8]; 3], config: &[u8], wide: bool, fixed: bool) -> Vec<u8> {
    let mut file = atom(b"ftyp", b"avis\0\0\0\0avis");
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
    entry.extend(atom(b"av1C", config));
    entry.extend(atom(b"colr", b"nclx\0\x01\0\x0d\0\x06\x80"));
    let mut stsd = words(&[0, 1]);
    stsd.extend(atom(b"av01", &entry));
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
