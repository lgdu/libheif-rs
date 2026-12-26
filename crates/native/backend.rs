// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{DecodeError, DecoderBackend, DecoderInfo, Image, PlanarImage};
#[cfg(heif_alt)]
#[path = "decoder.rs"]
mod decoder;
#[cfg(heif_alt)]
pub(crate) use decoder::Decoder;

#[cfg(heif_av1)]
pub(crate) const DEFAULT: DecoderBackend = DecoderBackend::Dav1d;
#[cfg(not(heif_av1))]
pub(crate) const DEFAULT: DecoderBackend = DecoderBackend::Libde265;

/// Resolve this format's decoder, including runtime availability. A request
/// for a different format's decoder is distinct from a disabled feature.
pub fn decoder_info(request: DecoderBackend) -> Result<DecoderInfo, DecodeError> {
    use DecoderBackend::*;
    if request == Auto || request == DEFAULT {
        return Ok(DecoderInfo {
            backend: DEFAULT,
            implementation: if cfg!(heif_av1) { "dav1d" } else { "libde265" },
            version: crate::native::version(),
        });
    }
    if request != Ffmpeg && !(cfg!(heif_av1) && request == Libaom) {
        return Err(DecodeError::Unsupported("decoder for a different codec"));
    }
    #[cfg(heif_alt)]
    if let Some(info) = decoder::probe(request) {
        return Ok(info);
    }
    Err(DecodeError::BackendUnavailable(request))
}

/// Available decoders for this format, default first. FFmpeg is listed only
/// if libavcodec has a decoder registered for the requested codec.
pub fn available_decoders() -> impl Iterator<Item = DecoderInfo> {
    [DEFAULT, DecoderBackend::Libaom, DecoderBackend::Ffmpeg]
        .into_iter()
        .filter_map(|b| decoder_info(b).ok())
}

/// Decode an opaque primary into native planes. Optional decoders support
/// coded images, grids, identity images and overlays. No implicit switching on failure.
pub fn decode_planar_with_backend(
    data: &[u8],
    threads: u32,
    backend: DecoderBackend,
) -> Result<PlanarImage, DecodeError> {
    let info = decoder_info(backend)?;
    if info.backend == DEFAULT {
        return crate::decode_planar_with_threads(data, threads);
    }
    #[cfg(heif_alt)]
    {
        use crate::{grid::planar, rgba::OpaqueImage};
        use DecodeError::Container;
        match crate::rgba::opaque_image(data, None, threads)? {
            OpaqueImage::Coded(item) => {
                if !item.has_transform {
                    return coded(&item, threads, backend);
                }
                let index = heif_core::ImageIndex::parse(data).map_err(Container)?;
                let (ops, crop) = index.coded_transforms(item.id).map_err(Container)?;
                let mut tile = item.coded_view();
                tile.color = None;
                planar::transform(
                    coded(&tile, threads, backend)?,
                    &ops,
                    item.clean_aperture,
                    crop,
                    item.color,
                )
            }
            OpaqueImage::Grid(grid) => planar::assemble_using(&grid, threads, None, |i, _| {
                let item = &grid.tiles[i];
                if !item.has_transform {
                    return coded(item, 1, backend);
                }
                let mut raw = item.coded_view();
                raw.color = None;
                planar::transform(
                    coded(&raw, 1, backend)?,
                    grid.tile_orientation(i),
                    item.clean_aperture,
                    grid.tile_crop_index(i),
                    item.color,
                )
            }),
            OpaqueImage::Derived(mut d) => {
                d.set_backend(backend);
                d.run(threads, None)
            }
            OpaqueImage::Overlay(mut d) => {
                d.set_backend(backend);
                d.run(threads, None)
            }
        }
    }
    #[cfg(not(heif_alt))]
    Err(DecodeError::BackendUnavailable(backend))
}

/// Decode to RGB8 using the requested decoder and the shared pixel pipeline.
pub fn decode_with_backend(
    data: &[u8],
    threads: u32,
    backend: DecoderBackend,
) -> Result<Image, DecodeError> {
    if backend == DecoderBackend::Auto || backend == DEFAULT {
        return crate::decode_with_threads(data, threads);
    }
    let image = decode_planar_with_backend(data, threads, backend)?;
    Ok(crate::grid::planar::render(image, crate::grid::Target::Rgb)?.into_rgb())
}

#[cfg(all(heif_alt, heif_av1))]
pub(crate) fn coded(
    item: &heif_core::PrimaryItem<'_>,
    threads: u32,
    backend: DecoderBackend,
) -> Result<PlanarImage, DecodeError> {
    crate::with_packet(item, backend, |packet, item, expected| {
        if item.av1_operating_point.unwrap_or(0) != 0 || expected.spatial_layer.unwrap_or(0) != 0 {
            return Err(DecodeError::Unsupported(
                "alternative decoder operating point",
            ));
        }
        let mut decoder = Decoder::new(backend, threads, crate::MAX_PIXELS)?;
        decoder.send_av1(packet, 0, expected)?;
        decoder.single((item.width, item.height), item.color, expected.format)
    })
}

#[cfg(all(heif_alt, not(heif_av1)))]
pub(crate) fn append_nal(packet: &mut Vec<u8>, nal: &[u8]) -> Result<(), DecodeError> {
    let n = nal.len().checked_add(4).ok_or(DecodeError::Limit)?;
    if n > 256 << 20 || packet.len() > (256 << 20) - n {
        return Err(DecodeError::Limit);
    }
    packet.try_reserve(n).map_err(|_| DecodeError::Limit)?;
    packet.extend_from_slice(&[0, 0, 0, 1]);
    packet.extend_from_slice(nal);
    Ok(())
}

#[cfg(all(heif_alt, not(heif_av1)))]
pub(crate) fn coded(
    item: &heif_core::PrimaryItem<'_>,
    threads: u32,
    backend: DecoderBackend,
) -> Result<PlanarImage, DecodeError> {
    if &item.kind != b"hvc1" {
        return Err(DecodeError::Unsupported("primary item type"));
    }
    let mut packet = Vec::new();
    let format = crate::hevc::submit(item, |nal| append_nal(&mut packet, nal))?;
    let mut decoder = Decoder::new(backend, threads, crate::MAX_PIXELS)?;
    decoder.packet(&packet, 0)?;
    decoder.single((item.width, item.height), item.color, format)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_backend_selection_never_falls_back() {
        let default = decoder_info(DecoderBackend::Auto).unwrap();
        assert_eq!(default.backend, DEFAULT);
        assert_eq!(available_decoders().next(), Some(default));
        assert!(!default.version.is_empty());
        let other = if cfg!(heif_av1) {
            DecoderBackend::Libde265
        } else {
            DecoderBackend::Dav1d
        };
        assert!(matches!(
            decoder_info(other),
            Err(DecodeError::Unsupported(_))
        ));
        for backend in [DecoderBackend::Ffmpeg, DecoderBackend::Libaom] {
            if backend == DecoderBackend::Libaom && !cfg!(heif_av1) {
                continue;
            }
            match decoder_info(backend) {
                Ok(info) => {
                    assert_eq!(info.backend, backend);
                    assert!(!info.version.is_empty() && !info.implementation.is_empty());
                    assert!(decode_with_backend(&[], 1, backend).is_err());
                }
                Err(DecodeError::BackendUnavailable(b)) => {
                    assert_eq!(b, backend);
                    assert!(matches!(
                        decode_with_backend(&[], 1, b),
                        Err(DecodeError::BackendUnavailable(_))
                    ));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}
