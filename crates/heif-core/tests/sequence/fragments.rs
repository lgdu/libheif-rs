// SPDX-License-Identifier: LGPL-3.0-or-later
//! Hand-built fragmented layouts, independent of the fragment muxer.
use heif_core::Boxes;

#[allow(dead_code)]
#[path = "fixture.rs"]
mod fixture;

pub fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&((8 + data.len()) as u32).to_be_bytes()[..], kind, data].concat()
}

pub fn words(kind: &[u8; 4], values: &[u32]) -> Vec<u8> {
    atom(
        kind,
        &values
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect::<Vec<_>>(),
    )
}

fn get<'a>(data: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    Boxes::new(data)
        .map(Result::unwrap)
        .find(|b| b.kind == *kind)
        .unwrap()
        .payload
}

pub fn patch(data: &mut [u8], kind: &[u8; 4], field: usize, n: u32) {
    let pos = data.windows(4).position(|w| w == kind).unwrap() + 4 + 4 * field;
    data[pos..pos + 4].copy_from_slice(&n.to_be_bytes());
}

pub fn init(hybrid: bool, edits: &[u32]) -> Vec<u8> {
    let input = fixture::file([b"a", b"b", b"c"], &[0x81, 0, 12, 0], false, false);
    let moov = get(&input, b"moov");
    let trak = get(moov, b"trak");
    let mdia = get(trak, b"mdia");
    let minf = get(mdia, b"minf");
    let stbl = get(minf, b"stbl");
    let mut file = atom(b"ftyp", get(&input, b"ftyp"));
    let table = if hybrid {
        file = input[..input.windows(4).position(|w| w == b"moov").unwrap() - 4].to_vec();
        [stbl, &words(b"ctts", &[0, 2, 2, 0, 1, 6])].concat()
    } else {
        [
            atom(b"stsd", get(stbl, b"stsd")),
            words(b"stts", &[0, 0]),
            words(b"stsc", &[0, 0]),
            words(b"stco", &[0, 0]),
            words(b"stsz", &[0, 0, 0]),
        ]
        .concat()
    };
    let info = [
        atom(b"vmhd", get(minf, b"vmhd")),
        atom(b"dinf", get(minf, b"dinf")),
        atom(b"stbl", &table),
    ]
    .concat();
    let media = [
        atom(b"mdhd", get(mdia, b"mdhd")),
        atom(b"hdlr", get(mdia, b"hdlr")),
        atom(b"minf", &info),
    ]
    .concat();
    let mut track = atom(b"tkhd", get(trak, b"tkhd"));
    if !edits.is_empty() {
        track.extend(atom(b"edts", &words(b"elst", edits)));
    }
    track.extend(atom(b"mdia", &media));
    let trex = words(b"trex", &[0, 2, 1, 3, 1, 0x0101_0000]);
    let movie = [
        atom(b"mvhd", get(moov, b"mvhd")),
        atom(b"trak", &track),
        atom(b"mvex", &trex),
    ]
    .concat();
    file.extend(atom(b"moov", &movie));
    if !hybrid {
        for (kind, index) in [(b"mdhd", 4), (b"mvhd", 4), (b"tkhd", 5)] {
            patch(&mut file, kind, index, 0);
        }
    }
    file
}

// First run has a moof-relative data offset, later runs inherit the
// previous end. Each traf uses the selected track's trex by default.
pub fn append(file: &mut Vec<u8>, number: u32, dts: u32, runs: &[Vec<u8>], data: &[u8]) {
    let traf = [
        words(b"tfhd", &[0x20000, 2]),
        words(b"tfdt", &[1 << 24, 0, dts]),
        runs.concat(),
    ]
    .concat();
    let mut moof = atom(
        b"moof",
        &[words(b"mfhd", &[0, number]), atom(b"traf", &traf)].concat(),
    );
    let offset = moof.len() as u32 + 8;
    patch(&mut moof, b"trun", 2, offset);
    file.extend(moof);
    file.extend(atom(b"mdat", data));
}
