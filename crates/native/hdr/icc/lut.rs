// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC RGB input shapers, three-dimensional CLUT and PCS output shapers.
use super::{
    IccIntent, Profile,
    device::{Mat3, media_scale, transform},
    fixed,
    pipeline::{Pipeline, decode_reference_black, interpolate},
    short, word,
};
use crate::DecodeError;

/// An owned input transform for an RGB display profile.
/// Supports XYZ and Lab PCS for `mAB` and `mft1`, and XYZ for `mft2`.
/// Also accepts v4.3+ XYZ D2B tables of 3-channel float matrices, CLUTs and segmented curves.
/// There is no fallback to a matrix or another rendering intent.
#[derive(Debug)]
pub struct IccLut(Input, [f64; 3]);

#[derive(Debug)]
enum Input {
    Classic(Classic),
    V4(Box<Pipeline>),
    Float(super::mpe::Pipeline),
}

#[derive(Debug)]
struct Classic {
    // Keep tables packed at their original precision, including large
    // cubes. Offsets below count samples, not bytes.
    samples: Vec<u8>,
    bytes: usize,
    lab: bool,
    side: usize,
    input_len: usize,
    output_len: usize,
    output_start: usize,
    perceptual_black: bool,
}

impl IccLut {
    /// Select the perceptual A2B0 table. The transform owns its tables
    /// and never borrows bytes from the original profile.
    pub fn from_profile(data: &[u8]) -> Result<Self, DecodeError> {
        Self::from_profile_with_intent(data, IccIntent::Perceptual)
    }

    /// Select one specific A2B table.
    pub fn from_profile_with_intent(data: &[u8], intent: IccIntent) -> Result<Self, DecodeError> {
        use DecodeError::{Invalid, Unsupported};
        let profile = Profile::parse(data).ok_or(Invalid("ICC RGB profile"))?;
        if &data[12..16] != b"mntr" {
            return Err(Unsupported("ICC display profile"));
        }
        if let Some(pipeline) = super::mpe::Pipeline::display(data, &profile, intent, false)? {
            return Ok(Self(Input::Float(pipeline), [1.; 3]));
        }
        let tag = *profile
            .tags()
            .get(intent.input())
            .ok_or(Unsupported("missing ICC A2B intent"))?;
        let scale = media_scale(data, &profile, intent)?;
        let input = if &tag[..4] == b"mAB " {
            Input::V4(Box::new(Pipeline::parse(data, tag, b"mAB ", intent)?))
        } else {
            Input::Classic(Classic::parse(data, tag, intent, false)?)
        };
        Ok(Self(input, scale))
    }

    fn xyz(&self, rgb: [u16; 3]) -> [f64; 3] {
        let xyz = match &self.0 {
            Input::Classic(lut) if lut.perceptual_black => decode_reference_black(lut.xyz(rgb)),
            Input::Classic(lut) => lut.xyz(rgb),
            Input::V4(lut) => lut.to_xyz(rgb),
            Input::Float(lut) => lut.source(rgb),
        };
        std::array::from_fn(|i| xyz[i] * self.1[i])
    }
}

/// A fixed RGB-to-RGB device link. This transform directly relates two
/// encoded devices and carries no implicit PCS, white adaptation or
/// black compensation. It must be explicitly selected by the caller.
/// A device link cannot act as an embedded display profile.
#[derive(Debug)]
pub struct IccDeviceLink(Input);

impl IccDeviceLink {
    /// Load a v2/v4 A2B0 `mft1`, `mft2` or v4 `mAB` pipeline, or a
    /// v4.3+ D2B0 `mpet` pipeline with floating-point matrices, CLUTs and segmented curves.
    pub fn from_profile(data: &[u8]) -> Result<Self, DecodeError> {
        use DecodeError::{Invalid, Unsupported};
        let profile = Profile::parse(data).ok_or(Invalid("ICC RGB link"))?;
        if !matches!(data[8], 2 | 4) || &data[12..16] != b"link" || &data[20..24] != b"RGB " {
            return Err(Unsupported("ICC RGB device link"));
        }
        let intent = IccIntent::Perceptual;
        if let Some(tag) = super::mpe::select(&profile, intent, false)? {
            return Ok(Self(Input::Float(super::mpe::Pipeline::parse(data, tag)?)));
        }
        let tag = *profile
            .tags()
            .get(b"A2B0")
            .ok_or(Unsupported("missing ICC link pipeline"))?;
        Ok(Self(if &tag[..4] == b"mAB " {
            Input::V4(Box::new(Pipeline::parse(data, tag, b"mAB ", intent)?))
        } else {
            Input::Classic(Classic::parse(data, tag, intent, false)?)
        }))
    }

    /// Map one full-range RGB16 triplet. Alpha is outside the link.
    pub fn transform_rgb16(&self, rgb: [u16; 3]) -> [u16; 3] {
        let device = match &self.0 {
            Input::Classic(t) => {
                let max = if t.bytes == 1 { 255. } else { 65535. };
                t.apply(rgb.map(|x| f64::from(x) / 65535.), false)
                    .map(|x| x / max)
            }
            Input::V4(t) => t.link(rgb),
            Input::Float(t) => t.apply(rgb.map(|x| f64::from(x) / 65535.)),
        };
        device.map(|v| (v * 65535.).round() as u16)
    }
}

impl Classic {
    fn parse(
        data: &[u8],
        tag: &[u8],
        intent: IccIntent,
        output: bool,
    ) -> Result<Self, DecodeError> {
        use DecodeError::{Invalid, Limit, Unsupported};
        let (bytes, start, input_len, output_len) = match &tag[..4] {
            b"mft1" if tag.len() >= 48 => (1, 48, 256, 256),
            b"mft2" if tag.len() >= 52 => (
                2,
                52,
                usize::from(short(&tag[48..])),
                usize::from(short(&tag[50..])),
            ),
            b"mft1" | b"mft2" => return Err(Invalid("truncated ICC LUT")),
            _ => return Err(Unsupported("ICC A2B type")),
        };
        let lab = match &data[20..24] {
            b"XYZ " => false,
            b"Lab " if bytes == 1 && !output => true,
            b"RGB " if !output && &data[12..16] == b"link" => false,
            _ => return Err(Unsupported("ICC LUT PCS")),
        };
        let side = usize::from(tag[10]);
        if word(&tag[4..]) != 0
            || tag[11] != 0
            || tag[8..10] != [3, 3]
            || side < 2
            || !(2..=4096).contains(&input_len)
            || !(2..=4096).contains(&output_len)
        {
            return Err(Invalid("ICC LUT dimensions or reserved fields"));
        }
        // The lut8/lut16 matrix is defined only for an XYZ input. For
        // device RGB it must be the identity, exactly representable in 16.16.
        for i in 0..9 {
            let expected = if i % 4 == 0 { 1. } else { 0. };
            if !output && fixed(&tag[12 + 4 * i..]) != expected {
                return Err(Unsupported("ICC LUT input matrix"));
            }
        }
        // side fits u8 and each shaper is bounded above by 4096 entries.
        // All products fit a 32-bit usize, even for the largest mft2 cube.
        let output_start = 3 * (input_len + side.pow(3));
        let len = bytes * (output_start + 3 * output_len);
        if tag.len() != start + len {
            return Err(Invalid("ICC LUT table length"));
        }
        let mut samples = Vec::new();
        samples.try_reserve_exact(len).map_err(|_| Limit)?;
        samples.extend_from_slice(&tag[start..]);
        Ok(Self {
            samples,
            bytes,
            lab,
            side,
            input_len,
            output_len,
            output_start,
            perceptual_black: data[8] == 4 && intent.reference_black(),
        })
    }

    #[inline]
    fn sample(&self, i: usize) -> f64 {
        if self.bytes == 1 {
            f64::from(self.samples[i])
        } else {
            f64::from(short(&self.samples[2 * i..]))
        }
    }

    #[inline]
    fn shaper(&self, start: usize, len: usize, x: f64) -> f64 {
        let pos = x.clamp(0., 1.) * (len - 1) as f64;
        let i = (pos as usize).min(len - 2);
        let y = self.sample(start + i);
        y + (self.sample(start + i + 1) - y) * (pos - i as f64)
    }

    fn apply(&self, rgb: [f64; 3], quantize: bool) -> [f64; 3] {
        let max = if self.bytes == 1 { 255. } else { 65535. };
        // For B2A, the signed matrix, shapers and CLUT have distinct
        // boundaries. A steep shaper near black amplifies even one LSB.
        let unit = |v: f64| {
            if quantize {
                (v.clamp(0., 1.) * 65535.).round() / 65535.
            } else {
                v
            }
        };
        let shaped = std::array::from_fn(|c| {
            unit(self.shaper(c * self.input_len, self.input_len, unit(rgb[c])) / max)
        });
        let mixed = interpolate([self.side; 3], shaped, false, |i| {
            self.sample(3 * self.input_len + i)
        });
        std::array::from_fn(|j| {
            self.shaper(
                self.output_start + j * self.output_len,
                self.output_len,
                unit(mixed[j] / max),
            )
        })
    }

    fn xyz(&self, rgb: [u16; 3]) -> [f64; 3] {
        let pcs = self.apply(rgb.map(|v| f64::from(v) / 65535.), false);
        if !self.lab {
            let scale = if self.bytes == 1 { 257. } else { 1. };
            return pcs.map(|v| v * scale / 32768.);
        }
        // ICC 8-bit Lab: L* spans 0..100, a* and b* span -128..127.
        let [l, a, b] = pcs;
        let y = (l * (100. / 255.) + 16.) / 116.;
        let inverse = |t: f64| {
            if t > 6. / 29. {
                t * t * t
            } else {
                (116. * t - 16.) * (27. / 24389.)
            }
        };
        [
            0.9642 * inverse(y + (a - 128.) / 500.),
            inverse(y),
            0.8249 * inverse(y - (b - 128.) / 200.),
        ]
    }
}

/// In a classic B2A transform, the input is encoded PCS XYZ. Its matrix
/// precedes the input shapers and may have negative cross-channel terms.
#[derive(Debug)]
pub(super) struct ClassicOutput {
    table: Classic,
    matrix: Mat3,
}

impl ClassicOutput {
    pub(super) fn parse(data: &[u8], tag: &[u8], intent: IccIntent) -> Result<Self, DecodeError> {
        let table = Classic::parse(data, tag, intent, true)?;
        let matrix =
            std::array::from_fn(|i| std::array::from_fn(|j| fixed(&tag[12 + 4 * (3 * i + j)..])));
        if super::device::inverse(matrix).is_none() {
            return Err(DecodeError::Invalid("ICC B2A matrix"));
        }
        Ok(Self { table, matrix })
    }

    pub(super) fn encode(&self, xyz: [f64; 3]) -> [f64; 3] {
        let xyz = if self.table.perceptual_black {
            super::pipeline::encode_reference_black(xyz)
        } else {
            xyz
        };
        let pcs = transform(self.matrix, xyz.map(|x| x * (32768. / 65535.)));
        let max = if self.table.bytes == 1 { 255. } else { 65535. };
        self.table.apply(pcs, true).map(|v| v / max)
    }
}

// inverse(BT.2020 RGB -> XYZ) × Bradford(D50 -> D65), using ICC D50
// XYZ (0.9642, 1, 0.8249) and D65 xy (0.3127, 0.3290).
pub(super) const FROM_D50: [[f64; 3]; 3] = [
    [1.647232432571893, -0.393612487905996, -0.235966812437656],
    [-0.682617327253648, 1.647612370157605, 0.012810348866968],
    [0.029681482923754, -0.062949259747089, 1.253885772714275],
];

impl IccLut {
    /// Transform full-range encoded RGB words to relative linear BT.2020.
    /// For implementation-defined XYZ8 encoding, follow Little CMS by
    /// expanding bytes to 16-bit values (×257) before decoding unsigned
    /// 1.15 XYZ. Adapt D50 to D65 and retain out-of-gamut components.
    pub fn linear_bt2020(&self, rgb: [u16; 3]) -> [f64; 3] {
        let [x, y, z] = self.xyz(rgb);
        FROM_D50.map(|[r, g, b]| r * x + g * y + b * z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl IccLut {
        pub(crate) fn identity_profile(wide: bool) -> Vec<u8> {
            profile(wide, false)
        }
    }

    fn profile(wide: bool, products: bool) -> Vec<u8> {
        let mut tag = vec![0; 48];
        tag[..4].copy_from_slice(if wide { b"mft2" } else { b"mft1" });
        tag[8..11].copy_from_slice(&[3, 3, 2]);
        for i in [12, 28, 44] {
            tag[i + 1] = 1;
        }
        let (input, output) = if wide {
            tag.extend([0, 2, 0, 4]);
            (2, 4)
        } else {
            (256, 256)
        };
        let mut push = |v: u16| {
            if wide {
                tag.extend(v.to_be_bytes());
            } else {
                tag.push((v / 257) as u8);
            }
        };
        for _ in 0..3 {
            for i in 0..input {
                push(i * (65535 / (input - 1)));
            }
        }
        for r in [0, 1] {
            for g in [0, 1] {
                for b in [0, 1] {
                    let values = if products {
                        [r * g, g * b, r * b]
                    } else {
                        [r, g, b]
                    };
                    for value in values {
                        push(65535 * value);
                    }
                }
            }
        }
        for _ in 0..3 {
            for i in 0..output {
                push(i * (65535 / (output - 1)));
            }
        }
        let mut p = vec![0; 144];
        p[8] = 2;
        p[12..24].copy_from_slice(b"mntrRGB XYZ ");
        p[36..40].copy_from_slice(b"acsp");
        p[68..80].copy_from_slice(&[0, 0, 0xf6, 0xd6, 0, 1, 0, 0, 0, 0, 0xd3, 0x2d]);
        p[131] = 1;
        p[132..136].copy_from_slice(b"A2B0");
        p[139] = 144;
        p[140..144].copy_from_slice(&(tag.len() as u32).to_be_bytes());
        p.extend(tag);
        let size = p.len() as u32;
        p[..4].copy_from_slice(&size.to_be_bytes());
        p
    }

    #[test]
    fn p214_v4_reference_black_depends_on_intent_not_lut_layout() {
        use IccIntent::*;
        // Little CMS 2.16, the same double-precision linear BT.2020 target
        // as p214_icc.py. This dark gray is above both reference blacks.
        for wide in [false, true] {
            for version in [2, 4] {
                for intent in [Perceptual, RelativeColorimetric, Saturation] {
                    let mut icc = profile(wide, false);
                    icc[8] = version;
                    icc[132..136].copy_from_slice(intent.input());
                    let lut = IccLut::from_profile_with_intent(&icc, intent).unwrap();
                    let actual = lut.linear_bt2020([1028; 3]);
                    let expected = if version == 4 && intent != RelativeColorimetric {
                        [1870, 1789, 2289]
                    } else {
                        [2092, 2010, 2510]
                    };
                    for (value, code) in actual.into_iter().zip(expected) {
                        assert!(((value * 65535.).round() as u16).abs_diff(code) <= 2);
                    }
                }
            }
        }
    }

    #[test]
    fn both_pcs_precisions_and_bradford_white() {
        let maximum = 65535. / 32768.;
        for wide in [false, true] {
            let lut = IccLut::from_profile(&profile(wide, false)).unwrap();
            assert_eq!(lut.xyz([0; 3]), [0.; 3]);
            assert_eq!(lut.xyz([65535; 3]), [maximum; 3]);
            let xyz = lut.xyz([65535, 0, 0]);
            assert_eq!(xyz, [maximum, 0., 0.]);
            let [r, g, _] = lut.linear_bt2020([65535, 0, 0]);
            assert!(r > 1. && g < 0.);
        }
        let lut = IccLut::from_profile(&profile(true, false)).unwrap();
        for v in lut.linear_bt2020([31595, 32768, 27030]) {
            assert!((v - 1.).abs() < 0.00003);
        }
    }

    #[test]
    fn lab8_neutral_axis_and_chromatic_sample() {
        let mut data = profile(false, false);
        data[20..24].copy_from_slice(b"Lab ");
        let lut = IccLut::from_profile(&data).unwrap();
        for (l, expected) in [(0, 0.), (10, 1000. / 255. * 27. / 24389.), (255, 1.)] {
            for v in lut.linear_bt2020([l * 257, 128 * 257, 128 * 257]) {
                assert!((v - expected).abs() < 1e-12);
            }
        }
        let [x, y, z] = lut.xyz([65535, 178 * 257, 168 * 257]);
        assert!((x - 0.9642 * 1.331).abs() < 1e-12);
        assert!((y - 1.).abs() < 1e-12);
        assert!((z - 0.8249 * 0.512).abs() < 1e-12);
        let mut wide = profile(true, false);
        wide[20..24].copy_from_slice(b"Lab ");
        assert!(IccLut::from_profile(&wide).is_err());
    }

    #[test]
    fn tetrahedra_and_shared_faces() {
        // A product at the binary vertices interpolates to the minimum of
        // the two coordinates, distinct from a trilinear interpolation.
        let lut = IccLut::from_profile(&profile(true, true)).unwrap();
        for r in [0, 8192, 32768, 49152, 65535] {
            for g in [0, 8192, 32768, 49152, 65535] {
                for b in [0, 8192, 32768, 49152, 65535] {
                    let got = lut.xyz([r, g, b]);
                    let expected = [r.min(g), g.min(b), r.min(b)];
                    for (v, n) in got.into_iter().zip(expected) {
                        assert!((v - f64::from(n) / 32768.).abs() < 1e-12);
                    }
                }
            }
        }
    }

    #[test]
    fn independent_input_and_output_curves() {
        let mut data = profile(true, false);
        // Red input [0,32768]. The first internal green output knot is 0.
        let input = 144 + 52;
        data[input + 2..input + 4].copy_from_slice(&32768u16.to_be_bytes());
        let green = input + 3 * 2 * 2 + 8 * 3 * 2 + 4 * 2;
        data[green + 2..green + 4].fill(0);
        let lut = IccLut::from_profile(&data).unwrap();
        let [r, g, b] = lut.xyz([65535, 21845, 21845]);
        assert!((r - 1.).abs() < 1e-12 && g.abs() < 1e-12 && (b - 21845. / 32768.).abs() < 1e-12);
    }

    #[test]
    fn rejects_invalid_directory_dimensions_and_unsupported_tags() {
        let valid = profile(true, false);
        for (at, value) in [
            (12, b'x'),
            (16, b'x'),
            (20, b'x'),
            (132, b'x'),
            (139, 140),
            (144, b'x'),
            (148, 1),
            (152, 4),
            (153, 4),
            (154, 1),
            (154, 255),
            (155, 1),
            (157, 0),
            (192, 17),
            (193, 1),
            (195, 3),
        ] {
            let mut data = valid.clone();
            data[at] = value;
            assert!(IccLut::from_profile(&data).is_err(), "byte {at}");
        }
        for n in 0..valid.len() {
            let mut data = valid[..n].to_vec();
            if n >= 144 {
                data[..4].copy_from_slice(&(n as u32).to_be_bytes());
                data[140..144].copy_from_slice(&((n - 144) as u32).to_be_bytes());
            }
            assert!(IccLut::from_profile(&data).is_err(), "length {n}");
        }
    }
}
