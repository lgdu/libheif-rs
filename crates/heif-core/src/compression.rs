// SPDX-License-Identifier: LGPL-3.0-or-later
//! Only decode an explicitly signalled stream. No format guessing.
use crate::boxes::{ItemError as Error, Result};

/// HEIF inline mask coding. Compression requires the `compression` feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskCompression {
    #[default]
    None,
    Deflate,
}

/// MIME content encoding, using libheif's spelling and framing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextCompression {
    #[default]
    None,
    Deflate,
    Zlib,
    Brotli,
}

impl TextCompression {
    pub(crate) fn encoding(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Deflate => "deflate",
            Self::Zlib => "compress_zlib",
            Self::Brotli => "br",
        }
    }
    pub(crate) fn parse(name: &str) -> Result<Self> {
        match name {
            "" | "identity" => Ok(Self::None),
            "deflate" => Ok(Self::Deflate),
            "compress_zlib" => Ok(Self::Zlib),
            "br" => Ok(Self::Brotli),
            _ => Err(Error::Unsupported("text content encoding")),
        }
    }
    /// Encode a metadata payload with this method's MIME framing.
    pub fn pack(self, bytes: &[u8]) -> Result<Vec<u8>> {
        if self == Self::None {
            return Ok(bytes.to_vec());
        }
        #[cfg(not(feature = "compression"))]
        return Err(Error::Unsupported("enable compression"));
        #[cfg(feature = "compression")]
        match self {
            Self::Deflate => Ok(miniz_oxide::deflate::compress_to_vec(bytes, 6)),
            Self::Zlib => Ok(miniz_oxide::deflate::compress_to_vec_zlib(bytes, 6)),
            Self::Brotli => {
                let mut out = Vec::new();
                let params = brotli::enc::BrotliEncoderParams {
                    quality: 5,
                    ..Default::default()
                };
                brotli::BrotliCompress(&mut &bytes[..], &mut out, &params)
                    .map_err(|_| Error::Invalid("Brotli input"))?;
                Ok(out)
            }
            Self::None => unreachable!(),
        }
    }

    /// Decode a metadata payload, rejecting output larger than `limit` bytes.
    pub fn unpack(self, bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
        let limit = limit.min(isize::MAX as usize);
        if self == Self::None {
            return if bytes.len() <= limit {
                Ok(bytes.to_vec())
            } else {
                Err(Error::Limit)
            };
        }
        #[cfg(not(feature = "compression"))]
        return Err(Error::Unsupported("enable compression"));
        #[cfg(feature = "compression")]
        if self == Self::Brotli {
            unbrotli(bytes, limit)
        } else {
            inflate(bytes, limit, self == Self::Zlib)
        }
    }
}

#[cfg(feature = "compression")]
fn inflate(mut data: &[u8], limit: usize, zlib: bool) -> Result<Vec<u8>> {
    use miniz_oxide::inflate::{
        TINFLStatus,
        core::{DecompressorOxide, decompress, inflate_flags::*},
    };
    let flags = TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF
        | if zlib {
            TINFL_FLAG_PARSE_ZLIB_HEADER
        } else {
            0
        };
    let mut state = Box::<DecompressorOxide>::default();
    let mut out = Vec::new();
    let mut written = 0;
    loop {
        let next = (out.len() * 2).max(4096).min(limit + 1);
        out.try_reserve_exact(next - out.len())
            .map_err(|_| Error::Limit)?;
        out.resize(next, 0);
        let (status, used, n) = decompress(&mut state, data, &mut out, written, flags);
        written += n;
        data = &data[used..];
        if written > limit {
            return Err(Error::Limit);
        }
        match status {
            TINFLStatus::Done if data.is_empty() => {
                out.truncate(written);
                return Ok(out);
            }
            TINFLStatus::HasMoreOutput if next <= limit => (),
            _ => return Err(Error::Invalid("deflate framing or length")),
        }
    }
}

#[cfg(feature = "compression")]
fn unbrotli(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    use brotli::{BrotliDecompressStream, BrotliResult, BrotliState, HeapAlloc};
    // RFC 7932 window sizes only. Retain the consumed length to reject tails.
    let mut state = BrotliState::new_strict(
        HeapAlloc::default(),
        HeapAlloc::default(),
        HeapAlloc::default(),
    );
    let mut out = Vec::new();
    let (mut available, mut pos, mut total) = (data.len(), 0, 0);
    let mut buf = [0; 8192];
    loop {
        let (mut space, mut n) = (buf.len(), 0);
        let status = BrotliDecompressStream(
            &mut available,
            &mut pos,
            data,
            &mut space,
            &mut n,
            &mut buf,
            &mut total,
            &mut state,
        );
        if n > limit - out.len() {
            return Err(Error::Limit);
        }
        out.try_reserve(n).map_err(|_| Error::Limit)?;
        out.extend_from_slice(&buf[..n]);
        match status {
            BrotliResult::ResultSuccess if available == 0 => return Ok(out),
            BrotliResult::NeedsMoreOutput if n > 0 => (),
            _ => return Err(Error::Invalid("Brotli framing or length")),
        }
    }
}

#[cfg(all(test, feature = "compression"))]
mod tests {
    use super::*;
    #[test]
    fn distinguish_deflate_and_zlib_framing() {
        // Python zlib.compressobj with wbits = -15 and +15 respectively.
        let raw = [75, 78, 44, 40, 201, 204, 207, 3, 0];
        let mut wrapped = [
            120, 156, 75, 78, 44, 40, 201, 204, 207, 3, 0, 11, 137, 2, 239,
        ];
        let (d, z) = (TextCompression::Deflate, TextCompression::Zlib);
        assert_eq!(d.unpack(&raw, 7).unwrap(), b"caption");
        assert_eq!(z.unpack(&wrapped, 7).unwrap(), b"caption");
        assert!(d.unpack(&wrapped, 7).is_err());
        assert!(z.unpack(&raw, 7).is_err());
        wrapped[14] ^= 1;
        assert!(z.unpack(&wrapped, 7).is_err());
    }

    #[test]
    fn enforce_exact_stream_and_output_cap() {
        let data = b"caption".repeat(20_000);
        for code in [
            TextCompression::Deflate,
            TextCompression::Zlib,
            TextCompression::Brotli,
        ] {
            let mut encoded = code.pack(&data).unwrap();
            assert_eq!(code.unpack(&encoded, data.len()).unwrap(), data);
            assert_eq!(code.unpack(&encoded, data.len() - 1), Err(Error::Limit));
            assert!(
                code.unpack(&encoded[..encoded.len() - 1], data.len())
                    .is_err()
            );
            encoded.push(0);
            assert!(code.unpack(&encoded, data.len()).is_err());
        }
    }
}
