// SPDX-License-Identifier: LGPL-3.0-or-later
//! Standalone single-threaded demux/index probe, built against both revisions.
use heif_core::{
    FragmentPacket, FragmentReader, SequenceConfig, SequenceDescriptions, SequenceMovie,
    SequencePlays, SequenceWriter,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    env, fs,
    io::Read,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

struct Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static HIGH: AtomicUsize = AtomicUsize::new(0);
fn add(n: usize) {
    HIGH.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
}
// Count live requested bytes, excluding allocator overhead and temporary
// realloc copies. Process RSS is measured separately by the parent.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            add(layout.size())
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            LIVE.fetch_sub(layout.size(), Relaxed);
            add(size);
        }
        q
    }
}
#[global_allocator]
static ALLOC: Meter = Meter;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
struct Digest {
    count: usize,
    hash: u64,
    changes: usize,
    description: u32,
}
impl Digest {
    fn mix(&mut self, num: u64) {
        self.hash = self.hash.wrapping_mul(31).wrapping_add(num);
    }
    fn packet(&mut self, p: FragmentPacket<'_>) {
        assert_eq!(p.sample_index, self.count);
        if p.description_index != self.description {
            self.description = p.description_index;
            self.changes += 1;
        }
        for n in [
            u64::from(p.track_id),
            u64::from(p.timescale),
            p.dts,
            p.pts.unwrap_or(i64::MIN) as u64,
            u64::from(p.decode_duration),
            u64::from(p.is_sync),
            u64::from(p.description_index),
            p.bytes.len() as u64,
        ] {
            self.mix(n);
        }
        for &v in p.bytes {
            self.mix(u64::from(v));
        }
        self.count += 1;
    }
}

fn make(file: &[u8]) -> Result<()> {
    let m = SequenceMovie::parse(file)?;
    let t = m.heic_track(0)?;
    assert_eq!(t.samples().len(), 21312);
    assert_eq!(t.timescale, 24000);
    let config = SequenceConfig::Heic(t.hevc_config);
    let mut alt = t.hevc_config.to_vec();
    // Same SPS/PPS, second hvcC explicitly declares avgFrameRate in fps*256.
    alt[19..21].copy_from_slice(&(24u16 * 256).to_be_bytes());
    assert_ne!(alt, t.hevc_config);
    let mut w =
        SequenceWriter::with_optional_color(192, 80, 24000, SequencePlays::Finite(1), None)?;
    let mut entries = vec![];
    let mut id = 2;
    for pass in 0..5 {
        for s in t.samples() {
            if s.is_sync {
                id = 3 - id;
            }
            assert_eq!(s.duration, 1000);
            w.push_sample_at(
                s.bytes,
                1000,
                s.is_sync,
                pass * t.samples().len() + s.pts as usize / 1000,
            )?;
            entries.push(id);
        }
    }
    let flat = w.finish_with_descriptions(
        SequenceDescriptions {
            configs: &[config, SequenceConfig::Heic(&alt)],
            indices: &entries,
        },
        None,
        None,
    )?;
    fs::write("multi.mp4", &flat)?;
    for (stem, data) in [("multi", flat.as_slice()), ("b", file)] {
        let movie = SequenceMovie::parse(data)?;
        let path = format!("{stem}.frag.mp4");
        movie.write_fragmented(u64::from(movie.timescale) * 2, fs::File::create(path)?)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    let path = &args[2];
    let mode = args[1].as_str();
    #[cfg(current)]
    if mode == "packets" {
        return packets(path);
    }
    #[cfg(current)]
    if mode == "recover" {
        return recover(path);
    }
    if mode == "make" {
        return make(&fs::read(path)?);
    }
    let mut d = Digest::default();
    let mut buffered = 0;
    let before = LIVE.load(Relaxed);
    HIGH.store(before, Relaxed);
    let mut first = 0;
    let mut opened = 0;
    let mut input = fs::File::open(path)?;
    let mut buf = [0u8; 16384];
    match mode {
        "retain" => {
            let mut r = FragmentReader::new(input.metadata()?.len() as usize);
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                r.push(&buf[..n])?;
                buffered = r.bytes().len();
                while let Some(p) = r.next_packet() {
                    if first == 0 {
                        first = buffered;
                    }
                    d.packet(p);
                }
            }
            // Do not charge a full-movie index to only one side. All fixtures
            // have explicit box lengths. Validation also runs in index mode.
            assert!(r.next_packet().is_none());
        }
        #[cfg(current)]
        "window" => {
            let mut r = heif_core::FragmentWindow::new(256 * 1024);
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                let mut offset = 0;
                while offset < n {
                    let used = r.push(&buf[offset..n])?;
                    assert_ne!(used, 0);
                    offset += used;
                    buffered = buffered.max(r.buffered_bytes());
                    let pos = r.position();
                    while let Some(p) = r.next_packet() {
                        if first == 0 {
                            first = pos as usize;
                        }
                        d.packet(p);
                    }
                }
            }
            assert_eq!(r.finish()?, heif_core::FragmentStatus::Finished);
            assert_eq!(r.position(), input.metadata()?.len());
        }
        _ => {
            let data = fs::read(path)?;
            buffered = data.len();
            let m = SequenceMovie::parse(&data)?;
            let id = m.tracks()[0].id;
            opened = LIVE.load(Relaxed) - before;
            match mode {
                "open" => {
                    d.mix(m.duration);
                    d.mix(u64::from(id));
                }
                "index" => {
                    for s in m.samples(id)? {
                        d.count += 1;
                        for v in [
                            s.dts,
                            s.pts,
                            u64::from(s.duration),
                            u64::from(s.decode_duration),
                            u64::from(s.is_sync),
                            u64::from(s.description_index),
                            s.bytes.len() as u64,
                        ] {
                            d.mix(v);
                        }
                    }
                }
                "seek" => {
                    let t = m.visual_track(id)?;
                    d.count = t.samples().len();
                    d.changes = t.description_count();
                    let mut state = 1u64;
                    for _ in 0..4096 {
                        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                        let tick = state % t.duration;
                        let i = t.sample_at_pts(tick).unwrap();
                        let sample = &t.samples()[i];
                        assert!(
                            sample.pts <= tick && tick < sample.pts + u64::from(sample.duration)
                        );
                        d.mix(i as u64);
                        d.mix(t.nearest_sync_sample(i).unwrap() as u64);
                    }
                }
                _ => return Err("unknown probe".into()),
            }
        }
    }
    let peak = HIGH.load(Relaxed) - before;
    println!(
        "{} {:x} {} {} {} {} {}",
        d.count, d.hash, d.changes, buffered, first, opened, peak
    );
    Ok(())
}

// The two controlled HEVC fixtures have 48-frame closed GOPs and may switch
// hvcC records. Export only complete packet data
// from the first GOP and from a checkpoint after descriptor changes.
#[cfg(current)]
fn recover(path: &str) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut input = fs::File::open(path)?;
    let mut r = heif_core::FragmentWindow::new(256 * 1024);
    let mut buf = [0u8; 16384];
    let mut mark = None;
    for (target, name) in [(0, "first"), (223, "linear"), (223, "restart")] {
        if name == "restart" {
            r.restore(mark.as_ref().unwrap())?;
        }
        let mut out = fs::File::create(format!("{name}.hevc"))?;
        let mut count = 0;
        let mut frame = 0;
        while count < 48 {
            let pos = r.position();
            input.seek(SeekFrom::Start(pos))?;
            let n = input.read(&mut buf)?;
            assert!(n > 0 && r.push(&buf[..n])? > 0);
            if r.status()? != heif_core::FragmentStatus::Ready {
                continue;
            }
            let tracks = r.tracks()?;
            let entries = tracks[0].descriptions().len();
            let configs = (1..=entries as u32)
                .map(|i| match tracks[0].visual_description(i)?.entry {
                    heif_core::VisualEntry::Hevc(e) => Ok(e.hevc_config.to_vec()),
                    _ => Err(heif_core::ItemError::Invalid("HEVC description")),
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let entries = configs
                .iter()
                .map(|v| heif_core::HevcEntry::parse(v))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            while let Some(p) = r.next_packet() {
                if p.sample_index < target * 48 {
                    continue;
                }
                assert_eq!(p.sample_index, target * 48 + count);
                let entry = &entries[p.description_index as usize - 1];
                if count == 0 {
                    assert!(p.is_sync);
                    for nal in entry.config_nals() {
                        out.write_all(&[0, 0, 0, 1])?;
                        out.write_all(nal)?;
                    }
                    frame = p.sample_index;
                }
                heif_core::scan_nal_units(p.bytes, entry.nal_length_size, |nal| {
                    out.write_all(&[0, 0, 0, 1]).unwrap();
                    out.write_all(nal).unwrap();
                    Ok(())
                })?;
                count += 1;
            }
            if name == "linear" && count == 0 && r.status()? == heif_core::FragmentStatus::NeedMore
            {
                if let Ok(cp) = r.checkpoint() {
                    mark = Some(cp);
                }
            }
        }
        assert_eq!(count, 48);
        println!(
            "{name} {frame} {} {}",
            if target == 0 {
                0
            } else {
                mark.as_ref().unwrap().offset()
            },
            r.position()
        );
    }
    Ok(())
}

// Binary transcript used outside the measured process. Leave timestamps
// signed until the FFprobe comparison normalizes the two clock origins.
#[cfg(current)]
fn packets(path: &str) -> Result<()> {
    use std::io::Write;
    let mut file = fs::File::open(path)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut r = heif_core::FragmentWindow::new(256 * 1024);
    let mut buf = [0; 16384];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut pos = 0;
        while pos < n {
            let used = r.push(&buf[pos..n])?;
            assert_ne!(used, 0);
            pos += used;
            while let Some(p) = r.next_packet() {
                out.write_all(&p.pts.unwrap().to_be_bytes())?;
                out.write_all(&p.dts.to_be_bytes())?;
                out.write_all(&p.decode_duration.to_be_bytes())?;
                out.write_all(&(p.bytes.len() as u32).to_be_bytes())?;
                out.write_all(&[u8::from(p.is_sync)])?;
                out.write_all(p.bytes)?;
            }
        }
    }
    assert_eq!(r.finish()?, heif_core::FragmentStatus::Finished);
    out.flush()?;
    Ok(())
}
