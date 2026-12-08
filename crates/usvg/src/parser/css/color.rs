// Copyright 2025 the ReckTEK authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! CSS Color 4 and 5: the colour functions an SVG may use, written out as `#rrggbb` or `#rrggbbaa`.
//!
//! `rgb()` and `hsl()` in their comma form are left to `svgtypes`, which reads them as it always did.
//! Everything else (`rgb(0 0 0 / 50%)`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`,
//! `color-mix()`, `light-dark()`) is worked out here in `f64` and clipped to sRGB.

use super::split_top;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Space {
    Srgb,
    SrgbLinear,
    Hsl,
    Hwb,
    Lab,
    Lch,
    Oklab,
    Oklch,
    P3,
    A98,
    Rec2020,
    Prophoto,
    XyzD50,
    XyzD65,
}

impl Space {
    fn polar(self) -> Option<usize> {
        match self {
            Space::Hsl | Space::Hwb => Some(0),
            Space::Lch | Space::Oklch => Some(2),
            _ => None,
        }
    }

    fn from_name(name: &str) -> Option<Space> {
        Some(match name {
            "srgb" => Space::Srgb,
            "srgb-linear" => Space::SrgbLinear,
            "hsl" => Space::Hsl,
            "hwb" => Space::Hwb,
            "lab" => Space::Lab,
            "lch" => Space::Lch,
            "oklab" => Space::Oklab,
            "oklch" => Space::Oklch,
            "display-p3" => Space::P3,
            "a98-rgb" => Space::A98,
            "rec2020" => Space::Rec2020,
            "prophoto-rgb" => Space::Prophoto,
            "xyz" | "xyz-d65" => Space::XyzD65,
            "xyz-d50" => Space::XyzD50,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Color {
    space: Space,
    c: [f64; 3],
    alpha: f64,
}

type M3 = [[f64; 3]; 3];

fn mul(m: &M3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

const SRGB_TO_XYZ: M3 = [
    [0.4123907992659595, 0.357584339383878, 0.1804807884018343],
    [0.21263900587151036, 0.715168678767756, 0.07219231536073371],
    [0.01933081871559185, 0.11919477979462599, 0.9505321522496606],
];
const XYZ_TO_SRGB: M3 = [
    [3.2409699419045226, -1.537383177570094, -0.4986107602930034],
    [-0.9692436362808796, 1.8759675015077202, 0.04155505740717559],
    [0.05563007969699366, -0.20397695888897652, 1.0569715142428786],
];
const P3_TO_XYZ: M3 = [
    [0.4865709486482162, 0.26566769316909306, 0.1982172852343625],
    [0.2289745640697488, 0.6917385218365064, 0.079286914093745],
    [0.0, 0.04511338185890264, 1.043944368900976],
];
const XYZ_TO_P3: M3 = [
    [2.493496911941425, -0.9313836179191239, -0.40271078445071684],
    [-0.8294889695615747, 1.7626640603183463, 0.023624685841943577],
    [0.03584583024378447, -0.07617238926804182, 0.9568845240076872],
];
const A98_TO_XYZ: M3 = [
    [0.5766690429101305, 0.1855582379065463, 0.1882286462349947],
    [0.29734497525053605, 0.6273635662554661, 0.0752914584939978],
    [0.02703136138641234, 0.07068885253582723, 0.9913375368376388],
];
const XYZ_TO_A98: M3 = [
    [2.0415879038107465, -0.5650069742788596, -0.34473135077832956],
    [-0.9692436362808795, 1.8759675015077202, 0.04155505740717557],
    [0.013444280632031142, -0.11836239223101838, 1.0151749943912054],
];
const REC2020_TO_XYZ: M3 = [
    [0.6369580483012914, 0.14461690358620832, 0.1688809751641721],
    [0.2627002120112671, 0.6779980715188708, 0.05930171646986196],
    [0.0, 0.028072693049087428, 1.060985057710791],
];
const XYZ_TO_REC2020: M3 = [
    [1.7166511879712674, -0.35567078377639233, -0.25336628137365974],
    [-0.6666843518324892, 1.6164812366349395, 0.01576854581391113],
    [0.017639857445310783, -0.042770613257808524, 0.9421031212354738],
];
const PROPHOTO_TO_XYZ_D50: M3 = [
    [0.7977604896723027, 0.13518583717574031, 0.0313493495815248],
    [0.2880711282292934, 0.7118432178101014, 0.00008565396060525902],
    [0.0, 0.0, 0.8251046025104601],
];
const XYZ_D50_TO_PROPHOTO: M3 = [
    [1.3457989731028281, -0.25558010007997534, -0.05110628506753401],
    [-0.5446224939028347, 1.5082327413132781, 0.02053603239147973],
    [0.0, 0.0, 1.2119675456389454],
];
const D65_TO_D50: M3 = [
    [1.0479298208405488, 0.022946793341019088, -0.05019222954313557],
    [0.029627815688159344, 0.990434484573249, -0.01707382502938514],
    [-0.009243058152591178, 0.015055144896577895, 0.7518742899580008],
];
const D50_TO_D65: M3 = [
    [0.9554734527042182, -0.023098536874261423, 0.0632593086610217],
    [-0.028369706963208136, 1.0099954580058226, 0.021041398966943008],
    [0.012314001688319899, -0.020507696433477912, 1.3303659366080753],
];

const D50_WHITE: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];

fn srgb_decode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a <= 0.04045 {
        a / 12.92
    } else {
        libm::pow((a + 0.055) / 1.055, 2.4)
    };
    r.copysign(v)
}

fn srgb_encode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a <= 0.0031308 {
        a * 12.92
    } else {
        1.055 * libm::pow(a, 1.0 / 2.4) - 0.055
    };
    r.copysign(v)
}

fn a98_decode(v: f64) -> f64 {
    libm::pow(v.abs(), 563.0 / 256.0).copysign(v)
}

fn a98_encode(v: f64) -> f64 {
    libm::pow(v.abs(), 256.0 / 563.0).copysign(v)
}

fn rec2020_decode(v: f64) -> f64 {
    const ALPHA: f64 = 1.09929682680944;
    const BETA: f64 = 0.018053968510807;
    let a = v.abs();
    let r = if a < BETA * 4.5 {
        a / 4.5
    } else {
        libm::pow((a + ALPHA - 1.0) / ALPHA, 1.0 / 0.45)
    };
    r.copysign(v)
}

fn rec2020_encode(v: f64) -> f64 {
    const ALPHA: f64 = 1.09929682680944;
    const BETA: f64 = 0.018053968510807;
    let a = v.abs();
    let r = if a < BETA {
        4.5 * a
    } else {
        ALPHA * libm::pow(a, 0.45) - (ALPHA - 1.0)
    };
    r.copysign(v)
}

fn prophoto_decode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a <= 16.0 / 512.0 { a / 16.0 } else { libm::pow(a, 1.8) };
    r.copysign(v)
}

fn prophoto_encode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a < 1.0 / 512.0 { a * 16.0 } else { libm::pow(a, 1.0 / 1.8) };
    r.copysign(v)
}

fn map3(v: [f64; 3], f: fn(f64) -> f64) -> [f64; 3] {
    [f(v[0]), f(v[1]), f(v[2])]
}

fn hsl_to_srgb(h: f64, s: f64, l: f64) -> [f64; 3] {
    let h = h.rem_euclid(360.0);
    let (s, l) = (s / 100.0, l / 100.0);
    let a = s * l.min(1.0 - l);
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).min(1.0).max(-1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

fn srgb_to_hsl(c: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = c;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (min + max) / 2.0;
    let mut h = f64::NAN;
    let mut s = 0.0;
    if d != 0.0 {
        s = if l == 0.0 || l == 1.0 {
            0.0
        } else {
            (max - l) / l.min(1.0 - l)
        };
        h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h *= 60.0;
    }
    [if h.is_nan() { 0.0 } else { h }, s * 100.0, l * 100.0]
}

fn hwb_to_srgb(h: f64, w: f64, b: f64) -> [f64; 3] {
    let (mut w, mut b) = (w / 100.0, b / 100.0);
    if w + b >= 1.0 {
        let gray = w / (w + b);
        return [gray, gray, gray];
    }
    let rgb = hsl_to_srgb(h, 100.0, 50.0);
    w = w.max(0.0);
    b = b.max(0.0);
    [
        rgb[0] * (1.0 - w - b) + w,
        rgb[1] * (1.0 - w - b) + w,
        rgb[2] * (1.0 - w - b) + w,
    ]
}

fn srgb_to_hwb(c: [f64; 3]) -> [f64; 3] {
    let hsl = srgb_to_hsl(c);
    let w = c[0].min(c[1]).min(c[2]);
    let b = 1.0 - c[0].max(c[1]).max(c[2]);
    [hsl[0], w * 100.0, b * 100.0]
}

fn lab_to_xyz_d50(l: f64, a: f64, b: f64) -> [f64; 3] {
    const KAPPA: f64 = 24389.0 / 27.0;
    const EPS: f64 = 216.0 / 24389.0;
    let f1 = (l + 16.0) / 116.0;
    let f0 = a / 500.0 + f1;
    let f2 = f1 - b / 200.0;
    let x = if f0.powi(3) > EPS { f0.powi(3) } else { (116.0 * f0 - 16.0) / KAPPA };
    let y = if l > KAPPA * EPS { f1.powi(3) } else { l / KAPPA };
    let z = if f2.powi(3) > EPS { f2.powi(3) } else { (116.0 * f2 - 16.0) / KAPPA };
    [x * D50_WHITE[0], y * D50_WHITE[1], z * D50_WHITE[2]]
}

fn xyz_d50_to_lab(xyz: [f64; 3]) -> [f64; 3] {
    const KAPPA: f64 = 24389.0 / 27.0;
    const EPS: f64 = 216.0 / 24389.0;
    let f = |v: f64| if v > EPS { libm::cbrt(v) } else { (KAPPA * v + 16.0) / 116.0 };
    let f0 = f(xyz[0] / D50_WHITE[0]);
    let f1 = f(xyz[1] / D50_WHITE[1]);
    let f2 = f(xyz[2] / D50_WHITE[2]);
    [116.0 * f1 - 16.0, 500.0 * (f0 - f1), 200.0 * (f1 - f2)]
}

fn oklab_to_xyz(l: f64, a: f64, b: f64) -> [f64; 3] {
    let l_ = l + 0.3963377773761749 * a + 0.2158037573099136 * b;
    let m_ = l - 0.1055613458156586 * a - 0.0638541728258133 * b;
    let s_ = l - 0.0894841775298119 * a - 1.2914855480194092 * b;
    let (l3, m3, s3) = (l_.powi(3), m_.powi(3), s_.powi(3));
    let lin = [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
    ];
    mul(&SRGB_TO_XYZ, lin)
}

fn xyz_to_oklab(xyz: [f64; 3]) -> [f64; 3] {
    let lin = mul(&XYZ_TO_SRGB, xyz);
    let l = 0.4122214708 * lin[0] + 0.5363325363 * lin[1] + 0.0514459929 * lin[2];
    let m = 0.2119034982 * lin[0] + 0.6806995451 * lin[1] + 0.1073969566 * lin[2];
    let s = 0.0883024619 * lin[0] + 0.2817188376 * lin[1] + 0.6299787005 * lin[2];
    let (l_, m_, s_) = (libm::cbrt(l), libm::cbrt(m), libm::cbrt(s));
    [
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    ]
}

fn polar_to_rect(c: [f64; 3]) -> [f64; 3] {
    let h = c[2].to_radians();
    [c[0], c[1] * libm::cos(h), c[1] * libm::sin(h)]
}

fn rect_to_polar(c: [f64; 3]) -> [f64; 3] {
    let chroma = (c[1] * c[1] + c[2] * c[2]).sqrt();
    let hue = if chroma < 1e-9 { 0.0 } else { libm::atan2(c[2], c[1]).to_degrees().rem_euclid(360.0) };
    [c[0], chroma, hue]
}

impl Color {
    fn to_xyz(self) -> [f64; 3] {
        let c = self.c;
        match self.space {
            Space::Srgb => mul(&SRGB_TO_XYZ, map3(c, srgb_decode)),
            Space::SrgbLinear => mul(&SRGB_TO_XYZ, c),
            Space::Hsl => mul(&SRGB_TO_XYZ, map3(hsl_to_srgb(c[0], c[1], c[2]), srgb_decode)),
            Space::Hwb => mul(&SRGB_TO_XYZ, map3(hwb_to_srgb(c[0], c[1], c[2]), srgb_decode)),
            Space::Lab => mul(&D50_TO_D65, lab_to_xyz_d50(c[0], c[1], c[2])),
            Space::Lch => {
                let r = polar_to_rect(c);
                mul(&D50_TO_D65, lab_to_xyz_d50(r[0], r[1], r[2]))
            }
            Space::Oklab => oklab_to_xyz(c[0], c[1], c[2]),
            Space::Oklch => {
                let r = polar_to_rect(c);
                oklab_to_xyz(r[0], r[1], r[2])
            }
            Space::P3 => mul(&P3_TO_XYZ, map3(c, srgb_decode)),
            Space::A98 => mul(&A98_TO_XYZ, map3(c, a98_decode)),
            Space::Rec2020 => mul(&REC2020_TO_XYZ, map3(c, rec2020_decode)),
            Space::Prophoto => mul(&D50_TO_D65, mul(&PROPHOTO_TO_XYZ_D50, map3(c, prophoto_decode))),
            Space::XyzD50 => mul(&D50_TO_D65, c),
            Space::XyzD65 => c,
        }
    }

    fn from_xyz(space: Space, xyz: [f64; 3], alpha: f64) -> Color {
        let c = match space {
            Space::Srgb => map3(mul(&XYZ_TO_SRGB, xyz), srgb_encode),
            Space::SrgbLinear => mul(&XYZ_TO_SRGB, xyz),
            Space::Hsl => srgb_to_hsl(map3(mul(&XYZ_TO_SRGB, xyz), srgb_encode)),
            Space::Hwb => srgb_to_hwb(map3(mul(&XYZ_TO_SRGB, xyz), srgb_encode)),
            Space::Lab => xyz_d50_to_lab(mul(&D65_TO_D50, xyz)),
            Space::Lch => rect_to_polar(xyz_d50_to_lab(mul(&D65_TO_D50, xyz))),
            Space::Oklab => xyz_to_oklab(xyz),
            Space::Oklch => rect_to_polar(xyz_to_oklab(xyz)),
            Space::P3 => map3(mul(&XYZ_TO_P3, xyz), srgb_encode),
            Space::A98 => map3(mul(&XYZ_TO_A98, xyz), a98_encode),
            Space::Rec2020 => map3(mul(&XYZ_TO_REC2020, xyz), rec2020_encode),
            Space::Prophoto => map3(mul(&XYZ_D50_TO_PROPHOTO, mul(&D65_TO_D50, xyz)), prophoto_encode),
            Space::XyzD50 => mul(&D65_TO_D50, xyz),
            Space::XyzD65 => xyz,
        };
        Color { space, c, alpha }
    }

    fn convert(self, space: Space) -> Color {
        if self.space == space {
            return self;
        }
        Color::from_xyz(space, self.to_xyz(), self.alpha)
    }

    /// Straight sRGB, each in 0..=1 and clipped.
    fn to_srgb(self) -> [f64; 4] {
        let c = self.convert(Space::Srgb).c;
        [
            c[0].clamp(0.0, 1.0),
            c[1].clamp(0.0, 1.0),
            c[2].clamp(0.0, 1.0),
            self.alpha.clamp(0.0, 1.0),
        ]
    }
}

// ----------------------------------------------------------------------------------------------
// Parsing.

/// Reads a number, a percentage or `none` as `(value, was_percent)`.
fn number_or_percent(token: &str) -> Option<(f64, bool)> {
    let t = token.trim();
    if t.eq_ignore_ascii_case("none") {
        return Some((0.0, false));
    }
    if let Some(p) = t.strip_suffix('%') {
        return Some((p.trim().parse::<f64>().ok()?, true));
    }
    Some((t.parse::<f64>().ok()?, false))
}

fn hue(token: &str) -> Option<f64> {
    let t = token.trim().to_ascii_lowercase();
    if t == "none" {
        return Some(0.0);
    }
    let units: [(&str, f64); 4] = [("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f64::consts::PI), ("turn", 360.0)];
    for (suffix, factor) in units {
        if let Some(n) = t.strip_suffix(suffix) {
            return Some(n.trim().parse::<f64>().ok()? * factor);
        }
    }
    t.parse().ok()
}

/// The arguments of a colour function as components and the optional alpha.
fn components(args: &str) -> Option<(Vec<&str>, f64)> {
    let (main, alpha) = match split_top(args, '/').as_slice() {
        [m] => (*m, 1.0),
        [m, a] => {
            let (v, pct) = number_or_percent(a)?;
            (*m, if pct { v / 100.0 } else { v })
        }
        _ => return None,
    };
    let main = main.trim();
    // Commas are the legacy separator; the modern form is space only, but both read the same.
    let mut comps: Vec<&str> = main
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    // The legacy form puts the alpha last: `rgba(0, 127, 0, 50%)`.
    let mut alpha = alpha;
    if comps.len() == 4 && main.contains(',') {
        let (v, pct) = number_or_percent(comps[3])?;
        alpha = if pct { v / 100.0 } else { v };
        comps.pop();
    }
    Some((comps, alpha))
}

/// Whether the arguments are the comma form with a percentage for the alpha: `0, 127, 0, 50%`.
pub(crate) fn percent_alpha(args: &str) -> bool {
    let parts: Vec<&str> = args.split(',').collect();
    parts.len() == 4 && parts[3].trim().ends_with('%')
}

fn function_parts(text: &str) -> Option<(String, &str)> {
    let t = text.trim();
    let open = t.find('(')?;
    let name = t[..open].trim().to_ascii_lowercase();
    if !t.ends_with(')') {
        return None;
    }
    Some((name, &t[open + 1..t.len() - 1]))
}

fn parse_color(text: &str, dark: bool, depth: u32) -> Option<Color> {
    if depth > 8 {
        return None;
    }
    let t = text.trim();
    if t.is_empty() {
        return None;
    }

    if !t.contains('(') {
        // A hex colour or a name: `svgtypes` knows them (`transparent` too).
        let c = <svgtypes::Color as std::str::FromStr>::from_str(t).ok()?;
        return Some(Color {
            space: Space::Srgb,
            c: [c.red as f64 / 255.0, c.green as f64 / 255.0, c.blue as f64 / 255.0],
            alpha: c.alpha as f64 / 255.0,
        });
    }

    let (name, args) = function_parts(t)?;
    match name.as_str() {
        "rgb" | "rgba" => {
            let (comps, alpha) = components(args)?;
            if comps.len() != 3 {
                return None;
            }
            let mut c = [0.0; 3];
            for (i, token) in comps.iter().enumerate() {
                let (v, pct) = number_or_percent(token)?;
                c[i] = if pct { v / 100.0 } else { v / 255.0 };
            }
            Some(Color { space: Space::Srgb, c, alpha })
        }
        "hsl" | "hsla" | "hwb" => {
            let (comps, alpha) = components(args)?;
            if comps.len() != 3 {
                return None;
            }
            let h = hue(comps[0])?;
            let a = number_or_percent(comps[1])?.0;
            let b = number_or_percent(comps[2])?.0;
            let space = if name == "hwb" { Space::Hwb } else { Space::Hsl };
            Some(Color { space, c: [h, a, b], alpha })
        }
        "lab" | "lch" | "oklab" | "oklch" => {
            let (comps, alpha) = components(args)?;
            if comps.len() != 3 {
                return None;
            }
            let ok = name.starts_with("ok");
            let polar = name.ends_with("ch");
            let (l, lp) = number_or_percent(comps[0])?;
            let l = if lp { if ok { l / 100.0 } else { l } } else { l };
            let second = number_or_percent(comps[1])?;
            let second_scale = match (ok, polar) {
                (false, false) => 125.0,
                (false, true) => 150.0,
                (true, false) => 0.4,
                (true, true) => 0.4,
            };
            let second = if second.1 { second.0 / 100.0 * second_scale } else { second.0 };
            let third = if polar {
                hue(comps[2])?
            } else {
                let t = number_or_percent(comps[2])?;
                if t.1 { t.0 / 100.0 * second_scale } else { t.0 }
            };
            let space = match (ok, polar) {
                (false, false) => Space::Lab,
                (false, true) => Space::Lch,
                (true, false) => Space::Oklab,
                (true, true) => Space::Oklch,
            };
            Some(Color { space, c: [l, second, third], alpha })
        }
        "color" => {
            let (comps, alpha) = components(args)?;
            if comps.len() != 4 {
                return None;
            }
            let space = Space::from_name(&comps[0].to_ascii_lowercase())?;
            let mut c = [0.0; 3];
            for i in 0..3 {
                let (v, pct) = number_or_percent(comps[i + 1])?;
                c[i] = if pct { v / 100.0 } else { v };
            }
            Some(Color { space, c, alpha })
        }
        "light-dark" => {
            let parts = split_top(args, ',');
            if parts.len() != 2 {
                return None;
            }
            parse_color(parts[if dark { 1 } else { 0 }], dark, depth + 1)
        }
        "color-mix" => color_mix(args, dark, depth),
        _ => None,
    }
}

fn color_mix(args: &str, dark: bool, depth: u32) -> Option<Color> {
    let parts = split_top(args, ',');
    if parts.len() != 3 {
        return None;
    }

    // `in oklab shorter hue`
    let words: Vec<String> = parts[0]
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.len() < 2 || words[0] != "in" {
        return None;
    }
    let space = Space::from_name(&words[1])?;
    let hue_method = if words.len() >= 4 && words[3] == "hue" { words[2].as_str() } else { "shorter" };

    let item = |text: &str| -> Option<(Color, Option<f64>)> {
        let t = text.trim();
        // The percentage may come first or last.
        let mut tokens: Vec<&str> = Vec::new();
        let mut depth_b = 0;
        let mut start = 0;
        for (i, c) in t.char_indices() {
            match c {
                '(' => depth_b += 1,
                ')' => depth_b -= 1,
                c if c.is_whitespace() && depth_b == 0 => {
                    if start < i {
                        tokens.push(&t[start..i]);
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        if start < t.len() {
            tokens.push(&t[start..]);
        }
        let mut pct = None;
        let mut color_tokens: Vec<&str> = Vec::new();
        for token in tokens {
            if let Some(p) = token.strip_suffix('%') {
                pct = Some(p.parse::<f64>().ok()?);
            } else {
                color_tokens.push(token);
            }
        }
        let color = parse_color(&color_tokens.join(" "), dark, depth + 1)?;
        Some((color, pct))
    };

    let (c1, p1) = item(parts[1])?;
    let (c2, p2) = item(parts[2])?;
    let (mut p1, mut p2) = match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    if p1 < 0.0 || p2 < 0.0 {
        return None;
    }
    let sum = p1 + p2;
    if sum == 0.0 {
        return None;
    }
    let alpha_mult = if sum < 100.0 { sum / 100.0 } else { 1.0 };
    p1 /= sum;
    p2 /= sum;

    let a = c1.convert(space);
    let b = c2.convert(space);
    let polar = space.polar();

    let mut ca = a.c;
    let mut cb = b.c;
    if let Some(h) = polar {
        // Hues: pick the arc.
        let (mut ha, mut hb) = (ca[h].rem_euclid(360.0), cb[h].rem_euclid(360.0));
        let d = hb - ha;
        match hue_method {
            "longer" => {
                if d > 0.0 && d < 180.0 {
                    ha += 360.0;
                } else if d > -180.0 && d <= 0.0 {
                    hb += 360.0;
                }
            }
            "increasing" => {
                if hb < ha {
                    hb += 360.0;
                }
            }
            "decreasing" => {
                if ha < hb {
                    ha += 360.0;
                }
            }
            _ => {
                if d > 180.0 {
                    ha += 360.0;
                } else if d < -180.0 {
                    hb += 360.0;
                }
            }
        }
        ca[h] = ha;
        cb[h] = hb;
    }

    // Premultiplied mix of everything but the hue.
    let alpha = a.alpha * p1 + b.alpha * p2;
    let mut out = [0.0; 3];
    for i in 0..3 {
        if Some(i) == polar {
            out[i] = ca[i] * p1 + cb[i] * p2;
        } else if alpha > 0.0 {
            out[i] = (ca[i] * a.alpha * p1 + cb[i] * b.alpha * p2) / alpha;
        } else {
            out[i] = ca[i] * p1 + cb[i] * p2;
        }
    }
    Some(Color { space, c: out, alpha: alpha * alpha_mult })
}

fn hex(c: [f64; 4]) -> String {
    let byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let (r, g, b, a) = (byte(c[0]), byte(c[1]), byte(c[2]), byte(c[3]));
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The colour functions `value` holds, replaced by hex colours; `None` when there was nothing to do
/// (or the value must stay as it is, for `svgtypes` to read).
pub(crate) fn rewrite(value: &str, dark: bool) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut changed = false;
    let mut i = 0;

    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'-' || bytes[i - 1] == b'#' || bytes[i - 1] == b'_')) {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'(' {
                let name = value[start..i].to_ascii_lowercase();
                let close = super::function_end(&value[start..]).map(|e| start + e);
                let close = match close {
                    Some(c) => c,
                    None => break,
                };
                let call = &value[start..=close];
                let is_color_fn = matches!(
                    name.as_str(),
                    "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch" | "color" | "color-mix" | "light-dark"
                );
                if is_color_fn {
                    let legacy = matches!(name.as_str(), "rgb" | "rgba" | "hsl" | "hsla")
                        && is_legacy_form(&call[call.find('(').unwrap() + 1..call.len() - 1]);
                    if !legacy {
                        if let Some(color) = parse_color(call, dark, 0) {
                            out.push_str(&value[last..start]);
                            out.push_str(&hex(color.to_srgb()));
                            last = close + 1;
                            changed = true;
                        }
                    }
                }
                i = close + 1;
                continue;
            }
            continue;
        }
        i += 1;
    }

    if !changed {
        return None;
    }
    out.push_str(&value[last..]);
    Some(out)
}

/// `rgb(1, 2, 3)` and `hsl(10, 50%, 50%)` with plain numbers: `svgtypes` reads these.
fn is_legacy_form(args: &str) -> bool {
    // `svgtypes` reads the fourth number of `rgb` as a plain number, so a percentage there is ours.
    if percent_alpha(args) {
        return false;
    }
    if args.contains('/') || args.to_ascii_lowercase().contains("none") {
        return false;
    }
    // Hue units are not understood by `svgtypes`.
    if args.contains("deg") || args.contains("rad") || args.contains("turn") || args.contains("grad") {
        return false;
    }
    args.contains(',')
}
