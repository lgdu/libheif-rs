//! Opt-in local check. Only aggregate counts are emitted.
use heif_core::{FileType, MAX_FTYP_BYTES};
use std::{
    env, fs,
    io::{self, Read},
};

#[test]
#[ignore = "set HEIF_CORPUS to a local directory of authorized images"]
fn local_file_types() -> io::Result<()> {
    let root = env::var_os("HEIF_CORPUS")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("set HEIF_CORPUS to a nonempty directory path"))?;
    let mut bytes = Vec::with_capacity(MAX_FTYP_BYTES + 1);
    let mut total = 0;
    let mut rejected = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !["heic", "heif", "hif", "avif"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        {
            continue;
        }
        bytes.clear();
        fs::File::open(path)?
            .take(MAX_FTYP_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        total += 1;
        if FileType::parse(&bytes).is_err() {
            rejected += 1;
        }
    }
    assert!(total > 0, "no supported files in the directory");
    println!("files checked: {total}, rejected headers: {rejected}");
    assert_eq!(rejected, 0, "some files lack a supported leading ftyp box");
    Ok(())
}
