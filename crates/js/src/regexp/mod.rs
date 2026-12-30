//! Regular expressions: pattern compiler and backtracking matcher.

mod compile;
mod exec;
mod parse;

use crate::string::StrView;

pub use exec::Scratch;

/// Set of regular expression flags.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Flags {
    pub has_indices: bool,
    pub global: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub unicode: bool,
    pub unicode_sets: bool,
    pub sticky: bool,
}

impl Flags {
    pub fn parse(s: StrView<'_>) -> Option<Flags> {
        let mut f = Flags::default();
        for u in s.units() {
            let bit = match char::from_u32(u as u32)? {
                'd' => &mut f.has_indices,
                'g' => &mut f.global,
                'i' => &mut f.ignore_case,
                'm' => &mut f.multiline,
                's' => &mut f.dot_all,
                'u' => &mut f.unicode,
                'v' => &mut f.unicode_sets,
                'y' => &mut f.sticky,
                _ => return None,
            };
            if std::mem::replace(bit, true) {
                return None;
            }
        }
        if f.unicode && f.unicode_sets { None } else { Some(f) }
    }
    /// The flags in canonical (alphabetical) order.
    pub fn text(&self) -> String {
        [
            (self.has_indices, 'd'),
            (self.global, 'g'),
            (self.ignore_case, 'i'),
            (self.multiline, 'm'),
            (self.dot_all, 's'),
            (self.unicode, 'u'),
            (self.unicode_sets, 'v'),
            (self.sticky, 'y'),
        ]
        .iter()
        .filter(|f| f.0)
        .map(|f| f.1)
        .collect()
    }
    /// Matching works on code points rather than code units.
    pub fn full_unicode(&self) -> bool {
        self.unicode || self.unicode_sets
    }
}

/// Capture slot value for "did not participate".
pub const UNSET: u32 = u32::MAX;

/// The matcher gave up: the pattern needs too much backtracking.
#[derive(Debug)]
pub struct TooComplex;

pub struct Program {
    code: Vec<compile::Inst>,
    classes: Vec<compile::Class>,
    /// Number of groups including the whole match.
    pub groups: usize,
    /// Named groups in order of first appearance, with their group numbers.
    pub names: Vec<(String, Vec<u32>)>,
    registers: usize,
    unicode: bool,
    /// Which first code units can start a match; `None` if anything can.
    first: Option<compile::FirstSet>,
    /// Can only match at the very start of the input.
    anchored: bool,
}

/// Reports what is wrong with a literal, if anything.
pub fn check(pattern: StrView<'_>, flags: StrView<'_>) -> Result<(), String> {
    let flags = Flags::parse(flags).ok_or("Invalid regular expression flags")?;
    parse::parse(pattern, flags).map(|_| ())
}

/// Compiles a pattern given in UTF-16.
pub fn compile(pattern: StrView<'_>, flags: Flags) -> Result<Program, String> {
    let tree = parse::parse(pattern, flags)?;
    Ok(compile::compile(tree, flags))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p: &str, flags: &str, s: &str) -> Option<Vec<Option<String>>> {
        let units: Vec<u16> = p.encode_utf16().collect();
        let f = Flags::parse(StrView::Latin1(flags.as_bytes())).unwrap();
        let prog = compile(StrView::Wide(&units), f).unwrap_or_else(|e| panic!("/{p}/: {e}"));
        let input: Vec<u16> = s.encode_utf16().collect();
        let narrow: Option<Vec<u8>> = input.iter().map(|&u| u8::try_from(u).ok()).collect();
        let mut sc = Scratch::default();
        let run = |v: StrView<'_>, sc: &mut Scratch| {
            if !prog.exec(v, 0, f.sticky, sc).unwrap() {
                return None;
            }
            let caps = sc.captures();
            Some(
                (0..prog.groups)
                    .map(|g| {
                        let (a, b) = (caps[g * 2], caps[g * 2 + 1]);
                        (a != UNSET).then(|| String::from_utf16_lossy(&input[a as usize..b as usize]))
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let wide = run(StrView::Wide(&input), &mut sc);
        if let Some(n) = narrow {
            assert_eq!(run(StrView::Latin1(&n), &mut sc), wide, "narrow and wide disagree on /{p}/");
        }
        wide
    }
    fn m(p: &str, s: &str) -> Option<String> {
        run(p, "", s).map(|g| g[0].clone().unwrap())
    }
    fn groups(p: &str, flags: &str, s: &str) -> String {
        match run(p, flags, s) {
            None => "null".into(),
            Some(g) => g.iter().map(|x| x.as_deref().unwrap_or("undefined").to_owned()).collect::<Vec<_>>().join("|"),
        }
    }

    #[test]
    fn basics() {
        assert_eq!(m("a+b", "xaaab").as_deref(), Some("aaab"));
        assert_eq!(m("a*?b", "aab").as_deref(), Some("aab"));
        assert_eq!(m("^\\d{3}-\\d{4}$", "555-1234").as_deref(), Some("555-1234"));
        assert_eq!(m("^\\d{3}-\\d{4}$", "555-12345"), None);
        assert_eq!(m("[^,]*", "abc,def").as_deref(), Some("abc"));
        assert_eq!(m("(?:ab|a)c", "ac").as_deref(), Some("ac"));
        assert_eq!(m("a{2,3}", "aaaa").as_deref(), Some("aaa"));
        assert_eq!(m("a{2,3}?", "aaaa").as_deref(), Some("aa"));
        assert_eq!(m("\\bfoo\\b", "a foo b").as_deref(), Some("foo"));
        assert_eq!(m(".", "\n"), None);
        assert_eq!(m("", "abc").as_deref(), Some(""));
    }

    #[test]
    fn captures() {
        // Examples from the specification.
        assert_eq!(groups("((a)|(ab))((c)|(bc))", "", "abc"), "abc|a|a|undefined|bc|undefined|bc");
        assert_eq!(groups("a[a-z]{2,4}", "", "abcdefghi"), "abcde");
        assert_eq!(groups("(aa|aabaac|ba|b|c)*", "", "aabaac"), "aaba|ba");
        assert_eq!(groups("(z)((a+)?(b+)?(c))*", "", "zaacbbbcac"), "zaacbbbcac|z|ac|a|undefined|c");
        assert_eq!(groups("(?=(a+))", "", "baaabac"), "|aaa");
        assert_eq!(groups("(?=(a+))a*b\\1", "", "baaabac"), "aba|a");
        assert_eq!(groups("(.*?)a(?!(a+)b\\2c)\\2(.*)", "", "baaabaac"), "baaabaac|ba|undefined|abaac");
        assert_eq!(groups("(a*)*", "", "b"), "|undefined");
        assert_eq!(groups("(?:a*?)*b", "", "aab"), "aab");
        assert_eq!(groups("(\\2a)(\\1)", "", "aa"), "aa|a|a");
    }

    #[test]
    fn lookbehind_and_names() {
        assert_eq!(groups("(?<=\\$)\\d+(\\.\\d*)?", "", "cost $10.50"), "10.50|.50");
        assert_eq!(groups("(?<!\\$)\\b\\d+", "", "$10 20"), "20");
        assert_eq!(groups("(?<=(\\d+)(\\d+))$", "", "1053"), "|1|053");
        assert_eq!(groups("(?<y>\\d{4})-(?<m>\\d\\d)", "", "on 2024-05"), "2024-05|2024|05");
        assert_eq!(groups("(?<q>['\"]).*?\\k<q>", "", "say \"it's\""), "\"it's\"|\"");
        assert_eq!(groups("(?:(?<a>x)|(?<a>y))\\k<a>", "", "yy"), "yy|undefined|y");
    }

    #[test]
    fn case_and_unicode() {
        assert_eq!(groups("straße", "i", "STRAßE"), "STRAßE");
        assert_eq!(groups("[a-z]+", "i", "ABC"), "ABC");
        assert_eq!(groups("[^a-z]+", "i", "ABC123"), "123");
        assert_eq!(groups("σ", "iu", "ς"), "ς");
        assert_eq!(groups("^.$", "u", "😀"), "😀");
        assert_eq!(groups("^.$", "", "😀"), "null");
        assert_eq!(groups("\\u{1F600}+", "u", "x😀😀"), "😀😀");
        assert_eq!(groups("\\p{Lu}\\p{Ll}+", "u", "über Ähre"), "Ähre");
        assert_eq!(groups("\\p{Script=Greek}+", "u", "abc αβγ"), "αβγ");
        assert_eq!(groups("[\\p{L}--[a-z]]+", "v", "abcDEF"), "DEF");
        assert_eq!(groups("[[a-z]&&[aeiou]]+", "v", "xyzaeb"), "ae");
        assert_eq!(groups("[\\w-]+", "", "a-b c"), "a-b");
        assert_eq!(groups("(?i:A)b", "", "ab aB"), "ab");
    }

    #[test]
    fn hard_cases() {
        let long = "a".repeat(200_000);
        assert_eq!(m("(?:a|b)*", &long).map(|s| s.len()), Some(200_000));
        assert_eq!(m("^(?:.|\\n)*$", &long).map(|s| s.len()), Some(200_000));
        assert_eq!(m("(a?){3}b", "aab").as_deref(), Some("aab"));
        assert_eq!(m("x*y", &"x".repeat(1000)), None);
        for bad in ["(", "a**", "[b-a]", "(?<n>a)(?<n>b)", "\\k<x>(?<y>a)", "a{2,1}", "*", "(?<=a)+"] {
            let u: Vec<u16> = bad.encode_utf16().collect();
            assert!(compile(StrView::Wide(&u), Flags::default()).is_err(), "/{bad}/ should be rejected");
        }
    }
}
