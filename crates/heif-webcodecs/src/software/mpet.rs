// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 v4 RGB device-to-PCS floating-point multiProcessElementsType.
//! Values stay in physical units between elements, including XYZ or Lab PCS.
use super::{BAD, Error, Result, UNSUPPORTED, display, encode, interpolate, short, word};

enum Stage<'a> {
    Matrix([f64; 12]),
    Grid([usize; 3], &'a [u8]),
    Gamma([[f64; 4]; 3]),
}

// Offsets in a position table are relative to its enclosing structure.
// Identical elements may share a record, partial overlaps are invalid.
fn records(data: &[u8], at: usize, count: usize) -> Result<Vec<&[u8]>> {
    let start = at + count * 8;
    let mut ranges = Vec::with_capacity(count);
    let mut parts = Vec::with_capacity(count);
    for i in 0..count {
        let p = word(data, at + 8 * i)? as usize;
        let size = word(data, at + 8 * i + 4)? as usize;
        let end = p.checked_add(size).ok_or(BAD)?;
        if p < start
            || size < 12
            || p % 4 != 0
            || ranges
                .iter()
                .any(|&(a, b)| p < b && a < end && (p, end) != (a, b))
        {
            return Err(BAD);
        }
        parts.push(data.get(p..end).ok_or(BAD)?);
        ranges.push((p, end));
    }
    Ok(parts)
}

fn number(data: &[u8], offset: usize) -> Result<f64> {
    let v = f32::from_bits(word(data, offset)?);
    if !v.is_finite() {
        return Err(BAD);
    }
    Ok(f64::from(v))
}

fn channels(data: &[u8]) -> Result<()> {
    if word(data, 4)? != 0 {
        return Err(BAD);
    }
    if short(data, 8)? != 3 || short(data, 10)? != 3 {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

impl<'a> Stage<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        channels(data)?;
        match &data[..4] {
            b"matf" => {
                if data.len() != 60 {
                    return Err(BAD);
                }
                let mut matrix = [0.; 12];
                for (i, v) in matrix.iter_mut().enumerate() {
                    *v = number(data, 12 + i * 4)?;
                }
                Ok(Self::Matrix(matrix))
            }
            b"clut" => {
                if data.get(15..28) != Some(&[0; 13]) {
                    return Err(BAD);
                }
                let dims = std::array::from_fn(|i| data[12 + i] as usize);
                if dims.iter().any(|&n| n > 65) {
                    return Err(Error::Limit);
                }
                let table = &data[28..];
                if dims.iter().any(|&n| n < 2) || table.len() != 12 * dims.iter().product::<usize>()
                {
                    return Err(BAD);
                }
                for i in (0..table.len()).step_by(4) {
                    number(table, i)?;
                }
                Ok(Self::Grid(dims, table))
            }
            b"cvst" => {
                let mut gamma = [[0.; 4]; 3];
                for (curve, dst) in records(data, 12, 3)?.into_iter().zip(&mut gamma) {
                    if &curve[..4] != b"curf"
                        || short(curve, 8)? != 1
                        || curve.get(12..16) != Some(b"parf")
                        || short(curve, 20)? != 0
                    {
                        return Err(UNSUPPORTED);
                    }
                    if curve.len() != 40
                        || word(curve, 4)? != 0
                        || short(curve, 10)? != 0
                        || word(curve, 16)? != 0
                        || short(curve, 22)? != 0
                    {
                        return Err(BAD);
                    }
                    for (i, v) in dst.iter_mut().enumerate() {
                        *v = number(curve, 24 + 4 * i)?;
                    }
                    if dst[0] <= 0. {
                        return Err(UNSUPPORTED);
                    }
                }
                Ok(Self::Gamma(gamma))
            }
            _ => Err(UNSUPPORTED),
        }
    }

    fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        match self {
            Self::Matrix(m) => std::array::from_fn(|i| {
                m[3 * i] * v[0] + m[3 * i + 1] * v[1] + m[3 * i + 2] * v[2] + m[i + 9]
            }),
            Self::Grid(dims, table) => interpolate(*dims, v, |i| {
                f64::from(f32::from_be_bytes(
                    table[i * 4..i * 4 + 4].try_into().unwrap(),
                ))
            }),
            Self::Gamma(curves) => std::array::from_fn(|i| {
                let [g, a, b, c] = curves[i];
                (a * v[i] + b).max(0.).powf(g) + c
            }),
        }
    }
}

pub(in super::super) fn convert(data: &[u8], lab: bool, rgba: &mut [u8]) -> Result<()> {
    channels(data)?;
    let n = word(data, 12)? as usize;
    if n == 0 {
        return Err(BAD);
    }
    if n > 16 {
        return Err(Error::Limit);
    }
    let stages = records(data, 16, n)?
        .into_iter()
        .map(Stage::parse)
        .collect::<Result<Vec<_>>>()?;
    let out = encode();
    for p in rgba.chunks_exact_mut(4) {
        let mut v = std::array::from_fn(|i| f64::from(p[i]) / 255.);
        for stage in &stages {
            v = stage.apply(v);
            if !v.iter().all(|x| x.is_finite()) {
                return Err(BAD);
            }
        }
        if lab {
            v = [v[0] / 100., (v[1] + 128.) / 255., (v[2] + 128.) / 255.];
        }
        display(p, v, lab, out);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix() -> Vec<u8> {
        let mut data = b"mpet\0\0\0\0\0\x03\0\x03".to_vec();
        for field in [1u32, 24, 60] {
            data.extend(field.to_be_bytes());
        }
        data.extend(b"matf\0\0\0\0\0\x03\0\x03");
        for value in [0.9642f32, 0., 0., 0., 1., 0., 0., 0., 0.8249, 0., 0., 0.] {
            data.extend(value.to_be_bytes());
        }
        data
    }

    #[test]
    fn float_pcs_uses_unscaled_xyz_and_preserves_alpha() {
        let mut pixel = [128, 128, 128, 33];
        convert(&matrix(), false, &mut pixel).unwrap();
        assert_eq!(pixel, [188, 188, 188, 33]);
    }

    #[test]
    fn bad_offsets_non_finite_coefficients_and_incomplete_stages_are_rejected() {
        let mut tag = matrix();
        for len in 0..tag.len() {
            assert!(convert(&tag[..len], false, &mut []).is_err());
        }
        tag[16..20].copy_from_slice(&20u32.to_be_bytes());
        assert_eq!(convert(&tag, false, &mut []), Err(BAD));
        tag = matrix();
        tag[36..40].copy_from_slice(&f32::NAN.to_be_bytes());
        assert_eq!(convert(&tag, false, &mut []), Err(BAD));
        tag[12..16].copy_from_slice(&17u32.to_be_bytes());
        assert_eq!(convert(&tag, false, &mut []), Err(Error::Limit));
    }

    #[test]
    fn shared_curves_are_legal_but_partial_overlaps_are_not() {
        let mut data = [0; 60];
        data[..16].copy_from_slice(&[0, 0, 0, 16, 0, 0, 0, 40, 0, 0, 0, 16, 0, 0, 0, 40]);
        assert!(records(&data, 0, 2).is_ok());
        data[11] = 20;
        assert_eq!(records(&data, 0, 2), Err(BAD));
    }
}
