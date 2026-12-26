// SPDX-License-Identifier: LGPL-3.0-or-later
//! Keep the native adapters typed. In particular a plugin-specific string
//! must not blindly enable file I/O or change the supplied frame layout.
use super::{ENCODE, Encoder, Error, INVALID};
use heif_pixels::{EncodeMode, PlanarImage};

pub(super) fn encode(
    e: &Encoder,
    image: &PlanarImage,
    alpha: bool,
    aspect: Option<(u32, u32)>,
    untagged_mono: bool,
) -> Result<Vec<u8>, Error> {
    let n = image.source_color;
    // The original creates a fresh encoder for alpha, copying only public parameters.
    let custom = if alpha { &[][..] } else { e.custom.as_slice() };
    let mode = if e.lossless || (alpha && e.lossless_alpha) {
        EncodeMode::Lossless
    } else if alpha {
        EncodeMode::Lossy(e.alpha_quality.unwrap_or(e.quality))
    } else {
        EncodeMode::Lossy(e.quality)
    };
    if e.format == 1 {
        let (aspect_h, aspect_v) = aspect.unwrap_or((1, 1));
        let mut controls = heif_heic::StillControls {
            aspect_h,
            aspect_v,
            omit_color_description: untagged_mono.into(),
            primaries: n.primaries.into(),
            transfer: n.transfer.into(),
            matrix: n.matrix.into(),
            full_range: n.full_range.into(),
            preset: [
                "ultrafast",
                "superfast",
                "veryfast",
                "faster",
                "fast",
                "medium",
                "slow",
                "slower",
                "veryslow",
                "placebo",
            ]
            .iter()
            .position(|x| *x == e.preset)
            .ok_or(INVALID)? as u32,
            tune: match e.tune {
                "psnr" => 0,
                "ssim" => 1,
                "grain" => 2,
                "fastdecode" => 3,
                _ => return Err(INVALID),
            },
            tu_depth: e.tu_intra_depth,
            complexity: if e.complexity_set { e.complexity } else { 0 },
            log_level: e.logging,
            frame_threads: 0,
            pools: -1,
            rd: -1,
            crf: -1.0,
        };
        let bad_value = crate::error(9, 5001, c"Invalid x265 option value");
        for (k, v) in custom {
            match k.as_str() {
                "frame-threads" => controls.frame_threads = v.parse().map_err(|_| bad_value)?,
                "sar" => {
                    let (h, v) = v.split_once(':').ok_or(bad_value)?;
                    controls.aspect_h = h.parse::<u16>().map_err(|_| bad_value)?.into();
                    controls.aspect_v = v.parse::<u16>().map_err(|_| bad_value)?.into();
                    if controls.aspect_h == 0 || controls.aspect_v == 0 {
                        return Err(bad_value);
                    }
                }
                "pools" if v == "none" => controls.pools = 0,
                "pools" => controls.pools = v.parse::<u8>().map_err(|_| bad_value)?.into(),
                "rd" => controls.rd = v.parse::<u8>().map_err(|_| bad_value)?.into(),
                "crf" => {
                    controls.crf = v.parse().map_err(|_| bad_value)?;
                    if !(0.0..=51.0).contains(&controls.crf) {
                        return Err(bad_value);
                    }
                }
                _ => return Err(crate::error(5, 2005, c"Unsupported x265 option")),
            }
        }
        if controls.rd > 6 || controls.pools > 64 || controls.frame_threads > 64 {
            return Err(bad_value);
        }
        // The native bridge applies private overrides last. Drop a shadowed
        // override when a later public setting targets the same x265 field.
        if e.quality_after_crf {
            controls.crf = -1.0;
        }
        if e.complexity_after_rd && controls.complexity >= 60 {
            controls.rd = -1;
        }
        heif_heic::encode_controlled(image, mode, e.threads, alpha, &controls).map_err(|_| ENCODE)
    } else {
        let (min_q, max_q) = if alpha && e.lossless_alpha {
            (0, 0)
        } else if alpha {
            (
                e.alpha_min_q.unwrap_or(e.min_q),
                e.alpha_max_q.unwrap_or(e.max_q),
            )
        } else {
            (e.min_q, e.max_q)
        };
        if e.tune == "iq" && mode == EncodeMode::Lossless {
            return Err(INVALID);
        }
        let unsupported = crate::error(8, 2005, c"Unsupported libaom option");
        let mut controls = heif_avif::StillControls {
            primaries: n.primaries.into(),
            transfer: n.transfer.into(),
            matrix: n.matrix.into(),
            full_range: n.full_range.into(),
            min_q,
            max_q,
            speed: e.speed,
            realtime: e.realtime.into(),
            auto_tiles: e.auto_tiles.into(),
            intrabc: e.enable_intrabc.into(),
            tune: match e.tune {
                "auto" => 0,
                "psnr" => 1,
                "ssim" => 2,
                "iq" => 3,
                _ => return Err(INVALID),
            },
            cq: -1,
        };
        for (k, v) in custom {
            match k.as_str() {
                "cq-level" => controls.cq = v.parse::<u8>().map_err(|_| unsupported)?.into(),
                "cpu-used" => controls.speed = v.parse().map_err(|_| unsupported)?,
                _ => return Err(unsupported),
            }
        }
        if controls.speed > 10 || controls.cq > 63 {
            return Err(unsupported);
        }
        heif_avif::encode_controlled(image, mode, e.threads, alpha, &controls).map_err(|_| ENCODE)
    }
}
