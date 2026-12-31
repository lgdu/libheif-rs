// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::{
    MetadataSample, PrimaryItem, SequenceConfig, SequenceDescriptions, SequenceMovie,
    SequenceMuxer, SequencePlays, SequenceReference as Edge, SequenceWriter, VisualHandler,
};
use std::{error::Error, fs};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn exercise(codec: &str, reverse: bool, cover: bool) -> Result<()> {
    let src = fs::read(format!("420.{codec}.packet"))?;
    let config = fs::read(format!("420.{codec}.config"))?;
    let still = fs::read(format!("420b.{codec}"))?;
    let config = if codec == "heic" {
        SequenceConfig::Heic(&config)
    } else {
        SequenceConfig::Avif(&config)
    };
    let mut mux = SequenceMuxer::new(1000)?;
    let mut picture = SequenceWriter::new(
        64,
        64,
        1000,
        SequencePlays::Finite(1),
        heif_pixels::ENCODE_COLOR,
    )?;
    if cover {
        picture.set_cover(&still)?;
    }
    picture.push_sample(&src, 47, true)?;
    picture.push_sample(&src, 71, true)?;
    picture.finish_into(
        &mut mux,
        VisualHandler::Picture,
        SequenceDescriptions::single(&config),
        None,
        None,
    )?;
    let ids: [u32; 5] = if reverse {
        [31, 13, 77, 41, 91]
    } else {
        [31, 13, 91, 41, 77]
    };
    for (slot, &id) in ids.iter().enumerate().skip(1) {
        let sample = id.to_be_bytes();
        let x = mux.add_uri_track(
            "urn:example:links",
            1000,
            &[MetadataSample {
                bytes: &sample,
                duration: 118,
            }],
        )?;
        assert_eq!(x as usize, slot + 1);
    }
    let mut file = mux.finish_with_track_ids(&ids, false)?;
    let mut graph = std::collections::BTreeMap::new();
    let mut f = vec![13, 31, 13];
    for step in 0..6 {
        let movie = SequenceMovie::parse(&file)?;
        if step == 1 {
            f.swap(0, 1);
        }
        if step == 2 {
            f.remove(2);
        }
        let mut edit = Vec::new();
        for (idx, id) in [91, 41, 77].into_iter().enumerate() {
            if step < 2 || (step == 2 && id == 91) || step == idx + 3 {
                let mut refs = vec![];
                if step < 3 {
                    refs.push(Edge {
                        kind: *b"zzzz",
                        target: 13,
                    });
                    for &target in if id == 91 { f.as_slice() } else { &[31] } {
                        refs.push(Edge {
                            kind: *b"cdsc",
                            target,
                        });
                    }
                }
                graph.insert(id, refs);
            }
        }
        for (&id, refs) in &graph {
            if step < 2 || step == 2 && id == 91 || step >= 3 && id == [91, 41, 77][step - 3] {
                edit.push((id, refs.as_slice()));
            }
        }
        if step == 0 {
            assert!(movie.rewrite_references(&[edit[0], edit[0]]).is_err());
            assert!(
                movie
                    .rewrite_references(&[(
                        77,
                        &[Edge {
                            kind: *b"cdsc",
                            target: 77
                        }]
                    )])
                    .is_err()
            );
            assert!(
                movie
                    .rewrite_references(&[(
                        77,
                        &[Edge {
                            kind: *b"cdsc",
                            target: 999
                        }]
                    )])
                    .is_err()
            );
            assert!(
                movie
                    .rewrite_references(&[(
                        77,
                        &[Edge {
                            kind: *b"auxl",
                            target: 31
                        }]
                    )])
                    .is_err()
            );
            assert!(movie.rewrite_references(&[(0, &[])]).is_err());
        }
        file = movie.rewrite_references(&edit)?;
        let copy = SequenceMovie::parse(&file)?;
        if cover {
            assert_eq!(
                PrimaryItem::parse(&still)?.data,
                PrimaryItem::parse(&file)?.data
            );
        }
        for &id in &ids {
            if id == 31 {
                let samples = copy.samples(id)?;
                assert_eq!(samples.len(), 2);
                for (s, t) in samples.iter().zip([47, 71]) {
                    assert_eq!(s.bytes, src);
                    assert_eq!(s.duration, t);
                }
            } else {
                assert_eq!(copy.samples(id)?[0].bytes, id.to_be_bytes());
            }
            let expected = graph.get(&id).map_or(&[][..], Vec::as_slice);
            assert_eq!(copy.track(id).unwrap().references(), expected);
            let incoming = ids.iter().copied().filter(|x| {
                graph.get(x).is_some_and(|r| {
                    r.contains(&Edge {
                        kind: *b"cdsc",
                        target: id,
                    })
                })
            });
            assert!(copy.referring_tracks(id, *b"cdsc").eq(incoming));
        }
        let key = format!("links-{}-{}-{step}.{codec}", reverse as u8, cover as u8);
        fs::write(&key, &file)?;
        println!("{key}");
    }
    Ok(())
}

fn main() -> Result<()> {
    for codec in ["heic", "avif"] {
        for reverse in [false, true] {
            for cover in [false, true] {
                exercise(codec, reverse, cover)?;
            }
        }
    }
    Ok(())
}
