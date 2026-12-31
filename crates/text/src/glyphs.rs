//! Pictures of glyphs, ready to be painted and kept for later use.

use crate::color::ColorGlyph;
use crate::font::Face;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use tb_gfx::path::FillRule;
use tb_gfx::{Color, Mask, Path, Rasterizer, Stroke, Transform};

#[derive(Debug)]
pub enum GlyphImage {
    /// Nothing to see, like a space.
    Empty,
    /// How much of every pixel the glyph covers.
    Mask(Mask),
    Color(ColorGlyph),
}

/// Positions within a pixel that glyphs are drawn at.
pub const SHIFTS: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: u32,
    glyph: u16,
    shift: u8,
    size: u32,
    tone: u32,
}

/// Keeps the pictures of glyphs in use.
#[derive(Default)]
pub struct GlyphCache {
    recent: HashMap<Key, Arc<GlyphImage>>,
    /// Those from before; dropped when `recent` is full unless used again.
    older: HashMap<Key, Arc<GlyphImage>>,
    bytes: usize,
    raster: Rasterizer,
}

const MAX_BYTES: usize = 8 << 20;

impl GlyphCache {
    /// The picture of a glyph for a text size in pixels. `shift` moves it to the right by
    /// quarters of a pixel. `ink` is the colour it will be painted with.
    pub fn get(&mut self, face: &Face, glyph: u16, size: f32, shift: u8, ink: Color) -> Arc<GlyphImage> {
        let color = face.has_color();
        let tone = if color { ink.to_pixel() } else { tone(ink) as u32 };
        let key = Key { face: face.id, glyph, shift, size: size.to_bits(), tone };
        if let Some(g) = self.recent.get(&key) {
            return g.clone();
        }
        let image =
            self.older.remove(&key).unwrap_or_else(|| Arc::new(draw(face, glyph, size, shift, ink, &mut self.raster)));
        self.bytes += 64
            + match &*image {
                GlyphImage::Empty => 0,
                GlyphImage::Mask(m) => m.data.len(),
                GlyphImage::Color(c) => c.image.pixels().len() * 4,
            };
        if self.bytes > MAX_BYTES {
            self.older = std::mem::take(&mut self.recent);
            self.bytes = 0;
        }
        self.recent.insert(key, image.clone());
        image
    }
}

fn draw(face: &Face, glyph: u16, size: f32, shift: u8, ink: Color, raster: &mut Rasterizer) -> GlyphImage {
    let shift = shift as f32 / SHIFTS as f32;
    if face.has_color()
        && let Some(c) = face.color_glyph(glyph, size, shift, ink)
    {
        return if c.image.is_empty() { GlyphImage::Empty } else { GlyphImage::Color(c) };
    }
    let path = face.shape_of(glyph);
    if path.is_empty() {
        return GlyphImage::Empty;
    }
    let scale = size / face.font.units;
    let m = Transform::new(scale, 0.0, 0.0, scale, shift, 0.0);
    let all = m.apply_rect(&path.bounds()).round_out();
    if all.width() > 4096 || all.height() > 4096 {
        return GlyphImage::Empty;
    }
    let mut mask = Mask::from_path(&path, &m, FillRule::NonZero, all, raster);
    if mask.bounds.is_empty() {
        return GlyphImage::Empty;
    }
    let table = &tables()[tone(ink) as usize];
    mask.data.iter_mut().for_each(|v| *v = table[*v as usize]);
    GlyphImage::Mask(mask)
}

impl Face {
    /// The outline in font units as it is painted, which includes imitated bold.
    pub fn shape_of(&self, glyph: u16) -> Path {
        let mut path = self.outline(glyph);
        if self.embolden && !path.is_empty() {
            let mut stroke = Stroke::new(self.font.units / 34.0);
            stroke.miter_limit = 4.0;
            let edge = stroke.outline(&path, 1.0);
            // Outlines that turn in different directions would cancel each other out.
            if edge.signed_area() * path.signed_area() < 0.0 {
                path = path.reversed();
            }
            path.extend(&edge, &Transform::IDENTITY);
        }
        path
    }
}

/// Black text on white looks thinner than white on black. Brightness of the text in
/// eight steps decides how the edges are changed to make up for it.
fn tone(c: Color) -> u8 {
    let linear = |v: f32| v.clamp(0.0, 1.0).powf(GAMMA);
    let l = linear(c.r) * 0.2126 + linear(c.g) * 0.7152 + linear(c.b) * 0.0722;
    (l.powf(1.0 / GAMMA) * 255.0).round() as u8 >> 5
}

const GAMMA: f32 = 1.2;
const CONTRAST: f32 = 0.2;

fn tables() -> &'static [[u8; 256]; 8] {
    static TABLES: OnceLock<[[u8; 256]; 8]> = OnceLock::new();
    TABLES.get_or_init(|| {
        std::array::from_fn(|t| {
            // Three bits repeated to fill eight.
            let t = t as u32;
            let src = (t << 5 | t << 2 | t >> 1) as f32 / 255.0;
            let dst = 1.0 - src;
            let (linear_src, linear_dst) = (src.powf(GAMMA), dst.powf(GAMMA));
            let contrast = CONTRAST * linear_dst;
            std::array::from_fn(|i| {
                let a = i as f32 / 255.0;
                let a = a + (1.0 - a) * contrast * a;
                let v = if (dst - src).abs() < 1.0 / 256.0 {
                    a
                } else {
                    let out = (linear_src * a + (1.0 - a) * linear_dst).powf(1.0 / GAMMA);
                    (out - dst) / (src - dst)
                };
                (v * 255.0).round().clamp(0.0, 255.0) as u8
            })
        })
    })
}
