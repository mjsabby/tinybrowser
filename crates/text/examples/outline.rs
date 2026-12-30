//! Prints the width and outline of glyphs of a font:
//!
//!     cargo run --release -p tb-text --example outline -- font.ttf 0 wght=700 [step]

use std::sync::Arc;
use tb_gfx::Segment;
use tb_text::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = std::fs::read(&args[0]).expect("a font");
    let index = args.get(1).map_or(0, |v| v.parse().unwrap());
    let settings: Vec<(Tag, f32)> = args
        .get(2)
        .map_or("", String::as_str)
        .split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(t, v)| (Tag::parse(t).unwrap(), v.parse().unwrap()))
        .collect();
    let step = args.get(3).map_or(1, |v| v.parse().unwrap());
    let font = Arc::new(Font::parse(data, index).expect("a valid font"));
    let face = Face::new(font.clone(), &settings, false, 0.0);
    println!("{:?}", face.metrics);
    let mut out = String::new();
    for g in (0..font.glyph_count).step_by(step) {
        out += &format!("{g} {}", face.advance(g));
        for s in face.outline(g).segments() {
            match s {
                Segment::Move(p) => out += &format!(" M {:.2} {:.2}", p.x, -p.y),
                Segment::Line(p) => out += &format!(" L {:.2} {:.2}", p.x, -p.y),
                Segment::Quad(c, p) => out += &format!(" Q {:.2} {:.2} {:.2} {:.2}", c.x, -c.y, p.x, -p.y),
                Segment::Cubic(a, b, p) => {
                    out += &format!(" C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2}", a.x, -a.y, b.x, -b.y, p.x, -p.y)
                }
                Segment::Close => out += " Z",
            }
        }
        out.push('\n');
    }
    print!("{out}");
}
