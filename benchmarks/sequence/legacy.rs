// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_avif::{Format, SequenceDecoder, SequenceFrame, SequenceOptions};
use std::io::Write;

fn same(expected: &SequenceFrame, actual: SequenceFrame) {
    let bytes = |f: SequenceFrame| {
        (
            f.image.bytes,
            f.alpha.map(|a| a.bytes),
            f.depth.map(|d| d.bytes),
        )
    };
    assert_eq!(
        (
            expected.pts,
            expected.duration,
            expected.index,
            expected.sample_index
        ),
        (
            actual.pts,
            actual.duration,
            actual.index,
            actual.sample_index
        )
    );
    let (image, alpha, depth) = bytes(actual);
    assert!(image == expected.image.bytes);
    assert!(alpha.as_ref() == expected.alpha.as_ref().map(|a| &a.bytes));
    assert!(depth.as_ref() == expected.depth.as_ref().map(|d| &d.bytes));
}

pub fn read(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read(&args[3])?;
    let threads = args[4].parse()?;
    let options = SequenceOptions {
        threads,
        frame_delay: threads,
        ..Default::default()
    };
    let mut decoder = SequenceDecoder::with_legacy_alpha(&file, options)?;
    let t = decoder.track();
    let legacy = t.alpha_track().is_some_and(|a| &a.handler == b"pict");
    if legacy {
        assert!(heif_core::SequenceMovie::parse(&file).is_err());
        assert!(SequenceDecoder::new(&file).is_err());
        assert!(SequenceDecoder::with_track(&file, t.id, 1, 1).is_err());
    }
    let mut strict = if legacy {
        None
    } else {
        Some(SequenceDecoder::new(&file)?)
    };
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        "{} {} {} {} {} {} {}",
        t.width,
        t.height,
        decoder.timescale(),
        decoder.frame_count(),
        u8::from(legacy),
        u8::from(t.alpha_track().is_some()),
        u8::from(t.depth_track().is_some())
    )?;
    let frames = decoder.by_ref().collect::<Result<Vec<_>, _>>()?;
    let mut cursor = decoder.into_cursor();
    for (i, f) in frames.iter().enumerate().rev() {
        same(f, cursor.seek_frame(i as u64)?);
        same(f, cursor.seek_timestamp(f.pts + u64::from(f.duration) - 1)?);
    }
    for mut f in frames {
        if let Some(d) = &mut strict {
            same(&f, d.next().unwrap()?);
        }
        assert_eq!(f.image.format, Format::I420);
        writeln!(out, "{} {}", f.pts, f.duration)?;
        out.write_all(&f.image.bytes)?;
        for aux in [&f.alpha, &f.depth].into_iter().flatten() {
            assert_eq!(aux.format, Format::I400);
            out.write_all(&aux.bytes)?;
        }
        f.expand_alpha_to_full_range()?;
        if let Some(a) = f.alpha {
            out.write_all(&a.bytes)?;
        }
    }
    assert!(strict.is_none_or(|mut d| d.next().is_none()));
    Ok(())
}
