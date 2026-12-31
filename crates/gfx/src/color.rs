//! Colours and the colour spaces of CSS Color 4.

/// A colour in sRGB, not premultiplied. Components outside 0…1 are colours that
/// sRGB cannot show; they are kept until the colour is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ColorSpace {
    #[default]
    Srgb,
    SrgbLinear,
    DisplayP3,
    A98Rgb,
    ProPhotoRgb,
    Rec2020,
    XyzD50,
    XyzD65,
    Lab,
    Oklab,
    Lch,
    Oklch,
    Hsl,
    Hwb,
}

/// Which way round the colour wheel to go when mixing hues.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum HueMode {
    #[default]
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

impl ColorSpace {
    /// Position of the hue among the components.
    pub fn hue_index(self) -> Option<usize> {
        match self {
            ColorSpace::Lch | ColorSpace::Oklch => Some(2),
            ColorSpace::Hsl | ColorSpace::Hwb => Some(0),
            _ => None,
        }
    }
}

type M3 = [[f64; 3]; 3];

const SRGB_TO_XYZ: M3 = [
    [0.41239079926595934, 0.357584339383878, 0.1804807884018343],
    [0.21263900587151027, 0.715168678767756, 0.07219231536073371],
    [0.01933081871559182, 0.11919477979462598, 0.9505321522496607],
];
const P3_TO_XYZ: M3 = [
    [0.4865709486482162, 0.26566769316909306, 0.1982172852343625],
    [0.2289745640697488, 0.6917385218365064, 0.079286914093745],
    [0.0, 0.04511338185890264, 1.043944368900976],
];
const REC2020_TO_XYZ: M3 = [
    [0.6369580483012914, 0.14461690358620832, 0.1688809751641721],
    [0.2627002120112671, 0.6779980715188708, 0.05930171646986196],
    [0.0, 0.028072693049087428, 1.060985057710791],
];
const A98_TO_XYZ: M3 = [
    [0.5766690429101305, 0.1855582379065463, 0.1882286462349947],
    [0.29734497525053605, 0.6273635662554661, 0.0752914584939978],
    [0.02703136138641234, 0.07068885253582723, 0.9913375368376388],
];
const PROPHOTO_TO_XYZ_D50: M3 = [
    [0.7977666449006423, 0.13518129740053308, 0.0313477341283922],
    [0.2880748288194013, 0.711835234241873, 0.00008993693872564],
    [0.0, 0.0, 0.8251046025104602],
];
const D50_TO_D65: M3 = [
    [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
    [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
    [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
];
const LMS_FROM_SRGB: M3 = [
    [0.4122214708, 0.5363325363, 0.0514459929],
    [0.2119034982, 0.6806995451, 0.1073969566],
    [0.0883024619, 0.2817188376, 0.6299787005],
];
const OKLAB_FROM_LMS: M3 = [
    [0.2104542553, 0.7936177850, -0.0040720468],
    [1.9779984951, -2.4285922050, 0.4505937099],
    [0.0259040371, 0.7827717662, -0.8086757660],
];

fn apply(m: &M3, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn invert(m: &M3) -> M3 {
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d];
    let det = m[0][0] * (c(1, 1, 2, 2) - c(1, 2, 2, 1)) - m[0][1] * (c(1, 0, 2, 2) - c(1, 2, 2, 0))
        + m[0][2] * (c(1, 0, 2, 1) - c(1, 1, 2, 0));
    let k = 1.0 / det;
    [
        [(c(1, 1, 2, 2) - c(1, 2, 2, 1)) * k, (c(0, 2, 2, 1) - c(0, 1, 2, 2)) * k, (c(0, 1, 1, 2) - c(0, 2, 1, 1)) * k],
        [(c(1, 2, 2, 0) - c(1, 0, 2, 2)) * k, (c(0, 0, 2, 2) - c(0, 2, 2, 0)) * k, (c(0, 2, 1, 0) - c(0, 0, 1, 2)) * k],
        [(c(1, 0, 2, 1) - c(1, 1, 2, 0)) * k, (c(0, 1, 2, 0) - c(0, 0, 2, 1)) * k, (c(0, 0, 1, 1) - c(0, 1, 1, 0)) * k],
    ]
}

fn srgb_decode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    r.copysign(v)
}
fn srgb_encode(v: f64) -> f64 {
    let a = v.abs();
    let r = if a <= 0.0031308 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    r.copysign(v)
}

const LAB_WHITE: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
const LAB_E: f64 = 216.0 / 24389.0;
const LAB_K: f64 = 24389.0 / 27.0;

fn lab_to_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (a / 500.0 + fy, fy - b / 200.0);
    let f = |v: f64| if v.powi(3) > LAB_E { v.powi(3) } else { (116.0 * v - 16.0) / LAB_K };
    let y = if l > LAB_K * LAB_E { fy.powi(3) } else { l / LAB_K };
    [f(fx) * LAB_WHITE[0], y, f(fz) * LAB_WHITE[2]]
}
fn xyz_to_lab(v: [f64; 3]) -> [f64; 3] {
    let f = |i: usize| {
        let t = v[i] / LAB_WHITE[i];
        if t > LAB_E { t.cbrt() } else { (LAB_K * t + 16.0) / 116.0 }
    };
    let (x, y, z) = (f(0), f(1), f(2));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn hsl_to_rgb([h, s, l]: [f64; 3]) -> [f64; 3] {
    let f = |n: f64| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}
fn rgb_to_hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((hi + lo) / 2.0, hi - lo);
    if d.abs() < 1e-9 {
        return [f64::NAN, 0.0, l];
    }
    let s = if l == 0.0 || l == 1.0 { 0.0 } else { (hi - l) / l.min(1.0 - l) };
    let h = if hi == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if hi == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h * 60.0, s, l]
}

fn to_polar([l, a, b]: [f64; 3], none_below: f64) -> [f64; 3] {
    let c = a.hypot(b);
    [l, c, if c < none_below { f64::NAN } else { b.atan2(a).to_degrees().rem_euclid(360.0) }]
}
fn from_polar([l, c, h]: [f64; 3]) -> [f64; 3] {
    let (s, k) = h.to_radians().sin_cos();
    [l, c * k, c * s]
}

impl Color {
    pub const TRANSPARENT: Color = Color::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Color = Color::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Color = Color::new(1.0, 1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }
    pub fn rgba8(r: u8, g: u8, b: u8, a: u8) -> Color {
        let f = |v: u8| v as f32 / 255.0;
        Color::new(f(r), f(g), f(b), f(a))
    }
    /// From `0xrrggbb`.
    pub fn hex(rgb: u32) -> Color {
        Color::rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }
    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    /// Multiplies the opacity.
    pub fn fade(self, k: f32) -> Color {
        Color { a: self.a * k, ..self }
    }
    pub fn is_opaque(&self) -> bool {
        self.a >= 1.0
    }
    pub fn is_transparent(&self) -> bool {
        self.a <= 0.0
    }
    /// The nearest 8-bit colour as red, green, blue and alpha.
    pub fn to_rgba8(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }
    /// The colour as a premultiplied pixel.
    pub fn to_pixel(self) -> u32 {
        let a = self.a.clamp(0.0, 1.0);
        let f = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
        f(self.r) | f(self.g) << 8 | f(self.b) << 16 | ((a * 255.0 + 0.5) as u32) << 24
    }
    pub fn from_pixel(p: u32) -> Color {
        let a = (p >> 24) as f32 / 255.0;
        let k = if a > 0.0 { 1.0 / (a * 255.0) } else { 0.0 };
        let f = |s: u32| ((p >> s) & 255) as f32 * k;
        Color::new(f(0), f(8), f(16), a)
    }
    /// How bright the colour looks, from 0 to 1.
    pub fn luminance(self) -> f32 {
        let f = |v: f32| srgb_decode(v.clamp(0.0, 1.0) as f64) as f32;
        0.2126 * f(self.r) + 0.7152 * f(self.g) + 0.0722 * f(self.b)
    }

    /// Converts components of another space. Lightness, saturation and the like
    /// run from 0 to 1 except for `Lab` and `Lch` (0 to 100); hues are in degrees;
    /// NaN stands for a missing component.
    pub fn from_space(space: ColorSpace, c: [f32; 3], a: f32) -> Color {
        use ColorSpace::*;
        let c = c.map(|v| if v.is_nan() { 0.0 } else { v as f64 });
        let linear = |m: &M3, v: [f64; 3]| apply(&invert(&SRGB_TO_XYZ), apply(m, v));
        let ok = |v: [f64; 3]| {
            let lms = apply(&invert(&OKLAB_FROM_LMS), v).map(|v| v.powi(3));
            apply(&invert(&LMS_FROM_SRGB), lms)
        };
        let d50 = |v: [f64; 3]| linear(&D50_TO_D65, v);
        let rgb = match space {
            Srgb => c,
            Hsl => hsl_to_rgb([c[0], c[1].max(0.0), c[2]]),
            Hwb => {
                let [h, w, b] = c;
                if w + b >= 1.0 { [w / (w + b); 3] } else { hsl_to_rgb([h, 1.0, 0.5]).map(|v| v * (1.0 - w - b) + w) }
            }
            _ => match space {
                SrgbLinear => c,
                DisplayP3 => linear(&P3_TO_XYZ, c.map(srgb_decode)),
                A98Rgb => linear(&A98_TO_XYZ, c.map(|v| v.abs().powf(563.0 / 256.0).copysign(v))),
                ProPhotoRgb => {
                    let f = |v: f64| {
                        let a = v.abs();
                        (if a <= 16.0 / 512.0 { a / 16.0 } else { a.powf(1.8) }).copysign(v)
                    };
                    d50(apply(&PROPHOTO_TO_XYZ_D50, c.map(f)))
                }
                Rec2020 => {
                    let (al, be) = (1.09929682680944, 0.018053968510807);
                    let f = |v: f64| {
                        let a = v.abs();
                        (if a < be * 4.5 { a / 4.5 } else { ((a + al - 1.0) / al).powf(1.0 / 0.45) }).copysign(v)
                    };
                    linear(&REC2020_TO_XYZ, c.map(f))
                }
                XyzD50 => d50(c),
                XyzD65 => apply(&invert(&SRGB_TO_XYZ), c),
                Lab => d50(lab_to_xyz(c)),
                Lch => d50(lab_to_xyz(from_polar(c))),
                Oklab => ok(c),
                _ => ok(from_polar(c)),
            }
            .map(srgb_encode),
        };
        let [r, g, b] = rgb.map(|v| v as f32);
        Color { r, g, b, a: if a.is_nan() { 0.0 } else { a } }
    }

    /// The components in another space. The hue of a grey is NaN.
    pub fn to_space(self, space: ColorSpace) -> [f32; 3] {
        use ColorSpace::*;
        let c = [self.r, self.g, self.b].map(|v| v as f64);
        let lin = c.map(srgb_decode);
        let xyz = apply(&SRGB_TO_XYZ, lin);
        let d50 = || apply(&invert(&D50_TO_D65), xyz);
        let ok = || apply(&OKLAB_FROM_LMS, apply(&LMS_FROM_SRGB, lin).map(f64::cbrt));
        let out = match space {
            Srgb => c,
            SrgbLinear => lin,
            DisplayP3 => apply(&invert(&P3_TO_XYZ), xyz).map(srgb_encode),
            A98Rgb => apply(&invert(&A98_TO_XYZ), xyz).map(|v| v.abs().powf(256.0 / 563.0).copysign(v)),
            ProPhotoRgb => apply(&invert(&PROPHOTO_TO_XYZ_D50), d50()).map(|v| {
                let a = v.abs();
                (if a < 1.0 / 512.0 { a * 16.0 } else { a.powf(1.0 / 1.8) }).copysign(v)
            }),
            Rec2020 => apply(&invert(&REC2020_TO_XYZ), xyz).map(|v| {
                let a = v.abs();
                let (al, be) = (1.09929682680944, 0.018053968510807);
                (if a < be { a * 4.5 } else { al * a.powf(0.45) - (al - 1.0) }).copysign(v)
            }),
            XyzD50 => d50(),
            XyzD65 => xyz,
            Lab => xyz_to_lab(d50()),
            Lch => to_polar(xyz_to_lab(d50()), 0.015),
            Oklab => ok(),
            Oklch => to_polar(ok(), 4e-5),
            Hsl => rgb_to_hsl(c),
            Hwb => [rgb_to_hsl(c)[0], c[0].min(c[1]).min(c[2]), 1.0 - c[0].max(c[1]).max(c[2])],
        };
        out.map(|v| v as f32)
    }

    /// Mixes two colours in a colour space, as `color-mix()` and gradients do.
    pub fn mix(self, other: Color, t: f32, space: ColorSpace, hue: HueMode) -> Color {
        if space == ColorSpace::Srgb {
            let a = self.a + (other.a - self.a) * t;
            if a <= 0.0 {
                return Color::new(
                    self.r + (other.r - self.r) * t,
                    self.g + (other.g - self.g) * t,
                    self.b + (other.b - self.b) * t,
                    0.0,
                );
            }
            let f = |x: f32, y: f32| (x * self.a * (1.0 - t) + y * other.a * t) / a;
            return Color::new(f(self.r, other.r), f(self.g, other.g), f(self.b, other.b), a);
        }
        let (p, q) = (self.to_space(space), other.to_space(space));
        mix_components(space, hue, (p, self.a), (q, other.a), t)
    }
}

/// Mixes components already in `space`; NaN components take the other's value.
pub fn mix_components(space: ColorSpace, hue: HueMode, p: ([f32; 3], f32), q: ([f32; 3], f32), t: f32) -> Color {
    let (c, a) = mix_in_space(space, hue, p, q, t);
    Color::from_space(space, c, if a.is_nan() { 1.0 } else { a })
}

/// The same, giving the components of the result.
pub fn mix_in_space(
    space: ColorSpace,
    hue: HueMode,
    p: ([f32; 3], f32),
    q: ([f32; 3], f32),
    t: f32,
) -> ([f32; 3], f32) {
    let ((mut c1, mut a1), (mut c2, mut a2)) = (p, q);
    let fill = |x: &mut f32, y: &mut f32| {
        if x.is_nan() {
            *x = *y;
        } else if y.is_nan() {
            *y = *x;
        }
    };
    for i in 0..3 {
        fill(&mut c1[i], &mut c2[i]);
    }
    fill(&mut a1, &mut a2);
    let a = if a1.is_nan() { f32::NAN } else { a1 + (a2 - a1) * t };
    let mut out = [0.0; 3];
    for i in 0..3 {
        let (mut x, y) = (c1[i], c2[i]);
        if Some(i) == space.hue_index() {
            if x.is_nan() {
                out[i] = f32::NAN;
                continue;
            }
            x = x.rem_euclid(360.0);
            let mut d = y.rem_euclid(360.0) - x;
            match hue {
                HueMode::Shorter => {
                    d -= if d > 180.0 {
                        360.0
                    } else if d < -180.0 {
                        -360.0
                    } else {
                        0.0
                    }
                }
                HueMode::Longer => {
                    if d > 0.0 && d < 180.0 {
                        d -= 360.0;
                    } else if d > -180.0 && d <= 0.0 {
                        d += 360.0;
                    }
                }
                HueMode::Increasing => d += if d < 0.0 { 360.0 } else { 0.0 },
                HueMode::Decreasing => d -= if d > 0.0 { 360.0 } else { 0.0 },
            }
            out[i] = (x + d * t).rem_euclid(360.0);
        } else {
            let (w1, w2) = if a.is_nan() { (1.0, 1.0) } else { (a1, a2) };
            let k = if a.is_nan() { 1.0 } else { a };
            out[i] = if k > 0.0 { (x * w1 * (1.0 - t) + y * w2 * t) / k } else { x + (y - x) * t };
        }
    }
    (out, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(c: Color, want: [f32; 3]) {
        let got = [c.r, c.g, c.b];
        assert!((0..3).all(|i| (got[i] - want[i]).abs() < 0.002), "{got:?} instead of {want:?}");
    }

    /// What Chromium computes for the same colours.
    #[test]
    fn agrees_with_chromium() {
        use ColorSpace::*;
        for (space, c, want) in [
            (Lab, [46.2775, -47.5621, 48.5837], [-0.00083, 0.501984, 0.00004]),
            (Lab, [60.0, 20.0, -30.0], [0.625429, 0.523333, 0.776166]),
            (Lch, [50.0, 50.0, 270.0], [0.210076, 0.478056, 0.802191]),
            (Oklch, [0.7, 0.1, 200.0], [0.251614, 0.694282, 0.717111]),
            (Oklab, [0.6, 0.1, 0.1], [0.76461, 0.3765, 0.18159]),
            (Hsl, [120.0, 1.0, 0.25], [0.0, 0.5, 0.0]),
            (Hwb, [0.0, 0.2, 0.2], [0.8, 0.2, 0.2]),
            (DisplayP3, [0.8, 0.3, 0.4], [0.866686, 0.250168, 0.393468]),
            (A98Rgb, [0.8, 0.3, 0.4], [0.920033, 0.294948, 0.404244]),
            (ProPhotoRgb, [0.6, 0.3, 0.4], [0.837183, 0.245937, 0.487165]),
            (Rec2020, [0.6, 0.3, 0.4], [0.756745, 0.298178, 0.457095]),
            (XyzD50, [0.3, 0.3, 0.2], [0.631765, 0.573002, 0.52098]),
            (XyzD65, [0.3, 0.3, 0.2], [0.673561, 0.566064, 0.445379]),
            (SrgbLinear, [0.3, 0.2, 0.1], [0.583889, 0.484543, 0.349222]),
        ] {
            println!("{space:?}");
            near(Color::from_space(space, c, 1.0), want);
        }
    }

    #[test]
    fn round_trips() {
        use ColorSpace::*;
        let c = Color::rgba8(200, 30, 120, 255);
        for s in [SrgbLinear, DisplayP3, A98Rgb, ProPhotoRgb, Rec2020, XyzD50, XyzD65, Lab, Oklab, Lch, Oklch, Hsl, Hwb]
        {
            let d = Color::from_space(s, c.to_space(s), 1.0);
            assert_eq!(d.to_rgba8(), c.to_rgba8(), "{s:?}");
        }
    }

    /// The results of `color-mix()` in Chromium.
    #[test]
    fn mixes_like_chromium() {
        use ColorSpace::*;
        use HueMode::*;
        let (red, blue, green) = (Color::hex(0xff0000), Color::hex(0x0000ff), Color::hex(0x008000));
        let (pink, gold) = (Color::rgba8(200, 30, 120, 255), Color::hex(0xffd700));
        for (a, b, t, space, hue, want) in [
            (red, blue, 0.5, Oklab, Shorter, [0.550402, 0.325634, 0.636508]),
            (red, blue, 0.5, Oklch, Shorter, [0.729868, -0.174249, 0.760128]),
            // White has no hue, so the other colour's is used throughout.
            (Color::WHITE, blue, 0.5, Oklch, Shorter, [0.452849, 0.63809, 1.03604]),
            (red, blue, 0.5, Hsl, Shorter, [1.0, 0.0, 1.0]),
            (red, green, 0.3, Lch, Longer, [0.788811, 0.194987, 0.899324]),
            (pink, gold, 0.5, Lab, Shorter, [0.90993, 0.529606, 0.354776]),
            (pink, gold, 0.5, Oklch, Increasing, [1.01919, 0.449947, 0.100603]),
        ] {
            println!("{space:?}");
            near(a.mix(b, t, space, hue), want);
        }
        let half = red.with_alpha(0.0).mix(blue, 0.5, Srgb, Shorter);
        near(half, [0.0, 0.0, 1.0]);
        assert_eq!(half.a, 0.5);
    }
}
