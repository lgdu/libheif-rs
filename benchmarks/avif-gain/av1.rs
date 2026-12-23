// SPDX-License-Identifier: LGPL-3.0-or-later

/// Read AV1CodecConfigurationRecord when choosing a native output API.
/// The pixi property may be absent. The decoder checks any pixi against
/// the full configuration and validates the actual decoded format.
pub fn depth(av1c: Option<&[u8]>) -> Result<u8, &'static str> {
    let bytes = av1c.ok_or("missing av1C")?;
    let (header, _) = bytes.split_first_chunk::<4>().ok_or("short av1C")?;
    match header[2] & 0x60 {
        0 => Ok(8),
        0x40 => Ok(10),
        0x60 => Ok(12),
        _ => Err("invalid AV1 bit depth"),
    }
}

#[cfg(test)]
mod tests {
    use super::depth;

    #[test]
    fn chooses_native_depth_without_pixi() {
        for (profile, flags, expected) in [(0, 0x0c, 8), (1, 0x40, 10), (2, 0x68, 12)] {
            assert_eq!(depth(Some(&[0x81, profile << 5, flags, 0])), Ok(expected));
        }
        assert!(depth(None).is_err());
        assert!(depth(Some(&[0x81, 0, 0x40])).is_err());
        assert!(depth(Some(&[0x81, 0, 0x20, 0])).is_err());
    }
}
