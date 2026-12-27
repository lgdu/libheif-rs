// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile the same file with the pre-P14.1 library (no --cfg current).
use heif_core::{MetadataSample, SequenceMovie, SequenceMuxer};
use std::{fs, io::Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let path = &args[2];
    if args[1] == "create" {
        let mut mux = SequenceMuxer::metadata_only(1000)?;
        let n: usize = args[3].parse()?;
        let packets: Vec<_> = (0..n)
            .map(|i| MetadataSample {
                duration: 1 + (i % 2) as u32,
                bytes: &b"0123456789ab"[..4 + i % 9],
            })
            .collect();
        mux.add_uri_track("urn:example:bench", 1000, &packets)?;
        let bytes = mux.finish()?;
        fs::File::create(path)?.write_all(&bytes)?;
        println!("{}", bytes.len());
        return Ok(());
    }
    let file = fs::read(path)?;
    let movie = SequenceMovie::parse(&file)?;
    let id = movie.tracks()[0].id;
    let check = |iter: &mut dyn Iterator<Item = heif_core::SequenceSample>| {
        let mut sum = 0u64;
        let mut count = 0usize;
        for s in iter {
            sum = sum
                .wrapping_mul(31)
                .wrapping_add(u64::from(s.decode_duration));
            for &x in s.bytes {
                sum = sum.wrapping_mul(31).wrapping_add(u64::from(x));
            }
            count += 1;
        }
        println!("{count} {sum:x}");
    };
    match args[1].as_str() {
        "index" => check(&mut movie.samples(id)?.into_iter()),
        #[cfg(current)]
        "stream" => check(&mut movie.sample_iter(id)?),
        #[cfg(current)]
        "fragment" => {
            let mut file = std::io::BufWriter::with_capacity(65536, fs::File::create(&args[3])?);
            movie.write_fragmented(1000, &mut file)?;
            file.flush()?;
        }
        #[cfg(current)]
        "unbuffered" => movie.write_fragmented(1000, fs::File::create(&args[3])?)?,
        #[cfg(current)]
        "buffer" => fs::File::create(&args[3])?.write_all(&movie.to_fragmented(1000)?)?,
        _ => return Err("invalid mode".into()),
    }
    Ok(())
}
