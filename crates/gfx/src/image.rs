//! Bitmaps and their scaling.

use crate::blend;
use std::sync::{Arc, OnceLock};

/// An immutable bitmap of premultiplied pixels, cheap to clone.
#[derive(Clone)]
pub struct Image {
    width: u32,
    height: u32,
    pixels: Arc<Vec<u32>>,
    lazy: Arc<Lazy>,
}

#[derive(Default)]
struct Lazy {
    opaque: OnceLock<bool>,
    /// Halved again and again, down to a single pixel.
    mips: OnceLock<Vec<Image>>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Image({}×{})", self.width, self.height)
    }
}

impl PartialEq for Image {
    /// Whether both share the same pixels.
    fn eq(&self, other: &Image) -> bool {
        Arc::ptr_eq(&self.pixels, &other.pixels) && self.width == other.width
    }
}

impl Image {
    /// # Panics
    /// If the number of pixels does not match the size.
    pub fn new(width: u32, height: u32, pixels: Vec<u32>) -> Image {
        Image::from_shared(width, height, Arc::new(pixels))
    }
    pub fn from_shared(width: u32, height: u32, pixels: Arc<Vec<u32>>) -> Image {
        assert_eq!(pixels.len(), width as usize * height as usize, "size of image");
        Image { width, height, pixels, lazy: Arc::default() }
    }
    /// From red, green, blue and alpha bytes that are not premultiplied.
    pub fn from_rgba8(width: u32, height: u32, data: &[u8]) -> Image {
        let pixels = data.chunks_exact(4).map(|c| premultiply(u32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect();
        Image::new(width, height, pixels)
    }
    pub fn to_rgba8(&self) -> Vec<u8> {
        self.pixels.iter().flat_map(|&p| unpremultiply(p).to_le_bytes()).collect()
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }
    pub fn row(&self, y: u32) -> &[u32] {
        let w = self.width as usize;
        &self.pixels[y as usize * w..][..w]
    }
    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }
    pub fn is_opaque(&self) -> bool {
        *self.lazy.opaque.get_or_init(|| self.pixels.iter().all(|p| p >> 24 == 255))
    }

    /// The image halved `level` times (or as often as possible).
    pub fn mip(&self, level: usize) -> &Image {
        if level == 0 || (self.width <= 1 && self.height <= 1) {
            return self;
        }
        let mips = self.lazy.mips.get_or_init(|| {
            let mut all: Vec<Image> = vec![self.halve()];
            while let Some(l) = all.last().filter(|l| l.width > 1 || l.height > 1) {
                let next = l.halve();
                all.push(next);
            }
            all
        });
        mips.get(level - 1).or(mips.last()).unwrap_or(self)
    }

    fn halve(&self) -> Image {
        let (w, h) = (self.width.div_ceil(2).max(1), self.height.div_ceil(2).max(1));
        // Odd sizes do not divide evenly; weighing the pixels keeps the image in place.
        if (self.width > 1 && self.width % 2 == 1) || (self.height > 1 && self.height % 2 == 1) {
            return self.resize(w, h);
        }
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let a = self.row((y * 2).min(self.height - 1));
            let b = self.row((y * 2 + 1).min(self.height - 1));
            for x in 0..w as usize {
                let (i, j) = ((x * 2).min(a.len() - 1), (x * 2 + 1).min(a.len() - 1));
                let p = [a[i], a[j], b[i], b[j]];
                let sum = |s: u32| p.iter().map(|p| (p >> s) & 0x00ff_00ff).sum::<u32>() + 0x0002_0002;
                out.push(((sum(0) >> 2) & 0x00ff_00ff) | (((sum(8) >> 2) & 0x00ff_00ff) << 8));
            }
        }
        Image::new(w, h, out)
    }

    /// Scales to a given size, averaging the pixels when shrinking.
    pub fn resize(&self, width: u32, height: u32) -> Image {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (self.width, self.height) || self.is_empty() {
            return self.clone();
        }
        let (cols, rows) = (weights(self.width as usize, w as usize), weights(self.height as usize, h as usize));
        // Horizontally first; only the source rows needed are kept.
        let narrow: Vec<Vec<[f32; 4]>> = (0..self.height)
            .map(|y| {
                let row = self.row(y);
                cols.iter()
                    .map(|(start, k)| {
                        let mut sum = [0.0f32; 4];
                        for (p, k) in row[*start..].iter().zip(k) {
                            for (c, s) in sum.iter_mut().zip([0, 8, 16, 24]) {
                                *c += ((p >> s) & 255) as f32 * k;
                            }
                        }
                        sum
                    })
                    .collect()
            })
            .collect();
        let mut out = Vec::with_capacity(w as usize * h as usize);
        for (start, k) in &rows {
            let mut line = vec![[0.5f32; 4]; w as usize];
            for (row, k) in narrow[*start..].iter().zip(k) {
                for (o, v) in line.iter_mut().zip(row) {
                    for c in 0..4 {
                        o[c] += v[c] * k;
                    }
                }
            }
            out.extend(
                line.iter().map(|c| c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | (c[3] as u32) << 24),
            );
        }
        Image::new(w, h, out)
    }

    /// A part of the image; pixels outside of it are transparent.
    pub fn crop(&self, x: i32, y: i32, w: u32, h: u32) -> Image {
        let mut out = vec![0; w as usize * h as usize];
        for oy in 0..h as i32 {
            let sy = y + oy;
            if sy < 0 || sy >= self.height as i32 {
                continue;
            }
            let (from, to) = (x.max(0), (x + w as i32).min(self.width as i32));
            if from < to {
                let src = &self.row(sy as u32)[from as usize..to as usize];
                let at = oy as usize * w as usize + (from - x) as usize;
                out[at..at + src.len()].copy_from_slice(src);
            }
        }
        Image::new(w, h, out)
    }
}

/// For every output pixel the first input pixel and the weights of it and its
/// successors, for a tent filter as wide as an output pixel or an input pixel,
/// whichever is larger.
fn weights(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = from as f32 / to as f32;
    let radius = scale.max(1.0);
    (0..to)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale;
            let start = (center - radius).floor().max(0.0) as usize;
            let end = ((center + radius).ceil() as usize).min(from).max(start + 1);
            let mut k: Vec<f32> =
                (start..end).map(|j| (1.0 - (j as f32 + 0.5 - center).abs() / radius).max(0.0)).collect();
            let sum: f32 = k.iter().sum();
            if sum > 0.0 {
                k.iter_mut().for_each(|v| *v /= sum);
            } else {
                k.fill(1.0 / (end - start) as f32);
            }
            (start, k)
        })
        .collect()
}

pub fn premultiply(p: u32) -> u32 {
    let a = p >> 24;
    if a == 255 { p } else { (blend::mul(p, a) & 0x00ff_ffff) | (p & 0xff00_0000) }
}

pub fn unpremultiply(p: u32) -> u32 {
    let a = p >> 24;
    if a == 255 || a == 0 {
        return if a == 0 { 0 } else { p };
    }
    let f = |s: u32| ((((p >> s) & 255) * 255 + a / 2) / a).min(255) << s;
    f(0) | f(8) | f(16) | (p & 0xff00_0000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_round_trip() {
        for a in 1..=255u32 {
            let p = a << 24 | 0x40_80_ff;
            let q = unpremultiply(premultiply(p));
            assert_eq!(q >> 24, a);
            assert!((p & 255).abs_diff(q & 255) <= 128 / a + 1);
        }
        assert_eq!(unpremultiply(premultiply(0x00ff_ffff)), 0);
    }

    #[test]
    fn scaling_keeps_flat_colors() {
        let c = 0x80_40_20_10;
        let img = Image::new(7, 5, vec![c; 35]);
        for (w, h) in [(3, 3), (14, 10), (1, 1), (7, 9)] {
            assert!(img.resize(w, h).pixels().iter().all(|&p| p == c), "{w}×{h}");
        }
        assert!(img.mip(1).pixels().iter().chain(img.mip(9).pixels()).all(|&p| p == c));
        assert_eq!((img.mip(9).width(), img.mip(9).height()), (1, 1));
    }

    #[test]
    fn halving_averages() {
        let img = Image::new(2, 2, vec![0xff00_0000, 0xff00_0064, 0xff00_0000, 0xff00_0064]);
        assert_eq!(img.mip(1).pixels(), [0xff00_0032]);
    }

    #[test]
    fn cropping() {
        let img = Image::new(2, 2, vec![1, 2, 3, 4]);
        assert_eq!(img.crop(-1, 1, 3, 2).pixels(), [0, 3, 4, 0, 0, 0]);
        assert_eq!(img.crop(5, 5, 1, 1).pixels(), [0]);
    }
}
