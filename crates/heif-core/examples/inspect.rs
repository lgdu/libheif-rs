//! Read only enough bytes for a leading file type box and its size check.
use std::{env, error::Error, fs::File, io::Read};

use heif_core::{Brand, FileType, MAX_FTYP_BYTES};

fn display(brand: Brand) -> String {
    brand.escape_ascii().to_string()
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("usage: cargo run --example inspect -- <path>")?;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FTYP_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let info = FileType::parse(&bytes)?;
    println!("major brand    {}", display(info.major_brand));
    println!("minor version  {}", info.minor_version);
    for brand in info.compatible_brands() {
        println!("compatible     {}", display(brand));
    }
    Ok(())
}
