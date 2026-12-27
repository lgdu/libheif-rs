// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode the two window.sh fixtures without scanning for hvcC or loading the file.
use heif_core::{FragmentCheckpoint, FragmentWindow, VisualEntry};
use heif_sequence::SequenceDecoder;
use std::{
    env,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn group(file: &mut File, window: &mut FragmentWindow) -> Result<()> {
    let mut buf = [0; 16 * 1024];
    while !window.group_ready() {
        file.seek(SeekFrom::Start(window.position()))?;
        let n = file.read(&mut buf)?;
        if n == 0 || window.push(&buf[..n])? == 0 {
            return Err("unexpected end".into());
        }
    }
    Ok(())
}
fn main() -> Result<()> {
    let mut file = File::open(env::args().nth(1).ok_or("input")?)?;
    let mut window = FragmentWindow::new(256 * 1024);
    let mut mark: Option<FragmentCheckpoint> = None;
    let mut out = std::io::stdout().lock();
    // Four seconds from the beginning, then one 48-frame group twice.
    for n in 0..=224 {
        if n == 223 {
            mark = Some(window.checkpoint()?);
        }
        if n == 224 {
            window.restore(mark.as_ref().unwrap())?;
        }
        group(&mut file, &mut window)?;
        if n < 2 || n >= 223 {
            let (base, mut decoder) =
                SequenceDecoder::from_window(&window, 0, 1, Default::default())?;
            assert_eq!(base, n.min(223) as u64 * 48_000);
            let index = decoder.track().samples()[0].description_index;
            let desc = window.tracks()?[0].visual_description(index)?;
            let VisualEntry::Hevc(e) = desc.entry else {
                return Err("expected HEVC".into());
            };
            assert!(e.config_nals().len() >= 3);
            assert_eq!((desc.width, desc.height), (192, 80));
            let mut frames = 0;
            while let Some(frame) = decoder.next() {
                let f = frame?;
                assert_eq!((f.pts, f.duration), (frames * 1000, 1000));
                assert_eq!(f.image.bytes.len(), 23040);
                out.write_all(&f.image.bytes)?;
                frames += 1;
            }
            assert_eq!(frames, 48);
            eprintln!("{n} {base} {index} {}", window.buffered_bytes());
        }
        window.discard_group()?;
    }
    Ok(())
}
