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
    // v1.23.7 exposes five calibration parameters. Unlike the Rust
    // projection matrix, irot swaps dimensions only. clap uses the new
    // rounded dimensions when computing the principal point correction.
    let index = ImageIndex::parse(h.bytes()).ok()?;
    let m = index.camera_intrinsics(h.info.id).ok()??;
    let (mut w, mut height) = (f64::from(h.info.ispe_width), f64::from(h.info.ispe_height));
    let mut fx = m.focal_length_x * w;
    let mut fy = m.focal_length_y.map_or(fx, |v| v * height);
    let mut cx = m.principal_point_x * w;
    let mut cy = m.principal_point_y * height;
    let mut skew = m.skew;
    for b in index.associated_properties(h.info.id).ok()? {
        match &b.kind {
            b"clap" => {
                let mut words = b.payload.chunks_exact(4);
                let mut word = || Some(u32::from_be_bytes(words.next()?.try_into().ok()?));
                let mut rational = |signed| {
                    let n = word()?;
                    let d = word()?;
                    let n = if signed {
                        f64::from(n as i32)
                    } else {
                        f64::from(n)
                    };
                    (d != 0).then(|| n / f64::from(d))
                };
                let (cw, ch) = (rational(false)?, rational(false)?);
                w = cw.round();
                height = ch.round();
                cx -= (w - cw) * 0.5 + rational(true)?;
                cy -= (height - ch) * 0.5 + rational(true)?;
            }
            b"irot" if b.payload.first()? & 1 != 0 => std::mem::swap(&mut w, &mut height),
            b"imir" if b.payload.first()? & 1 != 0 => {
                fx = -fx;
                skew = -skew;
                cx = w - 1. - cx;
            }
            b"imir" => {
                fy = -fy;
                cy = height - 1. - cy;
            }
            _ => {}
        }
    }
    Some([fx, fy, cx, cy, skew])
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
#[cfg(unix)]
#[unsafe(no_mangle)]
extern "C" fn heif_context_debug_dump_boxes_to_file(c: Option<&Context>, fd: i32) {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    fn dump(data: &[u8], depth: usize, out: &mut impl Write) -> std::io::Result<()> {
        if depth > 24 {
            return Ok(());
        }
        for b in Boxes::new(data).flatten() {
            writeln!(
                out,
                "{}Box: {} ({} payload bytes)",
                "  ".repeat(depth),
                String::from_utf8_lossy(&b.kind),
                b.payload.len()
            )?;
            match &b.kind {
                b"meta" | b"iref" => dump(b.payload.get(4..).unwrap_or_default(), depth + 1, out)?,
                b"iprp" | b"ipco" | b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"grpl" => {
                    dump(b.payload, depth + 1, out)?
                }
                _ => {}
            }
        }
        Ok(())
    }
    if let Some(c) = c.filter(|_| fd >= 0) {
        // SAFETY: caller lends an open file descriptor. The wrapper never closes it.
        let mut out = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
        let _ = dump(c.bytes(), 0, &mut *out);
    }
}
set!(heif_context_set_write_mini_format, Context, i32, |c, v| c
    .settings
    .notes()
    .mini =
    v != 0);

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u8,
}
impl Bits {
    fn push(&mut self, v: u32, n: usize) {
        for k in (0..n).rev() {
            if self.used == 0 {
                self.bytes.push(0)
            }
            let pos = self.bytes.len() - 1;
            self.bytes[pos] |= (((v >> k) & 1) as u8) << (7 - self.used);
            self.used = (self.used + 1) % 8;
        }
    }
}
/// Only minimize losslessly representable single-item SDR files. As in
/// libheif, a request falls back to the regular container if ineligible.
pub(crate) fn minimize(data: &[u8]) -> Option<Vec<u8>> {
    let index = ImageIndex::parse(data).ok()?;
    if index.items().len() != 1 || Boxes::new(data).flatten().any(|b| &b.kind == b"moov") {
        return None;
    }
    let item = index.resolve(index.primary_id()).ok()?;
    let (brand, cfg) = match &item.kind {
        b"av01" => (b"avif", item.av1_config?),
        b"hvc1" => (b"heic", item.hevc_config?),
        _ => return None,
    };
    let (w, h) = (item.width, item.height);
    if w == 0
        || h == 0
        || w.max(h) > 32768
        || cfg.len() > 4095
        || item.data.is_empty()
        || item.data.len() > 1 << 28
    {
        return None;
    }
    for b in index.associated_properties(item.id).ok()? {
        match &b.kind {
            b"ispe" | b"pixi" | b"hvcC" | b"av1C" => {}
            b"colr" if b.payload.starts_with(b"nclx") => {}
            _ => return None,
        }
    }
    let info = crate::decode::inspect_id(data, item.id).ok()?;
    let color = item.color.unwrap_or(heif_core::Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    });
    let chroma = if info.preferred.0 == 2 {
        0
    } else {
        info.preferred.1
    };
    if !matches!(info.luma, 8 | 10 | 12)
        || !(0..=3).contains(&chroma)
        || !matches!(color.transfer, 1 | 2 | 6 | 13)
    {
        return None;
    }
    let mut b = Bits::default();
    b.push(0, 4);
    b.push(color.full_range.into(), 1);
    b.push(1, 2);
    b.push(0, 4);
    b.push(chroma as u32, 2);
    b.push(0, 3);
    b.push(1, 1);
    b.push(w - 1, 15);
    b.push(h - 1, 15);
    b.push(
        0,
        match chroma {
            1 => 2,
            2 => 1,
            _ => 0,
        },
    );
    b.push(u32::from(info.luma != 8), 1);
    if info.luma != 8 {
        b.push(info.luma as u32 - 9, 3)
    }
    for n in [color.primaries, color.transfer, color.matrix] {
        if n > 255 {
            return None;
        }
        b.push(n.into(), 8)
    }
    b.push(3, 2);
    b.push(cfg.len() as u32, 12);
    b.push(item.data.len() as u32 - 1, 28);
    let mut out = b"\0\0\0\x10ftypmif3".to_vec();
    out.extend(brand);
    out.extend(((8 + b.bytes.len() + cfg.len() + item.data.len()) as u32).to_be_bytes());
    out.extend(b"mini");
    out.extend(b.bytes);
    out.extend(cfg);
    out.extend(item.data.as_ref());
    MiniImage::parse(&out).ok()?;
    Some(out)
}
pub(crate) fn expand(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mini = MiniImage::parse(data).map_err(Failure::from)?;
    let mut file = mini.planar_decode_input().map_err(Failure::from)?;
    let idx = ImageIndex::parse(&file).map_err(Failure::from)?;
    let props = idx
        .associated_properties(idx.primary_id())
        .map_err(Failure::from)?;
    if let Some(p) = props
        .iter()
        .find(|p| p.payload.starts_with(b"nclx") && p.payload.len() == 11)
    {
        let k = p.payload.as_ptr() as usize - file.as_ptr() as usize + 4;
        file[k..k + 2].copy_from_slice(&mini.color.primaries.to_be_bytes());
        file[k + 2..k + 4].copy_from_slice(&mini.color.transfer.to_be_bytes());
        file[k + 4..k + 6].copy_from_slice(&mini.color.matrix.to_be_bytes());
        file[k + 6] = u8::from(mini.color.full_range) << 7;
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
