//! What shapes are filled with: colours, gradients and repeated images.

use crate::blend;
use crate::color::*;
use crate::geom::*;
use crate::image::Image;
use crate::raster::floor;
use std::f32::consts::TAU;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Color),
    Gradient(Arc<Gradient>),
    Pattern(Pattern),
}

impl From<Color> for Paint {
    fn from(c: Color) -> Paint {
        Paint::Color(c)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub at: f32,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Linear {
        from: Point,
        to: Point,
    },
    /// Between two circles.
    Radial {
        from: Point,
        r0: f32,
        to: Point,
        r1: f32,
    },
    /// Around a point, clockwise from the direction `angle` (0 is to the right).
    Conic {
        center: Point,
        angle: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub shape: Shape,
    /// In ascending order.
    pub stops: Vec<Stop>,
    pub repeat: bool,
    pub space: ColorSpace,
    pub hue: HueMode,
    /// Whether colours are weighted by their opacity (CSS) or not (canvas, SVG).
    pub premultiplied: bool,
    pub transform: Transform,
}

impl Gradient {
    pub fn new(shape: Shape, stops: Vec<Stop>) -> Gradient {
        Gradient {
            shape,
            stops,
            repeat: false,
            space: ColorSpace::Srgb,
            hue: HueMode::Shorter,
            premultiplied: true,
            transform: Transform::IDENTITY,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Sampling {
    /// Blends neighbouring pixels.
    #[default]
    Smooth,
    /// Takes the nearest pixel, for pixel art.
    Pixelated,
}

/// What an image shows beyond its edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Extend {
    /// The colour of the edge.
    #[default]
    Pad,
    Repeat,
    /// Nothing.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub image: Image,
    /// From pixels of the image to the coordinates of the shape.
    pub transform: Transform,
    pub x: Extend,
    pub y: Extend,
    pub sampling: Sampling,
}

// ---- shading -----------------------------------------------------------------

/// A paint made ready for a transform: computes rows of pixels.
pub(crate) enum Shader {
    Solid(u32),
    Linear { ramp: Ramp, dx: f32, dy: f32, start: f32 },
    Radial { ramp: Ramp, inverse: Transform, from: Point, r0: f32, d: Point, dr: f32 },
    Conic { ramp: Ramp, inverse: Transform, center: Point, angle: f32 },
    Image(ImageShader),
}

impl Shader {
    /// `None` if there is nothing to see.
    pub fn new(paint: &Paint, m: &Transform, alpha: f32) -> Option<Shader> {
        match paint {
            Paint::Color(c) => {
                let p = c.fade(alpha).to_pixel();
                (p != 0).then_some(Shader::Solid(p))
            }
            Paint::Pattern(p) => Some(Shader::Image(ImageShader::new(p, m, alpha)?)),
            Paint::Gradient(g) => {
                let last = g.stops.last()?;
                let solid = |c: Color| Shader::new(&Paint::Color(c), m, alpha);
                if g.stops.len() == 1 {
                    return solid(last.color);
                }
                let inverse = m.then_inner(&g.transform).invert()?;
                let ramp = Ramp::new(g, alpha);
                Some(match g.shape {
                    Shape::Linear { from, to } => {
                        let d = to - from;
                        let len = d.dot(d);
                        if len <= 0.0 {
                            return solid(last.color);
                        }
                        let t = |p: Point| (inverse.apply(p) - from).dot(d) / len;
                        let start = t(pt(0.5, 0.5));
                        let i = inverse;
                        let (dx, dy) = (pt(i.a, i.b).dot(d) / len, pt(i.c, i.d).dot(d) / len);
                        // Rounding errors would keep straight gradients from being
                        // recognised as such.
                        let tiny = (dx.abs() + dy.abs()) * 1e-6;
                        let f = |v: f32| if v.abs() <= tiny { 0.0 } else { v };
                        Shader::Linear { ramp, dx: f(dx), dy: f(dy), start }
                    }
                    Shape::Radial { from, r0, to, r1 } => {
                        if from == to && r0 == r1 {
                            return solid(last.color);
                        }
                        Shader::Radial { ramp, inverse, from, r0, d: to - from, dr: r1 - r0 }
                    }
                    Shape::Conic { center, angle } => Shader::Conic { ramp, inverse, center, angle },
                })
            }
        }
    }

    /// Computes the pixels of a row from `x` on.
    pub fn row(&self, x: i32, y: i32, out: &mut [u32]) {
        let center = pt(x as f32 + 0.5, y as f32 + 0.5);
        match self {
            Shader::Solid(c) => out.fill(*c),
            Shader::Image(i) => i.row(x, y, out),
            Shader::Linear { ramp, dx, dy, start } => {
                let t = start + dy * y as f32;
                if *dx == 0.0 {
                    out.fill(ramp.at(t, &mut 0));
                } else {
                    ramp.line(t, *dx, x, out);
                }
            }
            Shader::Radial { ramp, inverse, from, r0, d, dr } => {
                let start = inverse.apply(center) - *from;
                let step = pt(inverse.a, inverse.b);
                let mut hint = 0;
                if *d == Point::ZERO {
                    let k = 1.0 / dr;
                    for (i, o) in out.iter_mut().enumerate() {
                        let p = start + step * i as f32;
                        *o = ramp.at((p.dot(p).sqrt() - r0) * k, &mut hint);
                    }
                    return;
                }
                let a = d.dot(*d) - dr * dr;
                for (i, o) in out.iter_mut().enumerate() {
                    let p = start + step * i as f32;
                    let (b, c) = (p.dot(*d) + r0 * dr, p.dot(p) - r0 * r0);
                    let visible = |t: &f32| t.is_finite() && r0 + t * dr >= 0.0;
                    let t = if a.abs() < 1e-6 {
                        Some(c / (2.0 * b)).filter(visible)
                    } else {
                        let root = (b * b - a * c).sqrt();
                        let (t0, t1) = ((b + root) / a, (b - root) / a);
                        Some(t0.max(t1)).filter(visible).or(Some(t0.min(t1)).filter(visible))
                    };
                    *o = t.map_or(0, |t| ramp.at(t, &mut hint));
                }
            }
            Shader::Conic { ramp, inverse, center: c, angle } => {
                let start = inverse.apply(center) - *c;
                let step = pt(inverse.a, inverse.b);
                let mut hint = 0;
                for (i, o) in out.iter_mut().enumerate() {
                    let p = start + step * i as f32;
                    *o = ramp.at(((p.y.atan2(p.x) - angle) / TAU).rem_euclid(1.0), &mut hint);
                }
            }
        }
    }
}

/// The colours of a gradient as pieces that change linearly.
pub(crate) struct Ramp {
    pieces: Vec<Piece>,
    first: f32,
    last: f32,
    repeat: bool,
}

struct Piece {
    end: f32,
    /// Colour at position 0 and its change up to position 1, premultiplied, from
    /// 0 to 255.
    base: [f32; 4],
    slope: [f32; 4],
}

impl Ramp {
    fn new(g: &Gradient, alpha: f32) -> Ramp {
        let mut pieces = Vec::with_capacity(g.stops.len() + 1);
        let color = |c: Color| {
            let a = (c.a * alpha).clamp(0.0, 1.0);
            let f = |v: f32| v.clamp(0.0, 1.0) * a * 255.0;
            [f(c.r), f(c.g), f(c.b), a * 255.0]
        };
        let mut push = |a: f32, ca: [f32; 4], b: f32, cb: [f32; 4]| {
            let k = if b > a { 1.0 / (b - a) } else { 0.0 };
            let slope = std::array::from_fn(|i| (cb[i] - ca[i]) * k);
            let base = std::array::from_fn(|i| ca[i] - slope[i] * a);
            pieces.push(Piece { end: b, base, slope });
        };
        let (first, last) = (g.stops[0], g.stops[g.stops.len() - 1]);
        if !g.repeat {
            push(f32::MIN, color(first.color), first.at, color(first.color));
        }
        for w in g.stops.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b.at <= a.at {
                continue;
            }
            // Pieces that are not linear in premultiplied sRGB are approximated.
            let linear = g.space == ColorSpace::Srgb && (g.premultiplied || a.color.a == b.color.a);
            let n = if linear || a.color == b.color { 1 } else { 24 };
            let at = |i: usize| {
                let t = i as f32 / n as f32;
                let c = if i == 0 {
                    a.color
                } else if i == n {
                    b.color
                } else if g.premultiplied {
                    a.color.mix(b.color, t, g.space, g.hue)
                } else {
                    let opaque = a.color.with_alpha(1.0).mix(b.color.with_alpha(1.0), t, g.space, g.hue);
                    opaque.with_alpha(a.color.a + (b.color.a - a.color.a) * t)
                };
                (a.at + (b.at - a.at) * t, color(c))
            };
            for i in 0..n {
                let ((p, cp), (q, cq)) = (at(i), at(i + 1));
                push(p, cp, q, cq);
            }
        }
        push(last.at, color(last.color), f32::INFINITY, color(last.color));
        // A repeating gradient without extent shows the average, which its last
        // colour stands for.
        let repeat = g.repeat && last.at > first.at;
        Ramp { pieces, first: first.at, last: last.at, repeat }
    }

    /// The colours at `t + dx * x` and the positions that follow.
    fn line(&self, t: f32, dx: f32, x: i32, out: &mut [u32]) {
        let mut hint = 0;
        // Worked out from the pixel itself, so that it does not matter where a row
        // begins.
        let at = |i: usize| t + dx * (x + i as i32) as f32;
        if self.repeat {
            for (i, o) in out.iter_mut().enumerate() {
                *o = self.at(at(i), &mut hint);
            }
            return;
        }
        let mut i = 0;
        while i < out.len() {
            let k = self.find(at(i), hint);
            hint = k;
            let p = &self.pieces[k];
            // How far this piece goes: first a guess, then exactly.
            let (inside, edge): (&dyn Fn(usize) -> bool, f32) = if dx > 0.0 {
                (&|i| at(i) < p.end || k + 1 == self.pieces.len(), p.end)
            } else {
                (&|i| k == 0 || at(i) >= self.pieces[k - 1].end, if k > 0 { self.pieces[k - 1].end } else { f32::MIN })
            };
            let left = (out.len() - i) as f32;
            let mut end = i + ((edge - at(i)) / dx).clamp(1.0, left) as usize;
            while end < out.len() && inside(end) {
                end += 1;
            }
            while end > i + 1 && !inside(end - 1) {
                end -= 1;
            }
            let first = x + i as i32;
            for (n, o) in out[i..end].iter_mut().enumerate() {
                *o = p.color(t + dx * (first + n as i32) as f32);
            }
            i = end;
        }
    }

    #[inline]
    fn find(&self, t: f32, mut i: usize) -> usize {
        while i > 0 && t < self.pieces[i - 1].end {
            i -= 1;
        }
        while i + 1 < self.pieces.len() && t >= self.pieces[i].end {
            i += 1;
        }
        i
    }

    /// The colour at a position. `hint` is the piece used last, where the search
    /// starts.
    #[inline]
    fn at(&self, mut t: f32, hint: &mut usize) -> u32 {
        if self.repeat {
            t = self.first + (t - self.first).rem_euclid(self.last - self.first);
        }
        *hint = self.find(t, *hint);
        self.pieces[*hint].color(t)
    }
}

impl Piece {
    #[inline(always)]
    fn color(&self, t: f32) -> u32 {
        // Adding 2^23 leaves the rounded number in the lowest bits.
        let c = |i: usize| (self.base[i] + self.slope[i] * t + 8_388_608.0).to_bits() & 255;
        c(0) | c(1) << 8 | c(2) << 16 | c(3) << 24
    }
}

/// Pixels interpolated at a time.
const CHUNK: usize = 256;

/// Samples an image under a transform.
pub(crate) struct ImageShader {
    image: Image,
    /// From device pixels to pixels of the image.
    inverse: Transform,
    x: Extend,
    y: Extend,
    /// The image lies exactly on the pixels.
    whole: bool,
    smooth: bool,
    alpha: u32,
}

impl ImageShader {
    fn new(p: &Pattern, m: &Transform, alpha: f32) -> Option<ImageShader> {
        if p.image.is_empty() {
            return None;
        }
        let mut inverse = m.then_inner(&p.transform).invert()?;
        let mut image = p.image.clone();
        let smooth = p.sampling == Sampling::Smooth;
        if smooth {
            // Shrinks beforehand so that no pixel is skipped.
            let shrink = pt(inverse.a, inverse.b).length().max(pt(inverse.c, inverse.d).length());
            let level = if shrink > 1.01 { shrink.log2().ceil() as usize } else { 0 };
            if level > 0 {
                let small = image.mip(level).clone();
                let (sx, sy) =
                    (small.width() as f32 / image.width() as f32, small.height() as f32 / image.height() as f32);
                inverse = Transform::scale(sx, sy).then_inner(&inverse);
                image = small;
            }
        }
        let near = |v: f32| (v - v.round()).abs() < 1e-3;
        let whole = (inverse.a - 1.0).abs() < 1e-5
            && (inverse.d - 1.0).abs() < 1e-5
            && inverse.b.abs() < 1e-6
            && inverse.c.abs() < 1e-6
            && near(inverse.e)
            && near(inverse.f);
        let alpha = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        Some(ImageShader { image, inverse, x: p.x, y: p.y, whole, smooth, alpha })
    }

    fn row(&self, x: i32, y: i32, out: &mut [u32]) {
        if self.whole {
            self.copy(x + self.inverse.e.round() as i32, y + self.inverse.f.round() as i32, out);
        } else if self.smooth {
            self.interpolate(x, y, out);
        } else {
            self.nearest(x, y, out);
        }
        if self.alpha != 255 {
            for p in out {
                *p = blend::mul(*p, self.alpha);
            }
        }
    }

    fn copy(&self, x: i32, y: i32, out: &mut [u32]) {
        let (w, h) = (self.image.width() as i32, self.image.height() as i32);
        let Some(y) = wrap(y, h, self.y) else { return out.fill(0) };
        let row = self.image.row(y as u32);
        let mut i = 0;
        while i < out.len() {
            let sx = x + i as i32;
            let left = out.len() - i;
            let n = match self.x {
                Extend::Repeat => {
                    let s = sx.rem_euclid(w) as usize;
                    let n = left.min(row.len() - s);
                    out[i..i + n].copy_from_slice(&row[s..s + n]);
                    n
                }
                _ if sx < 0 => {
                    let n = left.min(-sx as usize);
                    out[i..i + n].fill(if self.x == Extend::Pad { row[0] } else { 0 });
                    n
                }
                _ if sx >= w => {
                    out[i..].fill(if self.x == Extend::Pad { row[row.len() - 1] } else { 0 });
                    left
                }
                _ => {
                    let n = left.min((w - sx) as usize);
                    out[i..i + n].copy_from_slice(&row[sx as usize..][..n]);
                    n
                }
            };
            i += n;
        }
    }

    fn nearest(&self, x: i32, y: i32, out: &mut [u32]) {
        let (w, h) = (self.image.width() as i32, self.image.height() as i32);
        let p = self.inverse.apply(pt(x as f32 + 0.5, y as f32 + 0.5));
        let (dx, dy) = (self.inverse.a, self.inverse.b);
        for (i, o) in out.iter_mut().enumerate() {
            let (sx, sy) = (p.x + dx * i as f32, p.y + dy * i as f32);
            let at = (wrap(floor(sx), w, self.x), wrap(floor(sy), h, self.y));
            *o = match at {
                (Some(x), Some(y)) => self.image.pixels()[(y * w + x) as usize],
                _ => 0,
            };
        }
    }

    fn interpolate(&self, x: i32, y: i32, out: &mut [u32]) {
        let (w, h) = (self.image.width() as i32, self.image.height() as i32);
        let p = self.inverse.apply(pt(x as f32 + 0.5, y as f32 + 0.5)) - pt(0.5, 0.5);
        let (dx, dy) = (self.inverse.a, self.inverse.b);
        // Positions with 8 fractional bits, rounded.
        let fixed = |v: f32| floor((v * 256.0 + 0.5).clamp(-1e9, 1e9));
        let pixels = self.image.pixels();
        if dy == 0.0 && dx.abs() <= 2.0 {
            // The same two rows for all pixels: mixes these first.
            let fy = fixed(p.y);
            let rows = [fy >> 8, (fy >> 8) + 1].map(|y| wrap(y, h, self.y).map(|y| self.image.row(y as u32)));
            let ty = (fy & 255) as u32;
            let mut mixed = [0u32; CHUNK * 2 + 2];
            let at = |i: usize| fixed(p.x + dx * i as f32);
            for (n, out) in out.chunks_mut(CHUNK).enumerate() {
                let (a, b) = (at(n * CHUNK) >> 8, at(n * CHUNK + out.len() - 1) >> 8);
                let (from, to) = (a.min(b), a.max(b) + 2);
                let inside = if from >= 0 && to <= w { Some(from as usize..to as usize) } else { None };
                let mixed = &mut mixed[..(to - from) as usize];
                match (rows, inside) {
                    ([Some(r0), Some(r1)], Some(cut)) => {
                        for ((m, a), b) in mixed.iter_mut().zip(&r0[cut.clone()]).zip(&r1[cut]) {
                            *m = blend::lerp(*a, *b, ty);
                        }
                    }
                    _ => {
                        for (i, m) in mixed.iter_mut().enumerate() {
                            let x = wrap(from + i as i32, w, self.x);
                            let get = |r: Option<&[u32]>| r.zip(x).map_or(0, |(r, x)| r[x as usize]);
                            *m = blend::lerp(get(rows[0]), get(rows[1]), ty);
                        }
                    }
                }
                for (i, o) in out.iter_mut().enumerate() {
                    let fx = at(n * CHUNK + i);
                    let k = ((fx >> 8) - from) as usize;
                    *o = blend::lerp(mixed[k], mixed[k + 1], (fx & 255) as u32);
                }
            }
            return;
        }
        let get = |x: i32, y: i32| match (wrap(x, w, self.x), wrap(y, h, self.y)) {
            (Some(x), Some(y)) => pixels[(y * w + x) as usize],
            _ => 0,
        };
        for (i, o) in out.iter_mut().enumerate() {
            let (fx, fy) = (fixed(p.x + dx * i as f32), fixed(p.y + dy * i as f32));
            let (x, y, tx, ty) = (fx >> 8, fy >> 8, (fx & 255) as u32, (fy & 255) as u32);
            let top = blend::lerp(get(x, y), get(x + 1, y), tx);
            let bottom = blend::lerp(get(x, y + 1), get(x + 1, y + 1), tx);
            *o = blend::lerp(top, bottom, ty);
        }
    }
}

#[inline]
fn wrap(v: i32, n: i32, extend: Extend) -> Option<i32> {
    match extend {
        Extend::Pad => Some(v.clamp(0, n - 1)),
        Extend::Repeat => Some(v.rem_euclid(n)),
        Extend::None => (v >= 0 && v < n).then_some(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(p: &Paint, y: i32, n: usize) -> Vec<u32> {
        let mut out = vec![0; n];
        Shader::new(p, &Transform::IDENTITY, 1.0).unwrap().row(0, y, &mut out);
        out
    }
    fn stops(list: &[(f32, u32)]) -> Vec<Stop> {
        list.iter().map(|&(at, c)| Stop { at, color: Color::hex(c) }).collect()
    }

    #[test]
    fn linear_gradients() {
        let shape = Shape::Linear { from: pt(0.0, 0.0), to: pt(4.0, 0.0) };
        let mut g = Gradient::new(shape, stops(&[(0.0, 0x000000), (1.0, 0xff0000)]));
        let red = |v: &[u32]| v.iter().map(|p| p & 255).collect::<Vec<_>>();
        assert_eq!(red(&row(&Paint::Gradient(Arc::new(g.clone())), 0, 6)), [32, 96, 159, 223, 255, 255]);
        g.repeat = true;
        assert_eq!(red(&row(&Paint::Gradient(Arc::new(g.clone())), 0, 6)), [32, 96, 159, 223, 32, 96]);
        // A hard edge in the middle.
        g.stops = stops(&[(0.0, 0), (0.5, 0), (0.5, 0xff0000), (1.0, 0xff0000)]);
        assert_eq!(red(&row(&Paint::Gradient(Arc::new(g)), 0, 5)), [0, 0, 255, 255, 0]);
    }

    #[test]
    fn radial_gradients() {
        let c = pt(3.5, 0.5);
        let shape = Shape::Radial { from: c, r0: 0.0, to: c, r1: 3.0 };
        let g = Gradient::new(shape, stops(&[(0.0, 0x000000), (1.0, 0xff0000)]));
        let want = [255, 170, 85, 0, 85, 170, 255];
        assert_eq!(row(&Paint::Gradient(Arc::new(g.clone())), 0, 7).iter().map(|p| p & 255).collect::<Vec<_>>(), want);
        // The general formula agrees when the centres nearly coincide.
        let shape = Shape::Radial { from: c, r0: 0.0, to: pt(3.5001, 0.5), r1: 3.0 };
        let got = row(&Paint::Gradient(Arc::new(Gradient { shape, ..g })), 0, 7);
        assert!(got.iter().zip(want).all(|(p, w)| (p & 255).abs_diff(w) <= 1), "{got:x?}");
    }

    #[test]
    fn patterns() {
        let image = Image::new(2, 1, vec![0xff00_0000, 0xff00_0080]);
        let p = |x, sampling, scale| {
            Paint::Pattern(Pattern {
                image: image.clone(),
                transform: Transform::scale(scale, 1.0),
                x,
                y: Extend::Pad,
                sampling,
            })
        };
        let red = |p: &Paint| row(p, 0, 6).iter().map(|p| p & 255).collect::<Vec<_>>();
        assert_eq!(red(&p(Extend::Repeat, Sampling::Smooth, 1.0)), [0, 128, 0, 128, 0, 128]);
        assert_eq!(red(&p(Extend::Pad, Sampling::Smooth, 1.0)), [0, 128, 128, 128, 128, 128]);
        assert_eq!(row(&p(Extend::None, Sampling::Smooth, 1.0), 0, 4)[2..], [0, 0]);
        assert_eq!(red(&p(Extend::Repeat, Sampling::Pixelated, 2.0)), [0, 0, 128, 128, 0, 0]);
        assert_eq!(red(&p(Extend::Pad, Sampling::Smooth, 2.0)), [0, 32, 96, 128, 128, 128]);
    }
}
