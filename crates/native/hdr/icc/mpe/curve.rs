// SPDX-License-Identifier: LGPL-3.0-or-later
//! ICC.1 segmented curves use (left, right] intervals. The first sample of
//! a sampled segment is the previous segment's value at the shared knot.
use super::super::short;
use super::{Invalid, Limit, Result, Unsupported, float, word};

#[derive(Debug)]
pub(super) struct Curve {
    knots: Vec<f64>,
    parts: Vec<Part>,
}

#[derive(Debug)]
enum Part {
    Power([f64; 4]),
    Log([f64; 5]),
    Exp([f64; 5]),
    Samples {
        low: f64,
        high: f64,
        values: Vec<f32>,
        peak: f64,
    },
}

impl Part {
    fn apply(&self, x: f64) -> f64 {
        match self {
            Self::Power([gamma, a, b, c]) => {
                let t = a * x + b;
                if *gamma == 1. {
                    t + c
                } else {
                    t.max(0.).powf(*gamma) + c
                }
            }
            Self::Log([gamma, a, b, c, d]) => {
                // The logarithm's domain is checked over the whole segment.
                let t = if *gamma == 1. { x } else { x.powf(*gamma) };
                a * (b * t + c).log10() + d
            }
            Self::Exp([a, b, c, d, e]) => a * b.powf(c * x + d) + e,
            Self::Samples {
                low, high, values, ..
            } => {
                let n = values.len() - 1;
                let pos = ((x - low) / (high - low)).clamp(0., 1.) * n as f64;
                let i = (pos as usize).min(n - 1);
                let first = f64::from(values[i]);
                first + (pos - i as f64) * (f64::from(values[i + 1]) - first)
            }
        }
    }
}

impl Curve {
    pub(super) fn parse(tag: &[u8]) -> Result<Self> {
        let bad = Invalid("ICC segmented curve");
        if tag.len() < 12 || &tag[..8] != b"curf\0\0\0\0" || tag[10..12] != [0; 2] {
            return Err(bad);
        }
        let n = usize::from(short(&tag[8..]));
        if n == 0 || n > 4096 {
            return Err(bad);
        }
        let start = 12 + 4 * (n - 1);
        let mut knots = Vec::with_capacity(n - 1);
        for k in tag.get(12..start).ok_or(bad)?.chunks_exact(4) {
            let x = f64::from(float(k)?);
            if knots.last().is_some_and(|&y| x <= y) {
                return Err(bad);
            }
            knots.push(x);
        }
        let mut parts: Vec<Part> = Vec::with_capacity(n);
        let mut data = &tag[start..];
        for i in 0..n {
            if data.len() < 12 || data[4..8] != [0; 4] {
                return Err(bad);
            }
            match &data[..4] {
                b"parf" => {
                    if data[10..12] != [0; 2] {
                        return Err(bad);
                    }
                    let kind = short(&data[8..]);
                    let size = match kind {
                        0 => 28,
                        1 | 2 => 32,
                        _ => return Err(Unsupported("ICC curve formula")),
                    };
                    let mut p = [0.; 5];
                    for (value, field) in p
                        .iter_mut()
                        .zip(data.get(12..size).ok_or(bad)?.chunks_exact(4))
                    {
                        *value = f64::from(float(field)?);
                    }
                    let [a, b, c, d, _] = p;
                    parts.push(match kind {
                        0 if a > 0. => Part::Power([a, b, c, d]),
                        1 if a > 0. => Part::Log(p),
                        2 if b > 0. => Part::Exp(p),
                        _ => return Err(bad),
                    });
                    data = &data[size..];
                }
                b"samf" if i > 0 && i + 1 < n => {
                    let samples = word(&data[8..]);
                    if samples == 0 || samples > (data.len() - 12) / 4 {
                        return Err(bad);
                    }
                    let (low, high) = (knots[i - 1], knots[i]);
                    let first = parts[i - 1].apply(low) as f32;
                    if !first.is_finite() {
                        return Err(bad);
                    }
                    let mut peak = first.abs();
                    let mut values = Vec::new();
                    values.try_reserve_exact(samples + 1).map_err(|_| Limit)?;
                    values.push(first);
                    for f in data[12..12 + samples * 4].chunks_exact(4) {
                        let sample = float(f)?;
                        peak = peak.max(sample.abs());
                        values.push(sample);
                    }
                    parts.push(Part::Samples {
                        low,
                        high,
                        values,
                        peak: f64::from(peak),
                    });
                    data = &data[12 + samples * 4..];
                }
                b"samf" => return Err(bad),
                _ => return Err(Unsupported("ICC curve segment type")),
            }
        }
        if !data.is_empty() {
            return Err(bad);
        }
        Ok(Self { knots, parts })
    }
    pub(super) fn apply(&self, x: f64) -> f64 {
        self.parts[self.knots.partition_point(|&v| v < x)].apply(x)
    }
    pub(super) fn bound(&self, input: f64) -> f64 {
        // Bound each formula at its segment endpoints. Log accepts a
        // fractional input exponent only in the nonnegative domain, so
        // its argument is monotonic too. Reject undefined limits.
        let mut lo = -input;
        let mut bound = 0f64;
        for (i, part) in self.parts.iter().enumerate() {
            if lo > input {
                break;
            }
            let hi = self.knots.get(i).copied().unwrap_or(input).min(input);
            if hi >= lo {
                let max = match part {
                    Part::Log([gamma, ..]) if *gamma != 1. && lo < 0. => return f64::INFINITY,
                    Part::Power(_) | Part::Exp(_) | Part::Log(_) => {
                        let (a, b) = (part.apply(lo), part.apply(hi));
                        if !a.is_finite() || !b.is_finite() {
                            return f64::INFINITY;
                        }
                        a.abs().max(b.abs())
                    }
                    Part::Samples { peak, .. } => *peak,
                };
                bound = bound.max(max);
            }
            lo = hi.max(-input);
        }
        bound
    }
}
