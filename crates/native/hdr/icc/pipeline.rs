// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 lutAToBType and lutBToAType for RGB display profiles.
use super::{Curve, IccIntent, Result, fixed, short, word};
use crate::DecodeError::{Invalid, Limit, Unsupported};

#[derive(Debug)]
struct Curves([Curve<'static>; 3]);

impl Curves {
    fn parse(mut block: &[u8]) -> Result<Self> {
        let invalid = Invalid("ICC embedded curve");
        let mut curves = [const { Curve::Linear }; 3];
        for curve in &mut curves {
            let n = Curve::size(block).ok_or(invalid)?;
            let tag = block.get(..n).ok_or(invalid)?;
            *curve = match Curve::parse(tag).ok_or(invalid)? {
                Curve::Linear => Curve::Linear,
                Curve::Gamma(g) => Curve::Gamma(g),
                Curve::Parametric(k, p) => Curve::Parametric(k, p),
                Curve::Samples(s) => {
                    let mut bytes = Vec::new();
                    bytes.try_reserve_exact(s.len()).map_err(|_| Limit)?;
                    bytes.extend_from_slice(&s);
                    Curve::Samples(bytes.into())
                }
            };
            // Embedded curves are individually aligned, including a gamma
            // curve whose 14-byte payload does not include the padding.
            let padded = n.next_multiple_of(4);
            if block.get(n..padded).ok_or(invalid)?.iter().any(|&x| x != 0) {
                return Err(invalid);
            }
            block = &block[padded..];
        }
        Ok(Self(curves))
    }

    fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.0[i].linear(v[i]))
    }

    // The affine stage may leave the unit interval on either side. In
    // particular D50-adapted red can have negative Z and wide-gamut yellow
    // can have Lab b* > 127. Pass signed components through identity B
    // curves, in both directions. A sampled curve ends at its last knot.
    fn apply_pcs(&self, pcs: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| {
            let curve = &self.0[i];
            if matches!(
                curve,
                Curve::Linear | Curve::Gamma(1.) | Curve::Parametric(0, [1., ..])
            ) {
                return pcs[i];
            }
            if !matches!(curve, Curve::Samples(_)) {
                let y = curve.evaluate(pcs[i].max(0.));
                if y.is_finite() && y <= f64::from(f32::MAX) {
                    return y;
                }
            }
            curve.linear(pcs[i])
        })
    }
}

#[derive(Debug)]
struct Cube {
    dims: [usize; 3],
    wide: bool,
    bytes: Vec<u8>,
}

impl Cube {
    fn parse(block: &[u8]) -> Result<Self> {
        let invalid = Invalid("ICC CLUT");
        if block.len() < 20 || block[3..16] != [0; 13] || block[17..20] != [0; 3] {
            return Err(invalid);
        }
        let dims: [usize; 3] = std::array::from_fn(|i| usize::from(block[i]));
        let precision = usize::from(block[16]);
        if dims.contains(&0) || dims.contains(&1) || !matches!(precision, 1 | 2) {
            return Err(invalid);
        }
        // At most 255^3 entries of 6 bytes each. Check the full source range
        // before allocating. Do not expand to floating point samples.
        let n = dims.iter().product::<usize>() * 3 * precision;
        let payload = block.get(20..20 + n).ok_or(invalid)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(n).map_err(|_| Limit)?;
        bytes.extend_from_slice(payload);
        Ok(Self {
            dims,
            wide: precision == 2,
            bytes,
        })
    }

    fn apply(&self, v: [f64; 3], trilinear: bool) -> [f64; 3] {
        interpolate(self.dims, v, trilinear, |i| {
            if self.wide {
                f64::from(short(&self.bytes[2 * i..])) / 65535.
            } else {
                f64::from(self.bytes[i]) / 255.
            }
        })
    }
}

// The last axis varies fastest. Sort the three fractional coordinates to
// locate the enclosing tetrahedron, including points on the far face.
pub(super) fn interpolate(
    dims: [usize; 3],
    v: [f64; 3],
    trilinear: bool,
    read: impl Fn(usize) -> f64,
) -> [f64; 3] {
    let mut index = 0;
    let mut edges = [(0., 0); 3];
    let [_, ny, nz] = dims;
    for (((edge, x), n), stride) in edges.iter_mut().zip(v).zip(dims).zip([ny * nz, nz, 1]) {
        let p = x.clamp(0., 1.) * (n - 1) as f64;
        let i = (p as usize).min(n - 2);
        index += i * stride;
        *edge = (p - i as f64, stride);
    }
    // Little CMS uses trilinear interpolation for Lab-indexed B2A tables.
    if trilinear {
        let [(x, i), (y, j), (z, k)] = edges;
        return std::array::from_fn(|c| {
            let sample = |a| read(3 * (index + a) + c);
            let line = |p| (1. - z) * sample(p) + z * sample(p + k);
            let plane = |p| (1. - y) * line(p) + y * line(p + j);
            (1. - x) * plane(0) + x * plane(i)
        });
    }
    edges.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let [(x, i), (y, j), (z, k)] = edges;
    std::array::from_fn(|c| {
        let sample = |a| read(3 * (index + a) + c);
        sample(0) * (1. - x) + sample(i) * (x - y) + sample(i + j) * (y - z) + sample(i + j + k) * z
    })
}

#[derive(Debug)]
struct Affine([f64; 12]);

impl Affine {
    fn apply(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let m = &self.0;
        std::array::from_fn(|i| m[3 * i] * x + m[3 * i + 1] * y + m[3 * i + 2] * z + m[i + 9])
    }
}

#[derive(Debug)]
pub(super) struct Pipeline {
    device: Option<(Curves, Cube)>,
    middle: Option<(Curves, Affine)>,
    pcs: Curves,
    lab: bool,
    perceptual_black: bool,
}

// ICC v4 perceptual and saturation LUTs use the perceptual reference
// medium black. The linear working space represents black at zero.
const BLACK: [f64; 3] = [0.00336, 0.0034731, 0.00287];
const WHITE: [f64; 3] = [0.9642, 1., 0.8249];

pub(super) fn decode_reference_black(xyz: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| (xyz[i] - BLACK[i]) * WHITE[i] / (WHITE[i] - BLACK[i]))
}

pub(super) fn encode_reference_black(xyz: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| xyz[i] + BLACK[i] * (1. - xyz[i] / WHITE[i]))
}

impl Pipeline {
    pub(super) fn parse(
        profile: &[u8],
        tag: &[u8],
        signature: &[u8; 4],
        intent: IccIntent,
    ) -> Result<Self> {
        if profile[8] != 4 || &tag[..4] != signature {
            return Err(Unsupported("ICC v4 LUT type"));
        }
        let lab = match &profile[20..24] {
            b"Lab " => true,
            b"XYZ " => false,
            b"RGB " if &profile[12..16] == b"link" => false,
            _ => return Err(Unsupported("ICC v4 LUT PCS")),
        };
        let invalid = Invalid("ICC v4 LUT stages");
        if tag.len() < 32 || tag[4..8] != [0; 4] || tag[8..12] != [3, 3, 0, 0] {
            return Err(invalid);
        }
        // Offsets are relative to the tag, in arbitrary on-disk order.
        let offsets = std::array::from_fn(|i| word(&tag[12 + i * 4..]));
        let [b, matrix, m, clut, a] = offsets;
        if b == 0
            || (matrix == 0) != (m == 0)
            || (clut == 0) != (a == 0)
            || offsets
                .iter()
                .any(|&i| i != 0 && (!(32..tag.len()).contains(&i) || i % 4 != 0))
            || [matrix, clut]
                .into_iter()
                .any(|i| i != 0 && offsets.iter().filter(|&&j| i == j).count() != 1)
        {
            return Err(invalid);
        }
        // Identical sets of curves may share an offset. Give each parser
        // only the bytes up to the next stage to catch partial overlap.
        let block = |i| {
            let end = offsets
                .into_iter()
                .filter(|&j| j > i)
                .min()
                .unwrap_or(tag.len());
            &tag[i..end]
        };
        let pcs = Curves::parse(block(b))?;
        let middle = if m == 0 {
            None
        } else {
            let coeff = block(matrix).get(..48).ok_or(invalid)?;
            let affine = Affine(std::array::from_fn(|i| fixed(&coeff[4 * i..])));
            Some((Curves::parse(block(m))?, affine))
        };
        let device = if a == 0 {
            None
        } else {
            Some((Curves::parse(block(a))?, Cube::parse(block(clut))?))
        };
        Ok(Self {
            device,
            middle,
            pcs,
            lab,
            perceptual_black: intent.reference_black(),
        })
    }

    /// Device RGB to D50 XYZ. mAB applies A, CLUT, M, affine, B in order.
    pub(super) fn to_xyz(&self, rgb: [u16; 3]) -> [f64; 3] {
        let xyz = self.pcs_to_xyz(self.pcs.apply_pcs(self.forward(rgb)));
        if self.perceptual_black {
            decode_reference_black(xyz)
        } else {
            xyz
        }
    }

    pub(super) fn link(&self, rgb: [u16; 3]) -> [f64; 3] {
        self.pcs.apply(self.forward(rgb))
    }

    fn forward(&self, rgb: [u16; 3]) -> [f64; 3] {
        let mut v = rgb.map(|v| f64::from(v) / 65535.);
        if let Some((a, clut)) = &self.device {
            v = clut.apply(a.apply(v), false);
        }
        if let Some((m, matrix)) = &self.middle {
            v = matrix.apply(m.apply(v));
        }
        v
    }

    fn pcs_to_xyz(&self, pcs: [f64; 3]) -> [f64; 3] {
        if !self.lab {
            return pcs.map(|v| v * (65535. / 32768.));
        }
        let [l, a, b] = pcs;
        let inverse = |t: f64| {
            if t > 6. / 29. {
                t * t * t
            } else {
                (116. * t - 16.) * (27. / 24389.)
            }
        };
        let y = (100. * l + 16.) / 116.;
        [
            0.9642 * inverse(y + (255. * a - 128.) / 500.),
            inverse(y),
            0.8249 * inverse(y - (255. * b - 128.) / 200.),
        ]
    }

    /// D50 XYZ to device RGB. mBA supplies its own reverse-direction
    /// operations; never infer these by numerically inverting an A2B table.
    pub(super) fn encode(&self, xyz: [f64; 3]) -> [f64; 3] {
        let xyz = if self.perceptual_black {
            encode_reference_black(xyz)
        } else {
            xyz
        };
        let pcs = if self.lab {
            let f = |t: f64| {
                if t > 216. / 24389. {
                    t.cbrt()
                } else {
                    (24389. / 27. * t + 16.) / 116.
                }
            };
            let [x, y, z] = xyz;
            let fy = f(y);
            [
                (116. * fy - 16.) / 100.,
                (500. * (f(x / 0.9642) - fy) + 128.) / 255.,
                (200. * (fy - f(z / 0.8249)) + 128.) / 255.,
            ]
        } else {
            xyz.map(|v| v * (32768. / 65535.))
        };
        let mut v = if let Some((m, matrix)) = &self.middle {
            m.apply(matrix.apply(self.pcs.apply_pcs(pcs)))
        } else {
            self.pcs.apply(pcs)
        };
        if let Some((a, clut)) = &self.device {
            v = a.apply(clut.apply(v, self.lab));
        }
        v
    }
}
