// SPDX-License-Identifier: LGPL-3.0-or-later
//! Complete snapshots on a finite edited timeline, independent of decode order.
use super::{Error, Result, VisualTrack, edits::include};
use crate::{Boxes, CameraExtrinsics, DepthCalibration, SequenceMuxer};

/// libheif-rs convention for timed depth calibration snapshots, not a
/// standardized HEIF depth track type. No URI is ever dereferenced.
pub const TIMED_DEPTH_CALIBRATION_URI: &str =
    "https://github.com/lgdu/libheif-rs/blob/main/docs/sequence-depth.zh-CN.md#calibration-v2";

/// One complete update. No field is inherited from a previous sample.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthCalibrationSample {
    /// Positive duration in metadata media ticks.
    pub duration: u32,
    pub calibration: DepthCalibration,
    pub extrinsics: Option<CameraExtrinsics>,
}

impl DepthCalibrationSample {
    /// V2 appends an optional cmex to the V1 auxC and optional cmin.
    pub fn to_sample(&self) -> Result<Vec<u8>> {
        if self.duration == 0 {
            return Err(Error::Invalid("calibration duration"));
        }
        let mut w = crate::writer::Writer(self.calibration.to_sample()?);
        if let Some(pose) = self.extrinsics {
            w.leaf(b"cmex", &pose.to_cmex()?);
        }
        Ok(w.0)
    }

    pub fn from_sample(data: &[u8], duration: u32) -> Result<Self> {
        if duration == 0 {
            return Err(Error::Invalid("calibration duration"));
        }
        let mut prefix = data;
        let mut extrinsics = None;
        let mut offset = 0;
        for (i, b) in Boxes::new(data).enumerate() {
            let b = b?;
            if i >= 3 || extrinsics.is_some() {
                return Err(Error::Invalid("calibration box order"));
            }
            if &b.kind == b"cmex" {
                extrinsics = Some(CameraExtrinsics::from_cmex(b.payload)?);
                prefix = &data[..offset];
            }
            offset = b.payload_offset + b.payload.len();
        }
        Ok(Self {
            duration,
            calibration: DepthCalibration::from_sample(prefix)?,
            extrinsics,
        })
    }
}

/// Immutable index of calibration intervals over the whole movie track,
/// including all passes and gaps. Intervals are closed on the left only.
#[derive(Clone, Debug)]
pub struct DepthCalibrationTimeline {
    pub(super) id: u32,
    pub(super) scale: u32,
    pub(super) fixed: bool,
    pub(super) ends: Vec<u64>,
    pub(super) samples: Vec<DepthCalibrationSample>,
}
impl DepthCalibrationTimeline {
    pub fn timescale(&self) -> u32 {
        self.scale
    }
    pub fn samples(&self) -> &[DepthCalibrationSample] {
        &self.samples
    }
    pub fn duration(&self) -> u64 {
        *self.ends.last().unwrap()
    }
    pub fn depth_track_id(&self) -> u32 {
        self.id
    }
    /// Search without rounding the caller's clock to metadata ticks.
    pub fn at_timestamp(
        &self,
        pts: u64,
        timescale: u32,
    ) -> Result<Option<&DepthCalibrationSample>> {
        if timescale == 0 {
            return Err(Error::Invalid("presentation clock"));
        }
        let t = u128::from(pts) * u128::from(self.scale);
        let i = self
            .ends
            .partition_point(|&end| u128::from(end) * u128::from(timescale) <= t);
        Ok(self.samples.get(i))
    }

    /// Snapshot at the start of a displayed depth frame. The pass and frame
    /// are zero-based. Hidden references do not advance the frame index.
    pub fn at_frame<E>(
        &self,
        depth: &VisualTrack<'_, E>,
        pass: u64,
        index: usize,
    ) -> Result<Option<&DepthCalibrationSample>> {
        if depth.id != self.id || !matches!(depth.kind, super::SequenceTrackKind::Depth { .. }) {
            return Err(Error::Invalid("calibration depth ID"));
        }
        let Some(f) = depth.pass_frame_timing(pass, index) else {
            return Ok(None);
        };
        let time = pass
            .checked_mul(depth.presentation_duration())
            .and_then(|v| v.checked_add(f.pts))
            .ok_or(Error::Limit)?;
        self.at_timestamp(time, depth.presentation_timescale())
    }

    // A capped export only includes the selected prefix of edited movie time.
    pub(super) fn trim(&mut self, ticks: u64, scale: u32) -> Result<usize> {
        if self.fixed {
            return Ok(self.samples[0].calibration.to_sample()?.len());
        }
        let mut clock = self.scale;
        include(&mut clock, ticks, u64::from(scale))?;
        let factor = u64::from(clock / self.scale);
        let end = u64::try_from(u128::from(ticks) * u128::from(clock) / u128::from(scale))
            .map_err(|_| Error::Limit)?;
        let mut start = 0;
        let mut bytes = 0usize;
        for (i, (s, e)) in self.samples.iter_mut().zip(&mut self.ends).enumerate() {
            let stop = e.checked_mul(factor).ok_or(Error::Limit)?.min(end);
            s.duration = u32::try_from(stop - start).map_err(|_| Error::Limit)?;
            *e = stop;
            bytes = bytes
                .checked_add(s.to_sample()?.len())
                .ok_or(Error::Limit)?;
            if stop == end {
                self.scale = clock;
                self.samples.truncate(i + 1);
                self.ends.truncate(i + 1);
                return Ok(bytes);
            }
            start = stop;
        }
        Err(Error::Invalid("short depth calibration track"))
    }

    pub(super) fn append(&self, mux: &mut SequenceMuxer, id: u32) -> Result<u32> {
        if self.fixed {
            mux.add_depth_calibration(id, &self.samples[0].calibration)
        } else {
            mux.add_depth_calibration_track(id, self.scale, &self.samples)
        }
    }
}
