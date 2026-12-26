// SPDX-License-Identifier: LGPL-3.0-or-later
/// A decoder request. Auto preserves the crate's original default even when
/// additional libraries are linked. Explicit requests never fall back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DecoderBackend {
    #[default]
    Auto,
    Dav1d,
    Libde265,
    LibjpegTurbo,
    OpenJpeg,
    OpenH264,
    Vvdec,
    Libaom,
    Ffmpeg,
}

/// The resolved decoder. For FFmpeg, `implementation` identifies the actual
/// libavcodec implementation, which may itself wrap another library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderInfo {
    pub backend: DecoderBackend,
    pub implementation: &'static str,
    pub version: &'static str,
}

/// Tighten the decoder's pixel budget using the declared item size (ispe).
/// The 256×256 floor and per-axis margin match libheif 1.23.7. The margin
/// covers padding for coding units and aligned rows (64 for AVC/JPEG, 128
/// for AV1). Use `u64::MAX` if there is no additional implementation limit.
/// A missing dimension leaves the implementation limit in effect.
pub fn coded_pixel_limit(ispe: (u32, u32), margin: u32, upper: u64) -> u64 {
    let (w, h) = ispe;
    if w == 0 || h == 0 {
        return upper;
    }
    let pad = u64::from(margin);
    let area = (u64::from(w) + pad).saturating_mul(u64::from(h) + pad);
    upper.min(area.max(256 * 256))
}

#[cfg(test)]
mod tests {
    use super::coded_pixel_limit;

    #[test]
    fn ispe_budget_never_relaxes_the_decoder_limit() {
        let upper = 64 << 20;
        assert_eq!(coded_pixel_limit((64, 64), 64, upper), 65_536);
        assert_eq!(coded_pixel_limit((720, 1280), 64, upper), 784 * 1344);
        assert_eq!(coded_pixel_limit((720, 1280), 128, upper), 848 * 1408);
        assert_eq!(coded_pixel_limit((16, 16), 64, 12), 12);
        assert_eq!(coded_pixel_limit((0, 1), 64, upper), upper);
        assert_eq!(coded_pixel_limit((u32::MAX, u32::MAX), 128, upper), upper);
    }
}
