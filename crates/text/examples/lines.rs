//! Draws lines of text: `lines cases.txt out.png width height`. Every line of the file
//! has families, size, weight, slope, ink, paper, letter spacing, word spacing, language
//! and text, separated by tabs. Prints the width of every line.

use tb_gfx::{Canvas, Color, Paint, Rect, Sampling};
use tb_text::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cases = std::fs::read_to_string(&args[0]).expect("a file");
    let (w, h): (u32, usize) = (args[2].parse().expect("a number"), args[3].parse().expect("a number"));
    let db = FontDb::new();
    let mut cache = GlyphCache::default();
    let count = cases.lines().count();
    let mut canvas = Canvas::new(w, (count * h) as u32);
    let color = |s: &str| Color::hex(u32::from_str_radix(s, 16).expect("a colour"));
    let start = std::time::Instant::now();
    for (i, line) in cases.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let number = |i: usize| f[i].parse::<f32>().expect("a number");
        let family = |n: &str| match Generic::from_name(n) {
            Some(g) => Family::Generic(g),
            None => Family::Named(n.to_lowercase().into()),
        };
        let query = Query {
            families: f[0].split(',').map(family).collect(),
            weight: number(2),
            slope: if f[3] == "italic" { Slope::Italic } else { Slope::Normal },
            optical_size: Some(number(1)),
            language: f[8].into(),
            ..Query::default()
        };
        let style = TextStyle {
            fonts: db.find(&query),
            size: number(1),
            features: Vec::new(),
            language: language_tag(f[8]),
            letter_spacing: number(6),
            word_spacing: number(7),
        };
        let y = (i * h) as f32;
        canvas.fill_rect(Rect::new(0.0, y, w as f32, h as f32), &Paint::Color(color(f[5])));
        let m = style.fonts.primary().metrics;
        let (ascent, descent) = ((m.ascent * style.size).round(), (m.descent * style.size).round());
        let baseline = y + ((h as f32 - ascent - descent) / 2.0).floor() + ascent;
        let runs = shape_simple(f[9], &style);
        let mut x = 10.0;
        let levels: Vec<u8> = runs.iter().map(|r| r.level).collect();
        let order = tb_unicode::visual_order(&levels);
        for r in order.iter().map(|&i| &runs[i]) {
            for g in &r.glyphs {
                if g.id != NOTHING {
                    let at = x + g.dx + 0.125;
                    let shift = ((at - at.floor()) * 4.0) as u8;
                    let (px, py) = (at.floor() as i32, (baseline + g.dy).round() as i32);
                    let ink = color(f[4]);
                    match &*cache.get(&r.face, g.id, r.size, shift, ink) {
                        GlyphImage::Empty => {}
                        GlyphImage::Mask(m) => canvas.draw_masks([(m, px, py)], &Paint::Color(ink)),
                        GlyphImage::Color(c) => {
                            let (w, h) = (c.image.width() as f32, c.image.height() as f32);
                            let to = Rect::new((px + c.x) as f32, (py + c.y) as f32, w, h);
                            canvas.draw_image(&c.image, Rect::new(0.0, 0.0, w, h), to, Sampling::Pixelated);
                        }
                    }
                }
                x += g.advance;
            }
        }
        let faces: Vec<String> = runs.iter().map(|r| r.face.font.info().family).collect();
        println!("{:.3}\t{}", x - 10.0, faces.join(","));
    }
    eprintln!("{count} lines in {:?}", start.elapsed());
    let bytes: Vec<u8> = canvas.pixels().iter().flat_map(|p| p.to_le_bytes()).collect();
    std::fs::write(&args[1], tb_image::encode_png(w, (count * h) as u32, &bytes)).expect("writing works");
}
