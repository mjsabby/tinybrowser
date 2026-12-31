//! Values of the properties of fonts, text, lists and generated content.

use super::paint::Image;
use super::*;

// ---- fonts -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontFamily {
    Named(Rc<str>),
    Generic(&'static str),
}

const GENERIC: &[&str] = &[
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
    "math",
    "emoji",
    "fangsong",
];

impl InList for FontFamily {}
impl Css for FontFamily {
    fn parse(p: &mut Parser) -> Option<Self> {
        if let Some(s) = p.string_token() {
            return Some(FontFamily::Named(s.into()));
        }
        let mut name = p.ident()?.to_string();
        while let Some(w) = p.ident() {
            name.push(' ');
            name.push_str(&w);
        }
        if let Some(g) = GENERIC.iter().find(|g| name.eq_ignore_ascii_case(g)) {
            return Some(FontFamily::Generic(g));
        }
        if matches!(&*name.to_ascii_lowercase(), "inherit" | "initial" | "unset" | "revert" | "revert-layer") {
            return None;
        }
        // What other browsers call it.
        if name.eq_ignore_ascii_case("-apple-system") || name.eq_ignore_ascii_case("blinkmacsystemfont") {
            return Some(FontFamily::Generic("system-ui"));
        }
        Some(FontFamily::Named(name.into()))
    }
    fn write(&self, out: &mut String) {
        let name = match self {
            FontFamily::Generic(g) => return out.push_str(g),
            FontFamily::Named(n) => n,
        };
        let simple = name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if simple { out.push_str(name) } else { write_string(name, out) }
    }
}

pub fn parse_font_size(p: &mut Parser) -> Option<Length> {
    const SIZES: &[(&str, f32)] = &[
        ("xx-small", 9.0),
        ("x-small", 10.0),
        ("small", 13.0),
        ("medium", 16.0),
        ("large", 18.0),
        ("x-large", 24.0),
        ("xx-large", 32.0),
        ("xxx-large", 48.0),
    ];
    if let Some(s) = SIZES.iter().find(|s| p.word(s.0)) {
        return Some(Length::Px(s.1));
    }
    if p.word("larger") {
        return Some(Length::Unit(1.2, length::Unit::Em));
    }
    if p.word("smaller") {
        return Some(Length::Unit(1.0 / 1.2, length::Unit::Em));
    }
    length::positive_length_percentage(p)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontWeight {
    Number(f32),
    Bolder,
    Lighter,
}

impl FontWeight {
    pub fn value(self) -> f32 {
        match self {
            FontWeight::Number(v) => v,
            _ => 400.0,
        }
    }
    /// The weight given that of the parent.
    pub fn relative_to(self, parent: f32) -> FontWeight {
        FontWeight::Number(match self {
            FontWeight::Number(v) => v,
            FontWeight::Bolder => match parent {
                p if p < 350.0 => 400.0,
                p if p < 550.0 => 700.0,
                p => p.max(900.0),
            },
            FontWeight::Lighter => match parent {
                p if p < 100.0 => p,
                p if p < 550.0 => 100.0,
                p if p < 750.0 => 400.0,
                _ => 700.0,
            },
        })
    }
}

impl Css for FontWeight {
    fn parse(p: &mut Parser) -> Option<Self> {
        Some(match p.ident() {
            Some(w) => match &*w.to_ascii_lowercase() {
                "normal" => FontWeight::Number(400.0),
                "bold" => FontWeight::Number(700.0),
                "bolder" => FontWeight::Bolder,
                "lighter" => FontWeight::Lighter,
                _ => return None,
            },
            None => FontWeight::Number(length::number(p).filter(|v| (1.0..=1000.0).contains(v))?),
        })
    }
    fn write(&self, out: &mut String) {
        match self {
            FontWeight::Number(v) => write_number(*v, out),
            FontWeight::Bolder => out.push_str("bolder"),
            FontWeight::Lighter => out.push_str("lighter"),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        Some(FontWeight::Number(self.value().mix(&o.value(), t, c)?.clamp(1.0, 1000.0)))
    }
}

/// The width of letters in percent of normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontStretch(pub f32);

impl Css for FontStretch {
    fn parse(p: &mut Parser) -> Option<Self> {
        const NAMES: &[(&str, f32)] = &[
            ("ultra-condensed", 50.0),
            ("extra-condensed", 62.5),
            ("condensed", 75.0),
            ("semi-condensed", 87.5),
            ("normal", 100.0),
            ("semi-expanded", 112.5),
            ("expanded", 125.0),
            ("extra-expanded", 150.0),
            ("ultra-expanded", 200.0),
        ];
        let named = NAMES.iter().find(|n| p.word(n.0)).map(|n| n.1);
        named.or_else(|| length::percentage(p).filter(|v| *v >= 0.0)).map(FontStretch)
    }
    fn write(&self, out: &mut String) {
        write_number(self.0, out);
        out.push('%');
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        self.0.mix(&o.0, t, c).map(FontStretch)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique(f32),
}

impl Css for FontStyle {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("normal") {
            Some(FontStyle::Normal)
        } else if p.word("italic") {
            Some(FontStyle::Italic)
        } else if p.word("oblique") {
            Some(FontStyle::Oblique(length::angle(p).unwrap_or(14.0)))
        } else {
            None
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            FontStyle::Normal => out.push_str("normal"),
            FontStyle::Italic => out.push_str("italic"),
            FontStyle::Oblique(a) => {
                out.push_str("oblique");
                if *a != 14.0 {
                    out.push(' ');
                    write_number(*a, out);
                    out.push_str("deg");
                }
            }
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        let angle = |s: &Self| match s {
            FontStyle::Normal => Some(0.0),
            FontStyle::Oblique(a) => Some(*a),
            FontStyle::Italic => None,
        };
        angle(self)?.mix(&angle(o)?, t, c).map(FontStyle::Oblique)
    }
}

/// Four letters and a number: a feature or an axis of a font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSetting {
    pub tag: [u8; 4],
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSettings(pub Rc<[FontSetting]>);

impl FontSettings {
    fn read(p: &mut Parser, value: impl Fn(&mut Parser) -> Option<f32>) -> Option<Self> {
        if p.word("normal") {
            return Some(FontSettings(Rc::new([])));
        }
        let list = p.list(|p| {
            let tag: [u8; 4] = p.string_token()?.as_bytes().try_into().ok()?;
            Some(FontSetting { tag, value: value(p)? })
        })?;
        Some(FontSettings(list.into()))
    }
    pub fn parse_features(p: &mut Parser) -> Option<Self> {
        Self::read(p, |p| {
            Some(if p.word("on") {
                1.0
            } else if p.word("off") {
                0.0
            } else {
                length::integer(p).map_or(1.0, |v| v as f32)
            })
        })
    }
}

impl Css for FontSettings {
    fn parse(p: &mut Parser) -> Option<Self> {
        Self::read(p, length::number)
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "normal" } else { "" });
        for (i, s) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { ", " } else { "" });
            write_string(&String::from_utf8_lossy(&s.tag), out);
            out.push(' ');
            write_number(s.value, out);
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        if self.0.len() != o.0.len() {
            return None;
        }
        let mixed = self.0.iter().map(|s| {
            let other = o.0.iter().find(|x| x.tag == s.tag)?;
            Some(FontSetting { tag: s.tag, value: s.value.mix(&other.value, t, c)? })
        });
        mixed.collect::<Option<Vec<_>>>().map(|l| FontSettings(l.into()))
    }
}

/// Words that turn features of fonts on or off, as for `font-variant-numeric`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variant(pub u16);

/// The words with the feature they set and its value. Words of one group exclude each
/// other.
const VARIANTS: &[(&str, &[u8; 4], u16, u8)] = &[
    ("common-ligatures", b"liga", 1, 1),
    ("no-common-ligatures", b"liga", 0, 1),
    ("discretionary-ligatures", b"dlig", 1, 2),
    ("no-discretionary-ligatures", b"dlig", 0, 2),
    ("historical-ligatures", b"hlig", 1, 3),
    ("no-historical-ligatures", b"hlig", 0, 3),
    ("contextual", b"calt", 1, 4),
    ("no-contextual", b"calt", 0, 4),
    ("lining-nums", b"lnum", 1, 5),
    ("oldstyle-nums", b"onum", 1, 5),
    ("proportional-nums", b"pnum", 1, 6),
    ("tabular-nums", b"tnum", 1, 6),
    ("diagonal-fractions", b"frac", 1, 7),
    ("stacked-fractions", b"afrc", 1, 7),
    ("ordinal", b"ordn", 1, 8),
    ("slashed-zero", b"zero", 1, 9),
];

impl Variant {
    /// All ligatures off.
    const NONE: Variant = Variant(0b1010_1010);

    fn read(p: &mut Parser, groups: std::ops::RangeInclusive<u8>) -> Option<Variant> {
        if p.word("normal") {
            return Some(Variant(0));
        }
        if *groups.start() == 1 && p.word("none") {
            return Some(Variant::NONE);
        }
        let (mut bits, mut seen) = (0, 0u16);
        let free = |v: &(&str, &[u8; 4], u16, u8), seen: u16| groups.contains(&v.3) && seen >> v.3 & 1 == 0;
        while let Some((i, v)) = VARIANTS.iter().enumerate().find(|(_, v)| free(v, seen) && p.word(v.0)) {
            bits |= 1 << i;
            seen |= 1 << v.3;
        }
        (bits != 0).then_some(Variant(bits))
    }
    pub fn parse_ligatures(p: &mut Parser) -> Option<Variant> {
        Self::read(p, 1..=4)
    }
    fn chosen(self) -> impl Iterator<Item = &'static (&'static str, &'static [u8; 4], u16, u8)> {
        VARIANTS.iter().enumerate().filter(move |(i, _)| self.0 >> i & 1 == 1).map(|(_, v)| v)
    }
    pub fn features(self) -> impl Iterator<Item = (&'static [u8; 4], u16)> {
        self.chosen().map(|v| (v.1, v.2))
    }
}

impl Css for Variant {
    fn parse(p: &mut Parser) -> Option<Self> {
        Self::read(p, 5..=9)
    }
    fn write(&self, out: &mut String) {
        out.push_str(&match self.0 {
            0 => "normal".into(),
            v if v == Self::NONE.0 => "none".into(),
            _ => self.chosen().map(|v| v.0).collect::<Vec<_>>().join(" "),
        });
    }
}

// ---- text ------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    /// Times the size of the font.
    Number(f32),
    Length(Length),
}

impl Css for LineHeight {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("normal") {
            return Some(LineHeight::Normal);
        }
        let number = length::positive_number(p).map(LineHeight::Number);
        number.or_else(|| length::positive_length_percentage(p).map(LineHeight::Length))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            // Percentages are of the size of the font and inherited as lengths.
            LineHeight::Length(l) => LineHeight::Length(Length::Px(l.computed(cx).resolve(cx.font_size))),
            l => l.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            LineHeight::Normal => out.push_str("normal"),
            LineHeight::Number(v) => write_number(*v, out),
            LineHeight::Length(l) => l.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, c: Color) -> Option<Self> {
        match (self, o) {
            (LineHeight::Number(a), LineHeight::Number(b)) => a.mix(b, t, c).map(LineHeight::Number),
            (LineHeight::Length(a), LineHeight::Length(b)) => Some(LineHeight::Length(a.mix(b, t))),
            _ => None,
        }
    }
}

/// Space between letters or words; `normal` is zero.
pub fn parse_spacing(p: &mut Parser) -> Option<Length> {
    if p.word("normal") { Some(Length::ZERO) } else { length::length_percentage(p) }
}

/// The width of a tab: a number of spaces or a length.
#[derive(Clone, Debug, PartialEq)]
pub enum TabSize {
    Spaces(f32),
    Length(Length),
}

impl Css for TabSize {
    fn parse(p: &mut Parser) -> Option<Self> {
        let spaces = length::positive_number(p).map(TabSize::Spaces);
        spaces.or_else(|| length::positive_length(p).map(TabSize::Length))
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            TabSize::Length(l) => TabSize::Length(l.computed(cx)),
            t => t.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            TabSize::Spaces(n) => write_number(*n, out),
            TabSize::Length(l) => l.write(out),
        }
    }
}

/// Lines drawn with the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecorationLine(pub u8);

impl DecorationLine {
    pub const UNDERLINE: u8 = 1;
    pub const OVERLINE: u8 = 2;
    pub const LINE_THROUGH: u8 = 4;
    const WORDS: &[(&str, u8)] =
        &[("underline", Self::UNDERLINE), ("overline", Self::OVERLINE), ("line-through", Self::LINE_THROUGH)];
}

impl Css for DecorationLine {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") { Some(DecorationLine(0)) } else { bits(p, Self::WORDS).map(DecorationLine) }
    }
    fn write(&self, out: &mut String) {
        write_bits(self.0, Self::WORDS, "none", out);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Thickness {
    Auto,
    FromFont,
    Length(Length),
}

impl Css for Thickness {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") {
            Some(Thickness::Auto)
        } else if p.word("from-font") {
            Some(Thickness::FromFont)
        } else {
            length::length_percentage(p).map(Thickness::Length)
        }
    }
    fn computed(&self, cx: &Context) -> Self {
        match self {
            Thickness::Length(l) => Thickness::Length(l.computed(cx)),
            t => t.clone(),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            Thickness::Auto => out.push_str("auto"),
            Thickness::FromFont => out.push_str("from-font"),
            Thickness::Length(l) => l.write(out),
        }
    }
    fn mix(&self, o: &Self, t: f32, _: Color) -> Option<Self> {
        match (self, o) {
            (Thickness::Length(a), Thickness::Length(b)) => Some(Thickness::Length(a.mix(b, t))),
            _ => None,
        }
    }
}

/// How many lines to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineClamp(pub Option<u32>);

impl Css for LineClamp {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(LineClamp(None));
        }
        length::integer(p).filter(|n| *n > 0).map(|n| LineClamp(Some(n as u32)))
    }
    fn write(&self, out: &mut String) {
        out.push_str(&self.0.map_or("none".into(), |n| n.to_string()));
    }
}

// ---- lists and generated content ---------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterStyle {
    None,
    Disc,
    Circle,
    Square,
    DisclosureOpen,
    DisclosureClosed,
    Decimal,
    DecimalLeadingZero,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
    LowerGreek,
}

const COUNTER_STYLES: &[(&str, CounterStyle)] = &[
    ("none", CounterStyle::None),
    ("disc", CounterStyle::Disc),
    ("circle", CounterStyle::Circle),
    ("square", CounterStyle::Square),
    ("disclosure-open", CounterStyle::DisclosureOpen),
    ("disclosure-closed", CounterStyle::DisclosureClosed),
    ("decimal", CounterStyle::Decimal),
    ("decimal-leading-zero", CounterStyle::DecimalLeadingZero),
    ("lower-roman", CounterStyle::LowerRoman),
    ("upper-roman", CounterStyle::UpperRoman),
    ("lower-alpha", CounterStyle::LowerAlpha),
    ("lower-latin", CounterStyle::LowerAlpha),
    ("upper-alpha", CounterStyle::UpperAlpha),
    ("upper-latin", CounterStyle::UpperAlpha),
    ("lower-greek", CounterStyle::LowerGreek),
];

impl CounterStyle {
    fn from_name(s: &str) -> Option<CounterStyle> {
        COUNTER_STYLES.iter().find(|c| s.eq_ignore_ascii_case(c.0)).map(|c| c.1)
    }
    fn name(self) -> &'static str {
        COUNTER_STYLES.iter().find(|c| c.1 == self).map_or("", |c| c.0)
    }

    /// A number in this style.
    pub fn format(self, n: i32) -> String {
        match self {
            CounterStyle::None => String::new(),
            CounterStyle::Disc => "•".into(),
            CounterStyle::Circle => "◦".into(),
            CounterStyle::Square => "▪".into(),
            CounterStyle::DisclosureOpen => "▾".into(),
            CounterStyle::DisclosureClosed => "▸".into(),
            CounterStyle::DecimalLeadingZero if n.abs() < 10 => {
                format!("{}0{}", if n < 0 { "-" } else { "" }, n.unsigned_abs())
            }
            CounterStyle::LowerRoman if (1..4000).contains(&n) => roman(n),
            CounterStyle::UpperRoman if (1..4000).contains(&n) => roman(n).to_uppercase(),
            CounterStyle::LowerAlpha if n > 0 => letters(n, 'a'..='z'),
            CounterStyle::UpperAlpha if n > 0 => letters(n, 'A'..='Z'),
            // Without the second form of sigma.
            CounterStyle::LowerGreek if n > 0 => letters(n, ('α'..='ρ').chain('σ'..='ω')),
            _ => n.to_string(),
        }
    }
    /// What follows the number in front of an item.
    pub fn suffix(self) -> &'static str {
        use CounterStyle::*;
        match self {
            None => "",
            Disc | Circle | Square | DisclosureOpen | DisclosureClosed => " ",
            _ => ". ",
        }
    }
}

fn letters(mut n: i32, alphabet: impl Iterator<Item = char>) -> String {
    let alphabet: Vec<char> = alphabet.collect();
    let count = alphabet.len() as i32;
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push(alphabet[(n % count) as usize]);
        n /= count;
    }
    s.iter().rev().collect()
}

fn roman(mut n: i32) -> String {
    let values = [1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1];
    let texts = ["m", "cm", "d", "cd", "c", "xc", "l", "xl", "x", "ix", "v", "iv", "i"];
    let mut s = String::new();
    for (v, t) in values.iter().zip(texts) {
        while n >= *v {
            s.push_str(t);
            n -= v;
        }
    }
    s
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListStyle {
    Counter(CounterStyle),
    Text(Rc<str>),
}

impl Css for ListStyle {
    fn parse(p: &mut Parser) -> Option<Self> {
        if let Some(s) = p.string_token() {
            return Some(ListStyle::Text(s.into()));
        }
        p.attempt(|p| CounterStyle::from_name(&p.ident()?).map(ListStyle::Counter))
    }
    fn write(&self, out: &mut String) {
        match self {
            ListStyle::Counter(c) => out.push_str(c.name()),
            ListStyle::Text(s) => write_string(s, out),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quotes {
    Auto,
    /// Opening and closing marks by level; none if empty.
    List(Rc<[(Rc<str>, Rc<str>)]>),
}

impl Css for Quotes {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") {
            return Some(Quotes::Auto);
        }
        if p.word("none") {
            return Some(Quotes::List(Rc::new([])));
        }
        let mut out = Vec::new();
        while let Some(a) = p.string_token() {
            out.push((a.into(), p.string_token()?.into()));
        }
        (!out.is_empty()).then(|| Quotes::List(out.into()))
    }
    fn write(&self, out: &mut String) {
        let list = match self {
            Quotes::Auto => return out.push_str("auto"),
            Quotes::List(l) if l.is_empty() => return out.push_str("none"),
            Quotes::List(l) => l,
        };
        for (i, (a, b)) in list.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            write_string(a, out);
            out.push(' ');
            write_string(b, out);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentItem {
    Text(Rc<str>),
    /// The innermost counter of a name, or all of them with a text in between.
    Counter(Rc<str>, Option<Rc<str>>, CounterStyle),
    OpenQuote,
    CloseQuote,
    NoOpenQuote,
    NoCloseQuote,
    Image(Image),
}

/// What a pseudo-element contains.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Normal,
    None,
    Items(Rc<[ContentItem]>),
}

impl ContentItem {
    fn parse(p: &mut Parser) -> Option<ContentItem> {
        if let Some(s) = p.string_token() {
            return Some(ContentItem::Text(s.into()));
        }
        for name in ["counter", "counters"] {
            if let Some(mut f) = p.function(name) {
                let counter = f.ident()?.into();
                let between =
                    if name == "counters" { Some(f.comma().then(|| f.string_token())??.into()) } else { None };
                let style = if f.comma() { CounterStyle::from_name(&f.ident()?)? } else { CounterStyle::Decimal };
                return f.done(ContentItem::Counter(counter, between, style));
            }
        }
        if let Some(i) = Image::parse(p) {
            return Some(ContentItem::Image(i));
        }
        Some(match &*p.ident()?.to_ascii_lowercase() {
            "open-quote" => ContentItem::OpenQuote,
            "close-quote" => ContentItem::CloseQuote,
            "no-open-quote" => ContentItem::NoOpenQuote,
            "no-close-quote" => ContentItem::NoCloseQuote,
            _ => return None,
        })
    }
    fn write(&self, out: &mut String) {
        match self {
            ContentItem::Text(s) => write_string(s, out),
            ContentItem::Counter(name, between, style) => {
                out.push_str(if between.is_some() { "counters(" } else { "counter(" });
                write_ident(name, out);
                if let Some(b) = between {
                    out.push_str(", ");
                    write_string(b, out);
                }
                if *style != CounterStyle::Decimal {
                    out.push_str(", ");
                    out.push_str(style.name());
                }
                out.push(')');
            }
            ContentItem::OpenQuote => out.push_str("open-quote"),
            ContentItem::CloseQuote => out.push_str("close-quote"),
            ContentItem::NoOpenQuote => out.push_str("no-open-quote"),
            ContentItem::NoCloseQuote => out.push_str("no-close-quote"),
            ContentItem::Image(i) => i.write(out),
        }
    }
}

impl Css for Content {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("normal") {
            return Some(Content::Normal);
        }
        if p.word("none") {
            return Some(Content::None);
        }
        let mut items = Vec::new();
        while !p.at_end() && p.peek() != Token::Delim('/') {
            items.push(ContentItem::parse(p)?);
        }
        // After a slash comes text for those who cannot see it.
        if p.slash() {
            while p.string_token().is_some() {}
        }
        (!items.is_empty()).then(|| Content::Items(items.into()))
    }
    fn computed(&self, cx: &Context) -> Self {
        let Content::Items(l) = self else { return self.clone() };
        let item = |i: &ContentItem| match i {
            ContentItem::Image(i) => ContentItem::Image(i.computed(cx)),
            i => i.clone(),
        };
        Content::Items(l.iter().map(item).collect())
    }
    fn write(&self, out: &mut String) {
        match self {
            Content::Normal => out.push_str("normal"),
            Content::None => out.push_str("none"),
            Content::Items(items) => {
                for (i, item) in items.iter().enumerate() {
                    out.push_str(if i > 0 { " " } else { "" });
                    item.write(out);
                }
            }
        }
    }
}

/// Counters to change: their names and by how much or to what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counters(pub Rc<[(Rc<str>, i32)]>);

impl Counters {
    fn read(p: &mut Parser, default: i32) -> Option<Self> {
        if p.word("none") {
            return Some(Counters(Rc::new([])));
        }
        let mut out = Vec::new();
        while let Some(n) = p.ident() {
            out.push((n.into(), length::integer(p).unwrap_or(default)));
        }
        (!out.is_empty()).then(|| Counters(out.into()))
    }
    pub fn parse_increment(p: &mut Parser) -> Option<Self> {
        Self::read(p, 1)
    }
}

impl Css for Counters {
    fn parse(p: &mut Parser) -> Option<Self> {
        Self::read(p, 0)
    }
    fn write(&self, out: &mut String) {
        out.push_str(if self.0.is_empty() { "none" } else { "" });
        for (i, (n, v)) in self.0.iter().enumerate() {
            out.push_str(if i > 0 { " " } else { "" });
            write_ident(n, out);
            out.push_str(&format!(" {v}"));
        }
    }
}

// ---- the look of the page as a whole -------------------------------------------------

/// Which colour schemes a part of the page has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorScheme {
    pub light: bool,
    pub dark: bool,
    pub only: bool,
}

impl ColorScheme {
    pub const NORMAL: ColorScheme = ColorScheme { light: false, dark: false, only: false };
    /// Whether to use the dark one if the user prefers it or not.
    pub fn is_dark(self, preferred: bool) -> bool {
        self.dark && (preferred || !self.light)
    }
}

impl Css for ColorScheme {
    fn parse(p: &mut Parser) -> Option<Self> {
        let mut c = ColorScheme::NORMAL;
        if p.word("normal") {
            return Some(c);
        }
        let mut any = false;
        while let Some(w) = p.ident() {
            match &*w.to_ascii_lowercase() {
                "light" => c.light = true,
                "dark" => c.dark = true,
                "only" => c.only = true,
                _ => {}
            }
            any = true;
        }
        any.then_some(c)
    }
    fn write(&self, out: &mut String) {
        let words = [("light", self.light), ("dark", self.dark), ("only", self.only)];
        let s: Vec<&str> = words.iter().filter(|w| w.1).map(|w| w.0).collect();
        out.push_str(&if s.is_empty() { "normal".into() } else { s.join(" ") });
    }
}

/// Colours of the handle and the bar for scrolling.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollbarColor(pub Option<(CssColor, CssColor)>);

impl Css for ScrollbarColor {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("auto") {
            return Some(ScrollbarColor(None));
        }
        Some(ScrollbarColor(Some((color::parse(p)?, color::parse(p)?))))
    }
    fn computed(&self, cx: &Context) -> Self {
        ScrollbarColor(self.0.as_ref().map(|v| v.computed(cx)))
    }
    fn write(&self, out: &mut String) {
        let Some((a, b)) = &self.0 else { return out.push_str("auto") };
        a.write(out);
        out.push(' ');
        b.write(out);
    }
}

/// Which gestures the system handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchAction(pub u8);

impl TouchAction {
    pub const PAN_X: u8 = 1;
    pub const PAN_Y: u8 = 2;
    pub const ZOOM: u8 = 4;
    pub const DOUBLE_TAP: u8 = 8;
    pub const AUTO: TouchAction = TouchAction(15);
    const WORDS: &[(&str, u8)] = &[("pan-x", Self::PAN_X), ("pan-y", Self::PAN_Y), ("pinch-zoom", Self::ZOOM)];
}

impl Css for TouchAction {
    fn parse(p: &mut Parser) -> Option<Self> {
        Some(TouchAction(if p.word("auto") {
            15
        } else if p.word("none") {
            0
        } else if p.word("manipulation") {
            7
        } else {
            bits(p, Self::WORDS)?
        }))
    }
    fn write(&self, out: &mut String) {
        match self.0 {
            15 => out.push_str("auto"),
            7 => out.push_str("manipulation"),
            v => write_bits(v, Self::WORDS, "none", out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mix, same};
    use super::*;

    #[test]
    fn text_values() {
        same::<List<FontFamily>>(&[
            ("Inter, 'Segoe UI', sans-serif", "Inter, \"Segoe UI\", sans-serif"),
            ("Noto Sans", "\"Noto Sans\""),
        ]);
        same::<Variant>(&[("tabular-nums slashed-zero", "tabular-nums slashed-zero"), ("tabular-nums x", "invalid")]);
        same::<Content>(&[
            ("'a' counter(x) / 'alt'", "\"a\" counter(x)"),
            ("counters(x, '.', upper-roman)", "counters(x, \".\", upper-roman)"),
        ]);
        same::<ColorScheme>(&[("dark light", "light dark"), ("normal", "normal")]);
        same::<DecorationLine>(&[("line-through underline", "underline line-through")]);
        same::<FontStyle>(&[("oblique 10deg", "oblique 10deg"), ("oblique", "oblique")]);
        assert_eq!(mix::<FontWeight>("normal", "bold", 0.5), "550");
        assert_eq!(FontWeight::Bolder.relative_to(400.0).value(), 700.0);
    }

    #[test]
    fn counters() {
        assert_eq!(CounterStyle::LowerRoman.format(1994), "mcmxciv");
        assert_eq!([1, 26, 27, 703].map(|n| CounterStyle::UpperAlpha.format(n)), ["A", "Z", "AA", "AAA"]);
        assert_eq!([1, 17, 18, 24].map(|n| CounterStyle::LowerGreek.format(n)), ["α", "ρ", "σ", "ω"]);
        assert_eq!(CounterStyle::DecimalLeadingZero.format(-3), "-03");
    }
}
