// SPDX-License-Identifier: LGPL-3.0-or-later
//! Handle setters have no context argument. Share their ordered additions
//! across handles of one document, without invalidating borrowed input bytes.
use crate::{
    Error, Failure, UNSUPPORTED,
    context::{Context, Handle},
    encode::{self, Collection},
    metadata::properties,
    profiles::{Ambient, ContentLight, Display, Mastering},
};
use heif_core::{Brand, FileType};
use std::sync::{Mutex, MutexGuard, OnceLock, atomic::AtomicU64};

const MAX_BRANDS: usize = 1000;

#[derive(Default)]
struct Changes {
    major: Option<Brand>,
    compatible: Vec<Brand>,
    unified: bool,
    fields: Vec<(u32, Brand, Vec<u8>)>,
    overflow: bool,
}

#[derive(Default)]
pub(super) struct Settings {
    // Keep the two-box diagnostic view, without retaining a second packet.
    pub(super) mini_dump: Option<Box<str>>,
    changes: Mutex<Changes>,
    // A plain still reader has no movie tables or pending annotation edits.
    // Keep these out of both the allocation and drop path in that case.
    pub(crate) tracks: OnceLock<Box<Mutex<crate::sequence::Movie>>>,
    pub(crate) edits: OnceLock<Box<Mutex<crate::annotations::Notes>>>,
    // Decoded metadata bytes are cumulative work, independent of the
    // live memory held by images or C buffers. A re-read gets new Settings.
    pub(crate) metadata_work: AtomicU64,
}
impl Settings {
    fn lock(&self) -> MutexGuard<'_, Changes> {
        self.changes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn brand(&self, value: u32, major: bool) {
        let mut changes = self.lock();
        let tag = value.to_be_bytes();
        if major {
            changes.major = (value != 0).then_some(tag);
        }
        if !changes.compatible.contains(&tag) {
            if changes.compatible.len() == MAX_BRANDS {
                changes.overflow = true;
            } else {
                changes.compatible.push(tag);
            }
        }
    }

    pub(super) fn tags(&self, id: u32) -> Vec<Brand> {
        self.lock()
            .fields
            .iter()
            .filter(|p| p.0 == id)
            .map(|p| p.1)
            .collect()
    }

    pub(super) fn display(&self, id: u32, mut value: Display) -> Display {
        for (target, kind, data) in &self.lock().fields {
            if *target == id {
                value.read_field(kind, data);
            }
        }
        value
    }

    // Imported inputs have no packet collection. Keep their existing
    // associations and track boxes, then apply the final handle selection.
    pub(super) fn imported(
        &self,
        data: &[u8],
        physical: u32,
        primary: u32,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let edits = self.lock();
        if edits.overflow {
            return Err(Failure::Limit.into());
        }
        let branded = !edits.compatible.is_empty() || edits.unified;
        let mut bytes = None;
        if primary != physical || branded || !edits.fields.is_empty() {
            let base = FileType::parse(data).map_err(|_| Failure::Invalid)?;
            let mut tags: Vec<_> = base.compatible_brands().collect();
            for brand in edits
                .compatible
                .iter()
                .copied()
                .chain(edits.unified.then_some(*b"unif"))
            {
                if !tags.contains(&brand) {
                    tags.push(brand);
                }
            }
            if tags.len() > MAX_BRANDS {
                return Err(Failure::Limit.into());
            }
            let ty = FileType::new(
                edits.major.unwrap_or(base.major_brand),
                base.minor_version,
                &tags,
            )
            .map_err(|_| Failure::Limit)?;
            if physical == 0 {
                bytes = Some(
                    heif_core::RegionWriter::rebrand_movie(data, ty, limit)
                        .map_err(Failure::from)?,
                );
            } else {
                let mut writer = heif_core::RegionWriter::preserving_media(data, limit)
                    .map_err(Failure::from)?;
                if branded {
                    writer.set_file_type(ty).map_err(Failure::from)?;
                }
                if primary != physical {
                    writer.set_primary_image(primary).map_err(Failure::from)?;
                }
                for (id, kind, payload) in &edits.fields {
                    writer
                        .set_display_property(*id, *kind, payload)
                        .map_err(Failure::from)?;
                }
                bytes = Some(writer.write().map_err(Failure::from)?);
            }
        }
        drop(edits);
        let notes = self.notes();
        if let Some(output) = notes.write_mode(bytes.as_deref().unwrap_or(data), Some(limit))? {
            bytes = Some(output);
        }
        if notes.mini && !branded {
            if let Some(output) = crate::auxiliary::minimize(bytes.as_deref().unwrap_or(data)) {
                bytes = Some(output);
            }
        }
        Ok(bytes)
    }

    // Rebuild only at write time. The regular muxer handles all offsets
    // including split idat/mdat grids. No lock is held during C callbacks.
    pub(super) fn output(
        &self,
        source: Option<&Collection>,
        data: &[u8],
        primary: u32,
    ) -> Result<Option<Vec<u8>>, Error> {
        let edits = self.lock();
        if edits.overflow {
            return Err(Failure::Limit.into());
        }
        if edits.compatible.is_empty()
            && !edits.unified
            && edits.fields.is_empty()
            && source.is_none_or(|c| c.essential_at_write.is_empty())
        {
            return Ok(None);
        }
        let source = source.ok_or(UNSUPPORTED)?;
        let base = FileType::parse(data).map_err(|_| Failure::Invalid)?;
        let mut tags = edits.compatible.clone();
        for tag in base
            .compatible_brands()
            .chain(edits.unified.then_some(*b"unif"))
        {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        if tags.len() > MAX_BRANDS {
            return Err(Failure::Limit.into());
        }
        let ty = FileType::new(
            edits.major.unwrap_or(base.major_brand),
            base.minor_version,
            &tags,
        )
        .map_err(|_| Failure::Limit)?;
        source.configured(primary, ty, &edits.fields).map(Some)
    }
}

impl Handle {
    fn attach(&self, value: Display) {
        let id = self.info.id;
        let Some((kind, data)) = encode::display_properties(value).pop() else {
            return;
        };
        let original = properties(self.bytes(), id)
            .iter()
            .any(|b| b.kind == kind && b.payload == data);
        let mut changes = self.settings().lock();
        if !self.writing() {
            // A setter on an imported image replaces only that image's
            // association. Setting the original value again cancels it.
            changes.fields.retain(|p| (p.0, p.1) != (id, kind));
        }
        if original {
            return;
        }
        let prop = (id, kind, data);
        if !changes.fields.contains(&prop) {
            if changes.fields.len() >= 1000 {
                changes.overflow = true;
            } else {
                changes.fields.push(prop);
            }
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_set_major_brand(ctx: Option<&Context>, brand: u32) {
    if let Some(ctx) = ctx {
        ctx.settings.brand(brand, true);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_add_compatible_brand(ctx: Option<&Context>, brand: u32) {
    if let Some(ctx) = ctx {
        ctx.settings.brand(brand, false);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_set_unif(ctx: Option<&Context>, flag: i32) {
    if let Some(ctx) = ctx {
        ctx.settings.lock().unified = flag != 0;
        ctx.settings.movie().unified = flag != 0;
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_set_content_light_level(
    h: Option<&Handle>,
    v: Option<&ContentLight>,
) {
    if let (Some(h), Some(&v)) = (h, v) {
        if v.max_content_light_level != 0 || v.max_pic_average_light_level != 0 {
            h.attach(Display {
                clli: Some(v),
                ..Default::default()
            });
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_set_mastering_display_colour_volume(
    h: Option<&Handle>,
    v: Option<&Mastering>,
) {
    if let (Some(h), Some(&v)) = (h, v) {
        h.attach(Display {
            mdcv: Some(v),
            ..Default::default()
        });
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_set_ambient_viewing_environment(
    h: Option<&Handle>,
    v: Option<&Ambient>,
) {
    if let (Some(h), Some(&v)) = (h, v) {
        h.attach(Display {
            amve: Some(v),
            ..Default::default()
        });
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_set_nominal_diffuse_white_luminance(
    h: Option<&Handle>,
    value: u32,
) {
    if let Some(h) = h {
        h.attach(Display {
            ndwt: Some(value),
            ..Default::default()
        });
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_set_pixel_aspect_ratio(h: Option<&Handle>, x: u32, y: u32) {
    if let Some(h) = h {
        h.attach(Display {
            pasp: Some((x, y)),
            ..Default::default()
        });
    }
}
