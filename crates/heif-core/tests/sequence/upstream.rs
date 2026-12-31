// SPDX-License-Identifier: LGPL-3.0-or-later
//! Port the table and track cases from libheif v1.23.7 with Rust fixtures.
use super::{CONFIG, change, fixture};
use heif_core::{ItemError, MetadataSample, SequenceLimits, SequenceMovie, SequenceMuxer};

fn field(bytes: &[u8], kind: &[u8; 4]) -> usize {
    bytes.windows(4).position(|s| s == kind).unwrap() - 4
}

fn replace(file: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let start = field(file, kind);
    let old = u32::from_be_bytes(file[start..start + 4].try_into().unwrap()) as usize;
    for parent in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        let p = field(file, parent);
        let n = u32::from_be_bytes(file[p..p + 4].try_into().unwrap()) as usize;
        file[p..p + 4].copy_from_slice(&((n - old + data.len()) as u32).to_be_bytes());
    }
    file.splice(start..start + old, data.iter().copied());
}

fn table(kind: &[u8; 4], fields: &[u32]) -> Vec<u8> {
    let mut boxed = ((fields.len() * 4 + 8) as u32).to_be_bytes().to_vec();
    boxed.extend(kind);
    for f in fields {
        boxed.extend(f.to_be_bytes());
    }
    boxed
}

fn movie() -> Vec<u8> {
    fixture::file([b"a", b"b", b"c"], CONFIG, false, true)
}

fn chunks(runs: &[(u32, u32)], layout: &[u32]) -> Vec<u8> {
    let samples: Vec<u8> = layout
        .iter()
        .flat_map(|&n| (0..n).map(|i| i as u8))
        .collect();
    let count = samples.len() as u32;
    let mut f = fixture::file([&samples, b"b", b"c"], CONFIG, false, false);
    let mut stsc = vec![0, runs.len() as u32];
    for &(first, n) in runs {
        stsc.extend([first, n, 1]);
    }
    let mut offsets = vec![0, layout.len() as u32];
    let mut start = 28;
    for n in layout {
        offsets.push(start);
        start += n;
    }
    for (kind, data) in [
        (b"stsc", stsc),
        (b"stco", offsets),
        (b"stts", vec![0, 1, count, 1]),
        (b"stsz", vec![0, 1, count]),
    ] {
        replace(&mut f, kind, &table(kind, &data));
    }
    change(&mut f, b"mdhd", 4, count);
    f
}

fn positions(file: &[u8]) -> Result<Vec<u8>, ItemError> {
    Ok(SequenceMovie::parse(file)?
        .samples(0)?
        .iter()
        .map(|s| s.bytes[0])
        .collect())
}

#[test]
fn stsc_runs_ties_and_decreasing_first_chunk() {
    for runs in [vec![(1, 1), (3, 2)], vec![(1, 1), (3, 5), (3, 2)]] {
        let file = chunks(&runs, &[1, 1, 2, 2, 2]);
        assert_eq!(positions(&file).unwrap(), [0, 0, 0, 1, 0, 1, 0, 1]);
    }
    let invalid = chunks(&[(1, 1), (4, 2), (3, 2)], &[1, 1, 1, 2, 2]);
    assert!(positions(&invalid).is_err());
}

#[test]
fn one_run_per_chunk() {
    let runs: Vec<_> = (1..=1000).map(|i| (i, i % 3 + 1)).collect();
    let layout: Vec<_> = runs.iter().map(|r| r.1).collect();
    let expected: Vec<_> = layout
        .iter()
        .flat_map(|&n| (0..n).map(|j| j as u8))
        .collect();
    assert_eq!(positions(&chunks(&runs, &layout)).unwrap(), expected);
}

#[test]
fn no_track_in_empty_context_or_still() {
    assert!(SequenceMovie::parse_optional(&[]).unwrap().is_none());
    let mut still = movie();
    still.truncate(field(&still, b"moov"));
    assert!(SequenceMovie::parse_optional(&still).unwrap().is_none());
    let mut malformed = movie();
    malformed.pop();
    assert!(SequenceMovie::parse_optional(&malformed).is_err());
}

#[test]
fn zero_sized_moov_extends_to_eof() {
    let mut f = movie();
    let pos = field(&f, b"moov");
    f[pos..pos + 4].fill(0);
    assert_eq!(positions(&f).unwrap(), b"abc");
}

#[test]
fn sdtp_limit_and_physical_index_budget() {
    let mut file = movie();
    let start = field(&file, b"stts");
    let mut data = file[start..start + 32].to_vec();
    data.extend(table(b"sdtp", &[0, 0]));
    replace(&mut file, b"stts", &data);
    for (max_sequence_frames, ok) in [(0, true), (4, true), (3, false), (2, false)] {
        let limits = SequenceLimits {
            max_sequence_frames,
            ..Default::default()
        };
        assert_eq!(SequenceMovie::parse_with_limits(&file, limits).is_ok(), ok);
    }
    // Exact three sizes and limits in upstream sdtp_sample_limit.cc.
    for (count, max_sequence_frames, ok) in [(1000, 100, false), (50, 100, true), (1000, 0, true)] {
        let mut f = movie();
        let i = field(&f, b"stts");
        let mut boxes = f[i..i + 32].to_vec();
        let mut sdtp = table(b"sdtp", &[0]);
        sdtp.resize(12 + count, 0);
        sdtp[..4].copy_from_slice(&((12 + count) as u32).to_be_bytes());
        boxes.extend(sdtp);
        replace(&mut f, b"stts", &boxes);
        let limits = SequenceLimits {
            max_sequence_frames,
            ..Default::default()
        };
        let result = SequenceMovie::parse_with_limits(&f, limits);
        if ok {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(ItemError::Limit)));
        }
    }
    let long = chunks(&[(1, 500_000)], &[500_000]);
    let limit = SequenceLimits {
        max_index_bytes: 1 << 20,
        ..Default::default()
    };
    assert!(matches!(
        SequenceMovie::parse_with_limits(&long, limit),
        Err(ItemError::Limit)
    ));
    assert!(SequenceMovie::parse(&long).is_ok());
}

#[test]
fn nonvisual_entry_only_rejected_when_referenced() {
    for kind in [b"mp4a", b"unkn"] {
        let mut f = movie();
        let p = field(&f, b"stsd");
        let n = u32::from_be_bytes(f[p..p + 4].try_into().unwrap()) as usize;
        let mut entry = f[p..p + n].to_vec();
        entry.extend(table(kind, &[0, 1, 0, 0, 0, 0, 0]));
        let len = entry.len() as u32;
        entry[..4].copy_from_slice(&len.to_be_bytes());
        replace(&mut f, b"stsd", &entry);
        change(&mut f, b"stsd", 1, 2);
        assert_eq!(positions(&f).unwrap(), b"abc");
        change(&mut f, b"stsc", 7, 2);
        assert!(SequenceMovie::parse(&f).is_err());
    }
}

#[test]
fn metadata_uri_repeated_references_and_sample_bound() {
    let mut m = SequenceMuxer::metadata_only(1000).unwrap();
    let samples = [MetadataSample {
        bytes: &[42; 4096],
        duration: 1,
    }];
    let a = m.add_uri_track("urn:test:a", 1000, &samples).unwrap();
    let b = m.add_uri_track("urn:test:b", 1000, &samples).unwrap();
    for _ in 0..2 {
        m.add_reference(b, *b"cdsc", a).unwrap();
    }
    let mut bytes = m.finish().unwrap();
    let dir = SequenceMovie::parse(&bytes).unwrap();
    assert!(dir.track(0).is_none());
    let t = dir.track(b).unwrap();
    assert_eq!(t.targets(*b"cdsc").collect::<Vec<_>>(), [a, a]);
    assert_eq!(dir.referring_tracks(a, *b"cdsc").collect::<Vec<_>>(), [b]);
    assert_eq!(dir.track(a).unwrap().targets(*b"cdsc").count(), 0);
    assert_eq!(t.entry(1).unwrap().uri, Some("urn:test:b"));
    assert!(matches!(
        dir.samples_with_limit(a, 1024),
        Err(ItemError::Limit)
    ));
    assert_eq!(
        dir.samples_with_limit(a, 4096).unwrap()[0].bytes,
        [42; 4096]
    );
    let pos = field(&bytes, b"uri ") + 4;
    bytes[pos..pos + 4].copy_from_slice(b"free");
    assert!(SequenceMovie::parse(&bytes).is_err());
}

#[test]
fn replace_reference_lists_by_real_id_atomically() {
    let mut mux = SequenceMuxer::metadata_only(1000).unwrap();
    for x in [1, 2, 3] {
        let sample = MetadataSample {
            bytes: &[x],
            duration: 10,
        };
        mux.add_uri_track("urn:test:edit", 1000, &[sample]).unwrap();
    }
    let bytes = mux.finish_with_track_ids(&[13, 92, 5], false).unwrap();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    let edge = |target| heif_core::SequenceReference {
        target,
        kind: *b"cdsc",
    };
    let targets = [edge(13), edge(5), edge(13)];
    for invalid in [0, 92, 777] {
        assert!(movie.rewrite_references(&[(92, &[edge(invalid)])]).is_err());
    }
    assert!(
        movie
            .rewrite_references(&[(92, &[]), (92, &targets)])
            .is_err()
    );
    assert!(
        movie
            .rewrite_references(&[(5, &vec![edge(13); 1025])])
            .is_err()
    );
    let bytes = movie
        .rewrite_references(&[(92, &targets), (5, &[edge(13)])])
        .unwrap();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    assert_eq!(movie.track(92).unwrap().references(), targets);
    assert!(movie.referring_tracks(13, *b"cdsc").eq([92, 5]));
    let bytes = movie.rewrite_references(&[(92, &[])]).unwrap();
    let movie = SequenceMovie::parse(&bytes).unwrap();
    assert!(movie.referring_tracks(13, *b"cdsc").eq([5]));
    assert_eq!(movie.samples(92).unwrap()[0].bytes, [2]);
}
