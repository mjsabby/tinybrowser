//! Time zones for systems that do not have them, from `zones.bin`, which
//! `tools/gen_timezones.py` describes.

use super::date::{Table, parse_posix};
use std::collections::HashMap;
use std::sync::OnceLock;

static DATA: &[u8] = include_bytes!("zones.bin");

/// Transitions are counted from here.
const FIRST: i64 = -(1 << 33);
/// Marks other names for a zone.
const IS_LINK: u16 = 0x8000;

struct Reader {
    at: usize,
}

impl Reader {
    fn byte(&mut self) -> u8 {
        self.at += 1;
        DATA.get(self.at - 1).copied().unwrap_or(0)
    }
    fn short(&mut self) -> u16 {
        u16::from_le_bytes([self.byte(), self.byte()])
    }
    fn number(&mut self) -> i64 {
        let mut n = 0;
        for shift in (0..56).step_by(7) {
            let b = self.byte();
            n |= ((b & 127) as i64) << shift;
            if b < 128 {
                break;
            }
        }
        n
    }
    fn text(&mut self) -> &'static str {
        let n = self.byte() as usize;
        self.at += n;
        DATA.get(self.at - n..self.at).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("")
    }
}

struct Index {
    /// Where the zones begin.
    zones: Vec<usize>,
    names: Vec<(&'static str, u16)>,
    /// From names in small letters to their places.
    by_name: HashMap<String, usize>,
    /// Names on Windows.
    windows: Vec<(&'static str, u16)>,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut r = Reader { at: 0 };
        let mut zones = Vec::new();
        for _ in 0..r.short() {
            let n = r.short() as usize;
            zones.push(r.at);
            r.at += n;
        }
        let mut list = || (0..r.short()).map(|_| (r.text(), r.short())).collect::<Vec<_>>();
        let names = list();
        let windows = list();
        let by_name = names.iter().enumerate().map(|(i, n)| (n.0.to_ascii_lowercase(), i)).collect();
        Index { zones, names, by_name, windows }
    })
}

/// How a name is written, however it was given.
pub(super) fn find(name: &str) -> Option<&'static str> {
    let index = index();
    index.by_name.get(&name.to_ascii_lowercase()).map(|i| index.names[*i].0)
}

/// The name for what Windows calls a zone, such as `W. Europe Standard Time`.
pub(super) fn from_windows(name: &str) -> Option<&'static str> {
    let index = index();
    let w = index.windows.iter().find(|w| w.0.eq_ignore_ascii_case(name))?;
    index.names.get(w.1 as usize).map(|n| n.0)
}

/// All names apart from those that are only other names.
pub(super) fn all() -> impl Iterator<Item = &'static str> {
    index().names.iter().filter(|n| n.1 & IS_LINK == 0).map(|n| n.0)
}

/// The rules of a zone.
pub(super) fn load(name: &str) -> Option<Table> {
    let index = index();
    let zone = index.names[*index.by_name.get(&name.to_ascii_lowercase())?].1 & !IS_LINK;
    let mut r = Reader { at: *index.zones.get(zone as usize)? };
    let mut table = Table::default();
    for _ in 0..r.byte() {
        let offset = i32::from_le_bytes([r.byte(), r.byte(), r.byte(), r.byte()]);
        table.types.push((offset as i64, r.text().to_string()));
    }
    table.tail = parse_posix(r.text());
    let mut last = FIRST;
    for _ in 0..r.number() {
        let n = r.number();
        last += if n & 1 == 0 { n / 2 * 3600 } else { n / 2 };
        table.transitions.push((last, r.byte()));
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::super::date::TimeZone;
    use super::*;

    #[test]
    fn same_as_the_system() {
        assert_eq!(find("europe/BERLIN"), Some("Europe/Berlin"));
        assert_eq!(from_windows("W. Europe Standard Time"), Some("Europe/Berlin"));
        assert!(all().any(|n| n == "Asia/Tokyo") && !all().any(|n| n == "US/Pacific"));
        let mut same = 0;
        let mut others = Vec::new();
        for (name, _) in &index().names {
            let own = load(name).unwrap_or_else(|| panic!("{name}"));
            let Ok(file) = std::fs::read(format!("/usr/share/zoneinfo/{name}")) else { continue };
            let system = TimeZone::from_tzif(name, &file).expect("a zone");
            let own = TimeZone::from_table(name, own);
            // From 1970 to 2099, at times that are not all the same in the day or the week. For
            // the time before, there are data with more and with less detail.
            let is_same = (0..4_100_000_000i64).step_by(1_000_003).all(|t| {
                let t = t as f64 * 1000.0;
                own.offset(t) == system.offset(t) && own.abbreviation(t) == system.abbreviation(t)
            });
            if is_same { same += 1 } else { others.push(*name) }
        }
        // The system can have a different version of the rules.
        assert!(others.len() <= same / 10, "{others:?}");
        println!("{same} zones are the same, but not {others:?}");
    }
}
