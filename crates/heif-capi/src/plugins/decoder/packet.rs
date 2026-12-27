// SPDX-License-Identifier: LGPL-3.0-or-later
//! The decoder ABI has no NAL length field. Configuration and media units
//! must have the same four-byte big-endian framing, even after a track or
//! description change. Reframe only for the plugin, never for raw reads.
use super::{Error, Failure, Limits};
use heif_core::{ItemError, scan_nal_units};
use std::borrow::Cow;

pub(crate) fn frame_packet<'a>(
    config: &[&[u8]],
    prefix: &[u8],
    sample: &'a [u8],
    width: usize,
    limits: &Limits,
) -> Result<Cow<'a, [u8]>, Error> {
    let mut len = config
        .iter()
        .try_fold(
            sample
                .len()
                .checked_add(prefix.len())
                .ok_or(Failure::Limit)?,
            |n, unit| n.checked_add(4)?.checked_add(unit.len()),
        )
        .ok_or(Failure::Limit)?;
    if width != 4 {
        if sample.is_empty() {
            return Err(Failure::Invalid.into());
        }
        // Validate the entire packet and charge the expanded size before a
        // single allocation. scan_nal_units also caps the number of units.
        scan_nal_units(sample, width, |unit| {
            if unit.is_empty() {
                return Err(ItemError::Invalid("empty NAL unit"));
            }
            len = len.checked_add(4 - width).ok_or(ItemError::Limit)?;
            Ok(())
        })
        .map_err(Failure::from)?;
    }
    if len > 256 << 20
        || [limits.max_memory_block_size, limits.max_total_memory]
            .iter()
            .any(|&cap| cap != 0 && len as u64 > cap)
    {
        return Err(Failure::Limit.into());
    }
    if len == sample.len() {
        return Ok(Cow::Borrowed(sample));
    }
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| Failure::Memory)?;
    let append = |out: &mut Vec<u8>, nal: &[u8]| {
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    };
    for unit in config {
        append(&mut data, unit);
    }
    data.extend_from_slice(prefix);
    if width == 4 {
        data.extend_from_slice(sample);
    } else {
        scan_nal_units(sample, width, |unit| {
            append(&mut data, unit);
            Ok(())
        })
        .map_err(Failure::from)?;
    }
    Ok(Cow::Owned(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_prefixes_include_config_and_charge_expansion() {
        let mut limits = Limits::default();
        let expected: &[u8] = &[0, 0, 0, 1, 7, 0, 0, 0, 2, 8, 9, 0, 0, 0, 1, 10];
        let config: &[&[u8]] = &[&[7]];
        for (width, bytes) in [(1, &[2, 8, 9, 1, 10][..]), (2, &[0, 2, 8, 9, 0, 1, 10][..])] {
            limits.max_memory_block_size = expected.len() as u64;
            let packet = frame_packet(config, &[], bytes, width, &limits)
                .ok()
                .unwrap();
            assert_eq!(packet.as_ref(), expected);
            limits.max_memory_block_size -= 1;
            assert!(frame_packet(config, &[], bytes, width, &limits).is_err());
        }
        limits.max_memory_block_size += 1;
        assert!(matches!(
            frame_packet(&[], &[], expected, 4, &limits),
            Ok(Cow::Borrowed(_))
        ));
    }

    #[test]
    fn reject_malformed_short_prefixes() {
        for (width, bytes) in [
            (1, &[][..]),
            (1, &[0]),
            (1, &[1, 7, 2, 8]),
            (2, &[0]),
            (2, &[1, 0, 8]),
            (3, &[0, 0, 1, 7]),
        ] {
            assert!(frame_packet(&[], &[], bytes, width, &Limits::default()).is_err());
        }
    }
}
