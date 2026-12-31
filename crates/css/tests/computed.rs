//! Compares property values with `computed.txt`, whose lines have the form
//! `property|value|specified|computed` as Chromium gives them. Differences that are known
//! are in `computed-differences.txt`. With `RECORD=1` that file is written.

use std::rc::Rc;
use tb_css::condition::{Device, supports_declaration};
use tb_css::declaration::Block;
use tb_css::length::Unit;
use tb_css::properties::{Property, Style};
use tb_css::shorthand::{self, Shorthand};
use tb_css::styler::{Env, Styler, resolved};
use tb_css::tokens::Parser;
use tb_css::types::text::LineHeight;

struct Fonts;
impl Env for Fonts {
    fn measure(&self, s: &Style, unit: Unit) -> f32 {
        let size = s.font_size();
        match unit {
            Unit::Lh => match &s.font.line_height {
                LineHeight::Normal => (size * 1.15).round(),
                LineHeight::Number(n) => n * size,
                LineHeight::Length(l) => l.resolve(size),
            },
            Unit::Ex => size * 0.448,
            Unit::Cap => size * 0.66,
            Unit::Ic => size,
            _ => size / 2.0,
        }
    }
    fn join(&self, _: &str, url: &str) -> String {
        format!("about:/{url}")
    }
}

fn text(s: &Style, p: Property) -> String {
    resolved(s, p, Fonts.measure(s, Unit::Lh))
}

const SOURCE: &str = "<!DOCTYPE html><html><body><div style='font-size:20px;color:rgb(0,128,0)'>\
    <span id=e></span></div></body></html>";

#[test]
fn same_as_chromium() {
    let (mut doc, _) = tb_dom::html::parse(SOURCE);
    let node = doc.by_id("e").expect("the element");
    let mut styler = Styler::new(Device { viewport: (1000.0, 600.0), ..Device::default() });
    let mut out = String::new();
    for line in include_str!("computed.txt").lines() {
        let parts: Vec<&str> = line.split('|').collect();
        let [p, v, specified, computed] = parts[..] else { panic!("{line}") };
        let mut report = |ours: &str, theirs: &str| {
            out.push_str(&format!("{p}: {v}\n    here      {ours}\n    chromium  {theirs}\n"));
        };
        let ok = supports_declaration(p, Parser::new(v));
        if ok != (specified != "invalid") {
            report(if ok { "valid" } else { "invalid" }, specified);
            continue;
        }
        if !ok {
            continue;
        }
        let same = |u: &str| u.to_string();
        let mut block = Block::default();
        block.set_text("font-size", "10px", false, &same);
        block.set_text(p, v, false, &same);
        let text_of = styler.set_inline(node, block);
        doc.set_attribute(node, tb_dom::names::STYLE, text_of);
        let changes = doc.take_changes();
        styler.note(&doc, &Fonts, &changes, 0.0);
        styler.update(&doc, &Fonts, 0.0);
        let style: Rc<Style> = styler.compute_hidden(&doc, &Fonts, node).expect("a style");
        let own = match (Property::from_name(p), Shorthand::from_name(p)) {
            (Some(q), _) => text(&style, q.0),
            (_, Some(s)) => shorthand::write(s, &|q| Some(text(&style, q))).unwrap_or_default(),
            _ => continue,
        };
        if own != computed {
            report(&own, computed);
        }
    }
    if std::env::var_os("RECORD").is_some() {
        std::fs::write("tests/computed-differences.txt", &out).expect("written");
        return;
    }
    let known = include_str!("computed-differences.txt");
    for (a, b) in out.lines().zip(known.lines()) {
        assert_eq!(a, b, "a difference that is not in computed-differences.txt");
    }
    assert_eq!(out.lines().count(), known.lines().count());
}
