//! The Unicode bidirectional algorithm (UAX #9).

use crate::{BidiClass, bidi_class, class_of, is_wide, text_tables};
use BidiClass::*;

/// Characters that stand for another one in right-to-left text, like brackets.
pub fn mirrored(cp: u32) -> Option<u32> {
    let t = &text_tables::MIRRORED;
    t.binary_search_by_key(&cp, |e| e.0).ok().map(|i| t[i].1)
}

/// How a letter connects to its neighbours in cursive scripts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joining {
    None,
    Right,
    Dual,
    Left,
    Causing,
    Transparent,
}

pub fn joining(cp: u32) -> Joining {
    use Joining::*;
    if cp < 0xad {
        return None;
    }
    [None, Right, Dual, Left, Causing, Transparent][class_of(&text_tables::JOINING, cp) as usize]
}

/// East Asian Wide, Fullwidth or Halfwidth.
pub(crate) fn is_east_asian(cp: u32) -> bool {
    is_wide(cp) || matches!(cp, 0x20a9 | 0xff61..=0xffdc | 0xffe8..=0xffee)
}

/// Whether the text needs the algorithm at all: if not, everything has level 0 in
/// a left-to-right paragraph.
pub fn has_rtl(text: &str) -> bool {
    // Everything below U+0590 is encoded with lead bytes below 0xd6.
    let bytes = text.as_bytes();
    if !bytes.iter().any(|&b| b >= 0xd6) {
        return false;
    }
    text.chars().any(|c| c as u32 >= 0x590 && matches!(bidi_class(c as u32), R | AL | AN | RLE | RLO | RLI))
}

/// The direction of the first strong character outside of isolates: the level of
/// a paragraph with `dir=auto`.
pub fn first_strong(text: &str) -> Option<u8> {
    let mut isolates = 0;
    for c in text.chars() {
        match bidi_class(c as u32) {
            L if isolates == 0 => return Some(0),
            R | AL if isolates == 0 => return Some(1),
            LRI | RLI | FSI => isolates += 1,
            PDI => isolates = (isolates - 1).max(0),
            _ => {}
        }
    }
    None
}

const MAX_DEPTH: u8 = 125;

/// The levels of one paragraph: `(end, level)` for runs of equal level, with `end`
/// as a byte offset. Separators within the text get the level of the paragraph.
pub fn levels(text: &str, base: u8) -> Vec<(usize, u8)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let codes: Vec<u32> = chars.iter().map(|c| c.1 as u32).collect();
    let classes: Vec<BidiClass> = codes.iter().map(|&c| bidi_class(c)).collect();
    let levels = resolve(&codes, &classes, base);
    let mut out: Vec<(usize, u8)> = Vec::new();
    for (i, &level) in levels.iter().enumerate() {
        let end = chars.get(i + 1).map_or(text.len(), |c| c.0);
        match out.last_mut() {
            Some(last) if last.1 == level => last.0 = end,
            _ => out.push((end, level)),
        }
    }
    out
}

/// Puts the runs of a line in the order they are shown, from left to right.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    let lowest_odd = levels.iter().copied().filter(|l| l % 2 == 1).min().unwrap_or(highest + 1);
    for level in (lowest_odd..=highest).rev() {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] < level {
                i += 1;
                continue;
            }
            let from = i;
            while i < order.len() && levels[order[i]] >= level {
                i += 1;
            }
            order[from..i].reverse();
        }
    }
    order
}

fn is_removed(c: BidiClass) -> bool {
    matches!(c, RLE | LRE | RLO | LRO | PDF | BN)
}
fn is_initiator(c: BidiClass) -> bool {
    matches!(c, LRI | RLI | FSI)
}
fn direction(level: u8) -> BidiClass {
    if level % 2 == 0 { L } else { R }
}

/// The level of every character.
fn resolve(codes: &[u32], original: &[BidiClass], base: u8) -> Vec<u8> {
    let n = codes.len();
    let mut class = original.to_vec();
    let mut level = vec![base; n];
    // The partner of isolate initiators and terminators.
    let mut partner = vec![usize::MAX; n];
    let mut open = Vec::new();
    for (i, &c) in original.iter().enumerate() {
        if is_initiator(c) {
            open.push(i);
        } else if c == PDI
            && let Some(k) = open.pop()
        {
            partner[i] = k;
            partner[k] = i;
        }
    }

    // X1–X8: explicit levels.
    let mut stack: Vec<(u8, Option<BidiClass>, bool)> = vec![(base, None, false)];
    let (mut excess_isolates, mut excess_embeddings, mut valid_isolates) = (0usize, 0usize, 0usize);
    for i in 0..n {
        let &(current, forced, _) = stack.last().unwrap();
        let up = |rtl: bool| if rtl { (current + 1) | 1 } else { (current + 2) & !1 };
        match original[i] {
            c @ (RLE | LRE | RLO | LRO) => {
                level[i] = current;
                let new = up(matches!(c, RLE | RLO));
                if new <= MAX_DEPTH && excess_isolates == 0 && excess_embeddings == 0 {
                    let force = match c {
                        RLO => Some(R),
                        LRO => Some(L),
                        _ => None,
                    };
                    stack.push((new, force, false));
                } else if excess_isolates == 0 {
                    excess_embeddings += 1;
                }
            }
            c @ (RLI | LRI | FSI) => {
                level[i] = current;
                if let Some(f) = forced {
                    class[i] = f;
                }
                let rtl = match c {
                    RLI => true,
                    LRI => false,
                    _ => {
                        let end = if partner[i] == usize::MAX { n } else { partner[i] };
                        strong(&original[i + 1..end]) == Some(1)
                    }
                };
                let new = up(rtl);
                if new <= MAX_DEPTH && excess_isolates == 0 && excess_embeddings == 0 {
                    valid_isolates += 1;
                    stack.push((new, None, true));
                } else {
                    excess_isolates += 1;
                }
            }
            PDI => {
                if excess_isolates > 0 {
                    excess_isolates -= 1;
                } else if valid_isolates > 0 {
                    excess_embeddings = 0;
                    while stack.last().is_some_and(|s| !s.2) {
                        stack.pop();
                    }
                    stack.pop();
                    valid_isolates -= 1;
                }
                let &(current, forced, _) = stack.last().unwrap();
                level[i] = current;
                if let Some(f) = forced {
                    class[i] = f;
                }
            }
            PDF => {
                if excess_isolates > 0 {
                } else if excess_embeddings > 0 {
                    excess_embeddings -= 1;
                } else if stack.len() > 1 && !stack.last().unwrap().2 {
                    stack.pop();
                }
                level[i] = stack.last().unwrap().0;
            }
            B => level[i] = base,
            c => {
                level[i] = current;
                if let Some(f) = forced
                    && c != BN
                {
                    class[i] = f;
                }
            }
        }
    }

    // X9: formatting characters take no further part.
    let kept: Vec<usize> = (0..n).filter(|&i| !is_removed(original[i])).collect();
    // X10: sequences of runs that belong together because an isolate splits them.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (k, &i) in kept.iter().enumerate() {
        match runs.last_mut() {
            Some(r) if level[kept[r.0]] == level[i] => r.1 = k + 1,
            _ => runs.push((k, k + 1)),
        }
    }
    let mut run_of = vec![usize::MAX; n];
    for (r, &(from, _)) in runs.iter().enumerate() {
        run_of[kept[from]] = r;
    }
    let explicit = level.clone();
    for &(from, to) in &runs {
        let first = kept[from];
        if original[first] == PDI && partner[first] != usize::MAX {
            // Continues a sequence that has been handled with its start.
            continue;
        }
        let mut seq: Vec<usize> = kept[from..to].to_vec();
        let mut last = kept[to - 1];
        while is_initiator(original[last]) && partner[last] != usize::MAX {
            let r = runs[run_of[partner[last]]];
            seq.extend_from_slice(&kept[r.0..r.1]);
            last = kept[r.1 - 1];
        }
        let own = explicit[first];
        let before = if from == 0 { base } else { explicit[kept[from - 1]] };
        let after = if is_initiator(original[last]) {
            base
        } else {
            let k = kept.partition_point(|&i| i <= last);
            kept.get(k).map_or(base, |&i| explicit[i])
        };
        let sos = direction(own.max(before));
        let eos = direction(own.max(after));
        weak(&seq, &mut class, sos);
        brackets(&seq, codes, original, &mut class, own, sos);
        neutral(&seq, &mut class, own, sos, eos);
        for &i in &seq {
            level[i] += match (own % 2, class[i]) {
                (0, R) => 1,
                (0, AN | EN) => 2,
                (1, L | EN | AN) => 1,
                _ => 0,
            };
        }
    }
    // Formatting characters go along with what precedes them.
    for i in 0..n {
        if is_removed(original[i]) {
            level[i] = if i == 0 { base } else { level[i - 1] };
        }
    }
    // L1: separators and the white space before them.
    let mut from = 0;
    for i in 0..=n {
        let end = i == n;
        if end || matches!(original[i], B | S) {
            for v in &mut level[from..i] {
                *v = base;
            }
            if !end {
                level[i] = base;
            }
            from = i + 1;
        } else if !(matches!(original[i], WS | PDI) || is_initiator(original[i]) || is_removed(original[i])) {
            from = i + 1;
        }
    }
    level
}

fn strong(classes: &[BidiClass]) -> Option<u8> {
    let mut depth = 0;
    for &c in classes {
        match c {
            L if depth == 0 => return Some(0),
            R | AL if depth == 0 => return Some(1),
            LRI | RLI | FSI => depth += 1,
            PDI if depth > 0 => depth -= 1,
            _ => {}
        }
    }
    None
}

/// W1–W7.
fn weak(seq: &[usize], class: &mut [BidiClass], sos: BidiClass) {
    let mut previous = sos;
    for &i in seq {
        if class[i] == NSM {
            class[i] = if is_initiator(previous) || previous == PDI { ON } else { previous };
        }
        previous = class[i];
    }
    let mut strong = sos;
    for &i in seq {
        match class[i] {
            R | L | AL => strong = class[i],
            EN if strong == AL => class[i] = AN,
            _ => {}
        }
    }
    for &i in seq {
        if class[i] == AL {
            class[i] = R;
        }
    }
    for k in 1..seq.len().saturating_sub(1) {
        let (a, b) = (class[seq[k - 1]], class[seq[k + 1]]);
        let c = &mut class[seq[k]];
        match *c {
            ES if a == EN && b == EN => *c = EN,
            CS if a == b && matches!(a, EN | AN) => *c = a,
            _ => {}
        }
    }
    let mut k = 0;
    while k < seq.len() {
        if class[seq[k]] != ET {
            k += 1;
            continue;
        }
        let from = k;
        while k < seq.len() && class[seq[k]] == ET {
            k += 1;
        }
        let number = (from > 0 && class[seq[from - 1]] == EN) || (k < seq.len() && class[seq[k]] == EN);
        for &i in &seq[from..k] {
            class[i] = if number { EN } else { ON };
        }
    }
    let mut strong = sos;
    for &i in seq {
        match class[i] {
            ES | CS => class[i] = ON,
            R | L => strong = class[i],
            EN if strong == L => class[i] = L,
            _ => {}
        }
    }
}

/// N0: brackets take the direction of what they enclose or of what precedes them.
fn brackets(seq: &[usize], codes: &[u32], original: &[BidiClass], class: &mut [BidiClass], own: u8, sos: BidiClass) {
    // Characters that are the same bracket by canonical equivalence.
    let same = |c: u32| match c {
        0x2329 => 0x3008,
        0x232a => 0x3009,
        c => c,
    };
    let mut open: Vec<(u32, usize)> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (k, &i) in seq.iter().enumerate() {
        let c = codes[i];
        if class[i] != ON || mirrored(c).is_none() {
            continue;
        }
        let table = &text_tables::BRACKETS;
        if let Ok(b) = table.binary_search_by_key(&c, |b| b.0) {
            if open.len() == 63 {
                break;
            }
            open.push((same(table[b].1), k));
        } else if let Some(at) = open.iter().rposition(|o| o.0 == same(c)) {
            pairs.push((open[at].1, k));
            open.truncate(at);
        }
    }
    pairs.sort_unstable();
    let embedding = direction(own);
    let strong = |c: BidiClass| match c {
        L => Some(L),
        R | EN | AN => Some(R),
        _ => None,
    };
    for (a, b) in pairs {
        let mut found = None;
        for &i in &seq[a + 1..b] {
            match strong(class[i]) {
                Some(d) if d == embedding => {
                    found = Some(d);
                    break;
                }
                Some(d) => found = Some(d),
                None => {}
            }
        }
        let Some(inside) = found else { continue };
        let dir = if inside == embedding {
            embedding
        } else {
            let before = seq[..a].iter().rev().find_map(|&i| strong(class[i])).unwrap_or(sos);
            if before == inside { inside } else { embedding }
        };
        for at in [a, b] {
            class[seq[at]] = dir;
            // Marks on the bracket follow it.
            for &i in seq[at + 1..].iter().take_while(|&&i| original[i] == NSM) {
                class[i] = dir;
            }
        }
    }
}

/// N1 and N2.
fn neutral(seq: &[usize], class: &mut [BidiClass], own: u8, sos: BidiClass, eos: BidiClass) {
    let is_neutral = |c: BidiClass| matches!(c, B | S | WS | ON | PDI) || is_initiator(c);
    let strong = |c: BidiClass| if c == L { L } else { R };
    let mut k = 0;
    while k < seq.len() {
        if !is_neutral(class[seq[k]]) {
            k += 1;
            continue;
        }
        let from = k;
        while k < seq.len() && is_neutral(class[seq[k]]) {
            k += 1;
        }
        let before = if from == 0 { sos } else { strong(class[seq[from - 1]]) };
        let after = if k == seq.len() { eos } else { strong(class[seq[k]]) };
        let dir = if before == after { before } else { direction(own) };
        for &i in &seq[from..k] {
            class[i] = dir;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_text() {
        assert!(!has_rtl("plain — text"));
        assert!(has_rtl("abc אבג"));
        assert_eq!(levels("abc אבג 12", 0), [(4, 0), (11, 1), (13, 2)]);
        assert_eq!(levels("אבג abc", 1), [(7, 1), (10, 2)]);
        // A closing bracket belongs to the text it encloses.
        assert_eq!(levels("א(ב)", 0), [(6, 1)]);
        assert_eq!(first_strong("12 \u{2067}א\u{2069} b"), Some(0));
        assert_eq!(mirrored('(' as u32), Some(')' as u32));
    }

    #[test]
    fn order_of_runs() {
        assert_eq!(visual_order(&[0, 1, 0]), [0, 1, 2]);
        assert_eq!(visual_order(&[1, 2, 1]), [2, 1, 0]);
        assert_eq!(visual_order(&[0, 1, 2, 1, 0]), [0, 3, 2, 1, 4]);
    }

    #[test]
    fn connections() {
        assert_eq!(joining('ب' as u32), Joining::Dual);
        assert_eq!(joining('ا' as u32), Joining::Right);
        assert_eq!(joining(0x64b), Joining::Transparent);
        assert_eq!(joining('a' as u32), Joining::None);
    }
}
