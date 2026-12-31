// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_core::SequenceMovie;
use std::{error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().nth(1).as_deref() == Some("prepare") {
        for codec in ["heic", "avif"] {
            let flat = fs::read(format!("links-0-1-2.{codec}"))?;
            let file = SequenceMovie::parse(&flat)?.to_fragmented(1)?;
            fs::write(format!("multifrag.{codec}"), file)?;
        }
        return Ok(());
    }
    let file = fs::read("source.bin")?;
    let out = fs::read("written.bin")?;
    let a = SequenceMovie::parse(&file)?;
    let b = SequenceMovie::parse(&out)?;
    assert_eq!(a.tracks().len(), b.tracks().len());
    let mut count = 0;
    for (x, y) in a.tracks().iter().zip(b.tracks()) {
        assert_eq!(x.id, y.id);
        assert_eq!(x.references(), y.references());
        let p = a.samples(x.id)?;
        let q = b.samples(y.id)?;
        assert_eq!(p.len(), q.len());
        for (i, j) in p.iter().zip(q) {
            assert_eq!(i.bytes, j.bytes);
            assert_eq!(i.dts, j.dts);
            assert_eq!(i.decode_duration, j.decode_duration);
            assert_eq!(i.pts, j.pts);
            assert_eq!(i.duration, j.duration);
            assert_eq!(i.description_index, j.description_index);
            assert_eq!(i.is_sync, j.is_sync);
            count += 1;
        }
    }
    assert!(count > 0);
    println!("{},{}", a.tracks().len(), count);
    Ok(())
}
