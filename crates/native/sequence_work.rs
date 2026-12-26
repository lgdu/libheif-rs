// SPDX-License-Identifier: LGPL-3.0-or-later
// See libheif 1.23.7 track_visual.cc. This bounds decoding work, not DPB
// storage. Each decoder owns its own counter, never a shared frame credit.
use crate::DecodeError;

use heif_core::{SequenceCodec, SequenceDecodeBudget};
#[cfg(heif_av1)]
const CODEC: SequenceCodec = SequenceCodec::Av1;
#[cfg(not(heif_av1))]
const CODEC: SequenceCodec = SequenceCodec::Hevc;

#[derive(Default)]
pub(super) struct Work(SequenceDecodeBudget);
impl Work {
    pub(super) fn check(&self) -> Result<(), DecodeError> {
        self.0.check(CODEC).map_err(|_| DecodeError::Limit)
    }
    pub(super) fn submitted(&mut self) -> Result<(), DecodeError> {
        self.0.submit(CODEC).map_err(|_| DecodeError::Limit)
    }
    pub(super) fn received(&mut self) {
        self.0.received(CODEC);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_repeated_submissions_and_delayed_output() {
        let mut w = Work::default();
        for _ in 0..32 {
            w.check().unwrap();
            w.submitted().unwrap();
        }
        assert!(w.check().is_err());
        assert!(w.check().is_err());
        w.received();
        w.check().unwrap();
    }

    #[test]
    fn one_non_displayed_packet_per_picture() {
        let mut w = Work::default();
        for _ in 0..300 {
            for _ in 0..2 {
                w.check().unwrap();
                w.submitted().unwrap();
            }
            w.received();
        }
    }
    #[test]
    fn extra_output_does_not_grant_credit() {
        let mut w = Work::default();
        for _ in 0..100 {
            w.check().unwrap();
            w.submitted().unwrap();
            w.received();
            w.received();
        }
        for _ in 0..32 {
            w.check().unwrap();
            w.submitted().unwrap();
        }
        assert!(w.check().is_err());
    }
    #[test]
    fn persistent_non_output_exhausts_work() {
        let mut w = Work::default();
        let mut pushed = 0;
        while w.check().is_ok() {
            pushed += 1;
            w.submitted().unwrap();
            if pushed % 3 == 0 {
                w.received();
            }
            assert!(pushed <= 2 * (pushed / 3) + 32);
        }
        assert_eq!(pushed, 92);
        assert!(w.check().is_err());
    }
}
