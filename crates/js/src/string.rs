//! String storage.
//!
//! Flat strings are Latin-1 when every unit fits in a byte and UTF-16
//! otherwise. That form is canonical, so equal contents always have equal
//! representations. Concatenation builds ropes that are flattened on demand.

use crate::value::StrId;
use std::cmp::Ordering;

pub const MAX_LEN: usize = (1 << 29) - 24;
const NONE: u32 = u32::MAX;

/// So many bytes fit into the space that the other kinds need anyway.
const SHORT: usize = 22;

pub enum StrData {
    /// Latin-1 as well, without memory of its own.
    Short {
        len: u8,
        bytes: [u8; SHORT],
    },
    Latin1(Box<[u8]>),
    Wide(Box<[u16]>),
    Rope {
        left: StrId,
        right: StrId,
        len: u32,
        wide: bool,
    },
}

pub struct JsStr {
    pub(crate) data: StrData,
    /// Content hash; 0 until computed.
    pub(crate) hash: u32,
    /// The interned string with the same contents, once looked up.
    pub(crate) atom: u32,
    /// Cached "is this an array index" answer; see [`IndexCache`].
    pub(crate) index: IndexCache,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum IndexCache {
    Unknown,
    No,
    Yes(u32),
}

impl Default for JsStr {
    fn default() -> Self {
        JsStr::new(StrData::latin1(&[]))
    }
}

impl StrData {
    #[inline]
    pub(crate) fn latin1(b: &[u8]) -> StrData {
        StrData::short(b).unwrap_or_else(|| StrData::Latin1(b.into()))
    }
    #[inline]
    pub(crate) fn from_latin1(b: Vec<u8>) -> StrData {
        StrData::short(&b).unwrap_or_else(|| StrData::Latin1(b.into_boxed_slice()))
    }
    #[inline]
    fn short(b: &[u8]) -> Option<StrData> {
        let mut bytes = [0; SHORT];
        bytes.get_mut(..b.len())?.copy_from_slice(b);
        Some(StrData::Short { len: b.len() as u8, bytes })
    }
    /// Two Latin-1 strings after each other, if the result is short.
    #[inline]
    pub(crate) fn short_of_two(a: &[u8], b: &[u8]) -> Option<StrData> {
        let len = a.len() + b.len();
        let mut bytes = [0; SHORT];
        let (x, y) = bytes.get_mut(..len)?.split_at_mut(a.len());
        x.copy_from_slice(a);
        y.copy_from_slice(b);
        Some(StrData::Short { len: len as u8, bytes })
    }
}

impl JsStr {
    pub(crate) fn new(data: StrData) -> JsStr {
        JsStr { data, hash: 0, atom: NONE, index: IndexCache::Unknown }
    }
    pub fn len(&self) -> usize {
        match &self.data {
            StrData::Short { len, .. } => *len as usize,
            StrData::Latin1(b) => b.len(),
            StrData::Wide(w) => w.len(),
            StrData::Rope { len, .. } => *len as usize,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub(crate) fn atom(&self) -> Option<StrId> {
        if self.atom == NONE { None } else { Some(StrId(self.atom)) }
    }
    /// The contents. Ropes must have been flattened first.
    pub(crate) fn view(&self) -> StrView<'_> {
        match &self.data {
            StrData::Short { len, bytes } => StrView::Latin1(&bytes[..*len as usize]),
            StrData::Latin1(b) => StrView::Latin1(b),
            StrData::Wide(w) => StrView::Wide(w),
            StrData::Rope { .. } => unreachable!("string rope read before flattening"),
        }
    }
    pub(crate) fn byte_size(&self) -> usize {
        match &self.data {
            StrData::Latin1(b) => b.len(),
            StrData::Wide(w) => w.len() * 2,
            StrData::Rope { .. } | StrData::Short { .. } => 0,
        }
    }
}

/// Borrowed string contents.
#[derive(Clone, Copy, Debug)]
pub enum StrView<'a> {
    Latin1(&'a [u8]),
    Wide(&'a [u16]),
}

impl<'a> StrView<'a> {
    #[inline]
    pub fn len(self) -> usize {
        match self {
            StrView::Latin1(b) => b.len(),
            StrView::Wide(w) => w.len(),
        }
    }
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    /// The UTF-16 code unit at `i`.
    #[inline]
    pub fn at(self, i: usize) -> u16 {
        match self {
            StrView::Latin1(b) => b[i] as u16,
            StrView::Wide(w) => w[i],
        }
    }
    #[inline]
    pub fn get(self, i: usize) -> Option<u16> {
        match self {
            StrView::Latin1(b) => b.get(i).map(|&c| c as u16),
            StrView::Wide(w) => w.get(i).copied(),
        }
    }
    pub fn slice(self, from: usize, to: usize) -> StrView<'a> {
        match self {
            StrView::Latin1(b) => StrView::Latin1(&b[from..to]),
            StrView::Wide(w) => StrView::Wide(&w[from..to]),
        }
    }
    pub fn units(self) -> impl DoubleEndedIterator<Item = u16> + 'a {
        (0..self.len()).map(move |i| self.at(i))
    }
    /// Code point starting at `i` and the number of units it occupies. Lone
    /// surrogates are returned as themselves.
    pub fn code_point_at(self, i: usize) -> (u32, usize) {
        let hi = self.at(i);
        if (0xd800..0xdc00).contains(&hi) {
            if let Some(lo) = self.get(i + 1) {
                if (0xdc00..0xe000).contains(&lo) {
                    return (0x10000 + ((hi as u32 - 0xd800) << 10) + (lo as u32 - 0xdc00), 2);
                }
            }
        }
        (hi as u32, 1)
    }
    pub fn code_points(self) -> CodePoints<'a> {
        CodePoints { s: self, pos: 0 }
    }
    pub fn is_ascii(self) -> bool {
        match self {
            StrView::Latin1(b) => b.is_ascii(),
            StrView::Wide(_) => false,
        }
    }
    /// UTF-8 copy; lone surrogates become U+FFFD.
    pub fn to_rust(self) -> String {
        match self {
            StrView::Latin1(b) => match std::str::from_utf8(b) {
                Ok(s) if b.is_ascii() => s.to_owned(),
                _ => b.iter().map(|&c| c as char).collect(),
            },
            StrView::Wide(w) => String::from_utf16_lossy(w),
        }
    }
    pub fn eq_str(self, s: &str) -> bool {
        match self {
            StrView::Latin1(b) if s.is_ascii() => b == s.as_bytes(),
            _ => self.units().eq(s.encode_utf16()),
        }
    }
    pub fn find(self, needle: StrView<'_>, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), needle.len());
        if m == 0 {
            return Some(from.min(n));
        }
        if m > n || from > n - m {
            return None;
        }
        match (self, needle) {
            (StrView::Latin1(h), StrView::Latin1(nd)) => {
                let first = nd[0];
                if m == 1 {
                    return h[from..].iter().position(|&c| c == first).map(|i| from + i);
                }
                let last = n - m;
                let mut i = from;
                while i <= last {
                    i += h[i..=last].iter().position(|&c| c == first)?;
                    if &h[i..i + m] == nd {
                        return Some(i);
                    }
                    i += 1;
                }
                None
            }
            // A canonical wide needle contains a unit a Latin-1 haystack cannot.
            (StrView::Latin1(_), StrView::Wide(_)) => None,
            _ => (from..=n - m).find(|&i| (0..m).all(|j| self.at(i + j) == needle.at(j))),
        }
    }
    pub fn rfind(self, needle: StrView<'_>, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), needle.len());
        if m > n {
            return None;
        }
        (0..=from.min(n - m)).rev().find(|&i| (0..m).all(|j| self.at(i + j) == needle.at(j)))
    }
    pub fn starts_with_at(self, needle: StrView<'_>, at: usize) -> bool {
        at + needle.len() <= self.len() && self.slice(at, at + needle.len()) == needle
    }
    /// Offsets of the contents with leading / trailing white space removed.
    pub fn trim_range(self, start: bool, end: bool) -> (usize, usize) {
        let (mut a, mut b) = (0, self.len());
        if start {
            while a < b && is_space(self.at(a)) {
                a += 1;
            }
        }
        if end {
            while b > a && is_space(self.at(b - 1)) {
                b -= 1;
            }
        }
        (a, b)
    }
}

impl PartialEq for StrView<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (StrView::Latin1(a), StrView::Latin1(b)) => a == b,
            (StrView::Wide(a), StrView::Wide(b)) => a == b,
            (a, b) => a.len() == b.len() && a.units().eq(b.units()),
        }
    }
}

impl Eq for StrView<'_> {}

impl PartialOrd for StrView<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StrView<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (*self, *other) {
            (StrView::Latin1(a), StrView::Latin1(b)) => a.cmp(b),
            (StrView::Wide(a), StrView::Wide(b)) => a.cmp(b),
            (a, b) => a.units().cmp(b.units()),
        }
    }
}

pub struct CodePoints<'a> {
    s: StrView<'a>,
    pos: usize,
}

impl Iterator for CodePoints<'_> {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        if self.pos >= self.s.len() {
            return None;
        }
        let (cp, n) = self.s.code_point_at(self.pos);
        self.pos += n;
        Some(cp)
    }
}

/// ECMAScript WhiteSpace or LineTerminator.
pub fn is_space(u: u16) -> bool {
    match u {
        9..=13 | 32 | 0xa0 | 0xfeff | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 => true,
        _ => false,
    }
}

/// Incrementally builds a string, widening only if it has to.
#[derive(Default)]
pub struct StrBuf {
    narrow: Vec<u8>,
    wide: Vec<u16>,
    is_wide: bool,
}

impl StrBuf {
    pub fn new() -> StrBuf {
        StrBuf::default()
    }
    pub fn with_capacity(n: usize) -> StrBuf {
        StrBuf { narrow: Vec::with_capacity(n), ..StrBuf::default() }
    }
    pub fn len(&self) -> usize {
        if self.is_wide { self.wide.len() } else { self.narrow.len() }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn widen(&mut self) {
        if !self.is_wide {
            self.wide = self.narrow.iter().map(|&b| b as u16).collect();
            self.narrow = Vec::new();
            self.is_wide = true;
        }
    }
    #[inline]
    pub fn push_unit(&mut self, u: u16) {
        if !self.is_wide {
            if u < 0x100 {
                self.narrow.push(u as u8);
                return;
            }
            self.widen();
        }
        self.wide.push(u);
    }
    pub fn push_code_point(&mut self, cp: u32) {
        if cp < 0x10000 {
            self.push_unit(cp as u16);
        } else {
            let c = cp - 0x10000;
            self.push_unit(0xd800 + (c >> 10) as u16);
            self.push_unit(0xdc00 + (c & 0x3ff) as u16);
        }
    }
    pub fn push_str(&mut self, s: &str) {
        if !self.is_wide && s.is_ascii() {
            self.narrow.extend_from_slice(s.as_bytes());
        } else {
            for c in s.chars() {
                self.push_code_point(c as u32);
            }
        }
    }
    pub fn push_int(&mut self, v: i32) {
        let mut digits = [0; 11];
        let mut at = digits.len();
        let mut n = v.unsigned_abs();
        loop {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        if v < 0 {
            at -= 1;
            digits[at] = b'-';
        }
        self.push_view(StrView::Latin1(&digits[at..]));
    }
    pub fn push_view(&mut self, v: StrView<'_>) {
        match v {
            StrView::Latin1(b) => {
                if self.is_wide {
                    self.wide.extend(b.iter().map(|&c| c as u16));
                } else {
                    self.narrow.extend_from_slice(b);
                }
            }
            StrView::Wide(w) => {
                self.widen();
                self.wide.extend_from_slice(w);
            }
        }
    }
    pub fn truncate(&mut self, len: usize) {
        if self.is_wide { self.wide.truncate(len) } else { self.narrow.truncate(len) }
    }
    pub fn view(&self) -> StrView<'_> {
        if self.is_wide { StrView::Wide(&self.wide) } else { StrView::Latin1(&self.narrow) }
    }
    pub(crate) fn into_data(self) -> StrData {
        if self.is_wide { wide_data(self.wide) } else { StrData::from_latin1(self.narrow) }
    }
}

/// Canonicalises UTF-16 contents, narrowing when every unit is Latin-1.
pub(crate) fn wide_data(w: Vec<u16>) -> StrData {
    if w.iter().all(|&u| u < 0x100) {
        StrData::from_latin1(w.iter().map(|&u| u as u8).collect())
    } else {
        StrData::Wide(w.into_boxed_slice())
    }
}

/// Canonical copy of a view.
pub(crate) fn view_data(v: StrView<'_>) -> StrData {
    match v {
        StrView::Latin1(b) => StrData::latin1(b),
        StrView::Wide(w) if w.iter().any(|&u| u > 0xff) => StrData::Wide(w.into()),
        StrView::Wide(w) => StrData::from_latin1(w.iter().map(|&u| u as u8).collect()),
    }
}

pub(crate) fn utf8_data(s: &str) -> StrData {
    if s.is_ascii() {
        return StrData::latin1(s.as_bytes());
    }
    if s.chars().all(|c| (c as u32) < 0x100) {
        return StrData::from_latin1(s.chars().map(|c| c as u32 as u8).collect());
    }
    StrData::Wide(s.encode_utf16().collect())
}

/// Content hash; never 0.
pub(crate) fn hash_view(v: StrView<'_>) -> u32 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    #[inline]
    fn step(h: u64, w: u64) -> u64 {
        let h = (h ^ w).wrapping_mul(K);
        h ^ (h >> 29)
    }
    let mut h = v.len() as u64 ^ 0x51_7c_c1_b7;
    match v {
        StrView::Latin1(b) => {
            let mut it = b.chunks_exact(8);
            for c in &mut it {
                h = step(h, u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
            }
            let mut w = 0u64;
            for &c in it.remainder() {
                w = w << 8 | c as u64;
            }
            h = step(h, w);
        }
        StrView::Wide(w) => {
            for c in w.chunks(4) {
                h = step(h, c.iter().fold(0u64, |a, &u| a << 16 | u as u64));
            }
        }
    }
    (h >> 16) as u32 | 1
}

/// Parses a canonical array index: `"0"`, `"42"`, but not `"01"` or `"4294967295"`.
pub(crate) fn parse_index(v: StrView<'_>) -> Option<u32> {
    let StrView::Latin1(b) = v else { return None };
    if b.is_empty() || b.len() > 10 || !b[0].is_ascii_digit() || (b[0] == b'0' && b.len() > 1) {
        return None;
    }
    let mut n: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + (c - b'0') as u64;
    }
    if n < u32::MAX as u64 { Some(n as u32) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_parsing() {
        let p = |s: &str| parse_index(StrView::Latin1(s.as_bytes()));
        assert_eq!(p("0"), Some(0));
        assert_eq!(p("4294967294"), Some(u32::MAX - 1));
        assert_eq!(p("4294967295"), None);
        assert_eq!(p("01"), None);
        assert_eq!(p("-1"), None);
        assert_eq!(p(""), None);
    }

    #[test]
    fn searching() {
        let h = StrView::Latin1(b"abcabcabd");
        assert_eq!(h.find(StrView::Latin1(b"abd"), 0), Some(6));
        assert_eq!(h.find(StrView::Latin1(b"abc"), 1), Some(3));
        assert_eq!(h.rfind(StrView::Latin1(b"abc"), 9), Some(3));
        assert_eq!(h.find(StrView::Latin1(b""), 4), Some(4));
        assert_eq!(h.find(StrView::Latin1(b"zz"), 0), None);
    }

    #[test]
    fn building() {
        let mut b = StrBuf::new();
        b.push_str("héllo");
        assert!(matches!(b.view(), StrView::Latin1(_)));
        b.push_str("→");
        assert!(matches!(b.view(), StrView::Wide(_)));
        assert_eq!(b.view().to_rust(), "héllo→");
        assert!(matches!(wide_data(vec![0x41, 0x42]), StrData::Short { len: 2, .. }));
    }

    #[test]
    fn short_strings() {
        assert_eq!(std::mem::size_of::<StrData>(), 24);
        for n in [0, 1, SHORT, SHORT + 1] {
            let b = vec![b'x'; n];
            let s = JsStr::new(StrData::latin1(&b));
            assert_eq!((s.len(), s.view().to_rust()), (n, "x".repeat(n)));
            assert_eq!(matches!(s.data, StrData::Short { .. }), n <= SHORT);
        }
        assert!(StrData::short_of_two(&[1; 12], &[2; 11]).is_none());
        let mut b = StrBuf::new();
        for i in [0, -1, 42, i32::MIN, i32::MAX] {
            b.push_int(i);
        }
        assert_eq!(b.view().to_rust(), "0-142-21474836482147483647");
    }
}
