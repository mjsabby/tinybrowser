//! Finds the fonts for styles.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use tb_css::length::Unit;
use tb_css::properties::{Font, Style};
use tb_css::types::text::{FontFamily, FontStyle, LineHeight};
use tb_css::types::{AutoNone, Caps, FontPosition, Kerning};
use tb_dom::{Atom, names};
use tb_text::{Face, Family, FontDb, FontSet, Generic, Query, Slope, Tag, TextStyle, language_tag};

use crate::px::Px;

/// The height of characters above and below the baseline, in whole pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heights {
    pub ascent: Px,
    pub descent: Px,
    pub gap: Px,
}

impl Heights {
    pub fn of(face: &Face, size: f32) -> Heights {
        let m = &face.metrics;
        let (ascent, descent) = ((m.ascent * size).round(), (m.descent * size).round());
        Heights { ascent: Px::new(ascent), descent: Px::new(descent), gap: Px::new((m.line_gap * size).max(0.0)) }
    }
    pub fn normal_line(&self) -> Px {
        self.ascent + self.descent + self.gap.round()
    }
}

/// The font of a style with everything that layout needs to know.
#[derive(Debug)]
pub struct FontInfo {
    pub text: TextStyle,
    pub heights: Heights,
    /// The height of lines, or `None` if it follows from the fonts.
    pub line: Option<Px>,
    /// Half of the height of an `x`.
    pub half_x: f32,
}

impl FontInfo {
    pub fn line_height(&self) -> Px {
        self.line.unwrap_or_else(|| self.heights.normal_line())
    }
}

pub struct Fonts {
    pub db: FontDb,
    /// By the address of the group of properties, which is kept.
    known: RefCell<HashMap<(usize, Atom), (Rc<Font>, Rc<FontInfo>)>>,
    sets: RefCell<Vec<(Rc<Font>, Atom, Arc<FontSet>)>>,
    version: Cell<u32>,
    /// The families that texts have asked for, in small letters.
    pub asked: RefCell<HashSet<Rc<str>>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts {
            db: FontDb::new(),
            known: RefCell::default(),
            sets: RefCell::default(),
            version: Cell::new(0),
            asked: RefCell::default(),
        }
    }
}

impl Fonts {
    /// To be called when there are new fonts.
    pub fn forget(&self) {
        self.known.borrow_mut().clear();
        self.sets.borrow_mut().clear();
        self.version.set(self.version.get() + 1);
    }
    pub fn version(&self) -> u32 {
        self.version.get()
    }

    pub fn get(&self, style: &Style, language: Atom) -> Rc<FontInfo> {
        let key = (Rc::as_ptr(&style.font) as usize, language);
        if let Some((_, f)) = self.known.borrow().get(&key) {
            return f.clone();
        }
        let info = Rc::new(self.make(&style.font, language));
        let mut known = self.known.borrow_mut();
        if known.len() > 5000 {
            known.clear();
        }
        known.insert(key, (style.font.clone(), info.clone()));
        info
    }

    fn set(&self, f: &Rc<Font>, language: Atom) -> Arc<FontSet> {
        let same = |o: &Font| {
            o.family == f.family
                && o.size == f.size
                && o.weight == f.weight
                && o.stretch == f.stretch
                && o.style == f.style
                && o.variations == f.variations
                && o.optical_sizing == f.optical_sizing
                && o.synthesis_weight == f.synthesis_weight
                && o.synthesis_style == f.synthesis_style
        };
        let mut sets = self.sets.borrow_mut();
        if let Some(s) = sets.iter().rev().find(|s| s.1 == language && same(&s.0)) {
            return s.2.clone();
        }
        let family = |f: &FontFamily| match f {
            FontFamily::Named(n) => {
                let name = n.to_lowercase();
                self.asked.borrow_mut().insert((&name[..]).into());
                Family::Named(name.into())
            }
            FontFamily::Generic(g) => Family::Generic(Generic::from_name(g).unwrap_or(Generic::Serif)),
        };
        let query = Query {
            families: f.family.iter().map(family).collect(),
            weight: f.weight.value(),
            stretch: f.stretch.0,
            slope: match f.style {
                FontStyle::Normal => Slope::Normal,
                FontStyle::Italic => Slope::Italic,
                FontStyle::Oblique(a) => Slope::Oblique(a),
            },
            settings: f.variations.0.iter().map(|s| (Tag::new(&s.tag), s.value)).collect(),
            optical_size: (f.optical_sizing == AutoNone::Auto).then(|| f.size.px().unwrap_or(16.0)),
            fake_bold: f.synthesis_weight == AutoNone::Auto,
            fake_slant: f.synthesis_style == AutoNone::Auto,
            language: language.as_str().into(),
        };
        let set = self.db.find(&query);
        if sets.len() > 500 {
            sets.clear();
        }
        sets.push((f.clone(), language, set.clone()));
        set
    }

    fn make(&self, f: &Rc<Font>, language: Atom) -> FontInfo {
        let size = f.size.px().unwrap_or(16.0);
        let fonts = self.set(f, language);
        let mut features: Vec<(Tag, u16)> = Vec::new();
        let mut add = |name: &[u8; 4], v: u16| {
            let tag = Tag::new(name);
            if !features.iter().any(|x| x.0 == tag) {
                features.push((tag, v));
            }
        };
        f.features.0.iter().for_each(|s| add(&s.tag, s.value as u16));
        f.ligatures.features().chain(f.numeric.features()).for_each(|(t, v)| add(t, v));
        match f.caps {
            Caps::Normal => {}
            Caps::Small => add(b"smcp", 1),
            Caps::AllSmall => {
                add(b"smcp", 1);
                add(b"c2sc", 1);
            }
            Caps::Petite => add(b"pcap", 1),
            Caps::AllPetite => {
                add(b"pcap", 1);
                add(b"c2pc", 1);
            }
            Caps::Unicase => add(b"unic", 1),
            Caps::Titling => add(b"titl", 1),
        }
        match f.position {
            FontPosition::Normal => {}
            FontPosition::Sub => add(b"subs", 1),
            FontPosition::Super => add(b"sups", 1),
        }
        if f.kerning == Kerning::None {
            add(b"kern", 0);
        }
        let letter_spacing = f.letter_spacing.resolve(size);
        // Letters that are spaced out do not form ligatures.
        if letter_spacing != 0.0 {
            for t in [b"liga", b"clig", b"dlig", b"hlig", b"calt"] {
                add(t, 0);
            }
        }
        let primary = fonts.primary();
        let line = match &f.line_height {
            LineHeight::Normal => None,
            LineHeight::Number(n) => Some(Px::new(n * size)),
            LineHeight::Length(l) => Some(Px::new(l.resolve(size))),
        };
        FontInfo {
            heights: Heights::of(primary, size),
            line,
            half_x: primary.metrics.x_height * size / 2.0,
            text: TextStyle {
                fonts,
                size,
                features,
                language: language_tag(language.as_str()),
                letter_spacing,
                word_spacing: f.word_spacing.resolve(size),
            },
        }
    }

    /// Sizes for units that depend on the font.
    pub fn measure(&self, style: &Style, unit: Unit) -> f32 {
        let info = self.get(style, names::EMPTY);
        let face = info.text.fonts.primary();
        let size = info.text.size;
        let advance = |c: char| Some(face.font.glyph(c as u32)).filter(|g| *g != 0).map(|g| face.advance(g));
        match unit {
            Unit::Ex => face.metrics.x_height * size,
            Unit::Cap => face.metrics.cap_height * size,
            Unit::Ch => advance('0').unwrap_or(0.5) * size,
            Unit::Ic => advance('\u{6c34}').unwrap_or(1.0) * size,
            Unit::Lh => info.line_height().f(),
            _ => size,
        }
    }
}
