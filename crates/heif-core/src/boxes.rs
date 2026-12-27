// SPDX-License-Identifier: LGPL-3.0-or-later
use std::fmt;

/// Errors resolving an item in a bounded in-memory HEIF document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemError {
    Truncated,
    Invalid(&'static str),
    Missing(&'static str),
    Unsupported(&'static str),
    Limit,
}

impl fmt::Display for ItemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated box or extent"),
            Self::Invalid(field) => write!(f, "invalid {field}"),
            Self::Missing(field) => write!(f, "missing {field}"),
            Self::Unsupported(field) => write!(f, "unsupported {field}"),
            Self::Limit => write!(f, "HEIF resource limit exceeded"),
        }
    }
}
impl std::error::Error for ItemError {}

pub(crate) type Result<T> = std::result::Result<T, ItemError>;

/// One box in the enclosing slice. Offsets are relative to that slice.
/// For UUID boxes the 16-byte user type is the start of the payload.
#[derive(Clone, Copy, Debug)]
pub struct BoxView<'a> {
    pub kind: [u8; 4],
    pub payload: &'a [u8],
    pub payload_offset: usize,
}

/// Iterate sibling boxes without allocation. A parse error ends iteration.
#[derive(Clone)]
pub struct Boxes<'a> {
    rest: &'a [u8],
    offset: usize,
}

impl<'a> Boxes<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            rest: data,
            offset: 0,
        }
    }

    fn read(&mut self) -> Result<BoxView<'a>> {
        let mut r = Reader(self.rest);
        let size = r.uint(4)?;
        let kind = r.fourcc()?;
        let size = match size {
            0 => self.rest.len(),
            1 => r.uint(8)?,
            n => n,
        };
        let header = self.rest.len() - r.0.len();
        if size < header {
            return Err(ItemError::Invalid("box size"));
        }
        let payload = self.rest.get(header..size).ok_or(ItemError::Truncated)?;
        let payload_offset = self.offset + header;
        self.offset += size;
        self.rest = &self.rest[size..];
        Ok(BoxView {
            kind,
            payload,
            payload_offset,
        })
    }
}

impl<'a> Iterator for Boxes<'a> {
    type Item = Result<BoxView<'a>>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let item = self.read();
        if item.is_err() {
            self.rest = &[];
        }
        Some(item)
    }
}

impl std::iter::FusedIterator for Boxes<'_> {}

#[derive(Clone)]
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (field, rest) = self.0.split_at_checked(n).ok_or(ItemError::Truncated)?;
        self.0 = rest;
        Ok(field)
    }

    pub fn fourcc(&mut self) -> Result<[u8; 4]> {
        Ok(self.take(4)?.try_into().unwrap())
    }

    pub fn uint(&mut self, n: usize) -> Result<usize> {
        if n > 8 {
            return Err(ItemError::Invalid("integer width"));
        }
        let mut bytes = [0; 8];
        bytes[8 - n..].copy_from_slice(self.take(n)?);
        usize::try_from(u64::from_be_bytes(bytes)).map_err(|_| ItemError::Limit)
    }

    pub fn full(&mut self, max_version: u8, allowed: usize) -> Result<(u8, usize)> {
        let version = self.uint(1)? as u8;
        let flags = self.uint(3)?;
        if version > max_version || flags & !allowed != 0 {
            return Err(ItemError::Unsupported("box version or flags"));
        }
        Ok((version, flags))
    }

    pub fn end(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ItemError::Invalid("trailing fields"))
        }
    }
}

impl<'a> BoxView<'a> {
    /// Property equality is independent of the storage location.
    pub(crate) fn key(&self) -> ([u8; 4], &'a [u8]) {
        (self.kind, self.payload)
    }
}

#[test]
fn upstream_idat_zero_size_terminates() {
    let mut boxes = Boxes::new(b"\0\0\0\0idate");
    let b = boxes.next().unwrap().unwrap();
    assert_eq!(b.key(), (*b"idat", b"e".as_slice()));
    assert!(format!("{b:?}").contains("101"));
    assert!(boxes.next().is_none());
}
