//! Coverage bitmaps: clips, glyphs and shadows.

use crate::geom::*;
use crate::path::*;
use crate::raster::*;
use std::sync::Arc;

/// Coverage of the pixels of a rectangle; everything outside counts as empty.
#[derive(Clone, Debug, Default)]
pub struct Mask {
    pub bounds: IRect,
    pub data: Vec<u8>,
}

/// Coverage of a stretch of pixels.
pub enum Cover<'a> {
    Nothing,
    All,
    Some(&'a [u8]),
}

impl Mask {
    pub fn new(bounds: IRect) -> Mask {
        Mask { bounds, data: vec![0; bounds.area()] }
    }

    /// The coverage of a path within `clip`.
    pub fn from_path(path: &Path, m: &Transform, rule: FillRule, clip: IRect, raster: &mut Rasterizer) -> Mask {
        raster.begin();
        raster.path(path, m);
        let mut mask = Mask::new(raster.bounds().intersect(&clip));
        let b = mask.bounds;
        raster.sweep(rule, b, |y, x, s| {
            let row = &mut mask.row_mut(y)[(x - b.x0) as usize..];
            match s {
                Span::Run(n, c) => row[..n].fill(c),
                Span::Mask(m) => row[..m.len()].copy_from_slice(m),
            }
        });
        mask
    }

    pub fn row(&self, y: i32) -> &[u8] {
        let w = self.bounds.width() as usize;
        &self.data[(y - self.bounds.y0) as usize * w..][..w]
    }
    pub fn row_mut(&mut self, y: i32) -> &mut [u8] {
        let w = self.bounds.width() as usize;
        &mut self.data[(y - self.bounds.y0) as usize * w..][..w]
    }
    pub fn get(&self, x: i32, y: i32) -> u8 {
        let b = self.bounds;
        if x < b.x0 || x >= b.x1 || y < b.y0 || y >= b.y1 { 0 } else { self.row(y)[(x - b.x0) as usize] }
    }

    /// Blurs with a Gaussian of the given standard deviation. The mask must have
    /// room for it: see [`extent`].
    pub fn blur(&mut self, sx: f32, sy: f32) {
        let (w, h) = (self.bounds.width() as usize, self.bounds.height() as usize);
        if w == 0 || h == 0 {
            return;
        }
        let mut lines = std::mem::take(&mut self.data);
        for (sigma, w, h) in [(sx, w, h), (sy, h, w)] {
            // Rows first; the second round has rows and columns exchanged.
            if sigma > 0.0 {
                let mut line = Line::new(sigma, w);
                for row in lines.chunks_exact_mut(w) {
                    line.blur(row);
                }
            }
            lines = transpose(&lines, w, h);
        }
        self.data = lines;
    }
}

fn transpose(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0; src.len()];
    for y0 in (0..h).step_by(16) {
        for x0 in (0..w).step_by(16) {
            for y in y0..(y0 + 16).min(h) {
                for x in x0..(x0 + 16).min(w) {
                    out[x * h + y] = src[y * w + x];
                }
            }
        }
    }
    out
}

/// How far a blur spreads beyond the edge of a shape, in pixels.
pub fn extent(sigma: f32) -> i32 {
    if sigma <= 0.0 { 0 } else { (sigma * 3.0).ceil() as i32 + 1 }
}

/// Widths of three box filters that together come close to a Gaussian.
pub(crate) fn boxes(sigma: f32) -> [usize; 3] {
    let ideal = (4.0 * sigma * sigma + 1.0).sqrt();
    let mut lower = ideal as usize;
    lower -= usize::from(lower % 2 == 0);
    let l = lower as f32;
    let m = ((12.0 * sigma * sigma - 3.0 * l * l - 12.0 * l - 9.0) / (-4.0 * l - 4.0)).round();
    std::array::from_fn(|i| if (i as f32) < m { lower } else { lower + 2 })
}

/// The weights of a Gaussian from the centre outwards.
pub(crate) fn kernel(sigma: f32) -> Vec<f32> {
    let n = (sigma * 3.0).ceil() as usize;
    let mut k: Vec<f32> = (0..=n).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
    k.iter_mut().for_each(|v| *v /= sum);
    k
}

/// Below this, three boxes are too coarse and the exact weights are used.
pub(crate) const SMALL: f32 = 2.0;

/// Blurs lines of coverage of the same length.
struct Line {
    kernel: Vec<f32>,
    boxes: [usize; 3],
    exact: Vec<f32>,
    buffer: Vec<u32>,
    sums: Vec<u32>,
}

impl Line {
    fn new(sigma: f32, w: usize) -> Line {
        let kernel = if sigma < SMALL { kernel(sigma) } else { Vec::new() };
        Line { kernel, boxes: boxes(sigma), exact: vec![0.0; w], buffer: vec![0; w], sums: vec![0; w + 1] }
    }

    fn blur(&mut self, row: &mut [u8]) {
        let n = row.len();
        if row.iter().all(|&v| v == 0) {
            return;
        }
        if !self.kernel.is_empty() {
            for (b, r) in self.exact.iter_mut().zip(row.iter()) {
                *b = *r as f32;
            }
            for (i, r) in row.iter_mut().enumerate() {
                let mut v = self.exact[i] * self.kernel[0];
                for (d, k) in self.kernel.iter().enumerate().skip(1) {
                    let left = if i >= d { self.exact[i - d] } else { 0.0 };
                    let right = if i + d < n { self.exact[i + d] } else { 0.0 };
                    v += (left + right) * k;
                }
                *r = (v + 0.5) as u8;
            }
            return;
        }
        // Eight more bits lessen the rounding errors.
        for (b, r) in self.buffer.iter_mut().zip(row.iter()) {
            *b = (*r as u32) << 8;
        }
        for size in self.boxes {
            let half = size / 2;
            let mut sum = 0u32;
            for (s, b) in self.sums[1..].iter_mut().zip(&self.buffer) {
                sum = sum.wrapping_add(*b);
                *s = sum;
            }
            let k = 1.0 / size as f32;
            for (i, b) in self.buffer.iter_mut().enumerate() {
                let (from, to) = (i.saturating_sub(half), (i + half + 1).min(n));
                // Adding 2^23 leaves the rounded number in the lowest bits.
                *b = (self.sums[to].wrapping_sub(self.sums[from]) as i32 as f32 * k + 8_388_608.0).to_bits() & 0xffff;
            }
        }
        for (b, r) in self.buffer.iter().zip(row.iter_mut()) {
            *r = ((b + 128) >> 8) as u8;
        }
    }
}

/// The blurred outline of a rounded rectangle. The middle of long sides, which
/// looks the same all along, is stored only once. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Shadow {
    data: Arc<Blurred>,
    offset: (i32, i32),
}

impl PartialEq for Shadow {
    /// Whether both share the same data and are at the same place.
    fn eq(&self, other: &Shadow) -> bool {
        Arc::ptr_eq(&self.data, &other.data) && self.offset == other.offset
    }
}

#[derive(Debug)]
struct Blurred {
    mask: Mask,
    /// Where columns were left out, and how many.
    cut_x: (i32, i32),
    cut_y: (i32, i32),
    bounds: IRect,
}

impl Shadow {
    /// In device pixels.
    pub fn new(shape: &RRect, sigma: f32) -> Shadow {
        Shadow::with_raster(shape, sigma, &mut Rasterizer::new())
    }

    pub fn with_raster(shape: &RRect, sigma: f32, raster: &mut Rasterizer) -> Shadow {
        let e = extent(sigma);
        let r = shape.rect;
        let radius = |f: fn(&Size) -> f32| shape.radii.iter().map(f).fold(0.0, f32::max);
        // Leaves out whole pixels, so that both edges keep their fractions.
        let cut = |len: f32, radius: f32| {
            let keep = 2.0 * (radius.ceil() + e as f32 + 2.0) + 1.0;
            (len - keep).floor().clamp(0.0, 1e6)
        };
        let (cx, cy) = (cut(r.w, radius(|s| s.w)), cut(r.h, radius(|s| s.h)));
        let small = RRect { rect: Rect::new(r.x, r.y, r.w - cx, r.h - cy), radii: shape.radii };
        let bounds = small.rect.round_out().inflate(e);
        let mut mask = Mask::from_path(&small.to_path(), &Transform::IDENTITY, FillRule::NonZero, bounds, raster);
        // Makes room for the blur.
        let mut wide = Mask::new(bounds);
        for y in mask.bounds.y0..mask.bounds.y1 {
            let at = (mask.bounds.x0 - bounds.x0) as usize;
            let row = mask.row(y);
            wide.row_mut(y)[at..at + row.len()].copy_from_slice(row);
        }
        mask = wide;
        mask.blur(sigma, sigma);
        let (cx, cy) = (cx as i32, cy as i32);
        let data = Blurred {
            cut_x: ((bounds.x0 + bounds.x1) / 2, cx),
            cut_y: ((bounds.y0 + bounds.y1) / 2, cy),
            bounds: IRect::new(bounds.x0, bounds.y0, bounds.x1 + cx, bounds.y1 + cy),
            mask,
        };
        Shadow { data: Arc::new(data), offset: (0, 0) }
    }

    /// The same shadow somewhere else.
    pub fn moved(&self, dx: i32, dy: i32) -> Shadow {
        Shadow { data: self.data.clone(), offset: (self.offset.0 + dx, self.offset.1 + dy) }
    }

    pub fn bounds(&self) -> IRect {
        let (b, (dx, dy)) = (self.data.bounds, self.offset);
        IRect::new(b.x0 + dx, b.y0 + dy, b.x1 + dx, b.y1 + dy)
    }

    /// Reports the coverage of a row within `x0..x1`, which must lie inside the
    /// bounds.
    pub fn row(&self, y: i32, x0: i32, x1: i32, mut sink: impl FnMut(i32, Span)) {
        let (dx, dy) = self.offset;
        self.data.row(y - dy, x0 - dx, x1 - dx, |x, span| sink(x + dx, span));
    }
}

impl Blurred {
    fn row(&self, y: i32, x0: i32, x1: i32, mut sink: impl FnMut(i32, Span)) {
        let (at, n) = self.cut_y;
        let row = self.mask.row(if y <= at { y } else { (y - n).max(at) });
        let b = self.mask.bounds;
        let (at, n) = self.cut_x;
        let slice = |a: i32, b_: i32| &row[(a - b.x0) as usize..(b_ - b.x0) as usize];
        let (l0, l1) = (x0, x1.min(at));
        if l0 < l1 {
            sink(l0, Span::Mask(slice(l0, l1)));
        }
        let (m0, m1) = (x0.max(at), x1.min(at + n));
        if m0 < m1 {
            sink(m0, Span::Run((m1 - m0) as usize, row[(at - b.x0) as usize]));
        }
        let (r0, r1) = (x0.max(at + n), x1);
        if r0 < r1 {
            sink(r0, Span::Mask(slice(r0 - n, r1 - n)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The integral of a Gaussian.
    fn cdf(x: f64) -> f64 {
        let n = 4000;
        let (a, b) = (-10.0, x);
        let h = (b - a) / n as f64;
        let f = |t: f64| (-t * t / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt();
        (0..n).map(|i| f(a + (i as f64 + 0.5) * h) * h).sum()
    }

    #[test]
    fn blur_is_close_to_a_gaussian() {
        for sigma in [0.8f32, 1.5, 2.0, 5.0, 12.0] {
            let e = extent(sigma);
            let mut m = Mask::new(IRect::new(-e, 0, 100, 1));
            m.row_mut(0)[e as usize..].fill(255);
            m.blur(sigma, 0.0);
            for x in -e..50 {
                let want = 255.0 * cdf((x as f64 + 0.5) / sigma as f64);
                let got = m.get(x, 0) as f64;
                assert!((want - got).abs() < 5.0, "sigma {sigma} at {x}: {got} instead of {want}");
            }
        }
    }

    #[test]
    fn shortened_shadow_equals_the_full_one() {
        let shape = RRect::uniform(Rect::new(10.25, 20.5, 150.5, 90.25), 9.0);
        let s = Shadow::new(&shape, 3.0);
        assert!(s.data.cut_x.1 > 0 && s.data.cut_y.1 > 0);
        let b = s.bounds();
        let mut full =
            Mask::from_path(&shape.to_path(), &Transform::IDENTITY, FillRule::NonZero, b, &mut Rasterizer::new());
        let mut wide = Mask::new(b);
        for y in full.bounds.y0..full.bounds.y1 {
            for x in full.bounds.x0..full.bounds.x1 {
                wide.row_mut(y)[(x - b.x0) as usize] = full.get(x, y);
            }
        }
        full = wide;
        full.blur(3.0, 3.0);
        for y in b.y0..b.y1 {
            let mut n = 0;
            s.row(y, b.x0, b.x1, |x, span| {
                for i in 0..span.len() {
                    let got = match span {
                        Span::Run(_, c) => c,
                        Span::Mask(m) => m[i],
                    };
                    let want = full.get(x + i as i32, y);
                    assert!(got.abs_diff(want) <= 1, "{} {y}: {got} instead of {want}", x + i as i32);
                    n += 1;
                }
            });
            assert_eq!(n, b.width());
        }
    }
}
