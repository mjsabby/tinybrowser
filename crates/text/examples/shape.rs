//! Shapes the lines of a file, to compare with other programs. Each line holds
//! font path, index, axes (`wght=700,…`), `ltr` or `rtl`, features (`liga=0,…`),
//! language and text, separated by tabs.
//!
//!     cargo run --release -p tb-text --example shape -- cases.txt

use std::collections::HashMap;
use std::sync::Arc;
use tb_text::*;

fn main() {
    let path = std::env::args().nth(1).expect("a file with cases");
    let cases = std::fs::read_to_string(path).expect("readable");
    let mut fonts: HashMap<(String, String), Arc<Face>> = HashMap::new();
    for line in cases.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [path, index, axes, dir, features, language, text] = fields[..] else { continue };
        let settings = |s: &str| -> Vec<(Tag, f32)> {
            s.split(',')
                .filter_map(|p| p.split_once('='))
                .map(|(t, v)| (Tag::parse(t).unwrap(), v.parse().unwrap()))
                .collect()
        };
        let face = fonts.entry((format!("{path}#{index}"), axes.to_string())).or_insert_with(|| {
            let data = std::fs::read(path).expect("a font");
            let font = Font::parse(data, index.parse().unwrap()).expect("a valid font");
            Face::new(Arc::new(font), &settings(axes), false, 0.0)
        });
        let features: Vec<(Tag, u16)> = settings(features).into_iter().map(|(t, v)| (t, v as u16)).collect();
        let script = text
            .chars()
            .map(|c| tb_unicode::script(c as u32))
            .find(|s| !matches!(s, tb_unicode::Script::Common | tb_unicode::Script::Inherited))
            .unwrap_or(tb_unicode::Script::Common);
        let mut out = Vec::new();
        let input = Input {
            text,
            start: 0,
            end: text.len(),
            rtl: dir == "rtl",
            script,
            language: language_tag(language),
            features: &features,
        };
        face.shape(&input, &mut out);
        let shown: Vec<String> = out
            .iter()
            .filter(|g| g.id != NOTHING)
            .map(|g| format!("{}:{}:{}:{}", g.id, g.advance.round(), g.dx.round(), -g.dy.round()))
            .collect();
        println!("{}", shown.join(" "));
    }
}
