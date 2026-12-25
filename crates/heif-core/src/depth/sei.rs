// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DepthRepresentation, DepthType, Error, Reader, Result};

const MAX_AUX: usize = 1 << 20;
const MAX_MODEL: usize = 256;

struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    fn get(&mut self, n: usize) -> Result<u32> {
        let mut v = 0;
        for _ in 0..n {
            let b = *self.0.get(self.1 / 8).ok_or(Error::Truncated)?;
            v = v << 1 | u32::from((b >> (7 - self.1 % 8)) & 1);
            self.1 += 1;
        }
        Ok(v)
    }
    fn ue(&mut self) -> Result<u32> {
        let mut zeros = 0;
        while self.get(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err(Error::Limit);
            }
        }
        Ok(((1u32 << zeros) - 1) + self.get(zeros)?)
    }
    fn value(&mut self) -> Result<f64> {
        let sign = if self.get(1)? == 0 { 1. } else { -1. };
        let exp = self.get(7)? as i32;
        if exp == 127 {
            return Err(Error::Invalid("reserved depth exponent"));
        }
        let len = self.get(5)? + 1;
        let mant = f64::from(self.get(len as usize)?) * 2f64.powi(-(len as i32));
        Ok(sign
            * if exp == 0 {
                mant * 2f64.powi(-30)
            } else {
                (1. + mant) * 2f64.powi(exp - 31)
            })
    }
}

#[derive(Default)]
struct Out(Vec<u8>, usize);
impl Out {
    fn put(&mut self, v: u32, n: usize) {
        for i in (0..n).rev() {
            if self.1 % 8 == 0 {
                self.0.push(0);
            }
            self.0[self.1 / 8] |= (((v >> i) & 1) as u8) << (7 - self.1 % 8);
            self.1 += 1;
        }
    }
    fn ue(&mut self, v: u32) -> Result<()> {
        let n = v.checked_add(1).ok_or(Error::Limit)?;
        let len = (32 - n.leading_zeros()) as usize;
        self.put(0, len - 1);
        self.put(n, len);
        Ok(())
    }
    fn value(&mut self, v: f64) -> Result<()> {
        let a = v.abs();
        if !a.is_finite() || a >= 2f64.powi(96) {
            return Err(Error::Invalid("depth value"));
        }
        let mut exp = if a < 2f64.powi(-30) {
            0
        } else {
            ((a.to_bits() >> 52) as i32) - 1023 + 31
        };
        let fraction = if exp == 0 {
            a * 2f64.powi(30)
        } else {
            a * 2f64.powi(31 - exp) - 1.
        };
        let mut mant = (fraction * 4294967296.).round() as u64;
        if mant == 1 << 32 {
            exp += 1;
            mant = 0;
        }
        if exp >= 127 || (exp == 0 && mant == 0 && a != 0.) {
            return Err(Error::Limit);
        }
        let len = 32 - (mant as u32).trailing_zeros().min(31);
        self.put(u32::from(v.is_sign_negative()), 1);
        self.put(exp as u32, 7);
        self.put(len - 1, 5);
        self.put((mant as u32) >> (32 - len), len as usize);
        Ok(())
    }
}

fn extended(r: &mut Reader<'_>) -> Result<usize> {
    let mut count = 0;
    loop {
        let b = r.uint(1)?;
        count += b;
        if b != 255 {
            return Ok(count);
        }
    }
}

impl DepthRepresentation {
    fn from_payload(bytes: &[u8]) -> Result<Self> {
        let mut r = Bits(bytes, 0);
        let flags = r.get(4)?;
        let kind = match r.ue()? {
            0 => DepthType::UniformInverseZ,
            1 => DepthType::UniformDisparity,
            2 => DepthType::UniformZ,
            3 => DepthType::NonuniformDisparity,
            _ => return Err(Error::Invalid("depth representation")),
        };
        let mut info = Self::new(kind);
        if flags & 3 != 0 {
            info.disparity_reference_view = Some(r.ue()?);
        }
        for (i, out) in [
            &mut info.z_near,
            &mut info.z_far,
            &mut info.d_min,
            &mut info.d_max,
        ]
        .into_iter()
        .enumerate()
        {
            if flags & (8 >> i) != 0 {
                *out = Some(r.value()?);
            }
        }
        if kind == DepthType::NonuniformDisparity {
            let last = r.ue()? as usize;
            if last >= MAX_MODEL {
                return Err(Error::Limit);
            }
            for _ in 0..=last {
                info.nonlinear_model.push(r.ue()?);
            }
        }
        let left = bytes.len() * 8 - r.1;
        if left > 7 || (left > 0 && r.get(left)? != 1 << (left - 1)) {
            return Err(Error::Invalid("depth payload alignment"));
        }
        Ok(info)
    }

    /// Decode the bytes following the NUL in a depth auxC. Unrelated
    /// messages are skipped. Ambiguous calibration is rejected.
    pub fn from_aux_subtype(data: &[u8]) -> Result<Option<Self>> {
        if data.is_empty() {
            return Ok(None);
        }
        if data.len() > MAX_AUX {
            return Err(Error::Limit);
        }
        let mut r = Reader(data);
        if r.uint(4)? != r.0.len() {
            return Err(Error::Invalid("depth array size"));
        }
        let mut result = None;
        while !r.0.is_empty() {
            let len = r.uint(4)?;
            let mut nal = Reader(r.take(len)?);
            let header = nal.uint(2)?;
            if header & 0x8000 != 0 || header & 7 == 0 {
                return Err(Error::Invalid("depth NAL header"));
            }
            if !matches!((header >> 9) & 63, 39 | 40) {
                continue;
            }
            let mut rbsp = Vec::with_capacity(nal.0.len());
            let mut zeros = 0;
            for (i, &v) in nal.0.iter().enumerate() {
                if zeros == 2 && v == 3 {
                    if !matches!(nal.0.get(i + 1), Some(0..=3)) {
                        return Err(Error::Invalid("SEI escape"));
                    }
                    zeros = 0;
                    continue;
                }
                zeros = if v == 0 { zeros + 1 } else { 0 };
                rbsp.push(v);
            }
            let mut sei = Reader(&rbsp);
            // Some encoders omit the final rbsp_trailing_bits in auxC.
            while !sei.0.is_empty() && sei.0 != [0x80] {
                let id = extended(&mut sei)?;
                let size = extended(&mut sei)?;
                let body = sei.take(size)?;
                if id == 177 {
                    if result.is_some() {
                        return Err(Error::Invalid("duplicate depth SEI"));
                    }
                    result = Some(Self::from_payload(body)?);
                }
            }
        }
        Ok(result)
    }

    /// Length-prefixed HEVC prefix SEI (payload 177), as consumed by
    /// libheif for both recognized depth URNs. Values round to 32 fractional bits.
    pub fn to_aux_subtype(&self) -> Result<Vec<u8>> {
        let mut bits = Out::default();
        let values = [self.z_near, self.z_far, self.d_min, self.d_max];
        for v in values {
            bits.put(u32::from(v.is_some()), 1);
        }
        bits.ue(self.kind as u32)?;
        if (self.d_min.is_some() || self.d_max.is_some()) != self.disparity_reference_view.is_some()
        {
            return Err(Error::Invalid("disparity reference view"));
        }
        if let Some(v) = self.disparity_reference_view {
            bits.ue(v)?;
        }
        for v in values.into_iter().flatten() {
            bits.value(v)?;
        }
        let n = self.nonlinear_model.len();
        if n > MAX_MODEL {
            return Err(Error::Limit);
        }
        if (self.kind == DepthType::NonuniformDisparity) != (n != 0) {
            return Err(Error::Invalid("nonlinear depth model"));
        }
        if n != 0 {
            bits.ue(n as u32 - 1)?;
            for &v in &self.nonlinear_model {
                bits.ue(v)?;
            }
        }
        if bits.1 % 8 != 0 {
            bits.put(1, 1);
        }
        let mut data = vec![0, 0, 0, 0, 0, 0, 0, 0, 0x4e, 1, 177];
        let len = bits.0.len();
        data.resize(data.len() + len / 255, 255);
        data.push((len % 255) as u8);
        let mut zeros = 0;
        for b in bits.0 {
            if zeros == 2 && b <= 3 {
                data.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            data.push(b);
        }
        data.push(0x80);
        let size = data.len() as u32;
        data[..4].copy_from_slice(&(size - 4).to_be_bytes());
        data[4..8].copy_from_slice(&(size - 8).to_be_bytes());
        Ok(data)
    }
}
