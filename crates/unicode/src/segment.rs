//! Grapheme cluster and word segmentation (a practical subset of UAX #29).

use crate::{Category, category, is_extended_pictographic, is_grapheme_extend, is_wide};

const ZWJ: u32 = 0x200d;

fn is_regional(cp: u32) -> bool {
    (0x1f1e6..=0x1f1ff).contains(&cp)
}

fn is_control(cp: u32) -> bool {
    matches!(category(cp), Category::Cc | Category::Zl | Category::Zp)
        || (category(cp) == Category::Cf
            && cp != ZWJ
            && cp != 0x200c
            && !(0xe0020..=0xe007f).contains(&cp)
            && !is_prepended(cp))
}

fn extends(cp: u32) -> bool {
    cp == ZWJ
        || is_grapheme_extend(cp)
        || category(cp) == Category::Mc
        || (0x1f3fb..=0x1f3ff).contains(&cp)
        || (0xe0020..=0xe007f).contains(&cp)
}

#[derive(Clone, Copy, PartialEq)]
enum Hangul {
    None,
    L,
    V,
    T,
    Lv,
    Lvt,
}

fn hangul(cp: u32) -> Hangul {
    match cp {
        0x1100..=0x115f | 0xa960..=0xa97c => Hangul::L,
        0x1160..=0x11a7 | 0xd7b0..=0xd7c6 => Hangul::V,
        0x11a8..=0x11ff | 0xd7cb..=0xd7fb => Hangul::T,
        0xac00..=0xd7a3 if (cp - 0xac00) % 28 == 0 => Hangul::Lv,
        0xac00..=0xd7a3 => Hangul::Lvt,
        _ => Hangul::None,
    }
}

/// Signs that belong to the character after them, such as the Arabic number sign.
fn is_prepended(cp: u32) -> bool {
    cp >= 0x600
        && matches!(cp, 0x600..=0x605 | 0x6dd | 0x70f | 0x890 | 0x891 | 0x8e2 | 0xd4e | 0x110bd | 0x110cd
            | 0x111c2 | 0x111c3 | 0x113d1 | 0x1193f | 0x11941 | 0x11a84..=0x11a89 | 0x11d46 | 0x11f02)
}

/// Consonants of the Indian scripts that form clusters with a virama.
fn is_consonant(cp: u32) -> bool {
    (0x915..=0xd3a).contains(&cp)
        && matches!(cp, 0x915..=0x939 | 0x958..=0x95f | 0x978..=0x97f | 0x995..=0x9a8 | 0x9aa..=0x9b0 | 0x9b2
            | 0x9b6..=0x9b9 | 0x9dc | 0x9dd | 0x9df | 0x9f0 | 0x9f1 | 0xa95..=0xaa8 | 0xaaa..=0xab0 | 0xab2 | 0xab3
            | 0xab5..=0xab9 | 0xaf9 | 0xb15..=0xb28 | 0xb2a..=0xb30 | 0xb32 | 0xb33 | 0xb35..=0xb39 | 0xb5c | 0xb5d
            | 0xb5f | 0xb71 | 0xc15..=0xc28 | 0xc2a..=0xc39 | 0xc58..=0xc5a | 0xd15..=0xd3a)
}

/// State carried across one cluster while scanning forward.
struct Cluster {
    prev: u32,
    regional_run: u32,
    /// The cluster so far is `ExtPict Extend*`, so a ZWJ can glue another pictograph on.
    pict: bool,
    /// The last consonant, and whether a virama has followed it.
    consonant: Option<bool>,
}

impl Cluster {
    fn new(first: u32) -> Self {
        Cluster {
            prev: first,
            regional_run: is_regional(first) as u32,
            pict: is_extended_pictographic(first),
            consonant: is_consonant(first).then_some(false),
        }
    }

    /// Whether `next` continues the cluster; updates state if so.
    fn accept(&mut self, next: u32) -> bool {
        let joined = if self.prev == 0x0d && next == 0x0a {
            true
        } else if self.prev < 0x300 && next < 0x300 && next != 0xad {
            false
        } else if is_control(self.prev) || is_control(next) {
            false
        } else if extends(next) || is_prepended(self.prev) {
            true
        } else if self.prev == ZWJ && self.pict && is_extended_pictographic(next) {
            true
        } else if is_regional(self.prev) && is_regional(next) {
            self.regional_run % 2 == 1
        } else if self.consonant == Some(true) && is_consonant(next) {
            true
        } else {
            matches!(
                (hangul(self.prev), hangul(next)),
                (Hangul::L, Hangul::L | Hangul::V | Hangul::Lv | Hangul::Lvt)
                    | (Hangul::Lv | Hangul::V, Hangul::V | Hangul::T)
                    | (Hangul::Lvt | Hangul::T, Hangul::T)
            )
        };
        if joined {
            if is_regional(next) {
                self.regional_run += 1;
            }
            if is_extended_pictographic(next) {
                self.pict = true;
            } else if !extends(next) {
                self.pict = false;
            }
            if is_consonant(next) {
                self.consonant = Some(false);
            } else if matches!(next, 0x94d | 0x9cd | 0xacd | 0xb4d | 0xc4d | 0xd4d) {
                self.consonant = self.consonant.map(|_| true);
            } else if !extends(next) {
                self.consonant = None;
            }
            self.prev = next;
        }
        joined
    }
}

/// Byte offset just past the grapheme cluster that starts at `at`.
pub fn next_grapheme(s: &str, at: usize) -> usize {
    let mut it = s[at..].char_indices();
    let Some((_, first)) = it.next() else { return s.len() };
    let mut state = Cluster::new(first as u32);
    for (i, c) in it {
        if !state.accept(c as u32) {
            return at + i;
        }
    }
    s.len()
}

/// Byte offset of the start of the grapheme cluster that ends at `at`.
pub fn prev_grapheme(s: &str, at: usize) -> usize {
    if at == 0 {
        return 0;
    }
    // Clusters are short; rescan from a safe boundary a little way back.
    let mut start = at;
    for (i, c) in s[..at].char_indices().rev().take(64) {
        start = i;
        if c == '\n' && i + 1 < at {
            start = i + 1;
            break;
        }
        if c.is_ascii_alphanumeric() && i + 1 < at {
            break;
        }
    }
    let mut pos = start;
    loop {
        let next = next_grapheme(s, pos);
        if next >= at {
            return pos;
        }
        pos = next;
    }
}

/// All cluster boundaries, including 0 and `s.len()`.
pub fn grapheme_boundaries(s: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut pos = 0;
    while pos < s.len() {
        pos = next_grapheme(s, pos);
        out.push(pos);
    }
    out
}

#[derive(PartialEq, Clone, Copy)]
enum WordKind {
    Word,
    Space,
    Punct,
    Ideograph,
}

fn word_kind(c: char) -> WordKind {
    let cp = c as u32;
    if c.is_whitespace() {
        WordKind::Space
    } else if is_wide(cp) {
        WordKind::Ideograph
    } else if c.is_alphanumeric() || c == '_' || is_grapheme_extend(cp) {
        WordKind::Word
    } else {
        WordKind::Punct
    }
}

/// The byte range of the "word" containing `at`, as selected by double-click.
pub fn word_at(s: &str, at: usize) -> (usize, usize) {
    let at = at.min(s.len());
    let Some(c) = s[at..].chars().next().or_else(|| s[..at].chars().next_back()) else { return (0, 0) };
    let kind = word_kind(c);
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    // Whether the character `c` at `i` belongs to the word around it.
    let joins = |i: usize, c: char| {
        let after = || s[i + c.len_utf8()..].chars().next();
        let before = || s[..i].chars().next_back();
        word_kind(c) == kind
            || (kind == WordKind::Word
                && match c {
                    '\'' | '’' => {
                        after().is_some_and(char::is_alphabetic) && before().is_some_and(char::is_alphabetic)
                    }
                    '.' | ',' => digit(before()) && digit(after()),
                    _ => false,
                })
    };
    let mut start = at;
    for (i, c) in s[..at].char_indices().rev() {
        if !joins(i, c) {
            break;
        }
        start = i;
    }
    let mut end = at;
    for (i, c) in s[at..].char_indices() {
        if !joins(at + i, c) {
            break;
        }
        end = at + i + c.len_utf8();
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clusters(s: &str) -> Vec<&str> {
        grapheme_boundaries(s).windows(2).map(|w| &s[w[0]..w[1]]).collect()
    }

    #[test]
    fn graphemes() {
        assert_eq!(clusters("abc"), ["a", "b", "c"]);
        assert_eq!(clusters("e\u{301}x"), ["e\u{301}", "x"]);
        assert_eq!(clusters("👨‍👩‍👧👍🏽"), ["👨‍👩‍👧", "👍🏽"]);
        assert_eq!(clusters("🇺🇸🇫🇷"), ["🇺🇸", "🇫🇷"]);
        assert_eq!(clusters("\r\na"), ["\r\n", "a"]);
        let s = "a👨‍👩‍👧b";
        assert_eq!(prev_grapheme(s, s.len() - 1), 1);
    }

    #[test]
    fn words() {
        let s = "hello, big world";
        assert_eq!(word_at(s, 1), (0, 5));
        assert_eq!(word_at(s, 8), (7, 10));
        assert_eq!(word_at(s, 5), (5, 6));
        let s = "it's 3.5, ok.";
        assert_eq!(word_at(s, 0), (0, 4));
        assert_eq!(word_at(s, 5), (5, 8));
        assert_eq!(word_at(s, 10), (10, 12));
    }
}
