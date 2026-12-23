// SPDX-License-Identifier: LGPL-3.0-or-later
//! Inspect HEIF tone-map inputs without a decoder or pixel buffers.
//! Report input positions so a local inventory need not disclose filenames.
use heif_core::{
    HuaweiGainMap, ImageIndex, IsoGainMapDiagnostics, ItemError, OppoGainMap, Orientation,
    PrimaryImage,
};
use std::{env, fs, process::ExitCode};

fn inspect(data: &[u8]) -> Result<Option<String>, ItemError> {
    let index = ImageIndex::parse(data)?;
    let Some(map) = index.iso_gain_map()? else {
        return Ok(None);
    };
    let (kind, mut width, mut height) = match map.image {
        PrimaryImage::Coded(i) => ("hvc1", i.width, i.height),
        PrimaryImage::Grid(g) => ("grid", g.width, g.height),
    };
    for op in map.orientation {
        if matches!(op, Orientation::Rotate(1 | 3)) {
            std::mem::swap(&mut width, &mut height);
        }
    }
    let m = map.metadata;
    let mut summary = format!(
        "tmap={} base={} gain={} {kind} {width}x{height} sets={} base_colour={} stops={}..{}",
        map.tmap_id,
        index.primary_id(),
        map.id,
        m.channels,
        m.use_base_colour_space,
        m.base_hdr_headroom,
        m.alternate_hdr_headroom
    );
    if let Ok(grid) = index.grid() {
        let mut base = (grid.width, grid.height);
        for op in grid.orientation {
            if matches!(op, Orientation::Rotate(1 | 3)) {
                base = (base.1, base.0);
            }
        }
        let (w, h) = base;
        summary.push_str(&format!(" base_size={w}x{h}"));
        if let Some(c) = grid.color {
            summary.push_str(&format!(
                " base_nclx={}/{}/{}",
                c.primaries, c.transfer, c.matrix
            ));
        }
    }
    if let Some(c) = map.alternate_color {
        summary.push_str(&format!(
            " tmap_nclx={}/{}/{}",
            c.primaries, c.transfer, c.matrix
        ));
    }
    if let Some(profile) = map.alternate_icc_profile {
        summary.push_str(&format!(" tmap_icc_bytes={}", profile.len()));
    }
    Ok(Some(summary))
}

// Query each item directly. In particular, neither the gain image nor the
// alternate rendition may supply missing static properties for the base.
fn properties(id: usize, data: &[u8]) -> Result<(), ItemError> {
    let show = |role: &str, item: u32, metadata: heif_core::HdrMetadata| {
        let clli = metadata.content_light_level.map_or_else(
            || "-".to_owned(),
            |p| {
                format!(
                    "{}/{}",
                    p.max_content_light_level, p.max_pic_average_light_level
                )
            },
        );
        let mdcv = metadata.mastering_display_colour_volume.map_or_else(
            || "-".to_owned(),
            |p| {
                let v = p.decode();
                format!(
                    "{:.4}/{:.4}",
                    v.min_display_mastering_luminance, v.max_display_mastering_luminance
                )
            },
        );
        println!("{id} {role}={item} clli={clli} mdcv_min_max={mdcv}");
    };
    if let Some((d, [base, tmap, gain])) = IsoGainMapDiagnostics::inspect_with_hdr_metadata(data)? {
        show("base", d.base_id, base);
        show("tmap", d.tmap_id, tmap);
        show("gain", d.gain_id, gain);
    } else {
        let index = ImageIndex::parse(data)?;
        show(
            "base",
            index.primary_id(),
            index.hdr_metadata(index.primary_id())?,
        );
    }
    Ok(())
}

fn describe(id: usize, data: &[u8]) -> Result<(), ItemError> {
    // The OPPO parser requires an unambiguous grid without a primary
    // tmap and validates the bounds of the HEIF prefix independently.
    if let Some(local) = OppoGainMap::parse(data)? {
        let source = match local.source_metadata() {
            Ok(Some(meta)) => format!(
                "sets={} stops={}..{}",
                meta.channels, meta.base_hdr_headroom, meta.alternate_hdr_headroom
            ),
            Ok(None) => "none".to_owned(),
            Err(e) => format!("invalid ({e})"),
        };
        println!(
            "{id} OPPO jxrs JPEG {}x{} sets=3 stops=0..{} source_APP2={source}",
            local.width, local.height, local.metadata.alternate_hdr_headroom
        );
        return Ok(());
    }
    match inspect(data) {
        Ok(Some(summary)) => println!("{id} {summary}"),
        Ok(None) => println!("{id} no primary tmap"),
        Err(e) => {
            if let Ok(Some(diagnostic)) = IsoGainMapDiagnostics::inspect(data) {
                if let Ok(map) = HuaweiGainMap::parse(data) {
                    println!(
                        "{id} Huawei uncalibrated {}x{} stops=0..{} raw gain available, external curve required {diagnostic:?}",
                        map.image.width, map.image.height, map.alternate_hdr_headroom
                    );
                } else {
                    println!("{id} diagnostic only {diagnostic:?}");
                }
            }
            return Err(e);
        }
    }
    Ok(())
}

// Inventory only. Check every referenced HEVC tile, never the first
// hvcC box in the file (which might describe a thumbnail or auxiliary).
fn depth(item: &heif_core::PrimaryItem<'_>) -> Result<u8, ItemError> {
    if &item.kind != b"hvc1" {
        return Err(ItemError::Unsupported("non-HEVC primary"));
    }
    let c = item
        .hevc_config
        .filter(|c| c.len() >= 23 && c[0] == 1)
        .ok_or(ItemError::Invalid("HEVC configuration"))?;
    let bits = 8 + (c[17] & 7);
    if (c[16] & 3 != 0 && c[17] & 7 != c[18] & 7)
        || item
            .pixel_depths
            .is_some_and(|v| v.is_empty() || v.iter().any(|&b| b != bits))
    {
        return Err(ItemError::Invalid("inconsistent HEVC depth"));
    }
    Ok(bits)
}

fn reverse_candidate(id: usize, data: &[u8]) -> Result<(), ItemError> {
    let index = ImageIndex::parse(data)?;
    let (bits, color) = match index.grid() {
        Ok(g) => {
            let bits = depth(g.tiles.first().ok_or(ItemError::Invalid("empty grid"))?)?;
            for tile in g.tiles.iter().skip(1) {
                if depth(tile)? != bits {
                    return Err(ItemError::Invalid("mixed HEVC depth"));
                }
            }
            if g.pixel_depths
                .is_some_and(|v| v.is_empty() || v.iter().any(|&b| b != bits))
            {
                return Err(ItemError::Invalid("inconsistent grid depth"));
            }
            (bits, g.color)
        }
        Err(_) => {
            let item = index.primary()?;
            (depth(&item)?, item.color)
        }
    };
    let transfer = color.map_or(2, |c| c.transfer);
    let direction = match index.iso_gain_map()? {
        None => "absent",
        Some(item) if item.metadata.base_hdr_headroom > item.metadata.alternate_hdr_headroom => {
            "reverse"
        }
        Some(item) if item.metadata.base_hdr_headroom < item.metadata.alternate_hdr_headroom => {
            "forward"
        }
        Some(_) => "equal",
    };
    let candidate = bits == 10 && matches!(transfer, 16 | 18) && direction == "reverse";
    println!(
        "{id} primary_depth={bits} transfer={transfer} tmap={direction} candidate={candidate}"
    );
    Ok(())
}

fn main() -> ExitCode {
    let mut files = env::args_os().skip(1).peekable();
    let include_properties = files.next_if(|arg| arg == "--properties").is_some();
    let screen = files.next_if(|arg| arg == "--reverse10").is_some();
    if files.peek().is_none() {
        eprintln!("usage: inspect-iso [--properties] [--reverse10] <path> ...");
        return ExitCode::FAILURE;
    }
    let mut status = ExitCode::SUCCESS;
    for (n, path) in files.enumerate() {
        let id = n + 1;
        match fs::read(path) {
            Ok(data) => {
                if include_properties {
                    if let Err(e) = properties(id, &data) {
                        println!("{id} property query failed ({e})");
                        status = ExitCode::FAILURE;
                    }
                }
                let result = if screen {
                    reverse_candidate(id, &data)
                } else {
                    describe(id, &data)
                };
                if let Err(e) = result {
                    println!("{id} unsupported or invalid input ({e})");
                    status = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                println!("{id} read failed ({})", e.kind());
                status = ExitCode::FAILURE;
            }
        }
    }
    status
}
