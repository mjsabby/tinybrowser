//! Where lines may be broken: the Unicode line breaking algorithm (UAX #14) with
//! the adjustments CSS asks for.

use crate::{Category, bidi::is_east_asian, category, class_of, is_extended_pictographic, text_tables};

/// The `word-break` property.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordBreak {
    #[default]
    Normal,
    BreakAll,
    KeepAll,
}

/// The `line-break` property.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineBreak {
    Loose,
    #[default]
    Normal,
    Strict,
    Anywhere,
}

/// Line breaking classes in the order the table encodes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[rustfmt::skip]
enum Class {
    XX, BK, CR, LF, NL, SP, ZW, WJ, GL, ZWJ, CM, AL, HL, ID, NU, BA, BB, B2, HY, HH, OP, CL, CP, EX, IS, SY, PR, PO,
    QU, NS, IN, CB, JL, JV, JT, H2, H3, RI, EB, EM, AK, AP, AS, VI, VF, SA, CJ, AI, SG,
}
use Class::*;

#[rustfmt::skip]
const CLASSES: [Class; 49] = [
    XX, BK, CR, LF, NL, SP, ZW, WJ, GL, ZWJ, CM, AL, HL, ID, NU, BA, BB, B2, HY, HH, OP, CL, CP, EX, IS, SY, PR, PO,
    QU, NS, IN, CB, JL, JV, JT, H2, H3, RI, EB, EM, AK, AP, AS, VI, VF, SA, CJ, AI, SG,
];

/// The classes of the first 256 characters, which most text consists of.
static FIRST: [Class; 256] = {
    let mut t = [XX; 256];
    let mut i = 0;
    while i + 1 < text_tables::LINE_BREAK.len() {
        let (from, to) = (text_tables::LINE_BREAK[i], text_tables::LINE_BREAK[i + 1]);
        let mut c = from >> 8;
        while c < to >> 8 && c < 256 {
            t[c as usize] = CLASSES[(from & 255) as usize];
            c += 1;
        }
        i += 1;
    }
    t
};

/// A character with the marks that follow it.
#[derive(Clone, Copy)]
struct Unit {
    at: u32,
    class: Class,
    /// Class before the adjustments for CSS.
    cp: u32,
    zwj: bool,
}

/// Collects the places where a line may be broken as byte offsets, together with
/// whether the line must be broken there. The end of the text is not included.
pub fn line_breaks(text: &str, options: impl Fn(usize) -> (WordBreak, LineBreak), mut found: impl FnMut(usize, bool)) {
    let mut units: Vec<Unit> = Vec::with_capacity(text.len());
    // Breaks are allowed around every typographic unit.
    let mut anywhere = Vec::new();
    for (at, c) in text.char_indices() {
        let cp = c as u32;
        let (word, strict) = options(at);
        if strict == LineBreak::Anywhere {
            anywhere.push(at);
        }
        let class = resolve(cp, word, strict);
        if matches!(class, CM | ZWJ)
            && let Some(last) = units.last_mut()
            && !matches!(last.class, BK | CR | LF | NL | SP | ZW)
        {
            last.zwj = class == ZWJ;
            continue;
        }
        let zwj = class == ZWJ;
        let class = if matches!(class, CM | ZWJ) { AL } else { class };
        units.push(Unit { at: at as u32, class, cp, zwj });
    }
    let mut state = State { before: 0, spaces: false, number: Number::No, flags: 0 };
    let mut anywhere = anywhere.into_iter().peekable();
    let mut graphemes = if anywhere.peek().is_some() { crate::grapheme_boundaries(text) } else { Vec::new() };
    graphemes.dedup();
    let mut next_grapheme = graphemes.into_iter().peekable();
    let mut emit = |at: usize, must: bool| {
        // Offers the boundaries up to here where breaks are allowed anywhere.
        while let Some(&g) = next_grapheme.peek()
            && g < at
        {
            next_grapheme.next();
            while anywhere.peek().is_some_and(|&a| a < g) {
                anywhere.next();
            }
            if anywhere.peek() == Some(&g) && g > 0 && g < text.len() {
                found(g, false);
            }
        }
        if at < text.len() {
            next_grapheme.next_if_eq(&at);
            found(at, must);
        }
    };
    for i in 1..units.len() {
        state.advance(&units, i - 1);
        match state.between(&units, i) {
            Break::No => {}
            Break::May => emit(units[i].at as usize, false),
            Break::Must => emit(units[i].at as usize, true),
        }
    }
    emit(text.len(), false);
}

fn raw_class(cp: u32) -> Class {
    if cp < 256 { FIRST[cp as usize] } else { CLASSES[class_of(&text_tables::LINE_BREAK, cp) as usize] }
}

fn resolve(cp: u32, word: WordBreak, strict: LineBreak) -> Class {
    let mut class = match raw_class(cp) {
        AI | SG | XX => AL,
        SA if matches!(category(cp), Category::Mn | Category::Mc) => CM,
        // Finding words of these languages would take a dictionary.
        SA => AL,
        CJ if strict == LineBreak::Strict => NS,
        CJ => ID,
        c => c,
    };
    if strict == LineBreak::Loose {
        class = match cp {
            0x2010 | 0x2013 | 0x3005 | 0x303b | 0x309d | 0x309e | 0x30fd | 0x30fe | 0x301c | 0x30a0 => ID,
            0x30fb | 0xff1a | 0xff1b | 0xff65 | 0x203c | 0x2047..=0x2049 | 0xff01 | 0xff1f => ID,
            _ if class == IN => ID,
            _ => class,
        };
    }
    match (word, class) {
        (WordBreak::BreakAll, AL | HL | NU) => ID,
        (WordBreak::KeepAll, ID | H2 | H3 | JL | JV | JT) => AL,
        _ => class,
    }
}

enum Break {
    No,
    May,
    Must,
}

#[derive(Clone, Copy, PartialEq)]
enum Number {
    No,
    /// `NU (SY | IS)*`
    Open,
    /// `NU (SY | IS)* (CL | CP)`
    Closed,
}

/// What the rules need to know about the text before a position.
struct State {
    /// The last unit that is not a space.
    before: usize,
    spaces: bool,
    number: Number,
    /// Number of regional indicators.
    flags: usize,
}

impl State {
    fn advance(&mut self, units: &[Unit], i: usize) {
        let c = units[i].class;
        self.number = match (c, self.number) {
            (NU, _) => Number::Open,
            (SY | IS, Number::Open) => Number::Open,
            (CL | CP, Number::Open) => Number::Closed,
            _ => Number::No,
        };
        self.flags = if c == RI { self.flags + 1 } else { 0 };
        self.spaces = c == SP;
        if c != SP || i == 0 {
            self.before = i;
        }
    }

    /// Whether to break before unit `i`.
    fn between(&self, units: &[Unit], i: usize) -> Break {
        let (pu, nu) = (&units[i - 1], &units[i]);
        let (p, n) = (pu.class, nu.class);
        // The bulk of any text.
        match (p, n) {
            (AL, AL) if pu.cp < 0x250 => return Break::No,
            (SP, AL) if units[self.before].class == AL => return Break::May,
            _ => {}
        }
        if matches!(p, BK | LF | NL) || (p == CR && n != LF) {
            return Break::Must;
        }
        if matches!(n, BK | CR | LF | NL | SP | ZW) {
            return Break::No;
        }
        let last = &units[self.before];
        if last.class == ZW {
            return Break::May;
        }
        let no = |cond: bool| if cond { Break::No } else { Break::May };
        let next = |k: usize| units.get(i + k).map(|u| u.class);
        if pu.zwj || n == WJ || p == WJ || p == GL {
            return Break::No;
        }
        if n == GL && !matches!(p, SP | BA | HY | HH) {
            return Break::No;
        }
        if matches!(n, CL | CP | EX | SY) || last.class == OP {
            return Break::No;
        }
        let quote = |u: &Unit, c: Category| u.class == QU && category(u.cp) == c;
        // An opening quotation mark holds on to what follows, even after spaces.
        if quote(last, Category::Pi) {
            let opens = match self.before.checked_sub(1).map(|k| units[k].class) {
                None => true,
                Some(c) => matches!(c, BK | CR | LF | NL | OP | QU | GL | SP | ZW),
            };
            if opens {
                return Break::No;
            }
        }
        if quote(nu, Category::Pf)
            && next(1).is_none_or(|c| matches!(c, SP | GL | WJ | CL | QU | CP | EX | IS | SY | BK | CR | LF | NL | ZW))
        {
            return Break::No;
        }
        if p == SP && n == IS && next(1) == Some(NU) {
            return Break::May;
        }
        if n == IS || (n == NS && matches!(last.class, CL | CP)) || (n == B2 && last.class == B2) {
            return Break::No;
        }
        if self.spaces {
            return Break::May;
        }
        // Quotation marks.
        if n == QU {
            let wide = |u: Option<&Unit>| u.is_some_and(|u| is_east_asian(u.cp));
            if category(nu.cp) != Category::Pi || !wide(Some(pu)) || !wide(units.get(i + 1)) {
                return Break::No;
            }
        }
        if p == QU {
            let wide = |u: Option<&Unit>| u.is_some_and(|u| is_east_asian(u.cp));
            if category(pu.cp) != Category::Pf || !wide(Some(nu)) || !wide(i.checked_sub(2).map(|k| &units[k])) {
                return Break::No;
            }
        }
        if n == CB || p == CB {
            // Except that a hyphen at the start of a word stays with it.
            return Break::May;
        }
        let before2 = i.checked_sub(2).map(|k| units[k].class);
        if matches!(p, HY | HH)
            && matches!(n, AL | HL)
            && before2.is_none_or(|c| matches!(c, BK | CR | LF | NL | SP | ZW | CB | GL))
        {
            return Break::No;
        }
        if matches!(n, BA | HH | HY | NS) || p == BB {
            return Break::No;
        }
        if matches!(p, HY | HH) && before2 == Some(HL) && n != HL {
            return Break::No;
        }
        if (p == SY && n == HL) || n == IN {
            return Break::No;
        }
        let dotted = |u: &Unit| matches!(u.class, AK | AS) || u.cp == 0x25cc;
        match (p, n) {
            (AL | HL, NU) | (NU, AL | HL) => Break::No,
            (PR, ID | EB | EM) | (ID | EB | EM, PO) => Break::No,
            (PR | PO, AL | HL) | (AL | HL, PR | PO) => Break::No,
            (_, PO | PR) if self.number != Number::No => Break::No,
            (PO | PR, OP) if next(1) == Some(NU) || (next(1) == Some(IS) && next(2) == Some(NU)) => Break::No,
            (PO | PR | HY | IS, NU) => Break::No,
            (_, NU) if self.number == Number::Open => Break::No,
            (JL, JL | JV | H2 | H3) | (JV | H2, JV | JT) | (JT | H3, JT) => Break::No,
            (JL | JV | JT | H2 | H3, PO) | (PR, JL | JV | JT | H2 | H3) => Break::No,
            (AL | HL, AL | HL) => Break::No,
            (AP, _) if dotted(nu) => Break::No,
            (_, VF | VI) if dotted(pu) => Break::No,
            (VI, _) if (n == AK || nu.cp == 0x25cc) && i >= 2 && dotted(&units[i - 2]) => Break::No,
            _ if dotted(pu) && dotted(nu) && next(1) == Some(VF) => Break::No,
            (IS, AL | HL) => Break::No,
            (AL | HL | NU, OP) => no(!is_east_asian(nu.cp)),
            (CP, AL | HL | NU) => no(!is_east_asian(pu.cp)),
            (RI, RI) => no(self.flags % 2 == 1),
            (EB, EM) => Break::No,
            (_, EM) => no(is_extended_pictographic(pu.cp) && category(pu.cp) == Category::Cn),
            _ => Break::May,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str, word: WordBreak, line: LineBreak) -> String {
        let mut out = String::new();
        let mut last = 0;
        line_breaks(
            text,
            |_| (word, line),
            |at, must| {
                out += &text[last..at];
                out.push(if must { '!' } else { '|' });
                last = at;
            },
        );
        out + &text[last..]
    }

    #[test]
    fn ordinary_text() {
        let s = |t| split(t, WordBreak::Normal, LineBreak::Normal);
        assert_eq!(s("Hello, brave new world."), "Hello, |brave |new |world.");
        assert_eq!(s("one\ntwo"), "one\n!two");
        assert_eq!(s("well-known 3-4 -5 (a b)"), "well-|known |3-4 |-5 |(a |b)");
        assert_eq!(s("$1,234.56 100% a/b"), "$1,234.56 |100% |a/|b");
        assert_eq!(s("a\u{a0}b c\u{ad}d"), "a\u{a0}b |c\u{ad}|d");
        assert_eq!(s("日本語、テスト。"), "日|本|語、|テ|ス|ト。");
        assert_eq!(s("👨‍👩‍👧👍🏽🇩🇪🇫🇷"), "👨‍👩‍👧|👍🏽|🇩🇪|🇫🇷");
    }

    #[test]
    fn css_options() {
        let s = |t, w| split(t, w, LineBreak::Normal);
        assert_eq!(s("abc 12", WordBreak::BreakAll), "a|b|c |1|2");
        assert_eq!(s("日本 語", WordBreak::KeepAll), "日本 |語");
        assert_eq!(split("a, b", WordBreak::Normal, LineBreak::Anywhere), "a|,| |b");
        assert_eq!(split("ょっと", WordBreak::Normal, LineBreak::Strict), "ょっ|と");
        assert_eq!(split("ょっと", WordBreak::Normal, LineBreak::Normal), "ょ|っ|と");
    }
}
