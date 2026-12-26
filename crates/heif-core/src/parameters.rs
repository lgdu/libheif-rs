// SPDX-License-Identifier: LGPL-3.0-or-later
//! Conversions used by libheif's generic string parameter API.

/// Parse an ASCII decimal prefix as in C `atoi`. No digits means zero.
/// Reject overflow instead of relying on the platform's undefined result.
pub fn integer(value: &str) -> Option<i32> {
    let s = value.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let n = digits.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        Some(0)
    } else {
        s[..s.len() - digits.len() + n].parse().ok()
    }
}

/// The generic setter in libheif 1.23.7 treats only `1` and `true` as true.
pub fn boolean(value: &str) -> bool {
    matches!(value, "true" | "1")
}

/// A libheif integer quality, including both endpoints.
pub fn quality(value: &str) -> Result<u8, crate::ItemError> {
    integer(value)
        .filter(|n| (0..=100).contains(n))
        .map(|n| n as u8)
        .ok_or(crate::ItemError::Invalid("encoder quality"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_conversion() {
        for text in ["", "no", "--3", "- 2", " +xx"] {
            assert_eq!(integer(text), Some(0));
        }
        assert_eq!(integer(" \t+018.2"), Some(18));
        assert_eq!(integer("\x0b-2147483648px"), Some(i32::MIN));
        assert_eq!(integer("2147483648"), None);
        assert_eq!(integer("-2147483649"), None);
        for text in ["true", "1"] {
            assert!(boolean(text));
        }
        for text in ["false", "0", "TRUE", "yes", " 1", "2"] {
            assert!(!boolean(text));
        }
    }
}
