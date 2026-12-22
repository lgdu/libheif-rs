//! Decode an AVIF to a binary PPM stream on stdout.
use std::{
    env,
    error::Error,
    fs,
    io::{self, Write},
};

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::args_os().nth(1).ok_or("usage: decode <image.avif>")?;
    let image = heif_avif::decode(&fs::read(path)?)?;
    let mut out = io::stdout().lock();
    write!(out, "P6\n{} {}\n255\n", image.width, image.height)?;
    out.write_all(&image.rgb)?;
    Ok(())
}
