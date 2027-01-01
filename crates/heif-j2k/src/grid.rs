// SPDX-License-Identifier: LGPL-3.0-or-later
//! Reference-grid components with exact sampling phase.
use super::*;

pub(super) fn planar_format(chroma: u8, depth: u8) -> Result<Format> {
    use Format::*;
    let formats = [
        [I400, I400p10, I400p12],
        [I420, I420p10, I420p12],
        [I422, I422p10, I422p12],
        [I444, I444p10, I444p12],
    ];
    let depth = match depth {
        8 => 0,
        10 => 1,
        12 => 2,
        _ => {
            return Err(ItemError::Unsupported(
                "use decode_native_with_backend for JPEG 2000 at 16 bits",
            )
            .into());
        }
    };
    Ok(formats[chroma as usize][depth])
}

impl Layout {
    pub(super) fn with_grid(mut self, grid: ReferenceGrid) -> Self {
        (self.ox, self.oy) = grid.image;
        (self.tx, self.ty) = grid.tile;
        self
    }
    pub(super) fn grid(&self) -> ReferenceGrid {
        ReferenceGrid {
            image: (self.ox, self.oy),
            tile: (self.tx, self.ty),
        }
    }
    fn rect(&self, plane: u32) -> Result<ComponentRect> {
        if plane >= self.planes {
            return Err(ItemError::Invalid("JPEG 2000 plane index").into());
        }
        let step = if plane == 0 {
            (1, 1)
        } else {
            (self.dx as u8, self.dy as u8)
        };
        let rect = self
            .grid()
            .component((self.w, self.h), step, self.discard as u8)?;
        if rect.width == 0 || rect.height == 0 {
            return Err(ItemError::Unsupported("empty JPEG 2000 resolution").into());
        }
        Ok(rect)
    }
    pub(super) fn byte_len(&self) -> Result<usize> {
        let mut samples = 0u64;
        for i in 0..self.planes {
            let r = self.rect(i)?;
            samples += u64::from(r.width) * u64::from(r.height);
        }
        (samples * if self.depth > 8 { 2 } else { 1 })
            .try_into()
            .map_err(|_| ItemError::Limit.into())
    }
}

/// Packed monochrome or Y, Cb, Cr components. The image origin and size
/// are measured at the returned resolution. Use [Self::component] for
/// subsampled plane sizes and origins. Values above 8 bits are little endian.
#[derive(Debug)]
pub struct GridComponents {
    pub grid: ReferenceGrid,
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub source_color: Nclx,
    pub bytes: Vec<u8>,
}

impl GridComponents {
    fn layout(&self) -> Result<Layout> {
        Ok(Layout::new(self.width, self.height, self.format)?.with_grid(self.grid))
    }

    pub fn component(&self, plane: u32) -> Result<ComponentRect> {
        self.layout()?.rect(plane)
    }

    pub fn required_bytes(&self) -> Result<usize> {
        self.layout()?.byte_len()
    }

    /// Write one OpenJPH codestream. Tile dimensions are in full-resolution
    /// reference units, even for subsampled components.
    pub fn encode_ht_packet(&self, options: HtOptions<'_>) -> Result<Vec<u8>> {
        let l = self.layout()?;
        if l.planes == 3 && self.source_color.matrix == 0 {
            return Err(ItemError::Unsupported("JPEG 2000 RGB").into());
        }
        if self.bytes.len() != l.byte_len()?
            || l.depth > 8
                && self
                    .bytes
                    .chunks_exact(2)
                    .any(|v| u16::from_le_bytes([v[0], v[1]]) >= 1 << l.depth)
        {
            return Err(Error::Pixels(heif_pixels::PixelError::Layout));
        }
        encode_bytes(
            &self.bytes,
            l,
            self.format.chroma_id(),
            Encoder::OpenJph(options),
        )
    }

    pub fn encode_ht(&self, options: HtOptions<'_>) -> Result<Vec<u8>> {
        self.mux(&self.encode_ht_packet(options)?)
    }

    pub(super) fn mux(&self, packet: &[u8]) -> Result<Vec<u8>> {
        let header = jpeg2000::header(self.format.plane_count() == 1);
        Ok(SingleImage::Jpeg2000 {
            header: &header,
            packet,
        }
        .mux_jpeg2000(self.source_color)?)
    }
}

/// Decode a direct unsigned primary item using OpenJPEG at a native wavelet
/// resolution. Zero keeps all levels. Limits apply to the original tile grid.
pub fn decode_resolution(file: &[u8], discard: u8, limits: DecodeLimits) -> Result<GridComponents> {
    decode_resolution_layers(file, discard, 0, limits)
}

/// Decode at most `layers` quality layers, independently of the number of
/// discarded spatial resolutions. Zero uses all layers. The full tile and
/// input budgets still apply to a preview.
pub fn decode_resolution_layers(
    file: &[u8],
    discard: u8,
    layers: u16,
    limits: DecodeLimits,
) -> Result<GridComponents> {
    let backend = DecoderBackend::OpenJpeg;
    let (item, info, palette) = primary(file, backend, limits)?;
    if palette.is_some() {
        return Err(ItemError::Unsupported("indexed JPEG 2000 reduction").into());
    }
    if discard > info.levels || discard > 31 {
        return Err(ItemError::Invalid("JPEG 2000 reduction").into());
    }
    let grid = ReferenceGrid::parse(&item.data)?;
    let format = planar_format(info.chroma, info.depth)?;
    let mut l = Layout::new(info.width, info.height, format)?.with_grid(grid);
    l.discard = discard.into();
    l.layers = layers.into();
    let rect = l.rect(0)?;
    let len = l.byte_len()?;
    let bytes = decode_grid_bytes(info, &item.data, l, len, backend)?;
    let step = 1u32 << discard;
    let tile = (grid.tile.0.div_ceil(step), grid.tile.1.div_ceil(step));
    Ok(GridComponents {
        grid: ReferenceGrid {
            image: rect.origin,
            tile,
        },
        width: rect.width,
        height: rect.height,
        format,
        source_color: item.color.unwrap_or(ENCODE_COLOR),
        bytes,
    })
}
