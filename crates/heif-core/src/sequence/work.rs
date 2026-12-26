// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Result};

/// Codecs with independent limits within one visual track.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SequenceCodec {
    Av1,
    Hevc,
    Jpeg,
    Jpeg2000,
    Avc,
    Vvc,
}

/// Per-track accounting corresponding to libheif's track_visual.cc.
/// Each frame pays for at most two packets of its own codec. A description
/// switch must not transfer credit or erase debt on a later return.
#[derive(Default, Debug)]
pub struct SequenceDecodeBudget {
    pending: [u8; 6],
    failed: bool,
}
impl SequenceDecodeBudget {
    pub fn check(&self, codec: SequenceCodec) -> Result<()> {
        let limit = match codec {
            SequenceCodec::Jpeg | SequenceCodec::Jpeg2000 => 1,
            // vvdec may parse ahead on top of ordinary frame reordering.
            SequenceCodec::Vvc => 64,
            _ => 32,
        };
        if self.failed || self.pending[codec as usize] >= limit {
            Err(Error::Limit)
        } else {
            Ok(())
        }
    }
    /// Call immediately before submitting a complete compressed sample.
    /// Once exhausted, further submissions fail until a fresh playback starts.
    pub fn submit(&mut self, codec: SequenceCodec) -> Result<()> {
        if self.check(codec).is_err() {
            self.failed = true;
            return Err(Error::Limit);
        }
        self.pending[codec as usize] += 1;
        Ok(())
    }
    pub fn received(&mut self, codec: SequenceCodec) {
        let n = &mut self.pending[codec as usize];
        *n = n.saturating_sub(2);
    }
}

#[cfg(test)]
mod tests {
    use super::{SequenceCodec::*, *};
    #[test]
    fn one_sample_without_output_then_stop() {
        let mut w = SequenceDecodeBudget::default();
        w.submit(Jpeg).unwrap();
        assert!(w.submit(Jpeg).is_err());
        w.received(Jpeg);
        assert!(w.submit(Jpeg).is_err());
        assert!(w.submit(Hevc).is_err());
    }
    #[test]
    fn budgets_are_independent_across_description_changes() {
        let mut w = SequenceDecodeBudget::default();
        for _ in 0..10 {
            w.submit(Hevc).unwrap();
        }
        w.submit(Jpeg).unwrap();
        assert!(w.submit(Jpeg).is_err());
        let mut w = SequenceDecodeBudget::default();
        for _ in 0..32 {
            w.submit(Hevc).unwrap();
        }
        for _ in 0..100 {
            w.submit(Jpeg).unwrap();
            w.received(Jpeg);
        }
        assert!(w.submit(Hevc).is_err());
    }
}
