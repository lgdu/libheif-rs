use std::{fmt, io};

/// Four bytes as stored on disk. Unknown and non-UTF-8 brands are preserved.
pub type Brand = [u8; 4];

/// Maximum compatible brands per file type box supported by this crate.
pub const MAX_BRANDS: usize = 1024;

/// Largest supported `ftyp` box, including an extended size field.
pub const MAX_FTYP_BYTES: usize = 24 + 4 * MAX_BRANDS;

/// Reasons a file type box could not be read or constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// The header or declared box extends beyond the input.
    Truncated,
    /// The first box does not have type `ftyp`.
    ExpectedFileType,
    /// The box is smaller than its mandatory fields or contains a partial brand.
    InvalidSize,
    /// The compatible brand list exceeds [`MAX_BRANDS`].
    TooManyBrands,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "incomplete ftyp box",
            Self::ExpectedFileType => "expected ftyp as the first box",
            Self::InvalidSize => "invalid ftyp box size",
            Self::TooManyBrands => "too many compatible brands",
        })
    }
}

impl std::error::Error for ParseError {}

/// Metadata from a leading ISO BMFF file type box, borrowing its brand list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileType<'a> {
    /// The major brand, independent of the compatible brand list.
    pub major_brand: Brand,
    /// The unsigned minor version in host byte order.
    pub minor_version: u32,
    brands: &'a [u8],
}

impl<'a> FileType<'a> {
    /// Builds a file type box from caller-owned compatible brands.
    pub fn new(
        major_brand: Brand,
        minor_version: u32,
        brands: &'a [Brand],
    ) -> Result<Self, ParseError> {
        if brands.len() > MAX_BRANDS {
            return Err(ParseError::TooManyBrands);
        }
        Ok(Self {
            major_brand,
            minor_version,
            brands: brands.as_flattened(),
        })
    }

    /// Reads the first box without allocating or interpreting later boxes.
    ///
    /// A zero size extends to the end of `input`. For this form, supply the
    /// whole file. For a nonzero size, a prefix containing the box suffices.
    pub fn parse(input: &'a [u8]) -> Result<Self, ParseError> {
        let (size, tail) = input
            .split_first_chunk::<4>()
            .ok_or(ParseError::Truncated)?;
        let (kind, tail) = tail.split_first_chunk::<4>().ok_or(ParseError::Truncated)?;
        if kind != b"ftyp" {
            return Err(ParseError::ExpectedFileType);
        }
        let (size, header) = match u32::from_be_bytes(*size) {
            0 => (input.len() as u64, 8),
            1 => {
                let extended = tail.first_chunk::<8>().ok_or(ParseError::Truncated)?;
                (u64::from_be_bytes(*extended), 16)
            }
            short => (u64::from(short), 8),
        };

        let payload_len = size.checked_sub(header).ok_or(ParseError::InvalidSize)?;
        if payload_len < 8 || payload_len % 4 != 0 {
            return Err(ParseError::InvalidSize);
        }
        if (payload_len - 8) / 4 > MAX_BRANDS as u64 {
            return Err(ParseError::TooManyBrands);
        }
        // The limit above bounds both offsets by MAX_FTYP_BYTES before conversion.
        let payload = input
            .get(header as usize..size as usize)
            .ok_or(ParseError::Truncated)?;
        let (major, tail) = payload
            .split_first_chunk::<4>()
            .ok_or(ParseError::InvalidSize)?;
        let (version, brands) = tail
            .split_first_chunk::<4>()
            .ok_or(ParseError::InvalidSize)?;
        Ok(Self {
            major_brand: *major,
            minor_version: u32::from_be_bytes(*version),
            brands,
        })
    }

    /// Iterates over the compatible brands in file order, preserving duplicates.
    pub fn compatible_brands(&self) -> impl ExactSizeIterator<Item = Brand> + 'a {
        self.brands
            .chunks_exact(4)
            .map(|b| [b[0], b[1], b[2], b[3]])
    }

    /// An HEVC animation may carry an independent HEVC cover even without
    /// the still-image brand. Require both the sequence brands and a movie.
    #[doc(hidden)]
    pub fn hevc_movie(&self, data: &[u8]) -> bool {
        let all = || std::iter::once(self.major_brand).chain(self.compatible_brands());
        all().any(|b| &b == b"msf1")
            && all().any(|b| matches!(&b, b"hevc" | b"hevx" | b"hevm" | b"hevs"))
            && crate::Boxes::new(data)
                .map_while(Result::ok)
                .any(|b| &b.kind == b"moov")
    }

    /// Writes a canonical 32-bit-size `ftyp` box, without any other file data.
    ///
    /// A parsed extended or zero size will be replaced by its explicit size.
    /// The brand list and minor version are preserved.
    pub fn write_to(&self, mut output: impl io::Write) -> io::Result<()> {
        // Both constructors bound the brand list to 4 * MAX_BRANDS bytes.
        let size = 16 + self.brands.len() as u32;
        output.write_all(&size.to_be_bytes())?;
        output.write_all(b"ftyp")?;
        output.write_all(&self.major_brand)?;
        output.write_all(&self.minor_version.to_be_bytes())?;
        output.write_all(self.brands)
    }
}
