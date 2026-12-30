//! Image effects: blurs, colour changes and drop shadows.

use crate::blend;
use crate::color::Color;
use crate::geom::*;
use crate::image::{premultiply, unpremultiply};
use crate::mask::{SMALL, boxes, extent, kernel};

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    /// Standard deviation.
    Blur(f32),
    /// Rows for red, green, blue and alpha: factors of the four channels and a
    /// constant.
    Matrix([[f32; 5]; 4]),
    DropShadow {
        offset: Point,
        sigma: f32,
        color: Color,
    },
}

impl Filter {
    fn mix(k: f32, full: [[f32; 3]; 3]) -> Filter {
        // Between no change (0) and the full effect (1).
        let mut m = [[0.0; 5]; 4];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = full[i][j] * k + if i == j { 1.0 - k } else { 0.0 };
            }
        }
        m[3][3] = 1.0;
        Filter::Matrix(m)
    }
    fn scale(k: f32, add: f32) -> Filter {
        let mut m = [[0.0; 5]; 4];
        for (i, row) in m.iter_mut().take(3).enumerate() {
            row[i] = k;
            row[4] = add;
        }
        m[3][3] = 1.0;
        Filter::Matrix(m)
    }
    pub fn brightness(k: f32) -> Filter {
        Filter::scale(k, 0.0)
    }
    pub fn contrast(k: f32) -> Filter {
        Filter::scale(k, 0.5 - 0.5 * k)
    }
    pub fn invert(k: f32) -> Filter {
        let k = k.min(1.0);
        Filter::scale(1.0 - 2.0 * k, k)
    }
    pub fn opacity(k: f32) -> Filter {
        let mut m = [[0.0; 5]; 4];
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = if i == 3 { k.min(1.0) } else { 1.0 };
        }
        Filter::Matrix(m)
    }
    pub fn grayscale(k: f32) -> Filter {
        Filter::mix(k.min(1.0), [[0.2126, 0.7152, 0.0722]; 3])
    }
    pub fn saturate(k: f32) -> Filter {
        // The opposite direction of turning grey.
        Filter::mix(1.0 - k, [[0.213, 0.715, 0.072]; 3])
    }
    pub fn sepia(k: f32) -> Filter {
        Filter::mix(k.min(1.0), [[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]])
    }
    pub fn hue_rotate(angle: f32) -> Filter {
        let (s, c) = angle.sin_cos();
        let mut m = [[0.0; 5]; 4];
        let base = [0.213, 0.715, 0.072];
        let cos = [[0.787, -0.715, -0.072], [-0.213, 0.285, -0.072], [-0.213, -0.715, 0.928]];
        let sin = [[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = base[j] + c * cos[i][j] + s * sin[i][j];
            }
        }
        m[3][3] = 1.0;
        Filter::Matrix(m)
    }

    /// How far the effect of a pixel reaches, in device pixels.
    pub fn margin(&self, scale: f32) -> i32 {
        match self {
            Filter::Blur(s) => extent(s * scale),
            Filter::Matrix(_) => 0,
            Filter::DropShadow { offset, sigma, .. } => {
                extent(sigma * scale) + (offset.x.abs().max(offset.y.abs()) * scale).ceil() as i32
            }
        }
    }

    /// Applies the effect to a bitmap that has enough room around its content.
    /// `m` is the transform the lengths are subject to.
    pub fn apply(&self, pixels: &mut Vec<u32>, w: usize, m: &Transform) {
        if w == 0 || pixels.is_empty() {
            return;
        }
        match self {
            Filter::Blur(s) => blur(pixels, w, s * m.mean_scale()),
            Filter::Matrix(k) => color_matrix(pixels, k),
            Filter::DropShadow { offset, sigma, color } => {
                let c = color.to_pixel();
                let mut shadow: Vec<u32> = pixels.iter().map(|p| blend::mul(c, blend::alpha(*p))).collect();
                blur(&mut shadow, w, sigma * m.mean_scale());
                let d = m.apply_vector(*offset);
                let (dx, dy) = (d.x.round() as i32, d.y.round() as i32);
                let h = pixels.len() / w;
                for y in 0..h {
                    let sy = y as i32 - dy;
                    if sy < 0 || sy >= h as i32 {
                        continue;
                    }
                    let from = &shadow[sy as usize * w..][..w];
                    for (x, p) in pixels[y * w..][..w].iter_mut().enumerate() {
                        let sx = x as i32 - dx;
                        if sx >= 0 && sx < w as i32 {
                            *p = blend::over(from[sx as usize], *p);
                        }
                    }
                }
            }
        }
    }
}

fn color_matrix(pixels: &mut [u32], m: &[[f32; 5]; 4]) {
    // Neighbouring pixels are often the same.
    let (mut last, mut result) = (0, None);
    for p in pixels {
        if result.is_none() || *p != last {
            last = *p;
            let u = unpremultiply(*p);
            let c = [0, 8, 16, 24].map(|s| ((u >> s) & 255) as f32);
            let mut out = 0;
            for (i, r) in m.iter().enumerate() {
                let v = r[0] * c[0] + r[1] * c[1] + r[2] * c[2] + r[3] * c[3] + r[4] * 255.0;
                out |= ((v.clamp(0.0, 255.0) + 0.5) as u32) << (i * 8);
            }
            result = Some(premultiply(out));
        }
        *p = result.unwrap_or(*p);
    }
}

/// Blurs premultiplied pixels; beyond the edges everything is transparent.
pub fn blur(pixels: &mut Vec<u32>, w: usize, sigma: f32) {
    if sigma <= 0.0 || w == 0 || pixels.is_empty() {
        return;
    }
    let h = pixels.len() / w;
    let mut lines = std::mem::take(pixels);
    for (w, h) in [(w, h), (h, w)] {
        if sigma < SMALL {
            let weights = kernel(sigma);
            let mut line = vec![[0.0f32; 4]; w];
            for row in lines.chunks_exact_mut(w).filter(|r| r.iter().any(|&p| p != 0)) {
                for (l, p) in line.iter_mut().zip(row.iter()) {
                    *l = channels(*p).map(|c| c as f32);
                }
                convolve(&line, &weights, row);
            }
        } else {
            let sizes = boxes(sigma);
            let mut line = vec![[0u32; 4]; w];
            let mut sums = vec![[0u32; 4]; w + 1];
            let reach = sizes.iter().sum::<usize>() / 2;
            for row in lines.chunks_exact_mut(w) {
                // Only what the visible pixels can reach.
                let Some(first) = row.iter().position(|&p| p != 0) else { continue };
                let last = row.iter().rposition(|&p| p != 0).unwrap_or(first);
                let row = &mut row[first.saturating_sub(reach)..(last + reach + 1).min(w)];
                let line = &mut line[..row.len()];
                // Eight more bits lessen the rounding errors.
                for (l, p) in line.iter_mut().zip(row.iter()) {
                    *l = channels(*p).map(|c| c << 8);
                }
                for size in sizes {
                    box_blur(line, &mut sums, size);
                }
                for (l, p) in line.iter().zip(row.iter_mut()) {
                    let c = l.map(|v| (v + 128) >> 8);
                    *p = c[0] | c[1] << 8 | c[2] << 16 | c[3] << 24;
                }
            }
        }
        lines = transpose(&lines, w, h);
    }
    *pixels = lines;
}

fn channels(p: u32) -> [u32; 4] {
    [p & 255, (p >> 8) & 255, (p >> 16) & 255, p >> 24]
}

fn convolve(src: &[[f32; 4]], weights: &[f32], out: &mut [u32]) {
    let n = src.len();
    for (i, o) in out.iter_mut().enumerate() {
        let mut v = src[i].map(|c| c * weights[0] + 0.5);
        for (d, k) in weights.iter().enumerate().skip(1) {
            let left = if i >= d { src[i - d] } else { [0.0; 4] };
            let right = if i + d < n { src[i + d] } else { [0.0; 4] };
            for c in 0..4 {
                v[c] += (left[c] + right[c]) * k;
            }
        }
        *o = v[0] as u32 | (v[1] as u32) << 8 | (v[2] as u32) << 16 | (v[3] as u32) << 24;
    }
}

/// Replaces every pixel by the mean of those around it. Only differences of the
/// running sums matter, so these may overflow.
fn box_blur(line: &mut [[u32; 4]], sums: &mut [[u32; 4]], size: usize) {
    let n = line.len();
    let mut sum = [0u32; 4];
    for (s, b) in sums[1..].iter_mut().zip(line.iter()) {
        for c in 0..4 {
            sum[c] = sum[c].wrapping_add(b[c]);
        }
        *s = sum;
    }
    let half = size / 2;
    let k = 1.0 / size as f32;
    for (i, o) in line.iter_mut().enumerate() {
        let (a, b) = (&sums[i.saturating_sub(half)], &sums[(i + half + 1).min(n)]);
        for c in 0..4 {
            // Adding 2^23 leaves the rounded number in the lowest bits.
            o[c] = (b[c].wrapping_sub(a[c]) as i32 as f32 * k + 8_388_608.0).to_bits() & 0xffff;
        }
    }
}

fn transpose(src: &[u32], w: usize, h: usize) -> Vec<u32> {
    let mut out = vec![0; src.len()];
    for y0 in (0..h).step_by(8) {
        for x0 in (0..w).step_by(8) {
            for y in y0..(y0 + 8).min(h) {
                for x in x0..(x0 + 8).min(w) {
                    out[x * h + y] = src[y * w + x];
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_the_sum() {
        for sigma in [1.0, 4.0] {
            let mut p = vec![0u32; 61 * 41];
            for y in 18..23 {
                p[y * 61 + 28..y * 61 + 33].fill(0xff80_0040);
            }
            blur(&mut p, 61, sigma);
            let sum = |s: u32| p.iter().map(|p| (p >> s) & 255).sum::<u32>() as f32 / 25.0;
            assert!((sum(24) - 255.0).abs() < 25.0, "{}", sum(24));
            assert!((sum(16) - 128.0).abs() < 25.0);
            // The same in both directions, but for rounding.
            let (a, b) = (channels(p[20 * 61 + 25]), channels(p[15 * 61 + 30]));
            assert!((0..4).all(|c| a[c].abs_diff(b[c]) <= 1), "{a:?} {b:?}");
        }
    }

    #[test]
    fn color_filters() {
        let apply = |f: Filter, p: u32| {
            let mut v = vec![p];
            f.apply(&mut v, 1, &Transform::IDENTITY);
            v[0]
        };
        let c = 0xff20_60c0;
        assert_eq!(apply(Filter::invert(1.0), c), 0xffdf_9f3f);
        assert_eq!(apply(Filter::saturate(1.0), c), c);
        assert_eq!(apply(Filter::hue_rotate(0.0), c), c);
        assert_eq!(apply(Filter::brightness(0.5), c), 0xff10_3060);
        assert_eq!(apply(Filter::opacity(0.5), 0xffff_ffff), 0x8080_8080);
        let g = apply(Filter::grayscale(1.0), c);
        assert_eq!((g & 255, (g >> 8) & 255), ((g >> 16) & 255, g & 255));
    }

    #[test]
    fn drop_shadow() {
        let mut p = vec![0, 0xff00_00ff, 0, 0];
        let f = Filter::DropShadow { offset: pt(2.0, 0.0), sigma: 0.0, color: Color::BLACK };
        f.apply(&mut p, 4, &Transform::IDENTITY);
        assert_eq!(p, [0, 0xff00_00ff, 0, 0xff00_0000]);
    }
}
