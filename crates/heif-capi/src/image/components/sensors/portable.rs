// SPDX-License-Identifier: LGPL-3.0-or-later
//! Non-essential capture properties for ordinary compressed images. cmpd
//! describes the capture channels, independent of the codec's internal YUV.
use super::*;
use heif_core::{BoxView, uncompressed::boxes::Definition};

impl Sensor {
    fn empty(&self) -> bool {
        self.polar.is_empty() && self.bad.is_empty() && self.nuc.is_empty()
    }
    pub(super) fn stale() -> Self {
        Self {
            incompatible: true,
            ..Default::default()
        }
    }
}

impl Image {
    pub(in crate::image) fn copy_capture(&mut self, source: &Image, identity: bool) {
        self.camera = source.camera.clone();
        if let Some(camera) = self.camera.as_mut().filter(|_| !identity) {
            camera.invalidate();
        }
        // Scaling and cropping must not move bad pixels or calibration sites
        // to unrelated locations. Layout changes can invalidate component IDs.
        let old = &source.components.sensor;
        self.components.sensor = if old.incompatible
            || source.components.pattern.is_some() != self.components.pattern.is_some()
            || (!old.empty()
                && (!identity || source.components.extra.len() != self.components.extra.len()))
        {
            Sensor::stale()
        } else {
            old.clone()
        };
    }

    pub(crate) fn invalidate_capture(&mut self) {
        if let Some(camera) = &mut self.camera {
            camera.invalidate();
        }
        if !self.components.sensor.empty() {
            self.components.sensor = Sensor::stale();
        }
    }

    pub(in crate::image) fn check_sensor_state(&self) -> Result<(), Error> {
        if self.components.sensor.incompatible {
            return Err(crate::UNSUPPORTED);
        }
        Ok(())
    }

    fn capture_channel(&self, id: u32) -> Result<u16, Error> {
        let (info, _, stride) = self.component(id).ok_or(BAD)?;
        match (info.kind, self.colorspace, stride) {
            (_, _, 0) => Err(crate::UNSUPPORTED),
            (1, 2, _) => Ok(0), // The C API exposes monochrome as the Y plane.
            (1..=3, 0, _) | (4..=6, 1, _) | (7, _, _) => Ok(info.kind),
            _ => Err(crate::UNSUPPORTED),
        }
    }

    pub(crate) fn write_compressed_sensors(
        &self,
        output: &mut Vec<([u8; 4], Vec<u8>)>,
        alpha: bool,
    ) -> Result<(), Error> {
        self.check_sensor_state()?;
        if self.components.pattern.is_some()
            || self
                .components
                .extra
                .iter()
                .any(|c| !matches!(c.info.kind, 0..=7))
        {
            // A visual encoder can silently omit private data planes.
            // An explicit capture copy must fail instead.
            return Err(crate::UNSUPPORTED);
        }
        if self.components.sensor.empty() {
            return Ok(());
        }
        let mut map = BTreeMap::new();
        let mut defs: Vec<Definition> = Vec::new();
        for id in 1..=self.count() as u32 {
            let kind = self.capture_channel(id)?;
            if (kind == 7 && !alpha) || defs.iter().any(|v| v.kind == kind) {
                return Err(crate::UNSUPPORTED);
            }
            map.insert(id, defs.len() as u32);
            defs.push(Definition { kind, uri: None });
        }
        for prop in std::iter::once(Property::Definitions(defs)).chain(self.sensor_boxes(&map)?) {
            let kind = prop.kind();
            let mut bytes = UncompressedBox::new(prop).encode().map_err(Failure::from)?;
            // UncompressedBox always writes a 32-bit size and type. Keep
            // the full-box version and flags in the property payload.
            bytes.drain(..8);
            output.push((kind, bytes));
        }
        Ok(())
    }

    pub(super) fn bind_sensor_channels(
        &self,
        defs: &[Definition],
        map: &mut [Vec<u32>],
    ) -> Result<(), Error> {
        let mut channels = BTreeMap::new();
        for id in 1..=self.count() as u32 {
            if channels.insert(self.capture_channel(id)?, id).is_some() {
                return Err(crate::UNSUPPORTED);
            }
        }
        for (definition, group) in defs.iter().zip(map) {
            let id = channels
                .remove(&definition.kind)
                .ok_or(crate::UNSUPPORTED)?;
            group.push(id);
        }
        Ok(())
    }

    pub(crate) fn attach_compressed_sensors(&mut self, props: &[BoxView<'_>]) {
        if !props
            .iter()
            .any(|p| matches!(&p.kind, b"splz" | b"sbpm" | b"snuc"))
        {
            return;
        }
        // An optional table that cannot be bound must not make a normally
        // decodable image unreadable. Fail explicitly at opt-in re-encode.
        if props.iter().filter(|p| &p.kind == b"cmpd").count() != 1
            || props.iter().any(|p| matches!(&p.kind, b"uncC" | b"cpat"))
            || self.read_sensor_tables(props, true).is_err()
        {
            self.components.sensor = Sensor::stale();
        }
    }
}
