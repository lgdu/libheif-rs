// SPDX-License-Identifier: LGPL-3.0-or-later
//! Per-image warning snapshots. As in libheif 1.23.7, decoder warnings are
//! local to the current image while colr disagreements accrue on the item.
use super::{ALLOCATION, Error, Failure, context::Handle, image::Image, options::Settings};
use heif_core::Nclx;
use heif_pixels::ItemPlaneOptions;
use std::ffi::{CString, c_int};
use std::sync::{Arc, Mutex, atomic::Ordering};

pub(super) type History = Mutex<Vec<Warning>>;

#[derive(Clone)]
pub(super) struct Warning {
    code: i32,
    subcode: i32,
    message: Arc<CString>,
}

const DISAGREE: &str = "colr box and bitstream colour signalling disagree";

impl Warning {
    pub(super) fn new(code: i32, subcode: i32, text: String) -> Self {
        Self {
            code,
            subcode,
            // Only numbers and constant descriptions, never a plugin pointer.
            message: Arc::new(CString::new(text).expect("internal warning text")),
        }
    }

    pub(crate) fn plugin(code: i32, subcode: i32) -> Self {
        let kind = match code {
            0 => return Self::new(code, subcode, "Success".into()),
            1 => "Input file does not exist",
            2 => "Invalid input",
            3 => "Unsupported file-type",
            4 => "Unsupported feature",
            5 => "Usage error",
            6 => "Memory allocation error",
            7 => "Decoder plugin generated an error",
            8 => "Encoder plugin generated an error",
            9 => "Error during encoding or writing output file",
            10 => "Color profile does not exist",
            11 => "Error while loading plugin",
            12 => "Canceled by user",
            13 => "End of sequence",
            _ => "Unknown error",
        };
        // libheif 1.23.7 error.cc. Warnings keep the public code pair,
        // never text or storage supplied by a transient decoder plugin.
        let detail = match subcode {
            0 => "Unspecified",
            100 => "Unexpected end of file",
            101 => "Invalid box size",
            102 => "No 'ftyp' box",
            103 => "No 'idat' box",
            104 => "No 'meta' box",
            105 => "No 'hdlr' box",
            106 => "No 'hvcC' box",
            107 => "No 'pitm' box",
            108 => "No 'ipco' box",
            109 => "No 'ipma' box",
            110 => "No 'iloc' box",
            111 => "No 'iinf' box",
            112 => "No 'iprp' box",
            113 => "No 'iref' box",
            114 => "Not a 'pict' handler",
            115 => "'ipma' box references a non-existing property",
            116 => "No properties assigned to item",
            117 => "Item has no data",
            118 => "Invalid grid data",
            119 => "Missing grid images",
            120 => "Invalid clean-aperture specification",
            121 => "Invalid overlay data",
            122 => "Overlay image outside of canvas area",
            123 => "Type of auxiliary image unspecified",
            124 => "No or invalid primary item",
            125 => "No 'infe' box",
            126 => "Unknown color profile type",
            127 => "Wrong tile image chroma format",
            128 => "Invalid fractional number",
            129 => "Invalid image size",
            130 => "Invalid pixi box",
            131 => "No 'av1C' box",
            132 => "Wrong tile image pixel depth",
            133 => "Unknown NCLX color primaries",
            134 => "Unknown NCLX transfer characteristics",
            135 => "Unknown NCLX matrix coefficients",
            136 => "Invalid region item data",
            137 => "Image has no 'ispe' property",
            138 => "Camera intrinsic matrix undefined",
            139 => "Camera extrinsic matrix undefined",
            140 => "Invalid JPEG 2000 codestream",
            141 => "No 'vvcC' box",
            142 => "No 'icbr' box",
            143 => "No 'avcC' box",
            149 => "Unsupported or invalid 'mini' box",
            150 => "Invalid data in generic compression inflation",
            151 => "No 'moov' box",
            152 => DISAGREE,
            1000 => "Security limit exceeded",
            1001 => "Compression initialisation method error",
            2000 => "Non-existing item ID referenced",
            2001 => "NULL argument received",
            2002 => "Non-existing image channel referenced",
            2003 => "The version of the passed plugin is not supported",
            2004 => "The version of the passed writer is not supported",
            2005 => "Unsupported parameter",
            2006 => "Invalid parameter value",
            2007 => "Invalid property",
            2008 => "Image reference cycle",
            3000 => "Unsupported codec",
            3001 => "Unsupported image type",
            3002 => "Unsupported data version",
            3003 => "Unsupported color conversion",
            3004 => "Unsupported item construction method",
            3005 => "Unsupported header compression method",
            3006 => "Unsupported generic compression method",
            3007 => "Unsupported essential item property",
            3008 => "Unsupported track type",
            4000 => "Unsupported bit depth",
            5000 => "Cannot write output data",
            5001 => "Initialization problem",
            5002 => "Encoding problem",
            5003 => "Cleanup problem",
            5004 => "Too many regions (>255) in an 'rgan' item.",
            6000 => "Plugin file cannot be loaded",
            6001 => "Trying to remove a plugin that is not loaded",
            6002 => "Error while scanning the directory for plugins",
            6003 if cfg!(feature = "plugin-loading") => {
                "No decoding plugin installed for this compression format"
            }
            6003 => "Support for this compression format has not been built in",
            _ => "Unknown error",
        };
        Self::new(code, subcode, format!("{kind}: {detail}"))
    }

    pub(crate) fn mismatch(text: &str) -> Self {
        Self::new(2, 152, format!("Invalid input: {DISAGREE}: {text}"))
    }
}

fn label(c: Nclx) -> String {
    let range = if c.full_range { "full" } else { "limited" };
    format!("{}/{}/{}/{range}", c.primaries, c.transfer, c.matrix)
}

fn defined(c: Nclx) -> bool {
    (c.primaries, c.transfer, c.matrix, c.full_range) != (2, 2, 2, true)
}

pub(crate) fn conflicts(a: Nclx, b: Nclx) -> bool {
    let disagree = |x, y| x != 2 && y != 2 && x != y;
    a.full_range != b.full_range
        || disagree(a.primaries, b.primaries)
        || disagree(a.transfer, b.transfer)
        || disagree(a.matrix, b.matrix)
}

pub(super) fn collect(h: &Handle, o: &Settings) -> Result<Vec<Warning>, Error> {
    let mut list = Vec::new();
    if let Some(p) = &o.grid_plugin {
        p.append_warnings(&mut list)?;
    }
    let grid = o.grid_warnings.load(Ordering::Relaxed);
    if grid > 0 {
        list.try_reserve_exact(grid).map_err(|_| ALLOCATION)?;
        list.resize(list.len() + grid, Warning::plugin(12, 0));
    }
    let Some(mut signal) = o
        .color_signal
        .lock()
        .map_err(|_| Failure::Decode)?
        .or(h.info.grid_signal)
    else {
        return Ok(list);
    };
    // Both plugins use the NCLX setters, which reset reserved values to 2.
    for (field, valid, subcode) in [
        (
            &mut signal.primaries,
            ItemPlaneOptions::valid_primaries as fn(u16) -> bool,
            133,
        ),
        (&mut signal.transfer, ItemPlaneOptions::valid_transfer, 134),
        (&mut signal.matrix, ItemPlaneOptions::valid_matrix, 135),
    ] {
        if !valid(*field) {
            list.push(Warning::plugin(2, subcode));
            *field = 2;
        }
    }
    let Some(colr) = h.info.profile.filter(|&c| defined(c) && defined(signal)) else {
        return Ok(list);
    };
    if conflicts(colr, signal) {
        let mut history = h.history().lock().map_err(|_| Failure::Decode)?;
        history.try_reserve(2).map_err(|_| ALLOCATION)?;
        history.push(Warning::mismatch(&format!(
            "colr box NCLX ({}) disagrees with bitstream signalling ({}); colr takes precedence per ISO/IEC 14496-12 and ISO/IEC 23000-22 (MIAF)",
            label(colr), label(signal)
        )));
        if o.autocorrect && signal.full_range && !colr.full_range {
            history.push(Warning::mismatch(
                "Autocorrecting full-range flag to ON (colr=limited, bitstream=full)",
            ));
        }
        list.try_reserve(history.len()).map_err(|_| ALLOCATION)?;
        list.extend_from_slice(&history);
    }
    Ok(list)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_add_decoding_warning(image: *mut Image, value: Error) {
    // SAFETY: the plugin must have exclusive access during this mutation.
    if let Some(img) = unsafe { image.as_mut() } {
        if img.warnings.try_reserve(1).is_ok() {
            img.warnings
                .push(Warning::plugin(value.code, value.subcode));
        }
    }
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn heif_image_get_decoding_warnings(
    image: *mut Image,
    first: c_int,
    out: *mut Error,
    capacity: c_int,
) -> c_int {
    // SAFETY: caller retains a live image throughout the query.
    let Some(img) = (unsafe { image.as_ref() }) else {
        return 0;
    };
    if capacity == 0 {
        return img.warnings.len().min(i32::MAX as usize) as i32;
    }
    if out.is_null() || first < 0 || capacity < 0 {
        return 0;
    }
    let Some(rest) = img.warnings.get(first as usize..) else {
        return 0;
    };
    let count = rest.len().min(capacity as usize);
    for (i, item) in rest.iter().take(count).enumerate() {
        let value = Error {
            code: item.code,
            subcode: item.subcode,
            message: item.message.as_ptr(),
        };
        // SAFETY: C grants capacity writable, disjoint slots. Messages are
        // immutable and remain valid until the owning image is released.
        unsafe { out.add(i).write(value) };
    }
    count as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unspecified_components_do_not_mask_a_range_conflict() {
        let a = Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: false,
        };
        let b = Nclx { matrix: 2, ..a };
        assert!(!conflicts(a, b));
        assert!(conflicts(
            a,
            Nclx {
                full_range: true,
                ..b
            }
        ));
        assert!(conflicts(a, Nclx { matrix: 1, ..b }));
    }
}
