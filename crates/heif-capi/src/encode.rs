// SPDX-License-Identifier: LGPL-3.0-or-later
//! Encode independent still images, keeping the original packets for later
//! primary selection and re-muxing. No caller pixel or option pointers escape.
mod author;
mod codec;
mod derived;
#[cfg(feature = "experimental-images")]
mod pyramid;
pub(super) use derived::GridDraft;
pub(crate) mod options;
pub(crate) mod pixels;
pub(crate) mod write;

use crate::{
    Error, Failure, NULL, UNSUPPORTED,
    context::{Context, Handle},
    encoder::Encoder,
    error, guarded,
    image::Image,
};
use heif_core::{GridTransform, ImageCollection, Nclx};
use options::EncodingOptions;
use std::{
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

const ENCODE: Error = error(8, 0, c"Encoding failed");
const INVALID: Error = error(5, 2006, c"Invalid encoder setting");
type Properties = Vec<([u8; 4], Vec<u8>)>;
struct Item {
    id: u32,
    packet: Vec<u8>,
    properties: Properties,
    alpha: Option<(u32, bool)>,
}

#[derive(Clone, Default)]
pub(crate) struct Collection {
    pub(crate) primary: Arc<AtomicU32>,
    items: Vec<Arc<Item>>,
    // Unknown essential fields can be authored, but must remain
    // undecodable when read back. Keep only the writer preview optional.
    pub(super) essential_at_write: Vec<usize>,
    pub(crate) edits: heif_core::StillEdits,
}

impl Collection {
    pub(crate) fn reserve(&mut self, notes: &crate::annotations::Notes) -> Result<(), Error> {
        notes.reserve(self.next_id() - 1, &mut self.edits)
    }
    pub(crate) fn reserve_tracks(
        &mut self,
        tracks: impl Iterator<Item = u32>,
    ) -> Result<(), Error> {
        for id in tracks {
            if id >= self.next_id() {
                self.edits.reserve_track(id).map_err(Failure::from)?;
            }
        }
        Ok(())
    }
    fn next_id(&self) -> u32 {
        (self.items.len() + self.edits.metadata_count() + self.edits.reserved_tracks()) as u32 + 1
    }
    fn slot(&self, id: u32) -> Result<u32, Error> {
        self.items
            .binary_search_by_key(&id, |i| i.id)
            .map(|p| p as u32 + 1)
            .map_err(|_| Failure::NoItem.into())
    }
    fn check_handle(&self, h: &Handle) -> Result<u32, Error> {
        let id = h.info.id;
        if !h
            .authored()
            .is_some_and(|old| Arc::ptr_eq(&old.primary, &self.primary))
            || (!self.edits.is_canvas(id)
                && self.items[(self.slot(id)? - 1) as usize].alpha.is_some())
        {
            return Err(Failure::NoItem.into());
        }
        Ok(id)
    }
    fn publish(mut self, ctx: &mut Context, primary: u32, id: u32) -> Result<Handle, Error> {
        let bytes = self.serialize(primary)?;
        ctx.publish(self, bytes, primary, id)
    }

    pub(super) fn configured(
        &self,
        primary: u32,
        ty: heif_core::FileType<'_>,
        fields: &[(u32, [u8; 4], Vec<u8>)],
    ) -> Result<Vec<u8>, Error> {
        let mut copy = self.clone();
        copy.edits
            .restore_essential(&self.essential_at_write)
            .map_err(Failure::from)?;
        copy.edits.set_file_type(ty).map_err(Failure::from)?;
        let last = copy.next_id() - 1;
        for (id, kind, data) in fields {
            if *id <= last {
                copy.edits
                    .property(last, *id, *kind, data.clone(), false)
                    .map_err(Failure::from)?;
            }
        }
        copy.serialize(primary)
    }

    fn serialize(&mut self, primary: u32) -> Result<Vec<u8>, Error> {
        let files: Vec<_> = self.items.iter().map(|i| i.packet.as_slice()).collect();
        self.edits.select_canvas(primary);
        if files.is_empty() {
            return Ok(self.edits.write_masks(primary).map_err(Failure::from)?);
        }
        let selected = if self.edits.is_canvas(primary) {
            1
        } else {
            self.slot(primary)?
        };
        let mut set = ImageCollection::for_encoding(&files, selected).map_err(|_| UNSUPPORTED)?;
        for (i, item) in (1..).zip(self.items.iter()) {
            if let Some((parent, premultiplied)) = item.alpha {
                set.set_alpha(i, self.slot(parent)?, premultiplied)
                    .map_err(|_| ENCODE)?;
            }
            set.set_still_properties(
                i,
                item.properties
                    .iter()
                    .map(|(kind, data)| (*kind, data.as_slice())),
            )
            .map_err(|_| ENCODE)?;
        }
        Ok(set.write_with_items(&self.edits).map_err(Failure::from)?)
    }
}

fn display(image: &Image, options: &EncodingOptions, nclx: Option<Nclx>) -> Properties {
    let mut props = Properties::new();
    if let Some((kind, profile)) = &image.profiles.icc {
        let mut data = kind.to_be_bytes().to_vec();
        data.extend_from_slice(profile);
        props.push((*b"colr", data));
    }
    if let Some(n) = nclx.filter(|_| {
        options.no_nclx == 0 && (options.save_both != 0 || image.profiles.icc.is_none())
    }) {
        let mut data = b"nclx".to_vec();
        for v in [n.primaries, n.transfer, n.matrix] {
            data.extend(v.to_be_bytes());
        }
        data.push(u8::from(n.full_range) << 7);
        props.push((*b"colr", data));
    }
    props.extend(display_properties(image.profiles.display));
    if let Some(v @ 0..=31) = image.extra.projection {
        props.push((*b"prfr", vec![0, 0, 0, 0, v as u8]));
    }
    if let Some(t) = image.extra.tai {
        let mut data = vec![0; 4];
        data.extend(
            heif_core::TaiTimestamp {
                tai_timestamp: t.tai_timestamp,
                synchronization_state: t.synchronization_state != 0,
                timestamp_generation_failure: t.timestamp_generation_failure != 0,
                timestamp_is_modified: t.timestamp_is_modified != 0,
            }
            .to_packet(),
        );
        props.push((*b"itai", data));
    }
    props
}

pub(super) fn display_properties(d: crate::profiles::Display) -> Properties {
    let mut props = Properties::new();
    macro_rules! property {
        ($key:literal,$($value:expr),+) => {{
            let mut bytes=Vec::new();
            $(bytes.extend($value.to_be_bytes());)+
            props.push((*$key,bytes));
        }}
    }
    if let Some((x, y)) = d.pasp.filter(|(x, y)| x != y) {
        property!(b"pasp", x, y);
    }
    if let Some(c) = d.clli {
        property!(
            b"clli",
            c.max_content_light_level,
            c.max_pic_average_light_level
        );
    }
    if let Some(m) = d.mdcv {
        let [x, y] = [m.display_primaries_x, m.display_primaries_y];
        property!(
            b"mdcv",
            x[0],
            y[0],
            x[1],
            y[1],
            x[2],
            y[2],
            m.white_point_x,
            m.white_point_y,
            m.max_display_mastering_luminance,
            m.min_display_mastering_luminance
        );
    }
    if let Some(a) = d.amve {
        property!(
            b"amve",
            a.ambient_illumination,
            a.ambient_light_x,
            a.ambient_light_y
        );
    }
    if let Some(n) = d.ndwt {
        property!(b"ndwt", 0u32, n);
    }
    props
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_encode_image(
    ctx: *mut Context,
    image: *const Image,
    encoder: *mut Encoder,
    input: *const EncodingOptions,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: forward the C arguments unchanged.
    unsafe { encode(ctx, image, encoder, input, out, None) }
}

unsafe fn encode(
    ctx: *mut Context,
    image: *const Image,
    encoder: *mut Encoder,
    input: *const EncodingOptions,
    out: *mut *mut Handle,
    thumbnail: Option<(&Handle, i32)>,
) -> Error {
    guarded(|| {
        if !out.is_null() {
            // SAFETY: the optional destination holds a writable handle pointer.
            unsafe { out.write(ptr::null_mut()) };
        }
        // SAFETY: live objects of the indicated types. The context is exclusive
        // during this operation, the image and settings are read-only.
        let (ctx, image, encoder) = unsafe {
            (
                ctx.as_mut().ok_or(NULL)?,
                image.as_ref().ok_or(NULL)?,
                encoder.as_ref().ok_or(NULL)?,
            )
        };
        let mut options = EncodingOptions::default();
        // SAFETY: copies at most the caller's declared version.
        unsafe { options::heif_encoding_options_copy(&mut options, input) };
        if encoder.format == 9 && encoder.session.is_none() {
            if thumbnail.is_some() || image.colorspace != 2 || image.chroma != 0 {
                return Err(crate::UNSUPPORTED);
            }
            let (pixels, stride, bits, width, height) = image.plane(0).ok_or(Failure::Invalid)?;
            if bits != 8
                || (width, height) != (image.width, image.height)
                || stride < width as usize
                || width == 0
            {
                return Err(crate::UNSUPPORTED);
            }
            ctx.limits.check_pixels(width, height)?;
            let size = (width as usize)
                .checked_mul(height as usize)
                .ok_or(Failure::Limit)?;
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(size).map_err(|_| Failure::Limit)?;
            for row in pixels.chunks(stride).take(height as usize) {
                bytes.extend_from_slice(row.get(..width as usize).ok_or(Failure::Invalid)?);
            }
            let mut c = ctx.collection()?;
            let id = c.next_id();
            c.edits
                .mask(id, (width, height), bytes)
                .map_err(Failure::from)?;
            let primary = c.primary.load(Ordering::Relaxed);
            let handle = c.publish(ctx, if primary == 0 { id } else { primary }, id)?;
            if !out.is_null() {
                // SAFETY: the caller provided a writable handle slot.
                unsafe { out.write(crate::ffi::owned(handle)) }
            }
            return Ok(());
        }
        if matches!(encoder.format, 2 | 3 | 5 | 7 | 10) {
            if thumbnail.is_some() {
                return Err(UNSUPPORTED);
            }
            // SAFETY: the profile, when present, is readable during encoding.
            let profile = unsafe { output_profile(&options) };
            let handle = encode_plugin_still(ctx, image, encoder, &options, profile)?;
            if !out.is_null() {
                // SAFETY: transfer only a complete, validated image.
                unsafe { out.write(crate::ffi::owned(handle)) }
            }
            return Ok(());
        }
        if encoder.format == 8 {
            if thumbnail.is_some() {
                return Err(crate::UNSUPPORTED);
            }
            // SAFETY: any nested unci parameters remain readable during encoding.
            let handle = unsafe {
                crate::image::unci::encode(ctx, image, &options, None, encoder.preserve_capture)?
            };
            if !out.is_null() {
                // SAFETY: out is writable and receives a single owned handle.
                unsafe { out.write(crate::ffi::owned(handle)) }
            }
            return Ok(());
        }
        let mut collection = ctx.collection()?;
        if thumbnail.is_none() {
            check_hevc_input(image, encoder)?;
        }
        ctx.limits.check_pixels(image.width, image.height)?;
        let id = collection.next_id();
        let primary = match collection.primary.load(Ordering::Relaxed) {
            0 => id,
            old => old,
        };
        let scaled;
        let image = if let Some((owner, size)) = thumbnail {
            collection.check_handle(owner)?;
            let size = u32::try_from(size).map_err(|_| INVALID)?;
            let max = image.width.max(image.height);
            if max <= size {
                return Ok(());
            }
            let dimension =
                |v: u32| ((u64::from(v) * u64::from(size) / u64::from(max)) as u32) & !1;
            scaled = image.scale(dimension(image.width), dimension(image.height))?;
            check_hevc_input(&scaled, encoder)?;
            &scaled
        } else {
            image
        };
        // SAFETY: a non-null output profile is borrowed during this call.
        let profile = unsafe { output_profile(&options) }.or(if input.is_null() {
            None
        } else {
            image.profiles.nclx
        });
        collection
            .items
            .extend(packets(id, image, encoder, &options, profile)?);
        if let Some((owner, _)) = thumbnail {
            collection
                .edits
                .reference(collection.next_id() - 1, *b"thmb", id, &[owner.info.id])
                .map_err(Failure::from)?;
        }
        let handle = collection.publish(ctx, primary, id)?;
        if !out.is_null() {
            // SAFETY: transfer ownership only after mux and validation succeed.
            unsafe { out.write(Box::into_raw(Box::new(handle))) };
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_set_primary_image(
    ctx: *mut Context,
    handle: *mut Handle,
) -> Error {
    guarded(|| {
        // SAFETY: the context is exclusive and the handle remains live.
        let (ctx, h) = unsafe { (ctx.as_mut().ok_or(NULL)?, handle.as_ref().ok_or(NULL)?) };
        #[cfg(feature = "experimental-images")]
        if h.info.tiled
            && h.writing()
            && (ctx.draft(h).is_ok()
                || (std::ptr::eq(h.settings(), ctx.settings.as_ref())
                    && h.bytes().as_ptr() == ctx.bytes().as_ptr()))
        {
            // The supported single tili item is primary even before the
            // last tile is submitted. Do not serialize an incomplete draft.
            return Ok(());
        }
        if !h.writing() {
            return ctx.select_read_primary(h);
        }
        let c = ctx.collection()?;
        let id = c.check_handle(h)?;
        if !heif_core::ImageIndex::parse(ctx.bytes())
            .map_err(Failure::from)?
            .top_level_images()
            .any(|i| i.id == id)
        {
            return Err(INVALID);
        }
        c.publish(ctx, id, id)?;
        Ok(())
    })
}

fn orientation(options: &EncodingOptions) -> Result<Properties, Error> {
    let mut transforms = Properties::new();
    for &op in GridTransform::from_exif_orientation(
        options.image_orientation.try_into().map_err(|_| INVALID)?,
    )
    .map_err(|_| INVALID)?
    {
        match op {
            GridTransform::Rotate(v) => transforms.push((*b"irot", vec![v])),
            GridTransform::Mirror(v) => transforms.push((*b"imir", vec![v])),
            _ => return Err(INVALID),
        }
    }
    Ok(transforms)
}

unsafe fn output_profile(options: &EncodingOptions) -> Option<Nclx> {
    // SAFETY: a non-null profile is borrowed for this call only.
    unsafe { options.output_nclx_profile.as_ref() }.map(|n| Nclx {
        primaries: n.color_primaries as u16,
        transfer: n.transfer_characteristics as u16,
        matrix: n.matrix_coefficients as u16,
        full_range: n.full_range_flag != 0,
    })
}

// hvcC stores bitDepthMinus8 in three bits. Reject unrepresentable
// input before the conversion path can turn this into a layout error.
pub(crate) fn check_hevc_input(image: &Image, encoder: &Encoder) -> Result<(), Error> {
    if encoder.format != 1 {
        return Ok(());
    }
    if [0, 1, 2, 3, 4, 5, 10]
        .iter()
        .any(|&c| image.plane(c).is_some_and(|p| p.2 > 15))
    {
        return Err(error(
            4,
            4000,
            c"HEVC bit depth exceeds the 15-bit hvcC limit",
        ));
    }
    // The built-in x265 adapter rounds up both dimensions before applying
    // the HEVC Level 7.2 luma limit, including for monochrome input.
    let rounded = |v: u32| (u64::from(v).max(64) + 1) & !1;
    if encoder.session.is_none()
        && rounded(image.width).saturating_mul(rounded(image.height)) > 142_606_336
    {
        return Err(error(9, 5002, c"Image too large for x265 (HEVC Level 7.2)"));
    }
    Ok(())
}

/// Additional plugin formats use their own configuration and framing. Reject
/// properties that cannot yet be preserved on this single-item path.
fn encode_plugin_still(
    ctx: &mut Context,
    image: &Image,
    encoder: &Encoder,
    options: &EncodingOptions,
    profile: Option<Nclx>,
) -> Result<Handle, Error> {
    let session = encoder.session.as_ref().ok_or(UNSUPPORTED)?;
    let display = image.profiles.display;
    if options.image_orientation != 1
        || encoder.preserve_capture
        || image.profiles.icc.is_some()
        || display.clli.is_some()
        || display.mdcv.is_some()
        || display.amve.is_some()
        || display.ndwt.is_some()
        || display.pasp.is_some_and(|(a, b)| a != b)
    {
        return Err(UNSUPPORTED);
    }
    ctx.limits.check_pixels(image.width, image.height)?;
    // Encoder_JPEG::get_forced_output_nclx takes priority over the
    // caller's target, both when converting pixels and signalling colr.
    let profile = if encoder.format == 3 {
        Some(Nclx {
            primaries: 6,
            transfer: 6,
            matrix: 6,
            full_range: true,
        })
    } else {
        profile
    };
    let prepared;
    let input = if image.plane(0).is_some_and(|p| p.2 == 16) {
        if profile.is_some_and(|p| Some(p) != image.profiles.nclx)
            || (options.save_alpha != 0 && image.plane(6).is_some())
        {
            return Err(UNSUPPORTED);
        }
        image
    } else {
        let mut negotiated = encoder.clone();
        negotiated.chroma = session.input_chroma(image)?;
        let (color, alpha) =
            pixels::prepare(image, &negotiated, options, profile.or(image.profiles.nclx))?;
        if alpha.is_some() {
            return Err(UNSUPPORTED);
        }
        prepared = crate::plugins::Session::prepare_image(color, false, image, profile.is_some())?;
        &prepared
    };
    let save = options.no_nclx == 0;
    let data = match encoder.format {
        2 => session.encode_avc(input, save)?,
        3 => session.encode_jpeg(input, save)?,
        5 => session.encode_vvc(input, save)?,
        7 | 10 => session.encode_jpeg2000(input, save)?,
        _ => return Err(UNSUPPORTED),
    };
    ctx.install_single(data)
}

fn packets(
    id: u32,
    image: &Image,
    encoder: &Encoder,
    options: &EncodingOptions,
    profile: Option<Nclx>,
) -> Result<Vec<Arc<Item>>, Error> {
    let mut items = Vec::new();
    let transforms = orientation(options)?;
    // The plugin negotiates a layout with each image, after its parameters
    // have been applied. Keep validation, conversion and alpha muxing shared.
    let mut negotiated;
    let encoder = if let Some(session) = &encoder.session {
        negotiated = encoder.clone();
        negotiated.chroma = session.input_chroma(image)?;
        &negotiated
    } else {
        encoder
    };
    let (mut color, alpha) =
        pixels::prepare(image, encoder, options, profile.or(image.profiles.nclx))?;
    // With no colour profile, a monochrome plane passes through
    // unchanged and the native encoder leaves its CICP fields unspecified.
    let untagged_mono = color.format.chroma_id() == 0 && profile.or(image.profiles.nclx).is_none();
    if untagged_mono {
        color.source_color = Nclx {
            primaries: 2,
            transfer: 2,
            matrix: 2,
            full_range: true,
        };
    }
    let mut properties = display(image, options, profile);

    let encode = |plane, alpha| {
        if let Some(session) = &encoder.session {
            session.encode(plane, alpha, image, profile.is_some())
        } else {
            codec::encode(
                encoder,
                &plane,
                alpha,
                if alpha {
                    None
                } else {
                    image.profiles.display.pasp
                },
                !alpha && untagged_mono,
            )
        }
    };
    let packet = encode(color, false)?;
    if encoder.preserve_capture {
        // Normalize against actual coded dimensions (including x265 padding).
        properties.extend(crate::capture::properties(image, &packet)?);
        image.write_compressed_sensors(&mut properties, alpha.is_some())?;
    }
    properties.extend_from_slice(&transforms);
    items.push(Arc::new(Item {
        id,
        packet,
        properties,
        alpha: None,
    }));
    if let Some(a) = alpha {
        let packet = encode(a, true)?;
        items.push(Arc::new(Item {
            id: id + 1,
            packet,
            properties: transforms,
            alpha: Some((id, image.premultiplied)),
        }));
    }
    Ok(items)
}
