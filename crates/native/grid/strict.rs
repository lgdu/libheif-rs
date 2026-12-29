// SPDX-License-Identifier: LGPL-3.0-or-later
//! Direct RGB8 output for flat, opaque grids selected by a strict C client.
use super::{
    Canvas, DecodeError::Container, Format, Invalid, Nclx, PrimaryItem, Result, Target,
    Unsupported, chroma, grid_format, render_grid_checked,
};
use heif_pixels::{Image, ItemPlaneOptions, source_color};
use std::sync::OnceLock;

/// A child colr applies *after* the HEVC plugin has validated the bitstream
/// signal. AV1 does not apply this extra restriction in strict mode.
pub(crate) fn validate_signal(signal: Nclx) -> Result<()> {
    if !cfg!(heif_av1) {
        if !ItemPlaneOptions::valid_primaries(signal.primaries) {
            return Err(Invalid("unknown primaries"));
        }
        if !ItemPlaneOptions::valid_transfer(signal.transfer) {
            return Err(Invalid("unknown transfer"));
        }
        if !ItemPlaneOptions::valid_matrix(signal.matrix) {
            return Err(Invalid("unknown matrix"));
        }
    }
    Ok(())
}

pub(super) fn coded<'a>(item: &'a PrimaryItem<'_>) -> PrimaryItem<'a> {
    let mut raw = item.coded_view();
    raw.color = None;
    raw
}

/// The planar assembler checks equality *before* applying the parent colr.
/// Share this check across workers, including the in-place expansion path.
#[derive(Default)]
pub(super) struct Signals(OnceLock<Nclx>);

impl Signals {
    fn child(&self, profile: Option<Nclx>, signal: Nclx) -> Result<Nclx> {
        validate_signal(signal)?;
        let child = source_color(profile, signal);
        if *self.0.get_or_init(|| child) != child {
            return Err(Unsupported("mixed grid color signals"));
        }
        Ok(child)
    }
}

impl Canvas<'_> {
    pub(super) fn tile_color(&self, item: &PrimaryItem<'_>, signal: Nclx) -> Result<Nclx> {
        let child = match &self.strict {
            Some(signals) => signals.child(item.color, signal)?,
            // The ordinary renderer already applied the tile profile.
            None => signal,
        };
        Ok(source_color(self.color, child))
    }
}

/// The caller retains the strict plane visitor for callbacks, crop, chroma
/// resampling, alpha and matrices requiring the AVIF conversion policy.
#[doc(hidden)]
pub fn decode_strict_grid_rgb8(data: &[u8], id: u32, threads: u32) -> Result<Option<Image>> {
    let index = crate::rgba::alpha_index(data, threads)?;
    if id != index.primary_id()
        || index.item(id).is_none_or(|i| &i.kind != b"grid")
        || index.is_nested_derived(id)
        || index.has_derived_alpha()
    {
        return Ok(None);
    }
    let grid = index.selected_grid(id).map_err(Container)?;
    if grid.has_alpha
        || grid.clean_aperture.is_some()
        || grid.tiles.iter().any(|t| t.has_transform)
        || grid.color.is_some_and(|p| matches!(p.matrix, 10 | 12))
        || chroma::needs_full_chroma(grid.width, grid.height, Format::I420, &grid.orientation)
        || grid_format(&grid)? != Format::I420
    {
        return Ok(None);
    }
    match render_grid_checked(&grid, threads, None, Target::Rgb, Some(Signals::default())) {
        Ok(output) => Ok(Some(output.into_rgb())),
        // A matrix signalled only by a tile can first become known while
        // rendering. Defer conversion to the original strict path. Propagate
        // all decoder, VUI and mixed-colour failures without relaxing checks.
        Err(Unsupported("color matrix")) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(heif_av1))]
    #[test]
    fn strict_opaque_validation_rejects_each_unknown_vui_field() {
        let signal = heif_pixels::ENCODE_COLOR;
        assert!(validate_signal(signal).is_ok());
        for bad in [
            Nclx {
                primaries: 255,
                ..signal
            },
            Nclx {
                transfer: 255,
                ..signal
            },
            Nclx {
                matrix: 255,
                ..signal
            },
        ] {
            assert!(matches!(validate_signal(bad), Err(Invalid(_))));
        }
    }

    #[test]
    fn reject_mixed_children_even_if_a_canvas_profile_would_hide_them() {
        let signals = Signals::default();
        let signal = heif_pixels::ENCODE_COLOR;
        let other = Nclx {
            full_range: !signal.full_range,
            ..signal
        };
        assert_eq!(signals.child(None, signal).unwrap(), signal);
        assert_eq!(signals.child(Some(signal), other).unwrap(), signal);
        assert!(signals.child(None, other).is_err());
        let reserved = Nclx {
            transfer: 255,
            ..signal
        };
        assert_eq!(
            signals.child(Some(signal), reserved).is_ok(),
            cfg!(heif_av1)
        );
    }
}
