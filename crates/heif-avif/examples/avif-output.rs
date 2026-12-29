// SPDX-License-Identifier: LGPL-3.0-or-later
//! Diagnostic subprocess for the P20 AVIF panel. Never score this process.
//! Each run uses one of the actual whole-image path, a Rust heap ledger,
//! or an isolated RGB8 conversion while the decoded planes are borrowed.
use std::{
    env, fs,
    hint::black_box,
    io::{self, Write},
    time::Instant,
};

#[allow(dead_code)]
#[path = "../../../benchmarks/libheif/rust_meter.rs"]
mod heap;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn page_size() -> Result<usize> {
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn getpagesize() -> std::ffi::c_int;
        }
        // SAFETY: getpagesize has no parameters or ownership requirements.
        let size = usize::try_from(unsafe { getpagesize() })?;
        if size.is_power_of_two() {
            return Ok(size);
        }
    }
    Err("expected a Linux host with power-of-two pages".into())
}

fn replay(plane: heif_avif::PlaneView<'_>, resident: bool) -> Result<Vec<u8>> {
    let (w, h) = (plane.width(), plane.height());
    let len = w as usize * h as usize * 3;
    let page = page_size()?;
    let mut output: Vec<u8> = Vec::new();
    let (reserve, touch) = if resident {
        let start = Instant::now();
        output.try_reserve_exact(len)?;
        let reserve = start.elapsed().as_nanos();
        let start = Instant::now();
        // Write one byte on every intersecting page, including the partial
        // first and last pages. Do not claim the other bytes are initialized.
        let bytes = &mut output.spare_capacity_mut()[..len];
        let first = page - (bytes.as_ptr().addr() % page);
        bytes[0].write(1);
        for at in (first..len).step_by(page) {
            bytes[at].write(1);
        }
        black_box(bytes);
        (reserve, start.elapsed().as_nanos())
    } else {
        (0, 0)
    };
    let before = output.as_ptr();
    let start = Instant::now();
    plane.write_avif_rgb8(&mut output)?;
    let elapsed = start.elapsed().as_nanos();
    if output.len() != len || (resident && before != output.as_ptr()) {
        return Err("unexpected RGB output allocation".into());
    }
    let color = plane.source_color();
    println!(
        "{w} {h} {len} {} {} {} {} {page} {reserve} {touch} {elapsed}",
        plane.format().chroma_id(),
        plane.format().bit_depth(),
        color.matrix,
        u8::from(color.full_range),
    );
    Ok(output)
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let data = fs::read(args.next().ok_or("file")?)?;
    let threads = args.next().ok_or("threads")?.parse::<u32>()?;
    let mode = args.next().ok_or("stage, heap, fresh or resident")?;
    let rgb = match mode.as_str() {
        "stage" => {
            let (image, t) = heif_avif::bench::profile_rgb8_threads(&data, threads)?;
            println!(
                "{} {} {} {} {} {} {} {} {}",
                image.width,
                image.height,
                image.rgb.len(),
                t.pictures,
                t.wall_ns,
                t.cpu_ns,
                t.caller_ns,
                t.dav1d_ns,
                t.pixels_ns
            );
            image.rgb
        }
        "heap" => {
            let (result, _) =
                heap::measure(true, || heif_avif::decode_with_threads(&data, threads));
            let image = result?;
            let usage = heap::stats(true, &[&image.rgb])?;
            println!(
                "{} {} {} {usage}",
                image.width,
                image.height,
                image.rgb.len()
            );
            image.rgb
        }
        "fresh" | "resident" => {
            heif_avif::with_decoded_planes_with_threads(&data, threads, |p| {
                replay(p, mode == "resident")
            })??
        }
        _ => return Err("unknown diagnostic mode".into()),
    };
    match args.next().as_deref() {
        Some("verify") => io::stdout().lock().write_all(&rgb)?,
        None => {
            black_box(&rgb);
        }
        _ => return Err("unexpected argument".into()),
    }
    Ok(())
}
