// SPDX-License-Identifier: LGPL-3.0-or-later
//! Versioned parameters for the two uncompressed item creation paths.
use super::*;

/// Rust representation of libheif 1.23.7's `heif_unci_image_parameters`.
/// The version controls field copying, independently of the uncC box version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnciParameters {
    pub version: i32,
    pub image_width: u32,
    pub image_height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    /// `None` is heif_unci_compression_off.
    pub compression: Option<Compression>,
}

impl Default for UnciParameters {
    fn default() -> Self {
        Self {
            version: 1,
            image_width: 0,
            image_height: 0,
            tile_width: 0,
            tile_height: 0,
            compression: None,
        }
    }
}

impl UnciParameters {
    /// Copy fields supported by both versions, retaining the destination
    /// version. Upstream's switch handles precisely a shared version of 1.
    pub fn copy_from_versioned(&mut self, src: &Self) {
        if self.version.min(src.version) == 1 {
            *self = Self {
                version: self.version,
                ..*src
            };
        }
    }

    fn grid(self) -> Result<(u32, u32)> {
        let axis = |size: u32, tile: u32| {
            if size == 0 || tile == 0 || size % tile != 0 {
                Err(Error::Invalid("unci tile geometry"))
            } else {
                Ok(size / tile)
            }
        };
        Ok((
            axis(self.image_width, self.tile_width)?,
            axis(self.image_height, self.tile_height)?,
        ))
    }
}

/// Uncompressed subset of `heif_encoding_options`. Own the nested values so
/// encoding remains independent of the lifetime of the caller's options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnciEncodingOptions {
    pub version: u8,
    pub prefer_short_form: bool,
    pub unci_parameters: Option<UnciParameters>,
}

impl Default for UnciEncodingOptions {
    fn default() -> Self {
        Self {
            version: 8,
            prefer_short_form: true,
            unci_parameters: None,
        }
    }
}

impl UnciEncodingOptions {
    /// Names and declared defaults from libheif 1.23.7's built-in encoder.
    /// The advertised "planar" default does not override [`Layout::interleave`].
    pub const STRING_PARAMETERS: &'static [(&'static str, &'static str)] =
        &[("interleave", "planar")];

    /// Whether the plugin declares a default, independently of read access.
    pub fn has_default(&self, name: &str) -> bool {
        Self::STRING_PARAMETERS.iter().any(|(key, _)| *key == name)
    }

    /// The plugin lists no allowed values for `interleave`. A known name
    /// without an enumeration is distinct from an unknown name.
    pub fn valid_string_values(&self, name: &str) -> Result<Option<&'static [&'static str]>> {
        if self.has_default(name) {
            Ok(None)
        } else {
            Err(Error::Unsupported("uncompressed encoder parameter"))
        }
    }

    /// Mirror `heif_encoder_get_parameter`. Even the listed `interleave`
    /// cannot be read. Query the actual item with [`PrimaryItem::uncompressed_layout`].
    pub fn get_parameter(&self, _name: &str) -> Result<String> {
        Err(Error::Unsupported("uncompressed encoder parameter"))
    }

    /// libheif rejects all named parameters, including the declared default.
    /// Select [`Layout::interleave`] when constructing the image instead.
    pub fn set_parameter(&mut self, _name: &str, _value: &str) -> Result<()> {
        Err(Error::Unsupported("uncompressed encoder parameter"))
    }

    pub fn copy_from_versioned(&mut self, src: &Self) {
        let version = self.version.min(src.version);
        if version == 8 {
            self.unci_parameters = src.unci_parameters;
        }
        if matches!(version, 7 | 8) {
            self.prefer_short_form = src.prefer_short_form;
        }
    }

    fn nested(&self) -> Option<UnciParameters> {
        if self.version >= 8 {
            self.unci_parameters
        } else {
            None
        }
    }

    /// Encode a whole item. Like heif_context_encode_image, this takes the
    /// dimensions from the image and only the compression from the nested
    /// parameters. libheif 1.23.7 copies the short-form preference but
    /// derives the box version from the layout. Use
    /// [Image::encode_with_short_form] to explicitly force a full header.
    pub fn encode(&self, image: &Image) -> Result<Vec<u8>> {
        self.encode_with_sensors(image, &[])
    }
    #[doc(hidden)]
    pub fn encode_with_sensors(
        &self,
        image: &Image,
        sensors: &[boxes::Property],
    ) -> Result<Vec<u8>> {
        if image.layout.columns != 1 || image.layout.rows != 1 {
            return Err(Error::Invalid("use the tiled unci encoder"));
        }
        image.encode_configured(
            self.nested().and_then(|p| p.compression),
            Units::Image,
            true,
            sensors,
        )
    }

    /// Direct parameters take precedence over the version-8 option. Reject
    /// zero tile extents before computing the grid. The prototype describes
    /// one complete tile or the whole canvas. Its pixels are never copied.
    pub fn add_empty(
        &self,
        direct: Option<UnciParameters>,
        prototype: &Image,
    ) -> Result<UnciEncoder> {
        let p = direct
            .or_else(|| self.nested())
            .ok_or(Error::Missing("unci parameters"))?;
        let (cols, rows) = p.grid()?;
        let size = (prototype.width, prototype.height);
        let image = if size == (p.tile_width, p.tile_height) {
            prototype.blank_tiled(cols, rows)?
        } else if size == (p.image_width, p.image_height)
            && (prototype.layout.columns, prototype.layout.rows) == (1, 1)
        {
            prototype.validate_pixels()?;
            let mut layout = prototype.layout.clone();
            layout.columns = cols;
            layout.rows = rows;
            let mut image = layout.blank(p.image_width, p.image_height)?;
            image.color = prototype.color;
            image
        } else {
            return Err(Error::Invalid("unci prototype dimensions"));
        };
        Ok(UnciEncoder {
            image,
            compression: p.compression,
            sensors: Vec::new(),
        })
    }
}

/// An in-memory uncompressed item. Unwritten tiles remain zero-filled.
pub struct UnciEncoder {
    image: Image,
    compression: Option<Compression>,
    sensors: Vec<boxes::Property>,
}

impl UnciEncoder {
    #[doc(hidden)]
    pub fn set_sensors(&mut self, sensors: Vec<boxes::Property>) {
        self.sensors = sensors;
    }
    pub fn set_tile(&mut self, column: u32, row: u32, tile: &Image) -> Result<()> {
        self.image.set_tile(column, row, tile)
    }

    pub fn finish(self) -> Result<Vec<u8>> {
        self.snapshot()
    }

    /// Serialize without consuming the draft. Later tile writes remain possible.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.image
            .encode_configured(self.compression, Units::Tile, true, &self.sensors)
    }
}
