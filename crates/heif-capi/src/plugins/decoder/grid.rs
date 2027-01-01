// SPDX-License-Identifier: LGPL-3.0-or-later
//! One module per decode, one decoder session per coded tile. The scheduler
//! joins all admitted workers before the last module reference can go away.
use super::{BAD, Error, Failure, Handle, Selected, UNSUPPORTED, borrow_rows};
use crate::{options::Settings, warnings::Warning};
use heif_core::PrimaryItem;
use heif_pixels::{PlanarImage, PlanarInfo, PlaneView, TileFailure};
use std::{cell::OnceCell, ffi::CString, sync::Mutex};

struct Diagnostic {
    layer: usize,
    slot: usize,
    fatal: bool,
    code: i32,
    subcode: i32,
    text: Option<CString>,
}

#[derive(Default)]
struct State {
    layer: usize,
    failures: Vec<Diagnostic>,
}

pub(crate) struct GridDecoder {
    selected: Selected,
    state: Mutex<State>,
}

impl GridDecoder {
    pub(crate) fn new(selected: Selected) -> Self {
        Self {
            selected,
            state: Mutex::default(),
        }
    }

    pub(crate) fn start(&self) {
        self.state.lock().unwrap().layer += 1;
    }

    pub(crate) fn decode(
        &self,
        options: &Settings,
        slot: usize,
        item: &PrimaryItem<'_>,
    ) -> Result<PlanarImage, TileFailure> {
        let message = OnceCell::new();
        let result = self.plane(options, item, &message);
        result.map_err(|status| {
            // As in grid.cc, never downgrade an exhausted resource limit
            // to a warning. Do not expose a partially decoded canvas then.
            let fatal = options.strict || status.subcode == 1000 || status.code == 6;
            let mut state = self.state.lock().unwrap();
            let layer = state.layer;
            if state.failures.try_reserve(1).is_err() {
                return TileFailure::Limit;
            }
            state.failures.push(Diagnostic {
                layer,
                slot,
                fatal,
                code: status.code,
                subcode: status.subcode,
                text: message.into_inner(),
            });
            if fatal {
                TileFailure::Abort
            } else {
                TileFailure::Skip
            }
        })
    }

    fn plane(
        &self,
        options: &Settings,
        item: &PrimaryItem<'_>,
        message: &OnceCell<CString>,
    ) -> Result<PlanarImage, Error> {
        if !matches!(
            (&item.kind, self.selected.format),
            (b"av01", 4) | (b"hvc1", 1)
        ) {
            return Err(UNSUPPORTED);
        }
        let budget = options.budget.as_ref().ok_or(BAD)?;
        budget.check_pixels(item.width, item.height)?;
        let image = self.selected.packet(item, options, budget, |s| {
            message.get_or_init(|| s.to_owned()).as_ptr()
        })?;
        let (rows, format) = borrow_rows(&image, false)?;
        let signal = image.profiles.nclx.unwrap_or(heif_pixels::ENCODE_COLOR);
        let size = PlanarInfo::required_bytes(item.width, item.height, format).ok_or(BAD)?;
        let _copy = budget.retain(size)?;
        let view = PlaneView::new(&rows, item.width, item.height, signal, format);
        Ok(view.to_planar().map_err(Failure::from)?)
    }

    // Inspect in dispatch order, never completion order. A previous layer's
    // skipped tiles cannot replace the first fatal error of the current one.
    pub(crate) fn error(&self, h: &Handle) -> Error {
        let state = self.state.lock().unwrap();
        let Some(d) = state
            .failures
            .iter()
            .filter(|d| d.layer == state.layer)
            .min_by_key(|d| (!d.fatal, d.slot))
        else {
            return Failure::Decode.into();
        };
        let mut err = crate::error(d.code, d.subcode, c"Grid tile decoder failed");
        if let Some(s) = &d.text {
            let saved = h.string(s.as_bytes());
            if !saved.is_null() {
                err.message = saved;
            }
        }
        err
    }

    pub(crate) fn append_warnings(&self, warnings: &mut Vec<Warning>) -> Result<(), Error> {
        let mut state = self.state.lock().unwrap();
        warnings
            .try_reserve(state.failures.len())
            .map_err(|_| crate::ALLOCATION)?;
        state.failures.sort_unstable_by_key(|d| (d.layer, d.slot));
        for d in &state.failures {
            warnings.push(Warning::plugin(d.code, d.subcode));
        }
        Ok(())
    }
}
