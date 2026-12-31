//! Arithmetic on premultiplied pixels and the blend modes built from it.
//!
//! A pixel is a `u32` holding red in the lowest and alpha in the highest byte,
//! with the colour channels multiplied by alpha.

/// Multiplies all four channels by `a / 255`, correctly rounded.
#[inline(always)]
pub const fn mul(p: u32, a: u32) -> u32 {
    let rb = (p & 0x00ff_00ff) * a + 0x0080_0080;
    let ga = ((p >> 8) & 0x00ff_00ff) * a + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
    let ga = (ga + ((ga >> 8) & 0x00ff_00ff)) & 0xff00_ff00;
    rb | ga
}

#[inline(always)]
pub const fn alpha(p: u32) -> u32 {
    p >> 24
}

/// `src` in front of `dst`.
#[inline(always)]
pub const fn over(dst: u32, src: u32) -> u32 {
    src + mul(dst, 255 - alpha(src))
}

/// `a * b / 255`, correctly rounded.
#[inline(always)]
pub const fn mul8(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

/// Weighted mean of two pixels; `t` runs from 0 to 256.
#[inline(always)]
pub const fn lerp(a: u32, b: u32, t: u32) -> u32 {
    let s = 256 - t;
    let rb = ((a & 0x00ff_00ff) * s + (b & 0x00ff_00ff) * t + 0x0080_0080) >> 8;
    let ga = ((a >> 8) & 0x00ff_00ff) * s + ((b >> 8) & 0x00ff_00ff) * t + 0x0080_0080;
    (rb & 0x00ff_00ff) | (ga & 0xff00_ff00)
}

/// How a layer or shape combines with what is behind it: the CSS blend modes and
/// the operators of the canvas `globalCompositeOperation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum BlendMode {
    #[default]
    SourceOver,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// Adds up, clamping at white.
    Plus,
    SourceIn,
    SourceOut,
    SourceAtop,
    DestinationOver,
    DestinationIn,
    DestinationOut,
    DestinationAtop,
    Xor,
    Copy,
}

impl BlendMode {
    /// Parses the names used by CSS and canvas.
    pub fn from_name(name: &str) -> Option<BlendMode> {
        use BlendMode::*;
        Some(match name {
            "normal" | "source-over" => SourceOver,
            "multiply" => Multiply,
            "screen" => Screen,
            "overlay" => Overlay,
            "darken" => Darken,
            "lighten" => Lighten,
            "color-dodge" => ColorDodge,
            "color-burn" => ColorBurn,
            "hard-light" => HardLight,
            "soft-light" => SoftLight,
            "difference" => Difference,
            "exclusion" => Exclusion,
            "hue" => Hue,
            "saturation" => Saturation,
            "color" => Color,
            "luminosity" => Luminosity,
            "plus-lighter" | "lighter" => Plus,
            "source-in" => SourceIn,
            "source-out" => SourceOut,
            "source-atop" => SourceAtop,
            "destination-over" => DestinationOver,
            "destination-in" => DestinationIn,
            "destination-out" => DestinationOut,
            "destination-atop" => DestinationAtop,
            "xor" => Xor,
            "copy" => Copy,
            _ => return None,
        })
    }

    /// The name that a canvas uses.
    pub fn name(self) -> &'static str {
        use BlendMode::*;
        match self {
            SourceOver => "source-over",
            Multiply => "multiply",
            Screen => "screen",
            Overlay => "overlay",
            Darken => "darken",
            Lighten => "lighten",
            ColorDodge => "color-dodge",
            ColorBurn => "color-burn",
            HardLight => "hard-light",
            SoftLight => "soft-light",
            Difference => "difference",
            Exclusion => "exclusion",
            Hue => "hue",
            Saturation => "saturation",
            Color => "color",
            Luminosity => "luminosity",
            Plus => "lighter",
            SourceIn => "source-in",
            SourceOut => "source-out",
            SourceAtop => "source-atop",
            DestinationOver => "destination-over",
            DestinationIn => "destination-in",
            DestinationOut => "destination-out",
            DestinationAtop => "destination-atop",
            Xor => "xor",
            Copy => "copy",
        }
    }

    /// Whether pixels that the source leaves transparent change nonetheless.
    pub fn affects_everything(self) -> bool {
        use BlendMode::*;
        matches!(self, SourceIn | SourceOut | DestinationIn | DestinationAtop | Copy)
    }

    /// Blends one pixel.
    pub fn blend(self, d: u32, s: u32) -> u32 {
        use BlendMode::*;
        let (sa, da) = (alpha(s), alpha(d));
        match self {
            SourceOver => over(d, s),
            DestinationOver => over(s, d),
            SourceIn => mul(s, da),
            SourceOut => mul(s, 255 - da),
            SourceAtop => add(mul(s, da), mul(d, 255 - sa)),
            DestinationIn => mul(d, sa),
            DestinationOut => mul(d, 255 - sa),
            DestinationAtop => add(mul(d, sa), mul(s, 255 - da)),
            Xor => add(mul(s, 255 - da), mul(d, 255 - sa)),
            Copy => s,
            Plus => add(s, d),
            _ if sa == 0 => d,
            _ if da == 0 => s,
            Multiply => separable(d, s, |b, s| b * s),
            Screen => separable(d, s, |b, s| b + s - b * s),
            Overlay => separable(d, s, |b, s| hard_light(s, b)),
            Darken => separable(d, s, f32::min),
            Lighten => separable(d, s, f32::max),
            ColorDodge => separable(d, s, |b, s| {
                if b == 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }),
            ColorBurn => separable(d, s, |b, s| {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }),
            HardLight => separable(d, s, hard_light),
            SoftLight => separable(d, s, |b, s| {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let c = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                    b + (2.0 * s - 1.0) * (c - b)
                }
            }),
            Difference => separable(d, s, |b, s| (b - s).abs()),
            Exclusion => separable(d, s, |b, s| b + s - 2.0 * b * s),
            Hue => whole(d, s, |b, s| set_luminosity(set_saturation(s, saturation(b)), luminosity(b))),
            Saturation => whole(d, s, |b, s| set_luminosity(set_saturation(b, saturation(s)), luminosity(b))),
            Color => whole(d, s, |b, s| set_luminosity(s, luminosity(b))),
            Luminosity => whole(d, s, |b, s| set_luminosity(b, luminosity(s))),
        }
    }
}

/// Adds the channels, clamping each at 255.
#[inline]
pub fn add(a: u32, b: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        out |= (((a >> shift) & 255) + ((b >> shift) & 255)).min(255) << shift;
    }
    out
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b * 2.0 * s
    } else {
        let s = 2.0 * s - 1.0;
        b + s - b * s
    }
}

fn unpack(p: u32) -> ([f32; 3], f32) {
    let a = alpha(p) as f32 / 255.0;
    let k = if a > 0.0 { 1.0 / (255.0 * a) } else { 0.0 };
    ([0, 8, 16].map(|s| (((p >> s) & 255) as f32 * k).min(1.0)), a)
}

/// The general formula: where only one of the two is present it shows as is, and
/// where both are, `mix` decides.
fn whole(d: u32, s: u32, mix: impl Fn([f32; 3], [f32; 3]) -> [f32; 3]) -> u32 {
    let ((cb, ab), (cs, a_s)) = (unpack(d), unpack(s));
    let m = mix(cb, cs);
    let a = a_s + ab - a_s * ab;
    let mut out = ((a * 255.0 + 0.5) as u32) << 24;
    for i in 0..3 {
        let c = a_s * (1.0 - ab) * cs[i] + ab * (1.0 - a_s) * cb[i] + a_s * ab * m[i];
        out |= ((c.clamp(0.0, a) * 255.0 + 0.5) as u32) << (i * 8);
    }
    out
}

fn separable(d: u32, s: u32, mix: impl Fn(f32, f32) -> f32) -> u32 {
    whole(d, s, |b, s| [mix(b[0], s[0]), mix(b[1], s[1]), mix(b[2], s[2])])
}

fn luminosity(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}
fn saturation(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}
fn set_luminosity(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - luminosity(c);
    let c = c.map(|v| v + d);
    let (lum, lo, hi) = (luminosity(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    let mut out = c;
    if lo < 0.0 {
        out = out.map(|v| lum + (v - lum) * lum / (lum - lo));
    }
    if hi > 1.0 {
        out = out.map(|v| lum + (v - lum) * (1.0 - lum) / (hi - lum));
    }
    out
}
fn set_saturation(c: [f32; 3], s: f32) -> [f32; 3] {
    let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if hi > lo { c.map(|v| (v - lo) * s / (hi - lo)) } else { [0.0; 3] }
}

// ---- rows --------------------------------------------------------------------

/// Paints a colour over a row, evenly covered.
#[inline]
pub fn fill_row(dst: &mut [u32], color: u32, coverage: u8) {
    let c = if coverage == 255 { color } else { mul(color, coverage as u32) };
    let inv = 255 - alpha(c);
    if inv == 0 {
        dst.fill(c);
    } else if c != 0 {
        for d in dst {
            *d = c + mul(*d, inv);
        }
    }
}

/// Paints a colour over a row with the coverage of every pixel given.
#[inline]
pub fn mask_row(dst: &mut [u32], color: u32, coverage: &[u8]) {
    for (d, &m) in dst.iter_mut().zip(coverage) {
        let c = mul(color, m as u32);
        *d = c + mul(*d, 255 - alpha(c));
    }
}

/// Paints a row of pixels over another, evenly covered.
#[inline]
pub fn copy_row(dst: &mut [u32], src: &[u32], coverage: u8) {
    if coverage == 255 {
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = over(*d, s);
        }
    } else {
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = over(*d, mul(s, coverage as u32));
        }
    }
}

/// Paints a row of pixels over another with the coverage of every pixel given.
#[inline]
pub fn mask_copy_row(dst: &mut [u32], src: &[u32], coverage: &[u8]) {
    for ((d, &s), &m) in dst.iter_mut().zip(src).zip(coverage) {
        *d = over(*d, mul(s, m as u32));
    }
}

/// The same for any mode: the result fades from the old to the new pixel with
/// the coverage.
pub fn blend_row(mode: BlendMode, dst: &mut [u32], src: &[u32], coverage: impl Fn(usize) -> u8) {
    for (i, (d, &s)) in dst.iter_mut().zip(src).enumerate() {
        let m = coverage(i) as u32;
        if m == 0 {
            continue;
        }
        let r = mode.blend(*d, s);
        *d = if m == 255 { r } else { add(mul(r, m), mul(*d, 255 - m)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplies_exactly() {
        for a in 0..=255u32 {
            for b in 0..=255u32 {
                let want = (a as f64 * b as f64 / 255.0 + 0.5).floor() as u32;
                assert_eq!(mul(a * 0x0101_0101, b), want * 0x0101_0101);
                assert_eq!(mul8(a, b), want);
            }
        }
    }

    #[test]
    fn lerp_has_exact_ends() {
        let (a, b) = (0x12_34_56_78, 0xff_00_80_fe);
        assert_eq!((lerp(a, b, 0), lerp(a, b, 256)), (a, b));
    }

    #[test]
    fn modes() {
        let (red, blue) = (0xff00_00ff, 0xffff_0000);
        assert_eq!(BlendMode::Multiply.blend(red, blue), 0xff00_0000);
        assert_eq!(BlendMode::Screen.blend(red, blue), 0xffff_00ff);
        assert_eq!(BlendMode::Difference.blend(red, red), 0xff00_0000);
        assert_eq!(BlendMode::Xor.blend(red, blue), 0);
        assert_eq!(BlendMode::SourceAtop.blend(0, blue), 0);
        // A half transparent source shows half of the blended colour.
        let half = 0x8080_0000;
        assert_eq!(BlendMode::Multiply.blend(0xffff_ffff, half), 0xffff_7f7f);
        for m in [BlendMode::Hue, BlendMode::Color, BlendMode::Luminosity, BlendMode::SoftLight] {
            assert_eq!(m.blend(0, blue), blue);
            assert_eq!(m.blend(red, 0), red);
        }
    }
}
