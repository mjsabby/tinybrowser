//! Draws text with a colour font, one cluster per cell of a grid:
//! `colors font.ttf size columns cell out.png text`. Clusters are separated by spaces.

use std::sync::Arc;
use tb_gfx::{Canvas, Color, FillRule, Paint, Rect, Sampling, Transform};
use tb_text::{Face, Font, Input, Tag};
use tb_unicode::Script;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let font = Font::parse(std::fs::read(&args[0]).expect("a font"), 0).expect("a font");
    let face = Face::new(Arc::new(font), &[], false, 0.0);
    let size: f32 = args[1].parse().expect("a size");
    let columns: usize = args[2].parse().expect("a number");
    let cell: usize = args[3].parse().expect("a number");
    let clusters: Vec<&str> = args[5].split(' ').collect();
    let (w, h) = (columns * cell, clusters.len().div_ceil(columns) * cell);
    let mut canvas = Canvas::new(w as u32, h as u32);
    canvas.fill_all(&Paint::Color(Color::new(1.0, 1.0, 1.0, 1.0)));
    let ink = Color::new(0.0, 0.0, 0.0, 1.0);
    let start = std::time::Instant::now();
    for (i, text) in clusters.iter().enumerate() {
        let mut glyphs = Vec::new();
        let script = Script::Common;
        let input = Input { text, start: 0, end: text.len(), rtl: false, script, language: Tag(0), features: &[] };
        face.shape(&input, &mut glyphs);
        let (mut x, y) = ((i % columns * cell) as f32, (i / columns * cell) as f32 + size.round());
        for g in &glyphs {
            if let Some(c) = face.color_glyph(g.id, size, 0.0, ink) {
                let (w, h) = (c.image.width() as f32, c.image.height() as f32);
                let to = Rect::new(x.round() + c.x as f32, y + c.y as f32, w, h);
                canvas.draw_image(&c.image, Rect::new(0.0, 0.0, w, h), to, Sampling::Pixelated);
            } else if g.id != tb_text::NOTHING {
                let scale = size / face.font.units;
                canvas.save();
                canvas.concat(&Transform::new(scale, 0.0, 0.0, scale, x, y));
                canvas.fill_path(&face.outline(g.id), FillRule::NonZero, &Paint::Color(ink));
                canvas.restore();
            }
            x += g.advance * size / face.font.units;
        }
    }
    eprintln!("{} clusters in {:?}", clusters.len(), start.elapsed());
    let bytes: Vec<u8> = canvas.pixels().iter().flat_map(|p| p.to_le_bytes()).collect();
    std::fs::write(&args[4], tb_image::encode_png(w as u32, h as u32, &bytes)).expect("writing works");
}
