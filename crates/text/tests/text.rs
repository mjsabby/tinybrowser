//! Tests with a font of squares, so that they give the same result on every system.

use std::sync::Arc;
use tb_gfx::Color;
use tb_text::*;

const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

fn style(db: &FontDb, family: &str) -> TextStyle {
    let query = Query { families: vec![Family::Named(family.into())], ..Query::default() };
    TextStyle {
        fonts: db.find(&query),
        size: 10.0,
        features: Vec::new(),
        language: Tag(0),
        letter_spacing: 0.0,
        word_spacing: 0.0,
    }
}

fn boxes() -> (FontDb, TextStyle) {
    let db = FontDb::new();
    assert!(db.add(&WebFont { family: "boxes".into(), ..WebFont::default() }, box_font()));
    let s = style(&db, "boxes");
    (db, s)
}

#[test]
fn measures() {
    let (_, s) = boxes();
    let m = s.fonts.primary().metrics;
    assert_eq!((m.ascent, m.descent, m.line_gap, m.x_height), (0.8125, 0.1875, 0.0, 0.8125));
    let info = s.fonts.primary().font.info();
    assert_eq!((info.family.as_str(), info.weight, info.italic), ("Boxes", (400.0, 400.0), false));
    let r = shape_simple("ab c", &s);
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].width, r[0].glyphs.iter().map(|g| g.id).collect::<Vec<_>>()), (40.0, vec![2, 2, 1, 2]));
}

#[test]
fn spacing() {
    let (_, mut s) = boxes();
    (s.letter_spacing, s.word_spacing) = (1.0, 5.0);
    let r = &shape_simple("ab c", &s)[0];
    assert_eq!(r.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>(), [11.0, 11.0, 16.0, 11.0]);
    let r = &shape_simple("אב", &s)[0];
    assert_eq!(
        r.glyphs.iter().map(|g| (g.cluster, g.advance, g.dx)).collect::<Vec<_>>(),
        [(2, 11.0, 1.0), (0, 11.0, 1.0)]
    );
}

#[test]
fn runs_and_positions() {
    let (_, s) = boxes();
    let text = "ab אבג cd\tx\n\u{fffc}";
    let r = shape_simple(text, &s);
    let kinds: Vec<_> = r.iter().map(|r| (r.kind, &text[r.start..r.end], r.level)).collect();
    use Kind::*;
    assert_eq!(
        kinds,
        [
            (Text, "ab ", 0),
            (Text, "אבג", 1),
            (Text, " ", 0),
            (Text, "cd", 0),
            (Tab, "\t", 0),
            (Text, "x", 0),
            (Newline, "\n", 0),
            (Object, "\u{fffc}", 0)
        ]
    );
    let rtl = &r[1];
    assert_eq!([3, 5, 7, 9].map(|o| rtl.position(text, o)), [0.0, 10.0, 20.0, 30.0]);
    assert_eq!([-5.0, 4.0, 6.0, 26.0, 99.0].map(|x| rtl.offset_at(text, x)), [3, 3, 5, 9, 9]);
    let part = rtl.slice(text, std::slice::from_ref(&s), 5, 9);
    assert_eq!((part.start, part.end, part.width), (5, 9, 20.0));
    assert_eq!(part.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(), [7, 5]);
}

#[test]
fn marks_stay_with_their_letter() {
    let (_, s) = boxes();
    let text = "ae\u{301}\u{1f468}\u{200d}\u{1f469}b";
    let r = shape_simple(text, &s);
    let clusters: Vec<_> = r.iter().flat_map(|r| r.clusters().collect::<Vec<_>>()).map(|c| (c.0, c.1)).collect();
    assert_eq!(clusters, [(0, 1), (1, 4), (4, 15), (15, 16)]);
}

#[test]
fn web_fonts_by_character() {
    let db = FontDb::new();
    let font = |ranges, weight| WebFont { family: "some".into(), ranges, weight: Some(weight), ..WebFont::default() };
    db.add(&font(vec![(0x61, 0x62)], (400.0, 400.0)), box_font());
    db.add(&font(vec![(0x63, 0x63), (0x20, 0x20)], (400.0, 400.0)), box_font());
    db.add(&font(vec![], (700.0, 700.0)), box_font());
    let s = style(&db, "some");
    let r = shape_simple("abcc", &s);
    assert_eq!(r.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(0, 2), (2, 4)]);
    assert_eq!(s.fonts.primary().id, r[1].face.id);
    let bold = Query { families: vec![Family::Named("some".into())], weight: 900.0, ..Query::default() };
    let bold = db.find(&bold);
    assert!(Arc::ptr_eq(&bold.face_for("a"), bold.primary()));
    assert!(!bold.primary().embolden);
}

#[test]
fn imitated_bold_and_slant() {
    let (db, _) = boxes();
    let q = Query {
        families: vec![Family::Named("boxes".into())],
        weight: 700.0,
        slope: Slope::Italic,
        ..Query::default()
    };
    let f = db.find(&q).primary().clone();
    assert!(f.embolden && f.slant == 0.25);
    let b = f.shape_of(2).tight_bounds();
    // 192 below and 832 above the baseline, moved by a quarter of that, and the edge.
    assert!((b.x + 48.0 + 1024.0 / 68.0).abs() < 8.0, "{b:?}");
    assert!((b.h - 1024.0 - 1024.0 / 34.0).abs() < 1.0, "{b:?}");
    let plain = Query { fake_bold: false, fake_slant: false, ..q };
    let f = db.find(&plain).primary().clone();
    assert!(!f.embolden && f.slant == 0.0);
}

#[test]
fn pictures_of_glyphs() {
    let (_, s) = boxes();
    let face = s.fonts.primary();
    let mut cache = GlyphCache::default();
    let GlyphImage::Mask(m) = &*cache.get(face, 2, 16.0, 0, BLACK) else { panic!("a mask") };
    assert_eq!((m.bounds, m.data.iter().all(|&v| v == 255)), (tb_gfx::IRect::new(0, -13, 16, 3), true));
    let GlyphImage::Mask(m) = &*cache.get(face, 2, 16.0, 2, BLACK) else { panic!("a mask") };
    assert_eq!((m.bounds.x1, m.get(5, 0)), (17, 255));
    assert!((120..150).contains(&m.get(0, 0)), "{}", m.get(0, 0));
    assert!(matches!(&*cache.get(face, 1, 16.0, 0, BLACK), GlyphImage::Empty));
    let again = cache.get(face, 2, 16.0, 0, BLACK);
    assert!(Arc::ptr_eq(&again, &cache.get(face, 2, 16.0, 0, BLACK)));
}

/// Files that are cut off or have wrong bytes must not cause a panic.
#[test]
fn damaged_fonts() {
    let good = box_font();
    let mut seed = 1u32;
    let mut random = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed >> 8
    };
    for i in 0..3000 {
        let mut d = good.clone();
        if i % 3 == 0 {
            d.truncate(random() as usize % d.len());
        }
        for _ in 0..random() % 6 {
            if !d.is_empty() {
                let at = random() as usize % d.len();
                d[at] = random() as u8;
            }
        }
        let Some(font) = Font::parse(d, 0) else { continue };
        let face = Face::new(Arc::new(font), &[], false, 0.0);
        let mut out = Vec::new();
        let text = "a b\u{301} אב";
        let script = tb_unicode::Script::Latin;
        let input = Input { text, start: 0, end: text.len(), rtl: false, script, language: Tag(0), features: &[] };
        face.shape(&input, &mut out);
        GlyphCache::default().get(&face, 2, 12.0, 1, BLACK);
    }
}
