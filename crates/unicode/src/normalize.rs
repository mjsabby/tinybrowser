//! NFC / NFD / NFKC / NFKD.

use crate::{combining_class, tables};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NormalizationForm {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const S_COUNT: u32 = L_COUNT * V_COUNT * T_COUNT;

fn mapping(cp: u32) -> Option<(&'static [u32], bool)> {
    let i = tables::DECOMP_INDEX.binary_search_by_key(&cp, |e| e.0).ok()?;
    let packed = tables::DECOMP_INDEX[i].1;
    let off = (packed >> 6) as usize;
    let len = ((packed >> 1) & 0x1f) as usize;
    Some((&tables::DECOMP_POOL[off..off + len], packed & 1 != 0))
}

fn decompose(cp: u32, compat: bool, out: &mut Vec<u32>) {
    if cp < 0xa0 {
        out.push(cp);
        return;
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
        let s = cp - S_BASE;
        out.push(L_BASE + s / (V_COUNT * T_COUNT));
        out.push(V_BASE + (s % (V_COUNT * T_COUNT)) / T_COUNT);
        if s % T_COUNT != 0 {
            out.push(T_BASE + s % T_COUNT);
        }
        return;
    }
    match mapping(cp) {
        Some((parts, is_compat)) if compat || !is_compat => {
            for &p in parts {
                decompose(p, compat, out);
            }
        }
        _ => out.push(cp),
    }
}

fn compose_pair(a: u32, b: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return Some(S_BASE + ((a - L_BASE) * V_COUNT + (b - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE) % T_COUNT == 0
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return Some(a + (b - T_BASE));
    }
    tables::COMPOSE.binary_search_by_key(&(a, b), |e| (e.0, e.1)).ok().map(|i| tables::COMPOSE[i].2)
}

/// Normalizes a sequence of code points. Lone surrogates pass through untouched.
pub fn normalize(input: impl IntoIterator<Item = u32>, form: NormalizationForm) -> Vec<u32> {
    let compat = matches!(form, NormalizationForm::Nfkc | NormalizationForm::Nfkd);
    let mut out = Vec::new();
    for cp in input {
        decompose(cp, compat, &mut out);
    }
    // Canonical ordering: stable-sort each run of non-starters by combining class.
    let mut i = 0;
    while i < out.len() {
        if combining_class(out[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < out.len() && combining_class(out[i]) != 0 {
            i += 1;
        }
        out[start..i].sort_by_key(|&c| combining_class(c));
    }
    if matches!(form, NormalizationForm::Nfd | NormalizationForm::Nfkd) || out.is_empty() {
        return out;
    }
    // Canonical composition.
    let mut result: Vec<u32> = Vec::with_capacity(out.len());
    let mut starter: Option<usize> = None;
    let mut last_class = 0u8;
    for &cp in &out {
        let class = combining_class(cp);
        if let Some(s) = starter {
            let blocked = result.len() - 1 > s && (last_class == 0 || last_class >= class);
            if !blocked {
                if let Some(c) = compose_pair(result[s], cp) {
                    result[s] = c;
                    continue;
                }
            }
        }
        result.push(cp);
        if class == 0 {
            starter = Some(result.len() - 1);
        }
        last_class = class;
    }
    result
}

/// First code point of the canonical decomposition: `é` → `e`. Used for
/// accent-insensitive collation keys.
pub fn base_letter(cp: u32) -> u32 {
    let mut cur = cp;
    while let Some((parts, false)) = mapping(cur) {
        cur = parts[0];
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(s: &str, f: NormalizationForm) -> String {
        normalize(s.chars().map(|c| c as u32), f).into_iter().filter_map(char::from_u32).collect()
    }

    #[test]
    fn round_trips() {
        use NormalizationForm::*;
        assert_eq!(norm("é", Nfd), "e\u{301}");
        assert_eq!(norm("e\u{301}", Nfc), "é");
        assert_eq!(norm("ﬁ", Nfkc), "fi");
        assert_eq!(norm("ﬁ", Nfc), "ﬁ");
        assert_eq!(norm("한글", Nfd).chars().count(), 6);
        assert_eq!(norm(&norm("한글", Nfd), Nfc), "한글");
        assert_eq!(norm("\u{1E9B}\u{0323}", Nfc), "\u{1E9B}\u{0323}");
        assert_eq!(norm("\u{1E9B}\u{0323}", Nfd), "\u{017F}\u{0323}\u{0307}");
        assert_eq!(norm("\u{1E9B}\u{0323}", Nfkc), "\u{1E69}");
        assert_eq!(norm("Å", Nfc), "Å");
        assert_eq!(base_letter('ệ' as u32), 'e' as u32);
    }
}
