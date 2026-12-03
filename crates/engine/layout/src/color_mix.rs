//! CSS `color-mix()` algorithm — CSS Color L5 §10.2.
//!
//! Pure computation module: takes two sRGB colors and a mixing specification,
//! returns the mixed color in sRGB. P4 wires this to CSS `color-mix()` parsing.
//!
//! Entry point: [`mix_colors`].
//!
//! # Supported interpolation spaces
//!
//! All spaces from the CSS Color Level 4/5 spec that are commonly used in
//! `color-mix()`:
//! - `srgb` — sRGB gamma-encoded
//! - `srgb-linear` — linearized sRGB (no gamma)
//! - `hsl` — Hue/Saturation/Lightness (polar)
//! - `hwb` — Hue/Whiteness/Blackness (polar)
//! - `lab` — CIE L*a*b* (D50)
//! - `lch` — CIE L*C*h° (D50, polar)
//! - `oklab` — Oklab perceptual space
//! - `oklch` — Oklch perceptual polar space
//! - `xyz-d65` — CIE XYZ (D65 white point)
//! - `xyz-d50` — CIE XYZ (D50 white point)
//! - `display-p3`, `display-p3-linear`, `a98-rgb`, `prophoto-rgb`, `rec2020` —
//!   predefined RGB spaces (gamma-encoded, except `display-p3-linear`)
//!
//! # P4 handoff
//!
//! Parse `color-mix(in <space>, <color1> [<pct>]?, <color2> [<pct>]?)` in
//! `apply_declaration()` (style.rs) and call [`mix_colors`]. Example:
//! ```ignore
//! // color-mix(in oklch, red 40%, blue)
//! let c1 = parse_color("red")?.to_f32();
//! let c2 = parse_color("blue")?.to_f32();
//! let result = mix_colors(MixColorSpace::Oklch, c1, 0.4, c2, 0.6);
//! ```
//!
//! See `docs/state/STATUS-P4.md` "Needs wiring" for the full wiring checklist.

/// CSS Color L5 §10.2 — interpolation color space for `color-mix()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixColorSpace {
    /// `srgb` — gamma-encoded sRGB (default per CSS Color L5).
    Srgb,
    /// `srgb-linear` — linearized sRGB, no gamma encoding.
    SrgbLinear,
    /// `hsl` — Hue/Saturation/Lightness. Hue is a polar axis.
    Hsl,
    /// `hwb` — Hue/Whiteness/Blackness. Hue is a polar axis.
    Hwb,
    /// `lab` — CIE L*a*b* (D50 white point).
    Lab,
    /// `lch` — CIE L*C*h° (D50 white point). Hue is a polar axis.
    Lch,
    /// `oklab` — Oklab perceptual uniform space.
    Oklab,
    /// `oklch` — Oklch perceptual polar space. Hue is a polar axis.
    Oklch,
    /// `xyz-d65` — CIE XYZ with D65 white point.
    XyzD65,
    /// `xyz-d50` — CIE XYZ with D50 white point (same as `xyz` in CSS Color L4).
    XyzD50,
    /// `display-p3` — Display P3 primaries with the sRGB transfer function.
    DisplayP3,
    /// `display-p3-linear` — Display P3 primaries, linear light.
    DisplayP3Linear,
    /// `a98-rgb` — Adobe RGB (1998), gamma 563/256.
    A98Rgb,
    /// `prophoto-rgb` — ProPhoto RGB (D50 primaries), gamma 1.8.
    ProphotoRgb,
    /// `rec2020` — ITU-R BT.2020 primaries and transfer function.
    Rec2020,
}

impl MixColorSpace {
    /// Parse a CSS `color-mix()` interpolation space identifier (case-insensitive).
    pub fn from_css(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "srgb" => Some(Self::Srgb),
            "srgb-linear" => Some(Self::SrgbLinear),
            "hsl" => Some(Self::Hsl),
            "hwb" => Some(Self::Hwb),
            "lab" => Some(Self::Lab),
            "lch" => Some(Self::Lch),
            "oklab" => Some(Self::Oklab),
            "oklch" => Some(Self::Oklch),
            "xyz" | "xyz-d65" => Some(Self::XyzD65),
            "xyz-d50" => Some(Self::XyzD50),
            "display-p3" => Some(Self::DisplayP3),
            "display-p3-linear" => Some(Self::DisplayP3Linear),
            "a98-rgb" => Some(Self::A98Rgb),
            "prophoto-rgb" => Some(Self::ProphotoRgb),
            "rec2020" => Some(Self::Rec2020),
            _ => None,
        }
    }

    /// Returns `true` if this space has a hue (polar) axis.
    pub fn is_polar(self) -> bool {
        matches!(self, Self::Hsl | Self::Hwb | Self::Lch | Self::Oklch)
    }
}

/// CSS Color L4 §12.4 — `<hue-interpolation-method>`: how the hue angle is
/// interpolated across the shortest/longest arc of the colour wheel for polar
/// spaces (`hsl`/`hwb`/`lch`/`oklch`). Non-polar spaces ignore this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HueInterpolationMethod {
    /// `shorter hue` — interpolate over the arc ≤ 180° (CSS default).
    #[default]
    Shorter,
    /// `longer hue` — interpolate over the arc ≥ 180° (the long way round).
    Longer,
    /// `increasing hue` — force the hue to increase (wrap past 360° if needed).
    Increasing,
    /// `decreasing hue` — force the hue to decrease (wrap below 0° if needed).
    Decreasing,
}

impl HueInterpolationMethod {
    /// Parse a CSS `<hue-interpolation-method>` keyword (case-insensitive).
    /// Recognises the four method keywords; the trailing `hue` token is handled
    /// by the caller. Returns `None` for anything else.
    pub fn from_css(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "shorter" => Some(Self::Shorter),
            "longer" => Some(Self::Longer),
            "increasing" => Some(Self::Increasing),
            "decreasing" => Some(Self::Decreasing),
            _ => None,
        }
    }
}

/// CSS Color L5 §10.2 — mix two sRGB colors in the given interpolation space.
///
/// Both `c1` and `c2` are sRGB [r, g, b, a] with each component in `[0.0, 1.0]`.
/// `w1` and `w2` are the percentage weights for `c1` and `c2` respectively,
/// each in `[0.0, 1.0]`. They should sum to 1.0 after normalization, but the
/// function normalizes them if they don't.
///
/// Returns the mixed color in sRGB `[r, g, b, a]`.
///
/// Hue (for polar spaces) is interpolated over the shorter arc — the CSS
/// default. Callers that need `longer`/`increasing`/`decreasing` hue must use
/// [`mix_colors_hue`].
///
/// # CSS spec reference
/// CSS Color Level 5 §10.2 "Mixing Colors: the color-mix() Function"
pub fn mix_colors(
    space: MixColorSpace,
    c1: [f32; 4],
    w1: f32,
    c2: [f32; 4],
    w2: f32,
) -> [f32; 4] {
    mix_colors_hue(space, c1, w1, c2, w2, HueInterpolationMethod::Shorter)
}

/// CSS Color L5 §10.2 + §12.4 — like [`mix_colors`], but with an explicit
/// `<hue-interpolation-method>` for polar spaces. Non-polar spaces ignore `hue`.
///
/// Used by the gradient `<color-interpolation-method>` polyfill so
/// `linear-gradient(in oklch longer hue, red, blue)` sweeps the long arc.
pub fn mix_colors_hue(
    space: MixColorSpace,
    c1: [f32; 4],
    w1: f32,
    c2: [f32; 4],
    w2: f32,
    hue: HueInterpolationMethod,
) -> [f32; 4] {
    // Normalize weights. If both are 0, return transparent.
    let total = w1 + w2;
    if total <= f32::EPSILON {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let p1 = w1 / total;
    let p2 = w2 / total;

    // Alpha is always interpolated in sRGB regardless of space (CSS Color L5 §10.2).
    let a1 = c1[3];
    let a2 = c2[3];
    let alpha = p1 * a1 + p2 * a2;

    // Premultiply alpha before converting to interpolation space.
    let pre1 = premultiply(c1);
    let pre2 = premultiply(c2);

    // Convert to interpolation space, mix, convert back.
    let mixed = match space {
        MixColorSpace::Srgb => lerp4(pre1, pre2, p2),

        MixColorSpace::SrgbLinear => {
            let lin1 = srgb_to_linear_arr(pre1);
            let lin2 = srgb_to_linear_arr(pre2);
            let mixed = lerp4(lin1, lin2, p2);
            linear_to_srgb_arr(mixed)
        }

        MixColorSpace::Hsl => {
            let h1 = srgb_to_hsl(pre1);
            let h2 = srgb_to_hsl(pre2);
            // HSL stores the hue at component 0.
            let mixed = mix_polar(h1, h2, p2, 0, hue);
            hsl_to_srgb(mixed)
        }

        MixColorSpace::Hwb => {
            let h1 = srgb_to_hwb(pre1);
            let h2 = srgb_to_hwb(pre2);
            // HWB stores the hue at component 0.
            let mixed = mix_polar(h1, h2, p2, 0, hue);
            hwb_to_srgb(mixed)
        }

        MixColorSpace::Lab => {
            let l1 = srgb_to_lab(pre1);
            let l2 = srgb_to_lab(pre2);
            let mixed = lerp4(l1, l2, p2);
            lab_to_srgb(mixed)
        }

        MixColorSpace::Lch => {
            let l1 = srgb_to_lch(pre1);
            let l2 = srgb_to_lch(pre2);
            // LCH stores the hue at component 2 ([L, C, h, a]).
            let mixed = mix_polar(l1, l2, p2, 2, hue);
            lch_to_srgb(mixed)
        }

        MixColorSpace::Oklab => {
            let l1 = srgb_to_oklab(pre1);
            let l2 = srgb_to_oklab(pre2);
            let mixed = lerp4(l1, l2, p2);
            oklab_to_srgb(mixed)
        }

        MixColorSpace::Oklch => {
            let l1 = srgb_to_oklch(pre1);
            let l2 = srgb_to_oklch(pre2);
            // Oklch stores the hue at component 2 ([L, C, h, a]).
            let mixed = mix_polar(l1, l2, p2, 2, hue);
            oklch_to_srgb(mixed)
        }

        MixColorSpace::XyzD65 => {
            let x1 = srgb_to_xyz_d65(pre1);
            let x2 = srgb_to_xyz_d65(pre2);
            let mixed = lerp4(x1, x2, p2);
            xyz_d65_to_srgb(mixed)
        }

        MixColorSpace::XyzD50 => {
            let x1 = srgb_to_xyz_d50(pre1);
            let x2 = srgb_to_xyz_d50(pre2);
            let mixed = lerp4(x1, x2, p2);
            xyz_d50_to_srgb(mixed)
        }

        MixColorSpace::DisplayP3
        | MixColorSpace::DisplayP3Linear
        | MixColorSpace::A98Rgb
        | MixColorSpace::ProphotoRgb
        | MixColorSpace::Rec2020 => {
            let rgb1 = srgb_to_predefined(space, pre1);
            let rgb2 = srgb_to_predefined(space, pre2);
            let mixed = lerp4(rgb1, rgb2, p2);
            predefined_to_srgb(space, mixed)
        }
    };

    // Un-premultiply alpha and set the interpolated alpha.
    let result = unpremultiply(mixed, alpha);
    clamp_srgb(result)
}

// ─── Hue interpolation (shortest path per CSS Color L5 §12.4) ────────────────

/// For polar spaces: interpolate a 4-component color where `hue_idx` selects
/// which component holds the hue (in degrees). The hue arc follows `method`
/// (CSS Color L4 §12.4); all other components — including alpha — are
/// interpolated linearly.
///
/// `hue_idx` differs by space: HSL/HWB store the hue at component 0
/// (`[h, …]`), whereas LCH/Oklch store it at component 2 (`[L, C, h, a]`).
/// Passing the wrong index makes the hue interpolate linearly while a
/// non-hue component is wrapped on the circle — see BUG-154.
fn mix_polar(
    from: [f32; 4],
    to: [f32; 4],
    t: f32,
    hue_idx: usize,
    method: HueInterpolationMethod,
) -> [f32; 4] {
    let mut out = lerp4(from, to, t);

    // Fix up the two hue endpoints per §12.4, then interpolate linearly between
    // them. The result may leave [0, 360); the `*_to_srgb` conversions treat the
    // hue as an angle (sin/cos), so an out-of-range hue is handled correctly.
    let (h1, h2) = adjust_hue_endpoints(from[hue_idx], to[hue_idx], method);
    out[hue_idx] = h1 + t * (h2 - h1);

    out
}

/// CSS Color L4 §12.4 — fix up two hue angles so a plain linear interpolation
/// between the returned pair traverses the arc selected by `method`. Both inputs
/// are first reduced to `[0, 360)`; the outputs may exceed that range.
fn adjust_hue_endpoints(
    from: f32,
    to: f32,
    method: HueInterpolationMethod,
) -> (f32, f32) {
    let mut h1 = from.rem_euclid(360.0);
    let mut h2 = to.rem_euclid(360.0);
    let diff = h2 - h1;
    match method {
        HueInterpolationMethod::Shorter => {
            if diff > 180.0 {
                h1 += 360.0;
            } else if diff < -180.0 {
                h2 += 360.0;
            }
        }
        HueInterpolationMethod::Longer => {
            if (0.0..180.0).contains(&diff) {
                h1 += 360.0;
            } else if diff > -180.0 && diff <= 0.0 {
                h2 += 360.0;
            }
        }
        HueInterpolationMethod::Increasing => {
            if diff < 0.0 {
                h2 += 360.0;
            }
        }
        HueInterpolationMethod::Decreasing => {
            if diff > 0.0 {
                h1 += 360.0;
            }
        }
    }
    (h1, h2)
}

// ─── Alpha pre/un-multiplication ─────────────────────────────────────────────

fn premultiply(c: [f32; 4]) -> [f32; 4] {
    let a = c[3];
    [c[0] * a, c[1] * a, c[2] * a, a]
}

fn unpremultiply(c: [f32; 4], alpha: f32) -> [f32; 4] {
    if alpha < f32::EPSILON {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [c[0] / alpha, c[1] / alpha, c[2] / alpha, alpha]
}

// ─── Basic helpers ────────────────────────────────────────────────────────────

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
        lerp(a[3], b[3], t),
    ]
}

fn clamp_srgb(c: [f32; 4]) -> [f32; 4] {
    [
        c[0].clamp(0.0, 1.0),
        c[1].clamp(0.0, 1.0),
        c[2].clamp(0.0, 1.0),
        c[3].clamp(0.0, 1.0),
    ]
}

// ─── sRGB ↔ linear sRGB ──────────────────────────────────────────────────────

/// CSS Color L4 §10.1 — sRGB transfer function (gamma decode).
fn gamma_decode(v: f32) -> f32 {
    if v.abs() <= 0.04045 {
        v / 12.92
    } else {
        ((v.abs() + 0.055) / 1.055).powf(2.4).copysign(v)
    }
}

/// CSS Color L4 §10.1 — sRGB inverse transfer function (gamma encode).
fn gamma_encode(v: f32) -> f32 {
    if v.abs() <= 0.003_130_8 {
        12.92 * v
    } else {
        (1.055 * v.abs().powf(1.0 / 2.4) - 0.055).copysign(v)
    }
}

fn srgb_to_linear_arr(c: [f32; 4]) -> [f32; 4] {
    [gamma_decode(c[0]), gamma_decode(c[1]), gamma_decode(c[2]), c[3]]
}

fn linear_to_srgb_arr(c: [f32; 4]) -> [f32; 4] {
    [gamma_encode(c[0]), gamma_encode(c[1]), gamma_encode(c[2]), c[3]]
}

// ─── sRGB ↔ HSL (CSS Color L4 §3.3) ─────────────────────────────────────────

/// Returns [hue_deg, saturation (0..1), lightness (0..1), alpha].
fn srgb_to_hsl(c: [f32; 4]) -> [f32; 4] {
    let r = c[0];
    let g = c[1];
    let b = c[2];
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let l = (max + min) / 2.0;

    let s = if delta < f32::EPSILON {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs())
    };

    let h = if delta < f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };

    [h, s, l, c[3]]
}

/// Returns sRGB from [hue_deg, saturation, lightness, alpha].
fn hsl_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let h = c[0].rem_euclid(360.0);
    let s = c[1].clamp(0.0, 1.0);
    let l = c[2].clamp(0.0, 1.0);

    let chroma = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h1 = h / 60.0;
    let x = chroma * (1.0 - (h1.rem_euclid(2.0) - 1.0).abs());

    let (r1, g1, b1) = match h1 as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };

    let m = l - chroma / 2.0;
    [r1 + m, g1 + m, b1 + m, c[3]]
}

// ─── sRGB ↔ HWB (CSS Color L4 §3.4) ─────────────────────────────────────────

/// Returns [hue_deg, whiteness (0..1), blackness (0..1), alpha].
fn srgb_to_hwb(c: [f32; 4]) -> [f32; 4] {
    let hsl = srgb_to_hsl(c);
    let w = c[0].min(c[1]).min(c[2]);
    let bk = 1.0 - c[0].max(c[1]).max(c[2]);
    [hsl[0], w, bk, c[3]]
}

/// Returns sRGB from [hue_deg, whiteness, blackness, alpha].
fn hwb_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let h = c[0];
    let mut w = c[1];
    let mut bk = c[2];
    // Normalize whiteness + blackness if they exceed 1.
    let sum = w + bk;
    if sum > 1.0 {
        w /= sum;
        bk /= sum;
    }
    let t = w + bk;
    // Convert via HSL with saturation=1, lightness derived from w+bk.
    let (r, g, b, _) = {
        let v = hsl_to_srgb([h, 1.0, 0.5, 1.0]);
        (v[0], v[1], v[2], v[3])
    };
    [
        r * (1.0 - t) + w,
        g * (1.0 - t) + w,
        b * (1.0 - t) + w,
        c[3],
    ]
}

// ─── sRGB ↔ CIE XYZ D65 ──────────────────────────────────────────────────────

/// CSS Color L4 §10.9 — sRGB linear to XYZ-D65.
/// Matrix from IEC 61966-2-1:2003.
fn linear_srgb_to_xyz_d65(lr: f32, lg: f32, lb: f32) -> (f32, f32, f32) {
    let x = 0.412_391 * lr + 0.357_584 * lg + 0.180_481 * lb;
    let y = 0.212_639 * lr + 0.715_169 * lg + 0.072_192 * lb;
    let z = 0.019_331 * lr + 0.119_195 * lg + 0.950_532 * lb;
    (x, y, z)
}

/// CSS Color L4 §10.9 — XYZ-D65 to linear sRGB.
fn xyz_d65_to_linear_srgb(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let r =  3.240_97 * x - 1.537_383 * y - 0.498_611 * z;
    let g = -0.969_244 * x + 1.875_968 * y + 0.041_555 * z;
    let b =  0.055_630 * x - 0.203_977 * y + 1.056_972 * z;
    (r, g, b)
}

fn srgb_to_xyz_d65(c: [f32; 4]) -> [f32; 4] {
    let (lr, lg, lb) = (gamma_decode(c[0]), gamma_decode(c[1]), gamma_decode(c[2]));
    let (x, y, z) = linear_srgb_to_xyz_d65(lr, lg, lb);
    [x, y, z, c[3]]
}

fn xyz_d65_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let (r, g, b) = xyz_d65_to_linear_srgb(c[0], c[1], c[2]);
    [gamma_encode(r), gamma_encode(g), gamma_encode(b), c[3]]
}

// ─── sRGB ↔ CIE XYZ D50 ──────────────────────────────────────────────────────

/// Bradford chromatic adaptation D65 → D50.
fn xyz_d65_to_d50(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let xd =  1.047_811 * x + 0.022_887 * y - 0.050_127 * z;
    let yd =  0.029_542 * x + 0.990_484 * y - 0.017_049 * z;
    let zd = -0.009_234 * x + 0.015_044 * y + 0.752_132 * z;
    (xd, yd, zd)
}

/// Bradford chromatic adaptation D50 → D65.
fn xyz_d50_to_d65(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let xd =  0.955_473 * x - 0.023_099 * y + 0.063_166 * z;
    let yd = -0.028_370 * x + 1.009_996 * y + 0.021_041 * z;
    let zd =  0.012_314 * x - 0.020_508 * y + 1.330_07 * z;
    (xd, yd, zd)
}

fn srgb_to_xyz_d50(c: [f32; 4]) -> [f32; 4] {
    let (lr, lg, lb) = (gamma_decode(c[0]), gamma_decode(c[1]), gamma_decode(c[2]));
    let (x65, y65, z65) = linear_srgb_to_xyz_d65(lr, lg, lb);
    let (x, y, z) = xyz_d65_to_d50(x65, y65, z65);
    [x, y, z, c[3]]
}

fn xyz_d50_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let (x65, y65, z65) = xyz_d50_to_d65(c[0], c[1], c[2]);
    let (r, g, b) = xyz_d65_to_linear_srgb(x65, y65, z65);
    [gamma_encode(r), gamma_encode(g), gamma_encode(b), c[3]]
}

// ─── sRGB ↔ predefined RGB spaces (CSS Color L4 §10) ─────────────────────────

type Mat3 = [[f64; 3]; 3];

fn mat3_mul(m: &Mat3, v: (f32, f32, f32)) -> (f32, f32, f32) {
    let (x, y, z) = (f64::from(v.0), f64::from(v.1), f64::from(v.2));
    (
        (m[0][0] * x + m[0][1] * y + m[0][2] * z) as f32,
        (m[1][0] * x + m[1][1] * y + m[1][2] * z) as f32,
        (m[2][0] * x + m[2][1] * y + m[2][2] * z) as f32,
    )
}

// Matrices from CSS Color L4 §10 sample code (full f64 precision).
const P3_LIN_TO_XYZ: Mat3 = [
    [0.486_570_948_648_216_2, 0.265_667_693_169_093_06, 0.198_217_285_234_362_5],
    [0.228_974_564_069_748_8, 0.691_738_521_836_570_8, 0.079_286_914_093_745],
    [0.0, 0.045_113_381_858_902_64, 1.043_944_368_900_976],
];
const XYZ_TO_P3_LIN: Mat3 = [
    [2.493_496_911_941_425, -0.931_383_617_919_123_9, -0.402_710_784_450_716_84],
    [-0.829_488_969_561_574_7, 1.762_664_060_318_346_3, 0.023_624_685_841_943_577],
    [0.035_845_830_243_784_47, -0.076_172_389_268_041_82, 0.956_884_524_007_687_2],
];
const A98_LIN_TO_XYZ: Mat3 = [
    [0.576_669_042_910_130_5, 0.185_558_237_906_546_3, 0.188_228_646_234_994_7],
    [0.297_344_975_250_536_05, 0.627_363_566_255_466_1, 0.075_291_458_493_997_8],
    [0.027_031_361_386_412_34, 0.070_688_852_535_827_23, 0.991_337_536_837_638_8],
];
const XYZ_TO_A98_LIN: Mat3 = [
    [2.041_587_903_810_746_5, -0.565_006_974_278_878_6, -0.344_731_350_778_329_56],
    [-0.969_243_636_280_879_5, 1.875_967_501_507_72, 0.041_555_057_407_175_57],
    [0.013_444_280_632_031_142, -0.118_362_392_231_010_14, 1.015_174_994_391_205_4],
];
const REC2020_LIN_TO_XYZ: Mat3 = [
    [0.636_958_048_301_291_4, 0.144_616_903_586_208_32, 0.168_880_975_164_172_1],
    [0.262_700_212_011_267_1, 0.677_998_071_518_870_8, 0.059_301_716_469_869_86],
    [0.0, 0.028_072_693_049_087_428, 1.060_985_057_710_790_9],
];
const XYZ_TO_REC2020_LIN: Mat3 = [
    [1.716_651_187_971_267_4, -0.355_670_783_776_392_33, -0.253_366_281_373_652_74],
    [-0.666_684_351_832_489_2, 1.616_481_236_634_939_3, 0.015_768_545_813_911_13],
    [0.017_639_857_445_310_783, -0.042_770_613_257_808_524, 0.942_103_121_235_473_8],
];
/// ProPhoto's matrices are relative to a D50 white point.
const PROPHOTO_LIN_TO_XYZ_D50: Mat3 = [
    [0.797_760_489_672_302_7, 0.135_185_837_175_740_31, 0.031_349_349_581_524_8],
    [0.288_071_128_229_293_4, 0.711_843_217_810_101_4, 0.000_085_653_960_605_259_02],
    [0.0, 0.0, 0.825_104_602_510_460_1],
];
const XYZ_D50_TO_PROPHOTO_LIN: Mat3 = [
    [1.345_798_973_102_828_1, -0.255_580_100_079_975_34, -0.051_106_285_067_533_01],
    [-0.544_622_493_902_834_7, 1.508_232_741_313_278_1, 0.020_536_032_391_479_73],
    [0.0, 0.0, 1.211_967_545_638_945_4],
];

fn a98_decode(v: f32) -> f32 {
    v.abs().powf(563.0 / 256.0).copysign(v)
}
fn a98_encode(v: f32) -> f32 {
    v.abs().powf(256.0 / 563.0).copysign(v)
}
fn prophoto_decode(v: f32) -> f32 {
    if v.abs() <= 16.0 / 512.0 { v / 16.0 } else { v.abs().powf(1.8).copysign(v) }
}
fn prophoto_encode(v: f32) -> f32 {
    if v.abs() <= 1.0 / 512.0 { 16.0 * v } else { v.abs().powf(1.0 / 1.8).copysign(v) }
}
const REC2020_ALPHA: f32 = 1.099_296_8;
const REC2020_BETA: f32 = 0.018_053_97;
fn rec2020_decode(v: f32) -> f32 {
    if v.abs() < REC2020_BETA * 4.5 {
        v / 4.5
    } else {
        ((v.abs() + REC2020_ALPHA - 1.0) / REC2020_ALPHA).powf(1.0 / 0.45).copysign(v)
    }
}
fn rec2020_encode(v: f32) -> f32 {
    if v.abs() < REC2020_BETA {
        4.5 * v
    } else {
        (REC2020_ALPHA * v.abs().powf(0.45) - (REC2020_ALPHA - 1.0)).copysign(v)
    }
}

/// sRGB (gamma, premultiplied or not) → channels of a predefined RGB `space`
/// (gamma-encoded for all but `display-p3-linear`). Out-of-range values are kept
/// so the round trip stays lossless for in-gamut colours.
fn srgb_to_predefined(space: MixColorSpace, c: [f32; 4]) -> [f32; 4] {
    let (x, y, z) = linear_srgb_to_xyz_d65(gamma_decode(c[0]), gamma_decode(c[1]), gamma_decode(c[2]));
    let (lin, enc): (_, fn(f32) -> f32) = match space {
        MixColorSpace::DisplayP3 => (mat3_mul(&XYZ_TO_P3_LIN, (x, y, z)), gamma_encode),
        MixColorSpace::DisplayP3Linear => (mat3_mul(&XYZ_TO_P3_LIN, (x, y, z)), |v| v),
        MixColorSpace::A98Rgb => (mat3_mul(&XYZ_TO_A98_LIN, (x, y, z)), a98_encode),
        MixColorSpace::Rec2020 => (mat3_mul(&XYZ_TO_REC2020_LIN, (x, y, z)), rec2020_encode),
        MixColorSpace::ProphotoRgb => {
            let (xd, yd, zd) = xyz_d65_to_d50(x, y, z);
            (mat3_mul(&XYZ_D50_TO_PROPHOTO_LIN, (xd, yd, zd)), prophoto_encode)
        }
        _ => unreachable!("not a predefined RGB space"),
    };
    [enc(lin.0), enc(lin.1), enc(lin.2), c[3]]
}

/// Inverse of [`srgb_to_predefined`]: predefined-space channels → sRGB (gamma).
fn predefined_to_srgb(space: MixColorSpace, c: [f32; 4]) -> [f32; 4] {
    let (dec, m): (fn(f32) -> f32, &Mat3) = match space {
        MixColorSpace::DisplayP3 => (gamma_decode, &P3_LIN_TO_XYZ),
        MixColorSpace::DisplayP3Linear => (|v| v, &P3_LIN_TO_XYZ),
        MixColorSpace::A98Rgb => (a98_decode, &A98_LIN_TO_XYZ),
        MixColorSpace::Rec2020 => (rec2020_decode, &REC2020_LIN_TO_XYZ),
        MixColorSpace::ProphotoRgb => (prophoto_decode, &PROPHOTO_LIN_TO_XYZ_D50),
        _ => unreachable!("not a predefined RGB space"),
    };
    let (x, y, z) = mat3_mul(m, (dec(c[0]), dec(c[1]), dec(c[2])));
    let (x, y, z) = if space == MixColorSpace::ProphotoRgb { xyz_d50_to_d65(x, y, z) } else { (x, y, z) };
    let (r, g, b) = xyz_d65_to_linear_srgb(x, y, z);
    [gamma_encode(r), gamma_encode(g), gamma_encode(b), c[3]]
}

// ─── sRGB ↔ CIE Lab D50 ──────────────────────────────────────────────────────

/// Lab f function (CSS Color L4 §10.7).
fn lab_f(t: f32) -> f32 {
    // (6/29)^3 = 0.008856
    const DELTA: f32 = 6.0 / 29.0;
    const DELTA3: f32 = DELTA * DELTA * DELTA; // ≈ 0.008856
    if t > DELTA3 {
        t.cbrt()
    } else {
        t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
    }
}

/// Lab f^-1 function.
fn lab_f_inv(t: f32) -> f32 {
    const DELTA: f32 = 6.0 / 29.0;
    if t > DELTA {
        t * t * t
    } else {
        3.0 * DELTA * DELTA * (t - 4.0 / 29.0)
    }
}

// D50 white point (normalized): Xn = 0.96422, Yn = 1.0, Zn = 0.82521.
const XN_D50: f32 = 0.964_22;
const YN_D50: f32 = 1.0;
const ZN_D50: f32 = 0.825_21;

fn xyz_d50_to_lab(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    let fx = lab_f(x / XN_D50);
    let fy = lab_f(y / YN_D50);
    let fz = lab_f(z / ZN_D50);
    let l = 116.0 * fy - 16.0;
    let a = 500.0 * (fx - fy);
    let b = 200.0 * (fy - fz);
    (l, a, b)
}

fn lab_to_xyz_d50(l: f32, a: f32, b: f32) -> (f32, f32, f32) {
    let fy = (l + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b / 200.0;
    (
        XN_D50 * lab_f_inv(fx),
        YN_D50 * lab_f_inv(fy),
        ZN_D50 * lab_f_inv(fz),
    )
}

fn srgb_to_lab(c: [f32; 4]) -> [f32; 4] {
    let (lr, lg, lb) = (gamma_decode(c[0]), gamma_decode(c[1]), gamma_decode(c[2]));
    let (x65, y65, z65) = linear_srgb_to_xyz_d65(lr, lg, lb);
    let (x50, y50, z50) = xyz_d65_to_d50(x65, y65, z65);
    let (l, a, b) = xyz_d50_to_lab(x50, y50, z50);
    [l, a, b, c[3]]
}

fn lab_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let (x50, y50, z50) = lab_to_xyz_d50(c[0], c[1], c[2]);
    let (x65, y65, z65) = xyz_d50_to_d65(x50, y50, z50);
    let (r, g, b) = xyz_d65_to_linear_srgb(x65, y65, z65);
    [gamma_encode(r), gamma_encode(g), gamma_encode(b), c[3]]
}

// ─── sRGB ↔ LCH (D50) ────────────────────────────────────────────────────────

/// Returns [L, C, h_deg, alpha].
fn srgb_to_lch(c: [f32; 4]) -> [f32; 4] {
    let lab = srgb_to_lab(c);
    let l = lab[0];
    let a = lab[1];
    let b = lab[2];
    let cap_c = (a * a + b * b).sqrt();
    let h = b.atan2(a).to_degrees().rem_euclid(360.0);
    [l, cap_c, h, lab[3]]
}

/// Takes [L, C, h_deg, alpha] and returns sRGB.
fn lch_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let l = c[0];
    let cap_c = c[1];
    let h = c[2].to_radians();
    let a = cap_c * h.cos();
    let b = cap_c * h.sin();
    lab_to_srgb([l, a, b, c[3]])
}

// ─── sRGB ↔ Oklab (CSS Color L4 §10.12) ──────────────────────────────────────

/// M1 matrix: linear sRGB → LMS (for Oklab).
fn linear_srgb_to_lms(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let l = 0.412_221 * r + 0.536_333 * g + 0.051_446 * b;
    let m = 0.211_904 * r + 0.680_700 * g + 0.107_397 * b;
    let s = 0.088_302 * r + 0.281_719 * g + 0.629_979 * b;
    (l, m, s)
}

/// M1 inverse: LMS → linear sRGB.
fn lms_to_linear_srgb(l: f32, m: f32, s: f32) -> (f32, f32, f32) {
    let r =  4.076_742 * l - 3.307_712 * m + 0.230_970 * s;
    let g = -1.268_438 * l + 2.609_757 * m - 0.341_320 * s;
    let b = -0.004_196 * l - 0.703_419 * m + 1.707_615 * s;
    (r, g, b)
}

/// M2 matrix: LMS^(1/3) → Oklab.
fn lms_cbrt_to_oklab(l: f32, m: f32, s: f32) -> (f32, f32, f32) {
    let ok_l = 0.210_454 * l + 0.793_618 * m - 0.004_072 * s;
    let ok_a = 1.977_999 * l - 2.428_592 * m + 0.450_594 * s;
    let ok_b = 0.025_904 * l + 0.782_772 * m - 0.808_676 * s;
    (ok_l, ok_a, ok_b)
}

/// M2 inverse: Oklab → LMS^(1/3).
fn oklab_to_lms_cbrt(l: f32, a: f32, b: f32) -> (f32, f32, f32) {
    let lc = l + 0.396_338 * a + 0.215_804 * b;
    let mc = l - 0.105_561 * a - 0.063_854 * b;
    let sc = l - 0.089_484 * a - 1.291_486 * b;
    (lc, mc, sc)
}

fn srgb_to_oklab(c: [f32; 4]) -> [f32; 4] {
    let lr = gamma_decode(c[0]);
    let lg = gamma_decode(c[1]);
    let lb = gamma_decode(c[2]);
    let (l, m, s) = linear_srgb_to_lms(lr, lg, lb);
    let (lc, mc, sc) = (l.cbrt(), m.cbrt(), s.cbrt());
    let (ok_l, ok_a, ok_b) = lms_cbrt_to_oklab(lc, mc, sc);
    [ok_l, ok_a, ok_b, c[3]]
}

fn oklab_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let (lc, mc, sc) = oklab_to_lms_cbrt(c[0], c[1], c[2]);
    let (l, m, s) = (lc * lc * lc, mc * mc * mc, sc * sc * sc);
    let (r, g, b) = lms_to_linear_srgb(l, m, s);
    [gamma_encode(r), gamma_encode(g), gamma_encode(b), c[3]]
}

// ─── sRGB ↔ Oklch ─────────────────────────────────────────────────────────────

/// Returns [L, C, h_deg, alpha].
fn srgb_to_oklch(c: [f32; 4]) -> [f32; 4] {
    let oklab = srgb_to_oklab(c);
    let l = oklab[0];
    let a = oklab[1];
    let b = oklab[2];
    let cap_c = (a * a + b * b).sqrt();
    let h = b.atan2(a).to_degrees().rem_euclid(360.0);
    [l, cap_c, h, oklab[3]]
}

/// Takes [L, C, h_deg, alpha] and returns sRGB.
fn oklch_to_srgb(c: [f32; 4]) -> [f32; 4] {
    let l = c[0];
    let cap_c = c[1];
    let h = c[2].to_radians();
    let a = cap_c * h.cos();
    let b = cap_c * h.sin();
    oklab_to_srgb([l, a, b, c[3]])
}

// ─── Relative color origin channels (CSS Color L5 §4.1) ──────────────────────

/// CSS Color L5 §4.1 — channel values of a relative-color origin color.
///
/// Given a straight (non-premultiplied) sRGB color `[r, g, b, a]` with each
/// component in `[0.0, 1.0]`, returns the four channel values
/// `[c0, c1, c2, alpha]` in the CSS-canonical units of `space`, matching what
/// the relative-color channel keywords resolve to:
///
/// | space   | c0          | c1        | c2        | alpha   |
/// |---------|-------------|-----------|-----------|---------|
/// | `Srgb`  | r·255       | g·255     | b·255     | a (0–1) |
/// | `Hsl`   | h (deg)     | s (0–100) | l (0–100) | a (0–1) |
/// | `Hwb`   | h (deg)     | w (0–100) | b (0–100) | a (0–1) |
/// | `Lab`   | L (0–100)   | a         | b         | a (0–1) |
/// | `Lch`   | L (0–100)   | C         | h (deg)   | a (0–1) |
/// | `Oklab` | L (0–1)     | a         | b         | a (0–1) |
/// | `Oklch` | L (0–1)     | C         | h (deg)   | a (0–1) |
///
/// Spaces other than these seven are not valid base functions for relative color
/// in Lumen and return the sRGB input unchanged.
#[must_use]
pub fn relative_origin_channels(space: MixColorSpace, srgb: [f32; 4]) -> [f32; 4] {
    match space {
        MixColorSpace::Srgb => [srgb[0] * 255.0, srgb[1] * 255.0, srgb[2] * 255.0, srgb[3]],
        MixColorSpace::Hsl => {
            let h = srgb_to_hsl(srgb);
            [h[0], h[1] * 100.0, h[2] * 100.0, h[3]]
        }
        MixColorSpace::Hwb => {
            let h = srgb_to_hwb(srgb);
            [h[0], h[1] * 100.0, h[2] * 100.0, h[3]]
        }
        MixColorSpace::Lab => srgb_to_lab(srgb),
        MixColorSpace::Lch => srgb_to_lch(srgb),
        MixColorSpace::Oklab => srgb_to_oklab(srgb),
        MixColorSpace::Oklch => srgb_to_oklch(srgb),
        _ => srgb,
    }
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.005
    }
    fn approx_eq4(a: [f32; 4], b: [f32; 4]) -> bool {
        approx_eq(a[0], b[0]) && approx_eq(a[1], b[1]) && approx_eq(a[2], b[2]) && approx_eq(a[3], b[3])
    }

    // ── MixColorSpace::from_css ──────────────────────────────────────────────

    #[test]
    fn parse_srgb_space() {
        assert_eq!(MixColorSpace::from_css("srgb"), Some(MixColorSpace::Srgb));
        assert_eq!(MixColorSpace::from_css("SRGB"), Some(MixColorSpace::Srgb));
    }

    #[test]
    fn parse_oklch_space() {
        assert_eq!(MixColorSpace::from_css("oklch"), Some(MixColorSpace::Oklch));
    }

    #[test]
    fn parse_xyz_alias() {
        assert_eq!(MixColorSpace::from_css("xyz"), Some(MixColorSpace::XyzD65));
        assert_eq!(MixColorSpace::from_css("xyz-d65"), Some(MixColorSpace::XyzD65));
        assert_eq!(MixColorSpace::from_css("xyz-d50"), Some(MixColorSpace::XyzD50));
    }

    #[test]
    fn parse_unknown_space_is_none() {
        assert_eq!(MixColorSpace::from_css("display-p3-ish"), None);
        assert_eq!(MixColorSpace::from_css(""), None);
    }

    #[test]
    fn polar_spaces_reported_correctly() {
        assert!(MixColorSpace::Hsl.is_polar());
        assert!(MixColorSpace::Hwb.is_polar());
        assert!(MixColorSpace::Lch.is_polar());
        assert!(MixColorSpace::Oklch.is_polar());
        assert!(!MixColorSpace::Srgb.is_polar());
        assert!(!MixColorSpace::Oklab.is_polar());
        assert!(!MixColorSpace::Lab.is_polar());
    }

    // ── HueInterpolationMethod::from_css ─────────────────────────────────────

    #[test]
    fn parse_hue_methods() {
        assert_eq!(HueInterpolationMethod::from_css("shorter"), Some(HueInterpolationMethod::Shorter));
        assert_eq!(HueInterpolationMethod::from_css("LONGER"), Some(HueInterpolationMethod::Longer));
        assert_eq!(HueInterpolationMethod::from_css("increasing"), Some(HueInterpolationMethod::Increasing));
        assert_eq!(HueInterpolationMethod::from_css("decreasing"), Some(HueInterpolationMethod::Decreasing));
        assert_eq!(HueInterpolationMethod::from_css("nonsense"), None);
        assert_eq!(HueInterpolationMethod::default(), HueInterpolationMethod::Shorter);
    }

    // ── adjust_hue_endpoints (CSS Color L4 §12.4) ────────────────────────────

    fn mid_hue(from: f32, to: f32, m: HueInterpolationMethod) -> f32 {
        let (h1, h2) = adjust_hue_endpoints(from, to, m);
        h1 + 0.5 * (h2 - h1)
    }

    #[test]
    fn hue_shorter_takes_short_arc() {
        // 350°→10° short arc crosses 360° → midpoint 0° (mod 360).
        assert!(approx_eq(mid_hue(350.0, 10.0, HueInterpolationMethod::Shorter), 360.0));
        // 30°→60° short arc → 45°.
        assert!(approx_eq(mid_hue(30.0, 60.0, HueInterpolationMethod::Shorter), 45.0));
    }

    #[test]
    fn hue_longer_takes_long_arc() {
        // 30°→60° the long way → midpoint 225°.
        assert!(approx_eq(mid_hue(30.0, 60.0, HueInterpolationMethod::Longer), 225.0));
        // 350°→10° the long way (backwards through 180°) → midpoint 180°.
        assert!(approx_eq(mid_hue(350.0, 10.0, HueInterpolationMethod::Longer), 180.0));
    }

    #[test]
    fn hue_increasing_forces_increase() {
        // 350°→10° increasing crosses 360° → midpoint 360°.
        assert!(approx_eq(mid_hue(350.0, 10.0, HueInterpolationMethod::Increasing), 360.0));
        // 30°→60° already increasing → 45°.
        assert!(approx_eq(mid_hue(30.0, 60.0, HueInterpolationMethod::Increasing), 45.0));
    }

    #[test]
    fn hue_decreasing_forces_decrease() {
        // 30°→60° decreasing wraps down → midpoint 225°.
        assert!(approx_eq(mid_hue(30.0, 60.0, HueInterpolationMethod::Decreasing), 225.0));
        // 350°→10° already decreasing → midpoint 180°.
        assert!(approx_eq(mid_hue(350.0, 10.0, HueInterpolationMethod::Decreasing), 180.0));
    }

    #[test]
    fn mix_colors_hue_shorter_longer_differ() {
        // red→blue in oklch: shorter vs longer arc must yield different colours.
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let short = mix_colors_hue(MixColorSpace::Oklch, red, 0.5, blue, 0.5, HueInterpolationMethod::Shorter);
        let long = mix_colors_hue(MixColorSpace::Oklch, red, 0.5, blue, 0.5, HueInterpolationMethod::Longer);
        assert!(!approx_eq4(short, long), "shorter {short:?} and longer {long:?} arcs must differ");
    }

    #[test]
    fn mix_colors_delegates_to_shorter() {
        // The legacy `mix_colors` entry point must equal `mix_colors_hue(.., Shorter)`.
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let a = mix_colors(MixColorSpace::Oklch, red, 0.5, blue, 0.5);
        let b = mix_colors_hue(MixColorSpace::Oklch, red, 0.5, blue, 0.5, HueInterpolationMethod::Shorter);
        assert!(approx_eq4(a, b));
    }

    // ── mix_colors: sRGB ─────────────────────────────────────────────────────

    #[test]
    fn mix_red_blue_50_50_srgb() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Srgb, red, 0.5, blue, 0.5);
        // sRGB mix: (0.5, 0, 0.5, 1)
        assert!(approx_eq(result[0], 0.5), "r: {}", result[0]);
        assert!(approx_eq(result[1], 0.0), "g: {}", result[1]);
        assert!(approx_eq(result[2], 0.5), "b: {}", result[2]);
        assert!(approx_eq(result[3], 1.0), "a: {}", result[3]);
    }

    #[test]
    fn mix_white_black_50_srgb() {
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let result = mix_colors(MixColorSpace::Srgb, white, 0.5, black, 0.5);
        assert!(approx_eq4(result, [0.5, 0.5, 0.5, 1.0]));
    }

    #[test]
    fn mix_100pct_c1_returns_c1() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Srgb, red, 1.0, blue, 0.0);
        assert!(approx_eq4(result, red));
    }

    #[test]
    fn mix_100pct_c2_returns_c2() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Srgb, red, 0.0, blue, 1.0);
        assert!(approx_eq4(result, blue));
    }

    #[test]
    fn mix_zero_weights_returns_transparent() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Srgb, red, 0.0, blue, 0.0);
        assert!(approx_eq(result[3], 0.0));
    }

    // ── mix_colors: sRGB-linear ──────────────────────────────────────────────

    #[test]
    fn mix_red_blue_linear() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        // Linear interpolation preserves energy (brighter midpoint than sRGB gamma mix).
        let result = mix_colors(MixColorSpace::SrgbLinear, red, 0.5, blue, 0.5);
        assert!(result[0] > 0.4, "r should be from linear sRGB mix");
        assert!(approx_eq(result[1], 0.0));
        assert!(result[2] > 0.4, "b should be from linear sRGB mix");
        assert!(approx_eq(result[3], 1.0));
    }

    // ── mix_colors: oklch ────────────────────────────────────────────────────

    #[test]
    fn mix_red_blue_oklch_50_50() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Oklch, red, 0.5, blue, 0.5);
        // Oklch mix goes through the hue arc; result should be a visible color.
        assert!(result[0] >= 0.0 && result[0] <= 1.0);
        assert!(result[3] >= 0.99);
    }

    // BUG-154 regression: srgb_to_oklch/srgb_to_lch store the hue at component 2
    // ([L, C, h, a]), so mix_polar must read the hue from index 2 — not index 0.
    // Red→blue 50/50 in a polar space takes the shorter hue arc (~329° → ~25°,
    // i.e. through magenta), so the result is magenta-ish: red and blue channels
    // dominate, green stays low. The pre-fix bug interpolated hue linearly
    // through green and produced rgb(0,146,0) instead.
    #[test]
    fn mix_red_blue_oklch_goes_through_magenta_not_green() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Oklch, red, 0.5, blue, 0.5);
        // Magenta arc: red and blue present, green suppressed.
        assert!(result[0] > 0.4, "r should be high (magenta arc): {}", result[0]);
        assert!(result[2] > 0.4, "b should be high (magenta arc): {}", result[2]);
        assert!(
            result[1] < result[0] && result[1] < result[2],
            "g must stay below r and b (not the green arc): {:?}",
            result
        );
    }

    #[test]
    fn mix_red_blue_lch_goes_through_magenta_not_green() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Lch, red, 0.5, blue, 0.5);
        assert!(result[0] > 0.4, "r should be high (magenta arc): {}", result[0]);
        assert!(result[2] > 0.4, "b should be high (magenta arc): {}", result[2]);
        assert!(
            result[1] < result[0] && result[1] < result[2],
            "g must stay below r and b (not the green arc): {:?}",
            result
        );
    }

    #[test]
    fn mix_same_color_oklch_returns_same() {
        let c = [0.5_f32, 0.3, 0.7, 1.0];
        let result = mix_colors(MixColorSpace::Oklch, c, 0.5, c, 0.5);
        assert!(approx_eq4(result, c));
    }

    // ── mix_colors: oklab ────────────────────────────────────────────────────

    #[test]
    fn mix_white_black_oklab() {
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let result = mix_colors(MixColorSpace::Oklab, white, 0.5, black, 0.5);
        // Oklab L=0.5 midpoint maps to sRGB ≈ 0.389 (perceptual, darker than 0.5).
        assert!(result[0] > 0.33 && result[0] < 0.46, "r: {}", result[0]);
        assert!(approx_eq(result[3], 1.0));
    }

    // ── mix_colors: lab ──────────────────────────────────────────────────────

    #[test]
    fn mix_white_black_lab() {
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let result = mix_colors(MixColorSpace::Lab, white, 0.5, black, 0.5);
        // Lab midpoint should be a medium grey.
        let mid = (result[0] + result[1] + result[2]) / 3.0;
        assert!(mid > 0.3 && mid < 0.7, "mid grey: {}", mid);
    }

    // ── mix_colors: xyz ──────────────────────────────────────────────────────

    #[test]
    fn mix_white_black_xyz_d65() {
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let result = mix_colors(MixColorSpace::XyzD65, white, 0.5, black, 0.5);
        let mid = (result[0] + result[1] + result[2]) / 3.0;
        // XYZ is linear: midpoint is 0.5 in linear light → gamma-encode → ≈ 0.735 in sRGB.
        assert!(mid > 0.6 && mid < 0.8, "xyz-d65 mid grey: {}", mid);
    }

    #[test]
    fn mix_white_black_xyz_d50() {
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let result = mix_colors(MixColorSpace::XyzD50, white, 0.5, black, 0.5);
        let mid = (result[0] + result[1] + result[2]) / 3.0;
        // XYZ D50 same as D65: linear midpoint → gamma-encode → ≈ 0.735.
        assert!(mid > 0.6 && mid < 0.8, "xyz-d50 mid grey: {}", mid);
    }

    // ── mix_colors: hsl ──────────────────────────────────────────────────────

    #[test]
    fn mix_red_blue_hsl() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Hsl, red, 0.5, blue, 0.5);
        // HSL: hue interpolates around the circle — result is a saturated color.
        assert!(result[0] + result[1] + result[2] > 0.5, "should not be black");
        assert!(approx_eq(result[3], 1.0));
    }

    // ── mix_colors: hwb ──────────────────────────────────────────────────────

    #[test]
    fn mix_red_blue_hwb() {
        let red = [1.0_f32, 0.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        let result = mix_colors(MixColorSpace::Hwb, red, 0.5, blue, 0.5);
        assert!(result[0] + result[1] + result[2] > 0.5);
        assert!(approx_eq(result[3], 1.0));
    }

    // ── predefined RGB spaces ────────────────────────────────────────────────

    const PREDEFINED: [MixColorSpace; 5] = [
        MixColorSpace::DisplayP3,
        MixColorSpace::DisplayP3Linear,
        MixColorSpace::A98Rgb,
        MixColorSpace::ProphotoRgb,
        MixColorSpace::Rec2020,
    ];

    #[test]
    fn predefined_spaces_parse() {
        assert_eq!(MixColorSpace::from_css("display-p3"), Some(MixColorSpace::DisplayP3));
        assert_eq!(MixColorSpace::from_css("display-p3-linear"), Some(MixColorSpace::DisplayP3Linear));
        assert_eq!(MixColorSpace::from_css("a98-rgb"), Some(MixColorSpace::A98Rgb));
        assert_eq!(MixColorSpace::from_css("prophoto-rgb"), Some(MixColorSpace::ProphotoRgb));
        assert_eq!(MixColorSpace::from_css("rec2020"), Some(MixColorSpace::Rec2020));
    }

    #[test]
    fn predefined_spaces_roundtrip() {
        let c = [0.3_f32, 0.6, 0.1, 1.0];
        for sp in PREDEFINED {
            let back = predefined_to_srgb(sp, srgb_to_predefined(sp, c));
            assert!(approx_eq4(back, c), "{sp:?} roundtrip: {back:?}");
        }
    }

    #[test]
    fn display_p3_primaries_match_known_srgb_linear_values() {
        // Display P3 green (0,1,0) in linear sRGB is (-0.2249, 1.0421, -0.0787).
        let (x, y, z) = mat3_mul(&P3_LIN_TO_XYZ, (0.0, 1.0, 0.0));
        let (r, g, b) = xyz_d65_to_linear_srgb(x, y, z);
        assert!((r + 0.2249).abs() < 0.002 && (g - 1.0421).abs() < 0.002 && (b + 0.0787).abs() < 0.002,
            "p3 green → ({r}, {g}, {b})");
    }

    #[test]
    fn predefined_spaces_mix_green_blue_varies_and_hits_endpoints() {
        let green = [0.0_f32, 128.0 / 255.0, 0.0, 1.0];
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        for sp in PREDEFINED {
            let a = mix_colors(sp, green, 1.0, blue, 0.0);
            let b = mix_colors(sp, green, 0.0, blue, 1.0);
            let m = mix_colors(sp, green, 0.5, blue, 0.5);
            assert!(approx_eq4(a, green), "{sp:?} start: {a:?}");
            assert!(approx_eq4(b, blue), "{sp:?} end: {b:?}");
            assert!(m[1] > 0.1 && m[2] > 0.1, "{sp:?} midpoint is a blend: {m:?}");
        }
    }

    #[test]
    fn display_p3_grey_ramp_matches_srgb_transfer() {
        // Display P3 shares the sRGB transfer function and white point, so a
        // black→white mix lands on the same grey as sRGB itself.
        let white = [1.0_f32; 4];
        let black = [0.0, 0.0, 0.0, 1.0];
        let p3 = mix_colors(MixColorSpace::DisplayP3, white, 0.5, black, 0.5);
        assert!(approx_eq4(p3, [0.5, 0.5, 0.5, 1.0]), "p3 grey: {p3:?}");
        let lin = mix_colors(MixColorSpace::DisplayP3Linear, white, 0.5, black, 0.5);
        let srgb_lin = mix_colors(MixColorSpace::SrgbLinear, white, 0.5, black, 0.5);
        assert!(approx_eq4(lin, srgb_lin), "p3-linear grey: {lin:?} vs {srgb_lin:?}");
    }

    // ── Alpha mixing ─────────────────────────────────────────────────────────

    #[test]
    fn alpha_interpolates_linearly() {
        let c1 = [1.0_f32, 0.0, 0.0, 1.0];
        let c2 = [0.0_f32, 0.0, 1.0, 0.0];
        let result = mix_colors(MixColorSpace::Srgb, c1, 0.5, c2, 0.5);
        assert!(approx_eq(result[3], 0.5), "alpha: {}", result[3]);
    }

    // ── Round-trip conversions ────────────────────────────────────────────────

    #[test]
    fn srgb_oklab_roundtrip() {
        let c = [0.6_f32, 0.2, 0.8, 1.0];
        let lab = srgb_to_oklab(c);
        let back = oklab_to_srgb(lab);
        assert!(approx_eq4(back, c), "roundtrip: {:?} → {:?} → {:?}", c, lab, back);
    }

    #[test]
    fn srgb_lab_roundtrip() {
        let c = [0.3_f32, 0.6, 0.1, 1.0];
        let lab = srgb_to_lab(c);
        let back = lab_to_srgb(lab);
        assert!(approx_eq4(back, c), "lab roundtrip: {:?}", back);
    }

    #[test]
    fn srgb_lch_roundtrip() {
        let c = [0.8_f32, 0.1, 0.3, 1.0];
        let lch = srgb_to_lch(c);
        let back = lch_to_srgb(lch);
        assert!(approx_eq4(back, c), "lch roundtrip: {:?}", back);
    }

    #[test]
    fn srgb_oklch_roundtrip() {
        let c = [0.4_f32, 0.7, 0.2, 1.0];
        let oklch = srgb_to_oklch(c);
        let back = oklch_to_srgb(oklch);
        assert!(approx_eq4(back, c), "oklch roundtrip: {:?}", back);
    }

    #[test]
    fn srgb_hsl_roundtrip() {
        let c = [0.9_f32, 0.3, 0.5, 1.0];
        let hsl = srgb_to_hsl(c);
        let back = hsl_to_srgb(hsl);
        assert!(approx_eq4(back, c), "hsl roundtrip: {:?}", back);
    }
}
