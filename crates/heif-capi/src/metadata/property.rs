// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use std::ffi::CString;

// New display fields have typed accessors. Only their tags are needed
// here, as they never satisfy raw() or the transform/text selectors.
fn associated(ctx: &Context, id: u32) -> Vec<BoxView<'_>> {
    if let Some(e) = ctx.early_items() {
        return e.metadata_properties(id);
    }
    let mut all = properties(ctx.bytes(), id);
    if !all.is_empty() {
        all.extend(ctx.settings.tags(id).into_iter().map(|kind| BoxView {
            kind,
            payload: &[],
            payload_offset: 0,
        }));
    }
    all
}

unsafe fn enumerate(
    ctx: Option<&Context>,
    id: u32,
    out: *mut u32,
    count: i32,
    accept: impl Fn([u8; 4]) -> bool,
) -> i32 {
    let Some(ctx) = ctx else { return 0 };
    let ids = associated(ctx, id)
        .into_iter()
        .enumerate()
        .filter(|(_, p)| accept(p.kind))
        .map(|(i, _)| i as u32 + 1);
    if out.is_null() {
        return ids.count() as i32;
    }
    // SAFETY: caller supplies count writable property IDs.
    unsafe { write_ids(out, count, ids) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_properties_of_type(
    ctx: Option<&Context>,
    id: u32,
    ty: u32,
    out: *mut u32,
    count: i32,
) -> i32 {
    // SAFETY: forwarded C output span.
    unsafe {
        enumerate(ctx, id, out, count, |kind| {
            ty == 0 || kind == ty.to_be_bytes()
        })
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_transformation_properties(
    ctx: Option<&Context>,
    id: u32,
    out: *mut u32,
    count: i32,
) -> i32 {
    // SAFETY: forwarded C output span.
    unsafe {
        enumerate(ctx, id, out, count, |kind| {
            matches!(&kind, b"irot" | b"imir" | b"clap")
        })
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_property_type(ctx: Option<&Context>, id: u32, prop: u32) -> u32 {
    let Some(ctx) = ctx else { return 0 };
    let Some(pos) = prop.checked_sub(1) else {
        return 0;
    };
    associated(ctx, id)
        .get(pos as usize)
        .map_or(0, |b| u32::from_be_bytes(b.kind))
}

// The typed getters accept property zero to mean the first matching
// property. This convention does not apply to get_property_type itself.
pub(crate) fn lookup(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    accept: impl Fn(&BoxView<'_>) -> bool,
) -> Result<BoxView<'_>, Error> {
    let all = associated(ctx.ok_or(NULL)?, id);
    if prop == 0 {
        return all.into_iter().find(accept).ok_or(NOT_FOUND);
    }
    if all.is_empty() {
        return Err(NOT_FOUND);
    }
    all.get(prop as usize - 1)
        .copied()
        .filter(accept)
        .ok_or(INVALID_PROPERTY)
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_property_transform_rotation_ccw(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
) -> i32 {
    lookup(ctx, id, prop, |b| &b.kind == b"irot")
        .ok()
        .and_then(|b| b.payload.first())
        .map_or(-1, |v| i32::from(v & 3) * 90)
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_property_transform_mirror(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
) -> i32 {
    lookup(ctx, id, prop, |b| &b.kind == b"imir")
        .ok()
        .and_then(|b| b.payload.first())
        .map_or(-1, |v| i32::from(v & 1))
}

// Return borders rather than the right/bottom inclusive coordinates.
// libheif truncates left, rounds top with half the denominator added,
// and rounds both inclusive endpoints again. Use wide signed arithmetic
// even for negative offsets and fractional clean apertures.
fn borders(n: i32, len: [i128; 2], offset: [i128; 2], round_start: bool) -> Option<(i32, i32)> {
    let [size, d] = len;
    let [delta, q] = offset;
    if n <= 0 || d <= 0 || q <= 0 {
        return None;
    }
    let denominator = 2 * d * q;
    let start = ((i128::from(n) * d - size) * q
        + 2 * delta * d
        + if round_start { denominator / 2 } else { 0 })
        / denominator;
    let last = (size + (start - 1) * d + d / 2) / d;
    Some((
        start.try_into().ok()?,
        (i128::from(n) - 1 - last).try_into().ok()?,
    ))
}

fn crop(data: &[u8], w: i32, h: i32) -> Option<[i32; 4]> {
    let mut words = data.chunks_exact(4);
    let mut read = || Some(u32::from_be_bytes(words.next()?.try_into().ok()?));
    let width = [read()? as i128, read()? as i128];
    let height = [read()? as i128, read()? as i128];
    let x = [read()? as i32 as i128, read()? as i128];
    let y = [read()? as i32 as i128, read()? as i128];
    let (left, right) = borders(w, width, x, false)?;
    let (top, bottom) = borders(h, height, y, true)?;
    Some([left, top, right, bottom])
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_item_get_property_transform_crop_borders(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    w: i32,
    h: i32,
    left: *mut i32,
    top: *mut i32,
    right: *mut i32,
    bottom: *mut i32,
) {
    let Ok(b) = lookup(ctx, id, prop, |b| &b.kind == b"clap") else {
        return;
    };
    let values = crop(b.payload, w, h).unwrap_or_default();
    for (out, value) in [left, top, right, bottom].into_iter().zip(values) {
        if !out.is_null() {
            // SAFETY: each optional output is a caller-provided integer.
            unsafe {
                out.write(value);
            }
        }
    }
}

fn owned_string(fields: &mut &[u8]) -> *mut c_char {
    // field() stops before a NUL byte, so there are no interior NULs.
    CString::new(field(fields)).unwrap_or_default().into_raw()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_property_extended_language(
    ctx: Option<&Context>,
    id: u32,
    out: *mut *mut c_char,
) -> Error {
    guarded(|| {
        if ctx.is_none() || out.is_null() {
            return Err(error(5, 2006, c"Invalid parameter"));
        }
        let property = lookup(ctx, id, 0, |b| &b.kind == b"elng")?;
        let mut fields = property.payload.get(4..).ok_or(Failure::Truncated)?;
        // The C API transfers a writable buffer. Free by pointer alone so
        // that shortening its contents cannot change the allocation layout.
        let lang = CString::new(field(&mut fields)).unwrap_or_default();
        let lang = items::allocated(lang.as_bytes_with_nul())?;
        // SAFETY: the caller owns one output slot and releases this independent copy.
        unsafe {
            out.write(lang.cast());
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_string_release(s: *const c_char) {
    // SAFETY: accepts only strings transferred via items::allocated.
    unsafe {
        items::release(&mut s.cast_mut());
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_property_user_description(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    out: *mut *mut UserDescription,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        let property = lookup(ctx, id, prop, |b| &b.kind == b"udes")?;
        let mut fields = property.payload.get(4..).ok_or(Failure::Truncated)?;
        let result = Box::new(UserDescription {
            lang: owned_string(&mut fields),
            name: owned_string(&mut fields),
            description: owned_string(&mut fields),
            tags: owned_string(&mut fields),
            ..Default::default()
        });
        // SAFETY: transfer one owned object through the caller's result slot.
        unsafe {
            out.write(Box::into_raw(result));
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_property_user_description_release(owned: *mut UserDescription) {
    if owned.is_null() {
        return;
    }
    // SAFETY: accepting only an unmodified result from the paired getter.
    let desc = unsafe { Box::from_raw(owned) };
    for s in [desc.lang, desc.name, desc.description, desc.tags] {
        // SAFETY: each field has a separate allocation from owned_string().
        unsafe {
            drop(CString::from_raw(s.cast_mut()));
        }
    }
}

// Raw access is available only for Box_other in the reference build.
// The known property classes have typed parsers, not a raw-data vector.
fn raw(b: &BoxView<'_>) -> bool {
    match &b.kind {
        b"uuid" => b
            .payload
            .get(..16)
            .and_then(|s| s.try_into().ok())
            .is_some_and(|uuid| {
                !matches!(
                    u128::from_be_bytes(uuid),
                    0x22cc04c7d6d94e079d904eb6ecbaf3a3
                        | 0x4363e9145b7d4aab97aebea69803b434
                        | 0x261ef3741d975bbaacbd9d2c8ea73522
                        | 0x9db9dd6e373c5a4e811021fc83a911fd
                )
            }),
        b"ispe" | b"auxC" | b"irot" | b"imir" | b"clap" | b"iscl" | b"rref" | b"hvcC" | b"av1C"
        | b"vvcC" | b"colr" | b"pixi" | b"pasp" | b"lsel" | b"a1op" | b"a1lx" | b"clli"
        | b"mdcv" | b"amve" | b"ndwt" | b"cmin" | b"cmex" | b"udes" | b"jpgC" | b"elng"
        | b"cmpd" | b"uncC" | b"cmpC" | b"icef" | b"cpat" | b"splz" | b"sbpm" | b"snuc"
        | b"cloc" | b"j2kH" | b"cdef" | b"cmap" | b"pclr" | b"j2kL" | b"mskC" | b"itai"
        | b"taic" | b"avcC" | b"tilC" | b"prfr" | b"free" | b"skip" => false,
        _ => true,
    }
}

fn payload(ctx: Option<&Context>, id: u32, prop: u32) -> Result<&[u8], Error> {
    let b = lookup(ctx, id, prop, raw)?;
    Ok(if &b.kind == b"uuid" {
        &b.payload[16..]
    } else {
        b.payload
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_property_raw_size(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    out: *mut usize,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        let bytes = payload(ctx, id, prop)?;
        // SAFETY: caller supplies one writable size_t.
        unsafe {
            out.write(bytes.len());
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_property_raw_data(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    out: *mut u8,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        let bytes = payload(ctx, id, prop)?;
        // SAFETY: destination must fit the size returned by raw_size.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_get_property_uuid_type(
    ctx: Option<&Context>,
    id: u32,
    prop: u32,
    out: *mut u8,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        let b = lookup(ctx, id, prop, raw)?;
        if &b.kind == b"uuid" {
            // SAFETY: raw() verified 16 input bytes. C requires a 16-byte output.
            unsafe {
                ptr::copy_nonoverlapping(b.payload.as_ptr(), out, 16);
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crop_keeps_asymmetric_rounding() {
        assert_eq!(borders(8, [5, 1], [0, 1], false), Some((1, 2)));
        assert_eq!(borders(8, [5, 1], [0, 1], true), Some((2, 1)));
        assert_eq!(borders(8, [4, 1], [-1, 1], true), Some((1, 3)));
        assert_eq!(borders(8, [4, 0], [0, 1], true), None);
        assert_eq!(borders(0, [4, 1], [0, 1], true), None);
    }
}
