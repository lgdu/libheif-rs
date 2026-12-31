// SPDX-License-Identifier: LGPL-3.0-or-later
//! Camera matrices, entity groups, diagnostic box listing and minimized stills.
use crate::{
    Error, Failure, NULL,
    context::{Context, Handle},
    error,
    ffi::*,
    guarded,
};
use heif_core::{Boxes, CameraExtrinsics, ImageIndex, mini::MiniImage};
use std::ptr;
fn intrinsic(h: &Handle) -> Option<[f64; 5]> {
    ImageIndex::parse(h.bytes())
        .ok()?
        .libheif_camera_intrinsics(h.info.id)
        .ok()?
}
fn extrinsic(h: &Handle) -> Option<CameraExtrinsics> {
    ImageIndex::parse(h.bytes())
        .ok()?
        .camera_extrinsics(h.info.id)
        .ok()?
}
get!(
    heif_image_handle_has_camera_intrinsic_matrix,
    Handle,
    i32,
    0,
    |h| intrinsic(h).is_some().into()
);
get!(
    heif_image_handle_has_camera_extrinsic_matrix,
    Handle,
    i32,
    0,
    |h| extrinsic(h).is_some().into()
);
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_camera_intrinsic_matrix(
    h: Option<&Handle>,
    out: Option<&mut [f64; 5]>,
) -> Error {
    guarded(|| {
        *out.ok_or(NULL)? =
            intrinsic(h.ok_or(NULL)?).ok_or(error(5, 138, c"Camera intrinsics undefined"))?;
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_camera_extrinsic_matrix(
    h: Option<&Handle>,
    out: Option<&mut *mut CameraExtrinsics>,
) -> Error {
    guarded(|| {
        let p = out.ok_or(NULL)?;
        *p = owned(extrinsic(h.ok_or(NULL)?).ok_or(error(
            5,
            139,
            c"Camera extrinsics undefined",
        ))?);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_camera_extrinsic_matrix_get_rotation_matrix(
    e: Option<&CameraExtrinsics>,
    out: Option<&mut [f64; 9]>,
) -> Error {
    guarded(|| {
        *out.ok_or(NULL)? = e.ok_or(NULL)?.rotation_matrix().map_err(Failure::from)?;
        Ok(())
    })
}
release!(heif_camera_extrinsic_matrix_release, CameraExtrinsics);

#[repr(C)]
struct Group {
    id: u32,
    kind: u32,
    items: *mut u32,
    count: u32,
}
// These are the concrete Box_EntityToGroup types registered in libheif
// 1.23.7. Generic children of grpl can have unrelated payload layouts.
pub(crate) fn entity_group_type(kind: &[u8; 4]) -> bool {
    matches!(kind, b"altr" | b"ster" | b"pymd")
}
fn groups(bytes: &[u8], ty: u32, item: u32) -> Option<Vec<Group>> {
    let meta = Boxes::new(bytes).flatten().find(|b| &b.kind == b"meta")?;
    let groups = Boxes::new(meta.payload.get(4..)?)
        .flatten()
        .find(|b| &b.kind == b"grpl")?;
    let mut out = vec![];
    let mut has_child = false;
    for b in Boxes::new(groups.payload).flatten() {
        has_child = true;
        if !entity_group_type(&b.kind) {
            continue;
        }
        let kind = u32::from_be_bytes(b.kind);
        if ty != 0 && kind != ty {
            continue;
        }
        let Some(header) = b.payload.get(..12) else {
            continue;
        };
        let id = u32::from_be_bytes(header[4..8].try_into().ok()?);
        let count = u32::from_be_bytes(header[8..12].try_into().ok()?);
        let Some(raw) = b
            .payload
            .get(12..)
            .and_then(|s| s.get(..(count as usize).checked_mul(4)?))
        else {
            continue;
        };
        let ids: Vec<_> = raw
            .chunks_exact(4)
            .map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
            .collect();
        if item == 0 || ids.contains(&item) {
            out.push(Group {
                id,
                kind,
                items: if ids.is_empty() {
                    ptr::null_mut()
                } else {
                    Box::into_raw(ids.into_boxed_slice()).cast()
                },
                count,
            })
        }
    }
    has_child.then_some(out)
}
#[unsafe(no_mangle)]
extern "C" fn heif_context_get_entity_groups(
    c: Option<&Context>,
    ty: u32,
    id: u32,
    n: Option<&mut i32>,
) -> *mut Group {
    let Some(n) = n else { return ptr::null_mut() };
    *n = 0;
    let Some(v) = c.and_then(|c| groups(c.bytes(), ty, id)) else {
        return ptr::null_mut();
    };
    // A filtered-out array is non-null and releasable even with zero entries.
    *n = v.len() as i32;
    Box::into_raw(v.into_boxed_slice()).cast()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_entity_groups_release(p: *mut Group, n: i32) {
    if p.is_null() || n < 0 {
        return;
    }
    // SAFETY: the pointer and count are the unmodified pair returned by get_entity_groups.
    let groups = unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(p, n as usize)) };
    for g in &groups {
        if g.items.is_null() {
            continue;
        }
        // SAFETY: each group uniquely owns its boxed entity list.
        unsafe {
            drop(Box::from_raw(ptr::slice_from_raw_parts_mut(
                g.items,
                g.count as usize,
            )))
        }
    }
}
#[cfg(any(unix, windows, test))]
fn dump(
    data: &[u8],
    depth: usize,
    full: bool,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    if depth > 24 {
        return Ok(());
    }
    if depth == 0 && data.get(8..12) == Some(b"mif3") {
        if let Ok(text) = heif_core::mini::dump(data) {
            return out.write_all(text.as_bytes());
        }
    }
    for b in Boxes::new(data).flatten() {
        if &b.kind == b"prfr" {
            if let Ok(text) = heif_core::OmafProjection::dump_box(b.payload) {
                out.write_all(text.as_bytes())?;
                continue;
            }
        }
        writeln!(
            out,
            "{}Box: {} ({} payload bytes)",
            "  ".repeat(depth),
            String::from_utf8_lossy(&b.kind),
            b.payload.len()
        )?;
        match &b.kind {
            b"meta" | b"iref" => {
                dump(b.payload.get(4..).unwrap_or_default(), depth + 1, full, out)?
            }
            b"j2kH" | b"iprp" | b"ipco" | b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl"
            | b"grpl" => dump(b.payload, depth + 1, full, out)?,
            b"sdtp" => {
                let samples = b.payload.get(4..).unwrap_or_default();
                let shown = if full {
                    samples.len()
                } else {
                    samples.len().min(64)
                };
                for (i, v) in samples[..shown].iter().enumerate() {
                    writeln!(
                        out,
                        "  [{i}] is_leading: {}, depends_on: {}, is_depended_on: {}, has_redundancy: {}",
                        v >> 6,
                        (v >> 4) & 3,
                        (v >> 2) & 3,
                        v & 3
                    )?;
                }
                if samples.len() > shown {
                    writeln!(out, "  ... {} more", samples.len() - shown)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn upstream_bounded_dependency_dump() {
    let mut data = 50020u32.to_be_bytes().to_vec();
    data.extend_from_slice(b"j2kH");
    data.extend_from_slice(&50012u32.to_be_bytes());
    data.extend_from_slice(b"sdtp");
    data.resize(50020, 0);
    let output = |full| {
        let mut out = Vec::new();
        dump(&data, 0, full, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    let short = output(false);
    assert!(short.len() < 16 * 1024 && short.contains("more"));
    let long = output(true);
    assert!(long.len() > 50000 && !long.contains("more") && long.contains("[49999]"));
}
// libheif accepts a C runtime file descriptor. On Windows it is not
// a HANDLE. Write through the same CRT without taking ownership of it.
#[cfg(windows)]
struct Descriptor(i32);

#[cfg(windows)]
impl std::io::Write for Descriptor {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        unsafe extern "C" {
            fn _write(fd: i32, bytes: *const u8, len: u32) -> i32;
        }
        let len = buf.len().min(i32::MAX as usize) as u32;
        // SAFETY: the caller lends a live CRT descriptor and the slice
        // covers the complete prefix until this synchronous call returns.
        let n = unsafe { _write(self.0, buf.as_ptr(), len) };
        usize::try_from(n).map_err(|_| std::io::Error::other("box dump write failed"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(any(unix, windows))]
#[unsafe(no_mangle)]
extern "C" fn heif_context_debug_dump_boxes_to_file(c: Option<&Context>, fd: i32) {
    if let Some(c) = c.filter(|_| fd >= 0) {
        #[cfg(unix)]
        {
            use std::os::fd::FromRawFd;
            // SAFETY: caller lends an open file descriptor. The wrapper never closes it.
            let mut out = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
            let _ = dump(c.bytes(), 0, false, &mut *out);
        }
        #[cfg(windows)]
        let _ = dump(c.bytes(), 0, false, &mut Descriptor(fd));
    }
}
set!(heif_context_set_write_mini_format, Context, i32, |c, v| c
    .settings
    .notes()
    .mini =
    v != 0);

/// Only single SDR images with lossless Annex O representations are eligible.
/// In particular a second attachment, a named item, a group, an unrelated
/// reference, or a profile on the coverage image must survive in a regular file.
pub(crate) fn minimize(data: &[u8]) -> Option<Vec<u8>> {
    let index = ImageIndex::parse(data).ok()?;
    if index.items().len() > 4 {
        return None;
    }
    for entry in Boxes::new(data) {
        let b = entry.ok()?;
        match &b.kind {
            b"ftyp" | b"mdat" | b"free" => (),
            b"meta" => {
                for child in Boxes::new(b.payload.get(4..)?) {
                    if !matches!(
                        &child.ok()?.kind,
                        b"hdlr"
                            | b"pitm"
                            | b"iinf"
                            | b"iloc"
                            | b"iprp"
                            | b"iref"
                            | b"idat"
                            | b"free"
                    ) {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    let item = index.primary().ok()?;
    let (brand, cfg) = match &item.kind {
        b"av01" => (b"avif", item.av1_config?),
        b"hvc1" => (b"heic", item.hevc_config?),
        _ => return None,
    };
    let alpha = index.alpha_image_id(item.id).ok()?;
    let mut exif = None;
    let mut xmp = None;
    let mut compressed = false;
    for entry in index.items() {
        if entry.protected {
            return None;
        }
        let deflate = crate::metadata::mini_fields(data, entry)?;
        if entry.id == item.id || Some(entry.id) == alpha {
            continue;
        }
        if !index.associated_properties(entry.id).ok()?.is_empty() {
            return None;
        }
        let raw = index.raw_item_data(entry.id, 1 << 20).ok()?;
        if raw.is_empty() {
            return None;
        }
        match &entry.kind {
            b"Exif" if exif.is_none() => exif = Some((entry.id, raw)),
            b"mime" if xmp.is_none() => {
                compressed = deflate;
                xmp = Some((entry.id, raw))
            }
            _ => return None,
        }
    }
    // A single compression flag covers both metadata streams. Keep prem
    // references in a regular document too, since v1.23.7 ignores the mini bit.
    if compressed && exif.is_some() {
        return None;
    }
    let mut expected = Vec::new();
    if let Some(id) = alpha {
        expected.push((*b"auxl", id));
    }
    if let Some((id, _)) = &exif {
        expected.push((*b"cdsc", *id));
    }
    if let Some((id, _)) = &xmp {
        expected.push((*b"cdsc", *id));
    }
    for r in index.references() {
        if r.to != item.id {
            return None;
        }
        let i = expected.iter().position(|k| *k == (r.kind, r.from))?;
        expected.swap_remove(i);
    }
    if !expected.is_empty() {
        return None;
    }

    let info = crate::decode::inspect_id(data, item.id).ok()?;
    let chroma = if info.preferred.0 == 2 {
        0
    } else {
        u8::try_from(info.preferred.1).ok()?
    };
    let props = index.associated_properties(item.id).ok()?;
    let orientation =
        heif_core::mini::orientation(props.iter().map(|b| (b.kind, b.payload))).ok()?;
    let mut icc = None;
    let mut nclx = false;
    for b in props {
        match &b.kind {
            b"ispe" | b"pixi" | b"hvcC" | b"av1C" | b"irot" | b"imir" => {}
            b"colr" if !nclx && b.payload.starts_with(b"nclx") && b.payload.len() == 11 => {
                nclx = true
            }
            b"colr" if icc.is_none() && b.payload.starts_with(b"prof") && b.payload.len() > 4 => {
                icc = Some(&b.payload[4..])
            }
            b"free" if b.payload.is_empty() => (),
            _ => return None,
        }
    }
    let color = item.color.unwrap_or(heif_core::Nclx {
        primaries: if icc.is_some() { 2 } else { 1 },
        transfer: if icc.is_some() { 2 } else { 13 },
        matrix: if chroma == 0 { 2 } else { 6 },
        full_range: true,
    });
    if !matches!(color.transfer, 1 | 2 | 6 | 13) {
        return None;
    }
    let mut mini = MiniImage::new(
        *brand,
        (item.width, item.height),
        chroma,
        u8::try_from(info.luma).ok()?,
        cfg,
        item.data.as_ref(),
    )
    .ok()?;
    mini.orientation = orientation;
    mini.explicit_cicp = nclx || icc.is_none();
    mini.color = color;
    mini.icc = icc.unwrap_or_default();
    mini.exif = exif.as_ref().map_or(&[], |(_, bytes)| bytes.as_ref());
    mini.xmp = xmp.as_ref().map_or(&[], |(_, bytes)| bytes.as_ref());
    mini.compressed_metadata = compressed;
    let coverage;
    if let Some(id) = alpha {
        coverage = index.resolve(id).ok()?;
        let aux = crate::decode::inspect_id(data, id).ok()?;
        let props = index.associated_properties(id).ok()?;
        if (coverage.kind, coverage.width, coverage.height) != (item.kind, item.width, item.height)
            || aux.luma != info.luma
            || aux.preferred.0 != 2
            || heif_core::mini::orientation(props.iter().map(|b| (b.kind, b.payload))).ok()?
                != orientation
        {
            return None;
        }
        for b in props {
            match &b.kind {
                b"ispe" | b"pixi" | b"hvcC" | b"av1C" | b"irot" | b"imir" => (),
                b"auxC" if b.payload.len() == coverage.auxiliary_type?.len() + 5 => (),
                b"free" if b.payload.is_empty() => (),
                _ => return None,
            }
        }
        mini.set_alpha(
            coverage.av1_config.or(coverage.hevc_config)?,
            &coverage.data,
            false,
        );
    }
    mini.encode().ok()
}

pub(crate) fn expand(
    data: &[u8],
    budget: &crate::limits::Budget,
    tables: &mut Option<crate::limits::Reservation>,
) -> Result<Vec<u8>, Error> {
    let mini = MiniImage::parse(data).map_err(Failure::from)?;
    let inflate = mini.compressed_metadata && !mini.exif.is_empty();
    let file = mini
        .expand(if inflate {
            budget.input_limit()
        } else {
            mini.exif.len()
        })
        .map_err(Failure::from)?;
    if inflate {
        let count = ImageIndex::parse(&file)
            .and_then(|idx| idx.raw_item_data(6, 1 << 28))
            .map_err(Failure::from)?
            .len();
        tables
            .as_mut()
            .ok_or(crate::limits::EXCEEDED)?
            .add_persistent(count)?;
    }
    Ok(file)
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn c_layout() {
    crate::layout::fields!("heif_entity_group",Group, entity_group_id=>id, entity_group_type=>kind, entities=>items, num_entities=>count);
}
