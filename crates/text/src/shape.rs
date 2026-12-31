//! Turns characters into glyphs.

use crate::data::*;
use crate::font::{Face, Table, Tag};
use crate::otl::{self, Applier, Info, Pos, Step, flag};
use std::sync::{Arc, Mutex, OnceLock};
use tb_unicode::{Category, Joining, NormalizationForm, Script};

/// A piece of text in one font, script and direction.
pub struct Input<'a> {
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
    pub rtl: bool,
    pub script: Script,
    /// Language system tag of OpenType, or zero.
    pub language: Tag,
    /// Features to turn on, off (0) or set to a value, in order of precedence.
    pub features: &'a [(Tag, u16)],
}

/// A glyph with its place. All measures are in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    /// Whether a line may be broken before this glyph without shaping again.
    pub safe: bool,
    /// Byte position of the first character it stands for.
    pub cluster: u32,
    pub advance: f32,
    pub dx: f32,
    pub dy: f32,
}

/// Glyph number for characters that show nothing.
pub const NOTHING: u16 = 0xffff;

/// Bits of `Info::mask`.
const ALL: u8 = 1;
const ISOLATED: u8 = 2;
const FINAL: u8 = 4;
const MEDIAL: u8 = 8;
const INITIAL: u8 = 16;
/// Parts of fractions written with U+2044.
const FRACTION: u8 = 32;
const NUMERATOR: u8 = 64;
const DENOMINATOR: u8 = 128;

/// Which lookups to apply for a script, language and set of features.
#[derive(Debug, Default)]
struct Plan {
    replace: Vec<Step>,
    position: Vec<Step>,
    kerns: bool,
    marks: bool,
    wants_kerning: bool,
    /// For mirrored forms of characters like brackets.
    mirror: Vec<Step>,
}

#[derive(PartialEq, Clone)]
struct Key {
    script: Script,
    language: Tag,
    rtl: bool,
    features: Vec<(Tag, u16)>,
}

#[derive(Default)]
pub(crate) struct Plans {
    list: Mutex<Vec<(Key, Arc<Plan>)>>,
    /// Class and mark class of every glyph.
    classes: OnceLock<Vec<(u8, u8)>>,
}

pub(crate) fn is_cursive(script: Script) -> bool {
    use Script::*;
    matches!(script, Arabic | Syriac | Mongolian | Nko)
}

/// The names OpenType has for a script, newest first.
fn script_tags(script: Script) -> &'static [Tag] {
    macro_rules! tags {
        ($($script:ident $($tag:literal)+),* $(,)?) => {
            match script {
                $(Script::$script => { const T: &[Tag] = &[$(Tag::new($tag)),+]; T })*
                _ => &[],
            }
        };
    }
    tags!(
        Latin b"latn", Greek b"grek", Cyrillic b"cyrl", Armenian b"armn", Hebrew b"hebr", Arabic b"arab",
        Syriac b"syrc", Thaana b"thaa", Nko b"nko ", Devanagari b"dev3" b"dev2" b"deva",
        Bengali b"bng3" b"bng2" b"beng", Gurmukhi b"gur3" b"gur2" b"guru", Gujarati b"gjr3" b"gjr2" b"gujr",
        Oriya b"ory3" b"ory2" b"orya", Tamil b"tml3" b"tml2" b"taml", Telugu b"tel3" b"tel2" b"telu",
        Kannada b"knd3" b"knd2" b"knda", Malayalam b"mlm3" b"mlm2" b"mlym", Sinhala b"sinh", Thai b"thai",
        Lao b"lao ", Tibetan b"tibt", Myanmar b"mym2" b"mymr", Georgian b"geor", Hangul b"hang", Ethiopic b"ethi",
        Cherokee b"cher", CanadianAboriginal b"cans", Khmer b"khmr", Mongolian b"mong", Hiragana b"kana",
        Katakana b"kana", Bopomofo b"bopo", Han b"hani", Yi b"yi  ", Gothic b"goth", Runic b"runr", Ogham b"ogam",
        Braille b"brai", Coptic b"copt", Tifinagh b"tfng", Balinese b"bali", Javanese b"java", Cham b"cham",
    )
}

/// The language system for a language tag like `de` or `zh-Hant`.
pub fn language_tag(language: &str) -> Tag {
    let lower = language.to_ascii_lowercase();
    let primary = lower.split('-').next().unwrap_or("");
    let t: &[u8; 4] = match primary {
        "ar" => b"ARA ",
        "az" => b"AZE ",
        "bg" => b"BGR ",
        "ca" => b"CAT ",
        "crh" => b"CRT ",
        "cs" => b"CSY ",
        "da" => b"DAN ",
        "de" => b"DEU ",
        "el" => b"ELL ",
        "en" => b"ENG ",
        "es" => b"ESP ",
        "fa" => b"FAR ",
        "fi" => b"FIN ",
        "fr" => b"FRA ",
        "he" | "iw" => b"IWR ",
        "hi" => b"HIN ",
        "hr" => b"HRV ",
        "hu" => b"HUN ",
        "id" => b"IND ",
        "it" => b"ITA ",
        "ja" => b"JAN ",
        "kk" => b"KAZ ",
        "ko" => b"KOR ",
        "ku" => b"KUR ",
        "lt" => b"LTH ",
        "lv" => b"LVI ",
        "mk" => b"MKD ",
        "mo" => b"MOL ",
        "mr" => b"MAR ",
        "ne" => b"NEP ",
        "nl" => b"NLD ",
        "nb" | "no" => b"NOR ",
        "nn" => b"NYN ",
        "pl" => b"PLK ",
        "pt" => b"PTG ",
        "ro" => b"ROM ",
        "ru" => b"RUS ",
        "sd" => b"SND ",
        "sk" => b"SKY ",
        "sl" => b"SLV ",
        "sr" => b"SRB ",
        "sv" => b"SVE ",
        "th" => b"THA ",
        "tr" => b"TRK ",
        "uk" => b"UKR ",
        "ur" => b"URD ",
        "vi" => b"VIT ",
        "zh" if lower.contains("hk") => b"ZHH ",
        "zh" if lower.contains("hant") || lower.contains("tw") || lower.contains("mo") => b"ZHT ",
        "zh" => b"ZHS ",
        _ => return Tag(0),
    };
    Tag::new(t)
}

impl Face {
    pub(crate) fn has_classes(&self) -> bool {
        u16(self.font.table(Table::Gdef), 4) != 0
    }

    /// Sets the glyph and what depends on it.
    #[inline]
    pub(crate) fn classify(&self, info: &mut Info, glyph: u16) {
        info.glyph = glyph;
        let classes = self.plans.classes.get_or_init(|| {
            let gdef = self.font.table(Table::Gdef);
            let glyphs = offset16(gdef, 4).unwrap_or(&[]);
            let marks = offset16(gdef, 10).unwrap_or(&[]);
            if glyphs.is_empty() {
                return Vec::new();
            }
            (0..self.font.glyph_count)
                .map(|g| (otl::class_of(glyphs, g) as u8, otl::class_of(marks, g) as u8))
                .collect()
        });
        if !classes.is_empty() {
            (info.class, info.mark_class) = classes.get(glyph as usize).copied().unwrap_or_default();
        }
    }

    fn plan(&self, input: &Input) -> Arc<Plan> {
        let mut list = self.plans.list.lock().unwrap_or_else(|e| e.into_inner());
        let same = |k: &Key| {
            k.script == input.script
                && k.rtl == input.rtl
                && k.language == input.language
                && k.features == input.features
        };
        if let Some((_, plan)) = list.iter().find(|p| same(&p.0)) {
            return plan.clone();
        }
        let plan = Arc::new(self.make_plan(input));
        let key =
            Key { script: input.script, language: input.language, rtl: input.rtl, features: input.features.to_vec() };
        if list.len() > 200 {
            list.clear();
        }
        list.push((key, plan.clone()));
        plan
    }

    fn make_plan(&self, input: &Input) -> Plan {
        let user = |tag: Tag| input.features.iter().rev().find(|f| f.0 == tag).map(|f| f.1);
        let mut plan = Plan { wants_kerning: user(Tag::new(b"kern")) != Some(0), ..Default::default() };
        let scripts = script_tags(input.script);
        // Which features apply, to which glyphs and in which order.
        let direction: [&[u8; 4]; 2] = if input.rtl { [b"rtla", b"rtlm"] } else { [b"ltra", b"ltrm"] };
        let everywhere: &[&[u8; 4]] = &[
            b"abvm", b"blwm", b"calt", b"ccmp", b"clig", b"curs", b"dist", b"kern", b"liga", b"locl", b"mark", b"mkmk",
            b"rclt", b"rlig",
        ];
        let mut stages: Vec<Vec<(Tag, u8)>> = vec![vec![(Tag::new(b"rvrn"), ALL)]];
        if is_cursive(input.script) {
            stages.push(vec![(Tag::new(b"ccmp"), ALL), (Tag::new(b"locl"), ALL)]);
            for (tag, mask) in [(b"isol", ISOLATED), (b"fina", FINAL), (b"medi", MEDIAL), (b"init", INITIAL)] {
                stages.push(vec![(Tag::new(tag), mask)]);
            }
            stages.push(vec![(Tag::new(b"rlig"), ALL)]);
            stages.push(vec![(Tag::new(b"calt"), ALL)]);
        }
        if input.script == Script::Hangul {
            stages.push([b"ljmo", b"vjmo", b"tjmo"].map(|t| (Tag::new(t), ALL)).to_vec());
        }
        let mut last: Vec<(Tag, u8)> = everywhere.iter().chain(&direction).map(|t| (Tag::new(t), ALL)).collect();
        for &(tag, _) in input.features {
            if !last.iter().any(|l| l.0 == tag) {
                last.push((tag, ALL));
            }
        }
        for (tag, mask) in [(b"frac", FRACTION), (b"numr", NUMERATOR), (b"dnom", DENOMINATOR)] {
            if !last.iter().any(|l| l.0 == Tag::new(tag)) {
                last.push((Tag::new(tag), mask));
            }
        }
        last.retain(|l| l.0 != Tag::new(b"rtlm"));
        stages.push(last);
        for positioning in [false, true] {
            let table = self.font.table(if positioning { Table::Gpos } else { Table::Gsub });
            let Some((system, _)) = otl::language_system(table, scripts, input.language) else { continue };
            let features = otl::features(table, system);
            let has = |t: &[u8; 4]| features.iter().any(|f| f.0 == Tag::new(t));
            if positioning {
                plan.kerns = has(b"kern");
                plan.marks = has(b"mark");
            }
            let collect = |stage: &[(Tag, u8)], required: bool| {
                let mut steps: Vec<Step> = Vec::new();
                for &(tag, index) in &features {
                    let wanted = if tag == Tag::default() {
                        required.then_some((ALL, 1))
                    } else {
                        let value = user(tag).unwrap_or(1);
                        stage.iter().find(|s| s.0 == tag && value > 0).map(|s| (s.1, value))
                    };
                    if let Some((mask, value)) = wanted {
                        otl::feature_lookups(table, index, &self.coords, |lookup| {
                            steps.push(Step { lookup, mask, value });
                        });
                    }
                }
                steps.sort_by_key(|s| s.lookup);
                steps.dedup_by(|b, a| {
                    let same = a.lookup == b.lookup;
                    if same {
                        a.mask |= b.mask;
                    }
                    same
                });
                steps
            };
            if positioning {
                let all: Vec<_> = stages.concat();
                plan.position = collect(&all, true);
            } else {
                for (i, stage) in stages.iter().enumerate() {
                    let steps = collect(stage, i + 1 == stages.len());
                    plan.replace.extend(steps);
                }
                plan.mirror = collect(&[(Tag::new(b"rtlm"), ALL)], false);
            }
        }
        plan
    }

    /// Shapes a piece of text. The glyphs come in the order they are shown, from
    /// left to right.
    pub fn shape(&self, input: &Input, out: &mut Vec<Glyph>) {
        let plan = self.plan(input);
        let mut info: Vec<Info> = Vec::with_capacity(input.end - input.start);
        self.map_characters(input, &mut info);
        if input.rtl {
            for i in 0..info.len() {
                let Some(m) = tb_unicode::mirrored(info[i].cp) else { continue };
                let glyph = self.font.glyph(m);
                if glyph != 0 {
                    self.classify(&mut info[i], glyph);
                } else if !plan.mirror.is_empty() {
                    let (mut one, mut nothing) = (vec![info[i]], Vec::new());
                    let mut a = Applier::new(self, false, &mut one, &mut nothing, true);
                    plan.mirror.iter().for_each(|s| a.run(s));
                    if let Some(g) = one.first() {
                        info[i] = *g;
                    }
                }
            }
        }
        if is_cursive(input.script) {
            connect_letters(input, &mut info);
        }
        if info.iter().any(|g| g.cp == 0x2044) {
            fractions(&mut info);
        }
        if !plan.replace.is_empty() {
            let mut nothing = Vec::new();
            let mut a = Applier::new(self, false, &mut info, &mut nothing, input.rtl);
            plan.replace.iter().for_each(|s| a.run(s));
        }

        let mut pos: Vec<Pos> =
            info.iter().map(|g| Pos { advance: self.advance(g.glyph), ..Default::default() }).collect();
        if !plan.position.is_empty() {
            let mut a = Applier::new(self, true, &mut info, &mut pos, input.rtl);
            plan.position.iter().for_each(|s| a.run(s));
        }
        if !plan.kerns && plan.wants_kerning {
            self.old_kerning(&mut info, &mut pos);
        }
        if !plan.marks {
            self.place_marks(&mut info, &mut pos, input.rtl);
        }
        // Marks take no room of their own.
        let hang = !plan.marks && !input.rtl;
        for (g, p) in info.iter().zip(&mut pos) {
            if g.class == otl::MARK {
                if hang && p.attached == 0 && p.advance != 0.0 {
                    p.dx -= p.advance;
                }
                p.advance = 0.0;
            }
            if g.flags & flag::INVISIBLE != 0 {
                *p = Pos { attached: p.attached, ..Default::default() };
            }
        }
        otl::finish(&mut pos, input.rtl);

        let first = info.first().map_or(0, |g| g.cluster);
        let from = out.len();
        out.extend(info.iter().zip(&pos).map(|(g, p)| Glyph {
            id: if g.flags & flag::INVISIBLE != 0 { NOTHING } else { g.glyph },
            safe: g.flags & flag::UNSAFE == 0 && g.cluster != first,
            cluster: g.cluster,
            advance: p.advance,
            dx: p.dx,
            dy: -p.dy,
        }));
        spaces(self, &info, &mut out[from..]);
        let text = &input.text[input.start..input.end];
        if text.bytes().any(|b| b >= 0xcc) {
            // What readers see as one character stays together.
            let mut end = 0;
            let mut start = 0;
            for g in &mut out[from..] {
                let at = g.cluster as usize - input.start;
                while at >= end {
                    (start, end) = (end, tb_unicode::next_grapheme(text, end));
                }
                if at > start {
                    g.cluster = (input.start + start) as u32;
                }
            }
        }
        if input.rtl {
            out[from..].reverse();
        }
    }

    /// The glyphs of the characters before any rule is applied.
    fn map_characters(&self, input: &Input, out: &mut Vec<Info>) {
        let text = &input.text[input.start..input.end];
        let simple_marks = !self.has_classes();
        let mut composed = false;
        for (at, c) in text.char_indices() {
            let cp = c as u32;
            let mut info = Info { cluster: (input.start + at) as u32, cp, mask: ALL, ..Default::default() };
            let glyph = self.glyph_or_similar(cp);
            if cp < 0x300 && cp != 0xad && (glyph != 0 || cp < 0xa0) {
                self.classify(&mut info, glyph);
                if cp < 0x20 || (0x7f..0xa0).contains(&cp) {
                    info.flags |= flag::INVISIBLE;
                }
                out.push(info);
                continue;
            }
            if is_selector(cp)
                && let Some(last) = out.last_mut()
                && let Some(glyph) = self.font.glyph_variant(last.cp, cp)
            {
                self.classify(last, glyph);
                continue;
            }
            // Thai and Lao vowels that consist of two parts, the first of which
            // comes before tone marks.
            if matches!(cp, 0xe33 | 0xeb3) {
                let (mark, vowel) = if cp == 0xe33 { (0xe4d, 0xe32) } else { (0xecd, 0xeb2) };
                let tones = |c: u32| matches!(c, 0xe34..=0xe37 | 0xe47..=0xe4e | 0xeb4..=0xeb7 | 0xec8..=0xecd);
                let mut i = out.len();
                while i > 0 && tones(out[i - 1].cp) {
                    i -= 1;
                }
                let mut first = Info { cp: mark, ..info };
                self.classify(&mut first, self.font.glyph(mark));
                out.insert(i, first);
                info.cp = vowel;
                self.classify(&mut info, self.font.glyph(vowel));
                out.push(info);
                continue;
            }
            let category = tb_unicode::category(cp);
            let is_mark = matches!(category, Category::Mn | Category::Mc | Category::Me);
            composed |= is_mark && tb_unicode::combining_class(cp) != 0;
            if glyph == 0 && !is_mark && !composed {
                // The font may have the parts of the character.
                composed = tb_unicode::normalize([cp], NormalizationForm::Nfd).len() > 1;
            }
            self.classify(&mut info, glyph);
            if simple_marks && category == Category::Mn {
                info.class = otl::MARK;
            }
            composed |= matches!(cp, 0x1160..=0x11ff);
            if tb_unicode::is_default_ignorable(cp) {
                info.flags |= flag::INVISIBLE;
                if cp == 0x200c {
                    info.flags |= flag::NON_JOINER;
                }
            }
            out.push(info);
        }
        if composed {
            self.normalize(out);
        }
    }

    /// Puts letters and marks together where the font has a glyph for both, and
    /// takes them apart where it does not.
    fn normalize(&self, info: &mut Vec<Info>) {
        let mut out: Vec<Info> = Vec::with_capacity(info.len());
        let mut i = 0;
        while i < info.len() {
            let from = i;
            i += 1;
            let joins = |cp| matches!(cp, 0x1160..=0x11ff) || tb_unicode::combining_class(cp) != 0;
            while i < info.len() && joins(info[i].cp) {
                i += 1;
            }
            let part = &info[from..i];
            if part.len() == 1 && part[0].glyph != 0 {
                out.push(part[0]);
                continue;
            }
            let missing = |v: &[u32]| v.iter().filter(|&&c| self.font.glyph(c) == 0).count();
            let mut best = tb_unicode::normalize(part.iter().map(|g| g.cp), NormalizationForm::Nfc);
            if missing(&best) > 0 {
                best = self.compose(part.iter().map(|g| g.cp));
                let original: Vec<u32> = part.iter().map(|g| g.cp).collect();
                let lost = missing(&best);
                if lost > missing(&original) || (lost > 0 && original.len() == 1) {
                    best = original;
                }
            }
            // The order of Unicode is not the one fonts expect.
            best.sort_by_key(|&c| mark_order(c));
            for cp in best {
                let mut g = Info { cp, cluster: part[0].cluster, mask: ALL, ..Default::default() };
                self.classify(&mut g, self.font.glyph(cp));
                if !self.has_classes() && tb_unicode::category(cp) == Category::Mn {
                    g.class = otl::MARK;
                }
                if tb_unicode::is_default_ignorable(cp) {
                    g.flags |= flag::INVISIBLE;
                }
                out.push(g);
            }
        }
        *info = out;
    }

    /// Joins those marks to the letter for which the font has a glyph.
    fn compose(&self, cps: impl Iterator<Item = u32>) -> Vec<u32> {
        let split = tb_unicode::normalize(cps, NormalizationForm::Nfd);
        let mut out: Vec<u32> = Vec::new();
        for c in split {
            let class = tb_unicode::combining_class(c);
            let blocked = out.len() > 1 && out.last().is_some_and(|&l| tb_unicode::combining_class(l) >= class);
            if let Some(&first) = out.first()
                && !blocked
                && let &[one] = &tb_unicode::normalize([first, c], NormalizationForm::Nfc)[..]
                && self.font.glyph(one) != 0
            {
                out[0] = one;
            } else {
                out.push(c);
            }
        }
        out
    }

    /// The glyph of a character or of one that looks the same.
    #[inline]
    pub fn glyph_or_similar(&self, cp: u32) -> u16 {
        let g = self.font.glyph(cp);
        if g != 0 { g } else { self.similar(cp) }
    }

    fn similar(&self, cp: u32) -> u16 {
        match cp {
            0..=0x1f | 0xa0 | 0x2000..=0x200a | 0x202f | 0x205f | 0x3000 => self.font.glyph(0x20),
            0x2011 if self.font.glyph(0x2010) != 0 => self.font.glyph(0x2010),
            0x2010 | 0x2011 | 0xad => self.font.glyph(0x2d),
            _ => 0,
        }
    }

    /// Places marks by the shapes of the glyphs, for fonts that do not say where
    /// they belong.
    fn place_marks(&self, info: &mut [Info], pos: &mut [Pos], rtl: bool) {
        // Across it counts how wide the letter is with the space around it.
        let measure = |g: &Info| {
            let r = self.outline(g.glyph).tight_bounds();
            tb_gfx::Rect::new(0.0, r.y, self.advance(g.glyph), r.h)
        };
        let mut base: Option<(usize, tb_gfx::Rect)> = None;
        let mut last = 0;
        for i in 0..info.len() {
            let class = if info[i].cp < 0x300 { 0 } else { tb_unicode::combining_class(info[i].cp) };
            if class == 0 {
                base = None;
                if info.get(i + 1).is_some_and(|n| n.cp >= 0x300 && tb_unicode::combining_class(n.cp) != 0) {
                    base = Some((i, measure(&info[i])));
                    last = 0;
                }
                continue;
            }
            let Some((b, whole)) = &mut base else { continue };
            // Marks of another kind start again at the letter.
            if class != last {
                last = class;
                *whole = measure(&info[*b]);
            }
            let mark = self.outline(info[i].glyph).tight_bounds();
            let gap = self.font.units / 16.0;
            let x = match class {
                200 | 218 | 228 => whole.x - mark.x,
                216 | 222 | 232 => whole.right() - mark.right(),
                _ => whole.center().x - mark.center().x,
            };
            // Here y points down.
            let mut y = 0.0;
            if matches!(class, 200 | 202 | 218 | 220 | 222 | 233) {
                let gap = if class < 210 { 0.0 } else { gap };
                y = (whole.bottom() + gap - mark.y).max(0.0);
                whole.h = whole.h.max(mark.bottom() + y - whole.y);
            } else if matches!(class, 214 | 216 | 228 | 230 | 232 | 234) {
                let gap = if class < 220 { 0.0 } else { gap };
                y = whole.y - gap - mark.bottom();
                if y > 0.0 {
                    y /= 2.0;
                }
                let top = whole.y.min(mark.y + y);
                (whole.y, whole.h) = (top, whole.bottom() - top);
            }
            let back: f32 = if rtl { 0.0 } else { pos[*b..i].iter().map(|p| p.advance).sum() };
            pos[i] = Pos { dx: x - back, dy: -y, ..Default::default() };
            let (from, to) = (info[*b].cluster, &mut info[i]);
            if to.cluster != from {
                to.flags |= flag::UNSAFE;
            }
        }
    }

    fn old_kerning(&self, info: &mut [Info], pos: &mut [Pos]) {
        let kern = self.font.table(Table::Kern);
        if u16(kern, 0) != 0 || kern.is_empty() {
            return;
        }
        let mut before: Option<usize> = None;
        for i in 0..info.len() {
            if info[i].class == otl::MARK || info[i].flags & flag::INVISIBLE != 0 {
                continue;
            }
            if let Some(b) = before {
                let k = otl::kerning(kern, info[b].glyph, info[i].glyph);
                if k != 0.0 {
                    let half = (k / 2.0).floor();
                    pos[b].advance += half;
                    pos[i].advance += k - half;
                    pos[i].dx += k - half;
                    info[i].flags |= flag::UNSAFE;
                }
            }
            before = Some(i);
        }
    }
}

/// The order of marks on a letter. It differs from that of Unicode for Hebrew and
/// Arabic, where fonts expect dots and doubling first.
fn mark_order(cp: u32) -> u8 {
    let class = if cp < 0x300 { 0 } else { tb_unicode::combining_class(cp) };
    const HEBREW: [u8; 17] = [22, 15, 16, 17, 23, 18, 19, 20, 21, 14, 24, 12, 25, 13, 10, 11, 26];
    match class {
        10..=26 => HEBREW[class as usize - 10],
        27..=32 => class + 1,
        33 => 27,
        _ => class,
    }
}

fn is_selector(cp: u32) -> bool {
    matches!(cp, 0xfe00..=0xfe0f | 0xe0100..=0xe01ef)
}

/// Widths of spaces the font has no glyph for.
fn spaces(face: &Face, info: &[Info], out: &mut [Glyph]) {
    for (g, o) in info.iter().zip(out) {
        if !matches!(g.cp, 0x2000..=0x200a | 0x202f | 0x205f | 0x3000) || face.font.glyph(g.cp) != 0 {
            continue;
        }
        let em = face.font.units;
        o.advance = match g.cp {
            0x2000 | 0x2002 => em / 2.0,
            0x2001 | 0x2003 | 0x3000 => em,
            0x2004 => em / 3.0,
            0x2005 => em / 4.0,
            0x2006 => em / 6.0,
            0x2007 => face.advance(face.font.glyph('0' as u32)),
            0x2008 => face.advance(face.font.glyph('.' as u32)),
            0x2009 => em / 5.0,
            0x200a => em / 10.0,
            0x205f => em * 4.0 / 18.0,
            _ => face.advance(face.font.glyph(' ' as u32)) / 2.0,
        };
    }
}

/// Marks the digits around fraction slashes.
fn fractions(info: &mut [Info]) {
    let is_digit = |g: &Info| tb_unicode::category(g.cp) == Category::Nd;
    for i in 0..info.len() {
        if info[i].cp != 0x2044 {
            continue;
        }
        let from = (0..i).rev().take_while(|&k| is_digit(&info[k])).last().unwrap_or(i);
        let to = (i + 1..info.len()).take_while(|&k| is_digit(&info[k])).last().unwrap_or(i);
        if from == i || to == i {
            continue;
        }
        let first = info[from].cluster;
        for (k, g) in info[from..=to].iter_mut().enumerate() {
            g.mask |= FRACTION;
            match (from + k).cmp(&i) {
                std::cmp::Ordering::Less => g.mask |= NUMERATOR,
                std::cmp::Ordering::Greater => g.mask |= DENOMINATOR,
                std::cmp::Ordering::Equal => {}
            }
            if g.cluster != first {
                g.flags |= flag::UNSAFE;
            }
        }
    }
}

/// Chooses the forms of letters that connect to each other.
fn connect_letters(input: &Input, info: &mut [Info]) {
    let joins = |cp: u32| tb_unicode::joining(cp);
    let forward = |j: Joining| matches!(j, Joining::Dual | Joining::Left | Joining::Causing);
    let backward = |j: Joining| matches!(j, Joining::Dual | Joining::Right | Joining::Causing);
    // The text around counts as well.
    let outside = |mut it: Box<dyn Iterator<Item = char> + '_>| {
        it.find_map(|c| Some(joins(c as u32)).filter(|&j| j != Joining::Transparent)).unwrap_or(Joining::None)
    };
    let mut before = outside(Box::new(input.text[..input.start].chars().rev()));
    let after = outside(Box::new(input.text[input.end..].chars()));
    let letters: Vec<usize> = (0..info.len()).filter(|&i| joins(info[i].cp) != Joining::Transparent).collect();
    for (k, &i) in letters.iter().enumerate() {
        let own = joins(info[i].cp);
        let next = letters.get(k + 1).map_or(after, |&n| joins(info[n].cp));
        let to_previous = forward(before) && backward(own);
        let to_next = forward(own) && backward(next);
        if own != Joining::None {
            info[i].mask |= match (to_previous, to_next) {
                (false, false) => ISOLATED,
                (true, false) => FINAL,
                (true, true) => MEDIAL,
                (false, true) => INITIAL,
            };
        }
        if to_previous && info[i].cluster != input.start as u32 {
            info[i].flags |= flag::UNSAFE;
        }
        before = own;
    }
}
