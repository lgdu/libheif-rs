// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::Result;
use heif_avc::{
    AvcEntry, DecoderBackend::Ffmpeg, Field, FieldOrder, SequenceDecoder, SequenceFrame,
};
use heif_core::{
    SequenceConfig, SequenceDescriptions, SequencePlays, SequenceWriter, SingleImage, VisualHandler,
};
use std::{
    fs::{File, read, read_to_string, write},
    io::Write,
};

#[path = "field_switch.rs"]
mod field_switch;

struct Coded {
    bytes: Vec<u8>,
    rank: usize,
    duration: u32,
    pts: u64,
    field: Option<Field>,
    order: FieldOrder,
    sync: bool,
}

fn check(
    d: &SequenceDecoder<'_>,
    f: &SequenceFrame,
    c: &Coded,
    size: (u32, u32),
    pass: u32,
    period: u64,
) {
    assert_eq!(f.play_index, pass);
    assert_eq!(f.index, c.rank);
    assert_eq!(f.pts, period * u64::from(pass) + c.pts);
    assert_eq!(f.duration, c.duration);
    assert_eq!(
        (f.image.width, f.image.height),
        (
            size.0,
            if c.field.is_some() {
                size.1 / 2
            } else {
                size.1
            }
        )
    );
    assert_eq!(d.last_field(), c.field);
    assert_eq!(d.last_field_order(), Some(c.order));
}

pub fn run(mode: &str) -> Result<()> {
    let config = read("source.avcc")?;
    let inline = read_to_string("entry.txt")? == "avc3";
    let entry = if inline {
        AvcEntry::parse_in_band(&config)?
    } else {
        AvcEntry::parse(&config)?
    };
    let (w, h) = entry.dimensions();
    assert!(entry.interlaced());
    let mut packets = Vec::new();
    let mut pair_count = 0;
    for line in read_to_string("units.txt")?.lines() {
        let nums: Vec<_> = line
            .split_whitespace()
            .map(|s| s.parse::<usize>().unwrap())
            .collect();
        let [pos, count, frame, display, temporal] = nums[..] else {
            panic!()
        };
        let mut samples = Vec::new();
        for i in pos..pos + count {
            samples.push(read(format!("unit-{i}"))?);
        }
        let order = match temporal {
            0 => FieldOrder::Progressive,
            1 => FieldOrder::TopFirst,
            2 => FieldOrder::BottomFirst,
            _ => panic!(),
        };
        let pair = samples.concat();
        let picture = entry.picture(&pair)?;
        assert_eq!(picture.is_pair(), count == 2);
        assert_eq!(picture.field(), None);
        if pos == 0 && mode == "pair" {
            let still = SingleImage::Avc {
                config: &config,
                packet: &read("start.au")?,
            }
            .mux_avc(w, h, heif_pixels::ENCODE_COLOR)?;
            write("start.heif", &still)?;
            let (p, o) = heif_avc::decode_with_field_order(&still, Ffmpeg)?;
            assert_eq!(o, order);
            write("start.raw", p.bytes)?;
        }
        pair_count += usize::from(count == 2);
        let split = matches!(mode, "split" | "switch");
        if !split {
            samples = vec![pair];
        }
        for (j, bytes) in samples.into_iter().enumerate() {
            let info = entry.picture(&bytes)?;
            let field = info.field();
            if split && count == 2 {
                assert_eq!(field, Some(if j == 0 { Field::Top } else { Field::Bottom }));
            } else {
                assert_eq!(field, None);
            }
            packets.push(Coded {
                bytes,
                rank: if split { display + j } else { frame },
                duration: if field.is_some() { 1 } else { 2 },
                pts: (2 * frame + j) as u64,
                field,
                order,
                sync: info.is_idr(),
            });
        }
    }
    if mode == "switch" {
        return field_switch::run(&packets, &config, inline, w as u16, h as u16);
    }
    let n = packets.len();
    let mut display = vec![0; n];
    let mut make = |plays| -> Result<Vec<u8>> {
        let mut wr = SequenceWriter::with_optional_color(
            w as u16,
            h as u16,
            50,
            SequencePlays::Finite(plays),
            None,
        )?;
        wr.set_avc_in_band(inline);
        for (i, c) in packets.iter().enumerate() {
            wr.push_sample_at(&c.bytes, c.duration, c.sync, c.rank)?;
            display[c.rank] = i;
        }
        Ok(wr.finish_with_handler(
            VisualHandler::Video,
            SequenceDescriptions::single(&SequenceConfig::Avc(&config)),
            None,
            None,
        )?)
    };
    let file = make(1)?;
    write(format!("{mode}.mp4"), &file)?;
    let looped = make(2)?;
    let mut file = File::create(format!("{mode}.raw"))?;
    let mut decoder = SequenceDecoder::with_backend(&looped, 1, 2, Ffmpeg)?;
    assert_eq!(decoder.timescale(), 50);
    let period = packets.iter().map(|v| u64::from(v.duration)).sum::<u64>();
    let mut selected = vec![0, 1, 2, n / 3, n / 2, n - 2, n - 1];
    selected.sort_unstable();
    selected.dedup();
    let mut targets = Vec::new();
    for pass in [0, 1] {
        for (i, &idx) in display.iter().enumerate() {
            let f = decoder
                .next()
                .ok_or("missing sample")?
                .map_err(|e| format!("play {pass} output {i}: {e}"))?;
            let c = &packets[idx];
            assert_eq!(f.sample_index, idx);
            check(&decoder, &f, c, (w, h), pass, period);
            file.write_all(&f.image.bytes)?;
            if selected.contains(&i) && pass == 0 {
                targets.push((idx, f.image.bytes));
            }
        }
    }
    assert!(decoder.next().is_none());
    let mut random = SequenceDecoder::with_backend(&looped, 2, 2, Ffmpeg)?;
    for (idx, expected) in targets.iter().rev() {
        let c = &packets[*idx];
        let f = random
            .seek_timestamp(period + c.pts + u64::from(c.duration) - 1)
            .map_err(|e| format!("seek {}: {e}", c.rank))?;
        check(&random, &f, c, (w, h), 1, period);
        assert!(f.image.bytes == *expected);
        let f = random.seek_frame(c.rank as u64)?;
        check(&random, &f, c, (w, h), 0, period);
        assert!(f.image.bytes == *expected);
    }
    println!("{n} {w} {h} {pair_count} {}", targets.len() * 2);
    Ok(())
}
