// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEVC brands follow the general profile in hvcC. Pixel precision alone
//! cannot distinguish range extensions from screen-content profiles.
#[derive(Clone, Copy)]
pub(crate) struct Profile {
    pub(crate) image: [u8; 4],
    pub(crate) miaf: bool,
}

impl Profile {
    const STRUCTURAL: Self = Self {
        image: *b"mif1",
        miaf: false,
    };
    // Legacy still muxer inputs can omit both the general profile and
    // level. Keep their original chroma/depth-based brands. Only use
    // this fallback for unlabelled stills, never a declared profile.
    pub(crate) fn for_image(hvcc: &[u8]) -> Self {
        if let Some(h) = hvcc.first_chunk::<19>().filter(|h| h[1] == 0 && h[12] == 0) {
            return Self {
                image: if (h[16] & 3, h[17] & 7) == (1, 0) {
                    *b"heic"
                } else {
                    *b"heix"
                },
                miaf: h[17] & 7 <= 2,
            };
        }
        Self::read(hvcc)
    }

    pub(crate) fn read(hvcc: &[u8]) -> Self {
        let Some(header) = hvcc.first_chunk::<12>() else {
            return Self::STRUCTURAL;
        };
        let compatible = |id: u8| header[1] & 31 == id || header[2] & (0x80 >> id) != 0;
        let main = compatible(1) || compatible(3);
        let image = if main {
            *b"heic"
        } else if compatible(2) || compatible(4) {
            *b"heix"
        } else {
            return Self::STRUCTURAL;
        };
        // ISO/IEC 23000-22 A.3–A.5. A profile with additional constraints
        // also qualifies. All listed RExt profiles are subsets of Main
        // 4:4:4 10 (lower_bit_rate) or Main 4:4:4 10 Intra.
        let constraints = u16::from_be_bytes([header[6], header[7]]) >> 3;
        let rext = compatible(4)
            && constraints & 0b110000000 == 0b110000000
            && constraints & 0b000000101 != 0;
        Self {
            image,
            miaf: header[1] >> 6 == 0 && (main || compatible(2) || rext),
        }
    }

    /// A grid's claim must hold for every tile.
    pub(crate) fn combine(self, tile: Self) -> Self {
        if self.image == *b"mif1" || tile.image == *b"mif1" {
            return Self::STRUCTURAL;
        }
        Self {
            image: self.image.max(tile.image),
            miaf: self.miaf && tile.miaf,
        }
    }

    pub(crate) fn ftyp(self, aligned: bool) -> &'static [u8] {
        let brands = match &self.image {
            b"heic" => b"heic\0\0\0\0mif1heicmiaf",
            b"heix" => b"heix\0\0\0\0mif1heixmiaf",
            _ => return b"mif1\0\0\0\0mif1",
        };
        if aligned && self.miaf {
            brands
        } else {
            &brands[..16]
        }
    }
}
