// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO gain map display options and D65 transforms in linear light.
use super::{Invalid, IsoGainMapMetadata, Result, Unsupported, srgb_curves};
use heif_core::Grid;

/// D65 RGB primaries. All three outputs are linear RGB16, without an
/// sRGB, HLG or PQ encoding step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrPrimaries {
    /// sRGB and BT.709 share these primaries.
    Srgb,
    DisplayP3,
    Bt2020,
}

/// Options for [`crate::decode_iso_hdr_with_options`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IsoHdrOptions {
    /// grid worker budget in 1..=64.
    pub threads: u32,
    /// Nonnegative log2 display white / SDR white. None uses the full
    /// alternate rendition. Excess capacity does not amplify the picture.
    /// At the base headroom neither offset is applied.
    pub display_headroom_stops: Option<f64>,
    /// None retains base primaries. A specified target requires known
    /// NCLX primaries or a supported matrix/TRC ICC profile on the base.
    pub output_primaries: Option<HdrPrimaries>,
}

impl Default for IsoHdrOptions {
    fn default() -> Self {
        Self {
            threads: 1,
            display_headroom_stops: None,
            output_primaries: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Display {
    pub(super) stops: f64,
    pub(super) matrix: Option<Matrix>,
}

impl Display {
    #[cfg(not(heif_av1))]
    pub(super) fn native(stops: f64) -> Self {
        Self {
            stops,
            matrix: None,
        }
    }

    pub(super) fn prepare(
        base: &super::Base<'_>,
        m: &mut IsoGainMapMetadata,
        options: IsoHdrOptions,
    ) -> Result<Self> {
        let full = m.alternate_hdr_headroom;
        let stops = options.display_headroom_stops.unwrap_or(full);
        if !stops.is_finite() || stops < 0. {
            return Err(Invalid("display headroom"));
        }
        // Validate the original curve, including when a display requests
        // a zero weight. Attenuation must not hide invalid gain bounds.
        if full <= 0.
            || full > 7.
            || m.base_hdr_headroom != 0.
            || !m.use_base_colour_space
            || m.gain_map_min.iter().any(|&v| v < -32.)
            || m.gain_map_max.iter().any(|&v| v > 32.)
        {
            return Err(Unsupported(if m.channels == 3 {
                "RGB tone map parameters"
            } else {
                "ISO tone map parameters"
            }));
        }
        let stops = stops.min(full);
        if stops < full {
            // Scale the log2 endpoints once. The gamma interpolation of
            // these endpoints is linear in the display weight.
            let weight = stops / full;
            for value in m.gain_map_min.iter_mut().chain(&mut m.gain_map_max) {
                *value *= weight;
            }
            if stops == 0. {
                m.base_offset = [0.; 3];
                m.alternate_offset = [0.; 3];
            }
        }
        let matrix = match options.output_primaries {
            None => None,
            Some(target) => Matrix::between(
                HdrPrimaries::for_base(base.color, base.icc_profile)?,
                target,
            ),
        };
        Ok(Self { stops, matrix })
    }
}

impl HdrPrimaries {
    /// Identify D65 primaries for explicit HDR output conversion. A supported
    /// ICC profile takes precedence over unspecified NCLX primaries. Any
    /// explicit conflict is rejected. Does not validate the coded payload.
    pub fn from_grid(grid: &Grid<'_>) -> Result<Self> {
        Self::for_base(grid.color, grid.icc_profile)
    }

    pub(super) fn for_base(color: Option<heif_core::Nclx>, icc: Option<&[u8]>) -> Result<Self> {
        // libavif resolves unspecified CICP primaries to BT.709. Use that
        // fallback for AV1 PQ only, never in place of an embedded ICC.
        #[cfg(heif_av1)]
        if icc.is_none() && color.is_some_and(|c| c.primaries == 2 && c.transfer == 16) {
            return Ok(Self::Srgb);
        }
        Self::signals(color, icc)
    }

    /// Resolve the alternate primaries from the tone-mapped rendition.
    /// The data texture's own colour description is never a fallback.
    pub fn from_tmap(item: &heif_core::IsoGainMap<'_, impl Sized>) -> Result<Self> {
        Self::signals(item.alternate_color, item.alternate_icc_profile)
    }

    fn signals(color: Option<heif_core::Nclx>, icc: Option<&[u8]>) -> Result<Self> {
        let nclx = color.map(|c| c.primaries).unwrap_or(2);
        let n = match nclx {
            1 => Some(HdrPrimaries::Srgb),
            9 => Some(HdrPrimaries::Bt2020),
            12 => Some(HdrPrimaries::DisplayP3),
            2 => None,
            _ => return Err(Unsupported("HDR base primaries")),
        };
        if let Some(profile) = icc {
            let p = icc_primaries(profile).ok_or(Unsupported("HDR base ICC colour space"))?;
            if n.is_some_and(|v| v != p) {
                return Err(Invalid("conflicting ICC and NCLX primaries"));
            }
            return Ok(p);
        }
        n.ok_or(Unsupported("unspecified HDR base primaries"))
    }
}

// RGB matrix/TRC display profiles only. Compare D50-adapted PCS colourants
// (column order R, G, B), allowing fixed-point and D50 rounding differences.
// An ICC description string is never sufficient evidence of a colour space.
fn icc_primaries(profile: &[u8]) -> Option<HdrPrimaries> {
    use HdrPrimaries::*;
    if (!srgb_curves(profile) && super::icc::tables(profile, 8).is_err())
        || &profile[12..16] != b"mntr"
        || &profile[20..24] != b"XYZ "
    {
        return None;
    }
    let word = |v: &[u8]| u32::from_be_bytes(v[..4].try_into().unwrap()) as usize;
    let count = word(&profile[128..]);
    let mut xyz = [None; 4];
    for rec in profile[132..].chunks_exact(12).take(count) {
        let slot = match &rec[..4] {
            b"rXYZ" => 0,
            b"gXYZ" => 1,
            b"bXYZ" => 2,
            b"wtpt" => 3,
            b"A2B0" | b"A2B1" | b"A2B2" | b"D2B0" | b"D2B1" | b"D2B2" | b"D2B3" => return None,
            _ => continue,
        };
        let pos = word(&rec[4..]);
        if pos < 132 + 12 * count || pos % 4 != 0 || word(&rec[8..]) != 20 || xyz[slot].is_some() {
            return None;
        }
        let tag = profile.get(pos..)?.get(..20)?;
        if &tag[..8] != b"XYZ \0\0\0\0" {
            return None;
        }
        xyz[slot] = Some(std::array::from_fn::<_, 3, _>(|c| {
            let start = 8 + 4 * c;
            f64::from(i32::from_be_bytes(
                tag[start..start + 4].try_into().unwrap(),
            )) / 65536.
        }));
    }
    let close =
        |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.0006);
    let d50 = [0.9642, 1., 0.8249];
    let pcs_white = close(xyz[3]?, d50);
    // Legacy ICC v2 sRGB display profiles can record the native D65
    // white in wtpt, while their matrix already maps to the D50 PCS.
    // Require the matching PCS illuminant and all three D50 colourants.
    let legacy_srgb = !pcs_white
        && profile[8] == 2
        && close(xyz[3]?, [0.95046, 1., 1.08906])
        && close(
            std::array::from_fn(|i| super::icc::fixed(&profile[68 + 4 * i..])),
            d50,
        )
        && !profile[132..]
            .chunks_exact(12)
            .take(count)
            .any(|rec| &rec[..4] == b"chad");
    if !pcs_white && !legacy_srgb {
        return None;
    }
    let source = [xyz[0]?, xyz[1]?, xyz[2]?];
    // Bradford adaptation from D65 to the ICC PCS white.
    for (id, primary) in [
        (
            Srgb,
            [
                [0.436041, 0.222485, 0.013920],
                [0.385113, 0.716905, 0.097067],
                [0.143046, 0.060610, 0.713913],
            ],
        ),
        (
            DisplayP3,
            [
                [0.515119, 0.241189, -0.001050],
                [0.291978, 0.692244, 0.041879],
                [0.157103, 0.066567, 0.784071],
            ],
        ),
        (
            Bt2020,
            [
                [0.673480, 0.279043, -0.001933],
                [0.165671, 0.675344, 0.029983],
                [0.125049, 0.045613, 0.796851],
            ],
        ),
    ] {
        if (pcs_white || id == Srgb) && source.into_iter().zip(primary).all(|(a, b)| close(a, b)) {
            return Some(id);
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(super) struct Matrix(pub(super) [[f32; 3]; 3], pub(super) [[f64; 3]; 3]);

impl Matrix {
    pub(super) fn between(source: HdrPrimaries, target: HdrPrimaries) -> Option<Self> {
        use HdrPrimaries::*;
        // inverse(target RGB -> XYZ D65) * (source RGB -> XYZ D65).
        let values: [[f64; 3]; 3] = match (source, target) {
            (Srgb, DisplayP3) => [
                [0.8224619687, 0.1775380313, 0.],
                [0.0331941989, 0.9668058011, 0.],
                [0.0170826307, 0.0723974407, 0.9105199286],
            ],
            (Srgb, Bt2020) => [
                [0.6274038959, 0.3292830384, 0.0433130657],
                [0.0690972894, 0.9195403951, 0.0113623156],
                [0.0163914389, 0.0880133079, 0.8955952532],
            ],
            (DisplayP3, Srgb) => [
                [1.2249401763, -0.2249401763, 0.],
                [-0.0420569547, 1.0420569547, 0.],
                [-0.0196375546, -0.0786360456, 1.0982736001],
            ],
            (DisplayP3, Bt2020) => [
                [0.7538330344, 0.1985973691, 0.0475695966],
                [0.045743849, 0.9417772198, 0.0124789312],
                [-0.0012103404, 0.0176017173, 0.9836086231],
            ],
            (Bt2020, Srgb) => [
                [1.6604910021, -0.5876411388, -0.0728498633],
                [-0.1245504745, 1.1328998971, -0.0083494226],
                [-0.0181507634, -0.100578898, 1.1187296614],
            ],
            (Bt2020, DisplayP3) => [
                [1.3435782526, -0.2821796705, -0.0613985821],
                [-0.0652974528, 1.0757879158, -0.0104904631],
                [0.0028217873, -0.0195984945, 1.0167767073],
            ],
            _ => return None,
        };
        Some(Self(values.map(|row| row.map(|v| v as f32)), values))
    }

    #[inline(always)]
    pub(super) fn write(&self, out: &mut [u8], [r, g, b]: [f32; 3]) {
        for (d, [x, y, z]) in out.chunks_exact_mut(2).zip(self.0) {
            let code = (x * r + y * g + z * b + 0.5) as u16;
            d.copy_from_slice(&code.to_le_bytes());
        }
    }
}
