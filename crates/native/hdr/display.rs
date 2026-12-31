// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO gain map display options and white-adapted transforms in linear light.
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
                RgbPrimaries::for_base(base.color, base.icc_profile)?,
                target,
            ),
        };
        Ok(Self { stops, matrix })
    }
}

impl HdrPrimaries {
    /// Identify one of the original D65 output spaces. Use
    /// [RgbPrimaries::from_grid] for DCI-P3 sources.
    pub fn from_grid(grid: &Grid<'_>) -> Result<Self> {
        RgbPrimaries::from_grid(grid)?
            .d65()
            .ok_or(Unsupported("source uses cinema white"))
    }

    /// Like [Self::from_grid], for a tone-mapped rendition.
    pub fn from_tmap(item: &heif_core::IsoGainMap<'_, impl Sized>) -> Result<Self> {
        RgbPrimaries::from_tmap(item)?
            .d65()
            .ok_or(Unsupported("alternate uses cinema white"))
    }
}

/// Named H.273 RGB spaces, including sources that require white adaptation
/// before output to a D65 display. A transfer characteristic is separate
/// from primaries. In particular, DCI-P3 and Display P3 share colourants
/// but have distinct reference whites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbPrimaries(u16);

impl From<HdrPrimaries> for RgbPrimaries {
    fn from(p: HdrPrimaries) -> Self {
        match p {
            HdrPrimaries::Srgb => Self::SRGB,
            HdrPrimaries::DisplayP3 => Self::DISPLAY_P3,
            HdrPrimaries::Bt2020 => Self::BT2020,
        }
    }
}

impl RgbPrimaries {
    pub const SRGB: Self = Self(1);
    pub const BT2020: Self = Self(9);
    /// SMPTE RP 431-2. White xy = (0.314, 0.351).
    pub const DCI_P3: Self = Self(11);
    /// SMPTE EG 432-1. White xy = (0.3127, 0.3290).
    pub const DISPLAY_P3: Self = Self(12);

    /// Resolve an explicit primaries code. Unspecified values and XYZ
    /// (10) have no corresponding RGB matrix here.
    pub const fn from_cicp(code: u16) -> Option<Self> {
        match code {
            1 | 9 | 11 | 12 => Some(Self(code)),
            _ => None,
        }
    }

    pub const fn cicp(self) -> u16 {
        self.0
    }

    /// The corresponding D65 output designation, if the whites agree.
    pub const fn d65(self) -> Option<HdrPrimaries> {
        match self {
            Self::SRGB => Some(HdrPrimaries::Srgb),
            Self::BT2020 => Some(HdrPrimaries::Bt2020),
            Self::DISPLAY_P3 => Some(HdrPrimaries::DisplayP3),
            _ => None,
        }
    }

    /// Convert linear values, including negative and above-white channels.
    /// Applies relative Bradford chromatic adaptation for different whites.
    pub fn convert_linear(self, target: Self, rgb: [f64; 3]) -> [f64; 3] {
        Matrix::between(self, target).map_or(rgb, |m| {
            let [r, g, b] = rgb;
            m.1.map(|[x, y, z]| x * r + y * g + z * b)
        })
    }

    /// Identify RGB primaries for explicit HDR output conversion. A supported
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
            return Ok(Self::SRGB);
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
            1 | 9 | 11 | 12 => Self::from_cicp(nclx),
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
fn icc_primaries(profile: &[u8]) -> Option<RgbPrimaries> {
    use RgbPrimaries as P;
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
    // Bradford adaptation from each native white to ICC D50.
    for (id, primary) in [
        (
            P::SRGB,
            [
                [0.436041, 0.222485, 0.013920],
                [0.385113, 0.716905, 0.097067],
                [0.143046, 0.060610, 0.713913],
            ],
        ),
        (
            P::DCI_P3,
            [
                [0.486161, 0.226684, -0.000802],
                [0.323851, 0.710334, 0.043235],
                [0.154188, 0.062983, 0.782466],
            ],
        ),
        (
            P::DISPLAY_P3,
            [
                [0.515119, 0.241189, -0.001050],
                [0.291978, 0.692244, 0.041879],
                [0.157103, 0.066567, 0.784071],
            ],
        ),
        (
            P::BT2020,
            [
                [0.673480, 0.279043, -0.001933],
                [0.165671, 0.675344, 0.029983],
                [0.125049, 0.045613, 0.796851],
            ],
        ),
    ] {
        if (pcs_white || id == P::SRGB) && source.into_iter().zip(primary).all(|(a, b)| close(a, b))
        {
            return Some(id);
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(super) struct Matrix(pub(super) [[f32; 3]; 3], pub(super) [[f64; 3]; 3]);

impl Matrix {
    pub(super) fn between(
        source: impl Into<RgbPrimaries>,
        target: impl Into<RgbPrimaries>,
    ) -> Option<Self> {
        use RgbPrimaries as P;
        // inverse(target RGB -> XYZ) * Bradford(src white -> dst white)
        // * (source RGB -> XYZ). The adaptation cancels for D65 pairs.
        let values: [[f64; 3]; 3] = match (source.into(), target.into()) {
            (P::SRGB, P::DISPLAY_P3) => [
                [0.8224619687, 0.1775380313, 0.],
                [0.0331941989, 0.9668058011, 0.],
                [0.0170826307, 0.0723974407, 0.9105199286],
            ],
            (P::SRGB, P::BT2020) => [
                [0.6274038959, 0.3292830384, 0.0433130657],
                [0.0690972894, 0.9195403951, 0.0113623156],
                [0.0163914389, 0.0880133079, 0.8955952532],
            ],
            (P::DISPLAY_P3, P::SRGB) => [
                [1.2249401763, -0.2249401763, 0.],
                [-0.0420569547, 1.0420569547, 0.],
                [-0.0196375546, -0.0786360456, 1.0982736001],
            ],
            (P::DISPLAY_P3, P::BT2020) => [
                [0.7538330344, 0.1985973691, 0.0475695966],
                [0.045743849, 0.9417772198, 0.0124789312],
                [-0.0012103404, 0.0176017173, 0.9836086231],
            ],
            (P::BT2020, P::SRGB) => [
                [1.6604910021, -0.5876411388, -0.0728498633],
                [-0.1245504745, 1.1328998971, -0.0083494226],
                [-0.0181507634, -0.100578898, 1.1187296614],
            ],
            (P::BT2020, P::DISPLAY_P3) => [
                [1.3435782526, -0.2821796705, -0.0613985821],
                [-0.0652974528, 1.0757879158, -0.0104904631],
                [0.0028217873, -0.0195984945, 1.0167767073],
            ],
            (P::DCI_P3, P::SRGB) => [
                [1.1575164062, -0.15496237807, -0.00255402813],
                [-0.04150007153, 1.04556792308, -0.00406785155],
                [-0.01805003896, -0.07857827265, 1.09662831161],
            ],
            (P::SRGB, P::DCI_P3) => [
                [0.86857973972, 0.12891913846, 0.00250112182],
                [0.03454041025, 0.96181138636, 0.00364820338],
                [0.01677142904, 0.07103999779, 0.91218857317],
            ],
            (P::DCI_P3, P::BT2020) => [
                [0.711783230689, 0.243660316930, 0.0445564523812],
                [0.0416151636465, 0.949841629659, 0.00854320669452],
                [-0.000844728363506, 0.0191095071760, 0.981735221188],
            ],
            (P::BT2020, P::DCI_P3) => [
                [1.42616650527, -0.36461226875, -0.06155423652],
                [-0.06250624181, 1.06897172237, -0.00646548056],
                [0.00244382265, -0.02112129694, 1.01867747429],
            ],
            (P::DCI_P3, P::DISPLAY_P3) => [
                [0.944645381264, 0.0581774080917, -0.00282278935615],
                [-0.00169968014332, 1.00571728154, -0.00401760139328],
                [0.000334006172611, 0.00150219338428, 0.998163800443],
            ],
            (P::DISPLAY_P3, P::DCI_P3) => [
                [1.05848715720, -0.0612340732668, 0.00274691606896],
                [0.00178743651714, 0.994205838019, 0.00400672546433],
                [-0.000356881625326, -0.00147574663937, 1.00183262826],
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

// H.273 transfer 17 (SMPTE ST 428-1). Reference white is 48 cd/m²
// while a normalized input of one represents 52.37 cd/m².
pub(super) fn st428(code: f64) -> f64 {
    code.powf(2.6) * (52.37 / 48.)
}
