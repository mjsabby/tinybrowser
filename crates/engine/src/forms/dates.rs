//! Fields for dates and times. They consist of numbers that are entered one by one.

use super::Kind;

const DAY: f64 = 86_400_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    /// Before or after noon.
    Half,
    Week,
}
use Part::*;

/// Days since 1970 of a date of our calendar.
pub(crate) fn days(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let of_year = (153 * ((month as i64 + 9) % 12) + 2) / 5 + day as i64 - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The year, the month and the day of a number of days since 1970.
pub(crate) fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let of_400 = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * of_400 + of_400 / 4 - of_400 / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 } as u32;
    (of_400 + era * 400 + i64::from(month <= 2), month, (of_year - (153 * m + 2) / 5 + 1) as u32)
}

pub(crate) fn month_length(year: i64, month: u32) -> u32 {
    let next = if month == 12 { days(year + 1, 1, 1) } else { days(year, month + 1, 1) };
    (next - days(year, month, 1)) as u32
}

/// The Monday of the first week of a year.
fn first_monday(year: i64) -> i64 {
    // The week with the fourth of January.
    let d = days(year, 1, 4);
    d - (d + 3).rem_euclid(7)
}

fn weeks_of(year: i64) -> u32 {
    ((first_monday(year + 1) - first_monday(year)) / 7) as u32
}

fn week_of(day: i64) -> (i64, u32) {
    // The year of a week is that of its Thursday.
    let (year, _, _) = civil(day - (day + 3).rem_euclid(7) + 3);
    (year, ((day - first_monday(year)) / 7) as u32 + 1)
}

fn digits(s: &str, len: usize) -> Option<u32> {
    if s.len() == len && s.bytes().all(|c| c.is_ascii_digit()) { s.parse().ok() } else { None }
}

/// The parts of a value: year, month, day, hour, minute, second and the rest of it.
fn read(k: Kind, value: &str) -> Option<([u32; 6], f64)> {
    let year = |s: &str| if s.len() >= 4 { digits(s, s.len()).filter(|y| *y > 0) } else { None };
    let month = |s: &str| {
        let (y, m) = s.rsplit_once('-')?;
        Some((year(y)?, digits(m, 2).filter(|m| (1..=12).contains(m))?))
    };
    let date = |s: &str| {
        let (ym, d) = s.rsplit_once('-')?;
        let (y, m) = month(ym)?;
        Some((y, m, digits(d, 2).filter(|d| *d >= 1 && *d <= month_length(y as i64, m))?))
    };
    let time = |s: &str| {
        let mut parts = s.splitn(3, ':');
        let h = digits(parts.next()?, 2).filter(|h| *h < 24)?;
        let m = digits(parts.next()?, 2).filter(|m| *m < 60)?;
        let (s, rest) = match parts.next() {
            None => (0, 0.0),
            Some(p) => {
                let (s, f) = p.split_once('.').unwrap_or((p, "0"));
                if f.is_empty() || f.len() > 3 || !f.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                (digits(s, 2).filter(|s| *s < 60)?, format!("0.{f}").parse::<f64>().ok()? * 1000.0)
            }
        };
        Some((h, m, s, rest))
    };
    match k {
        Kind::Date => date(value).map(|d| ([d.0, d.1, d.2, 0, 0, 0], 0.0)),
        Kind::Month => month(value).map(|d| ([d.0, d.1, 1, 0, 0, 0], 0.0)),
        Kind::Time => time(value).map(|t| ([1970, 1, 1, t.0, t.1, t.2], t.3)),
        Kind::DateTime => {
            let (d, t) = value.split_once(['T', ' '])?;
            let (d, t) = (date(d)?, time(t)?);
            Some(([d.0, d.1, d.2, t.0, t.1, t.2], t.3))
        }
        Kind::Week => {
            let (y, w) = value.split_once("-W")?;
            let y = year(y)?;
            let w = digits(w, 2).filter(|w| *w >= 1 && *w <= weeks_of(y as i64))?;
            let (y, m, d) = civil(first_monday(y as i64) + (w as i64 - 1) * 7);
            Some(([y as u32, m, d, 0, 0, 0], 0.0))
        }
        _ => None,
    }
}

/// A value as a number: milliseconds since 1970 or since midnight, or months since 1970.
pub(crate) fn parse(k: Kind, value: &str) -> Option<f64> {
    let ([y, m, d, h, min, s], rest) = read(k, value)?;
    if k == Kind::Month {
        return Some((y as f64 - 1970.0) * 12.0 + m as f64 - 1.0);
    }
    let day = days(y as i64, m, d) as f64;
    Some(day * DAY + (h * 3600 + min * 60 + s) as f64 * 1000.0 + rest)
}

pub(crate) fn format(k: Kind, v: f64) -> Option<String> {
    if !v.is_finite() || v.abs() > 8.64e15 {
        return None;
    }
    if k == Kind::Month {
        let (y, m) = ((v / 12.0).floor() as i64 + 1970, v.rem_euclid(12.0) as u32 + 1);
        return (y > 0).then(|| format!("{y:04}-{m:02}"));
    }
    let (y, m, d) = civil((v / DAY).floor() as i64);
    if y <= 0 {
        return None;
    }
    let ms = v.rem_euclid(DAY).floor() as u32;
    let (s, rest) = (ms / 1000, ms % 1000);
    let mut time = format!("{:02}:{:02}", s / 3600, s / 60 % 60);
    if ms % 60_000 != 0 {
        time += &format!(":{:02}", s % 60);
    }
    if rest != 0 {
        time += format!(".{rest:03}").trim_end_matches('0');
    }
    Some(match k {
        Kind::Date => format!("{y:04}-{m:02}-{d:02}"),
        Kind::Time => time,
        Kind::DateTime => format!("{y:04}-{m:02}-{d:02}T{time}"),
        Kind::Week => {
            let (y, w) = week_of((v / DAY).floor() as i64);
            format!("{y:04}-W{w:02}")
        }
        _ => return None,
    })
}

/// The parts of a field in the order of a language, with what is between them.
pub(crate) fn order(k: Kind, language: &str, seconds: bool) -> Vec<(Part, &'static str)> {
    let main = language.split('-').next().unwrap_or("");
    let american = language.eq_ignore_ascii_case("en-us") || language == "en";
    let mut date = match main {
        "en" if american => vec![(Month, "/"), (Day, "/"), (Year, "")],
        "en" | "fr" | "es" | "it" | "pt" | "el" | "vi" | "id" | "hi" | "ar" | "he" => {
            vec![(Day, "/"), (Month, "/"), (Year, "")]
        }
        "de" | "ru" | "pl" | "cs" | "tr" | "uk" | "fi" | "da" | "nb" | "no" | "ro" | "sk" => {
            vec![(Day, "."), (Month, "."), (Year, "")]
        }
        "nl" => vec![(Day, "-"), (Month, "-"), (Year, "")],
        "ja" | "zh" => vec![(Year, "/"), (Month, "/"), (Day, "")],
        _ => vec![(Year, "-"), (Month, "-"), (Day, "")],
    };
    let mut time = vec![(Hour, ":"), (Minute, "")];
    if seconds {
        time[1].1 = ":";
        time.push((Second, ""));
    }
    if american {
        time.last_mut().expect("has parts").1 = " ";
        time.push((Half, ""));
    }
    match k {
        Kind::Date => date,
        Kind::Month => {
            date.retain(|p| p.0 != Day);
            date.last_mut().expect("has parts").1 = "";
            date
        }
        Kind::Week => vec![(Week, ", "), (Year, "")],
        Kind::DateTime => {
            date.last_mut().expect("has parts").1 = ", ";
            date.extend(time);
            date
        }
        _ => time,
    }
}

/// What has been entered so far.
#[derive(Clone, Debug, Default)]
pub(crate) struct Dates {
    /// By the number of the part; hours count to 24.
    set: Option<[Option<u32>; 8]>,
    /// Which part is being entered, by its place in the order.
    pub active: usize,
    /// How many digits of it have been typed.
    typed: usize,
}

/// A part in the text of a field.
pub(crate) struct Shown {
    pub start: usize,
    pub end: usize,
}

impl Dates {
    /// All parts of the value that is there now.
    fn parts(&self, k: Kind, value: &str) -> [Option<u32>; 8] {
        if let Some(s) = self.set {
            return s;
        }
        let Some(([y, m, d, h, min, s], _)) = read(k, value) else { return [None; 8] };
        let mut out = [Some(y), Some(m), Some(d), Some(h), Some(min), Some(s), Some(h / 12), None];
        if k == Kind::Week {
            let (y, w) = week_of(days(y as i64, m, d));
            (out[Year as usize], out[Week as usize]) = (Some(y as u32), Some(w));
        }
        out
    }

    /// The text of the field and where its parts are.
    pub fn text(&self, k: Kind, value: &str, order: &[(Part, &str)]) -> (String, Vec<Shown>) {
        let parts = self.parts(k, value);
        let has_half = order.iter().any(|p| p.0 == Half);
        let mut out = String::from(if k == Kind::Week { "Week " } else { "" });
        let mut places = Vec::new();
        for (part, after) in order {
            let start = out.len();
            match (part, parts[*part as usize]) {
                (Year, Some(y)) => out += &format!("{y:04}"),
                (Hour, Some(h)) if has_half => out += &format!("{:02}", (h + 11) % 12 + 1),
                (Half, Some(h)) => out += if h == 0 { "AM" } else { "PM" },
                (_, Some(v)) => out += &format!("{v:02}"),
                (Year, None) => out += "yyyy",
                (Month, None) => out += "mm",
                (Day, None) => out += "dd",
                (_, None) => out += "--",
            }
            places.push(Shown { start, end: out.len() });
            out += after;
        }
        (out, places)
    }

    fn limits(part: Part, half: bool) -> (u32, u32) {
        match part {
            Year => (1, 9999),
            Month => (1, 12),
            Day => (1, 31),
            Hour if half => (1, 12),
            Hour => (0, 23),
            Minute | Second => (0, 59),
            Half => (0, 1),
            Week => (1, 53),
        }
    }

    fn put(&mut self, k: Kind, value: &str, order: &[(Part, &str)], part: Part, v: Option<u32>) {
        let mut parts = self.parts(k, value);
        let has_half = order.iter().any(|p| p.0 == Half);
        let half = parts[Half as usize].unwrap_or(0);
        parts[part as usize] = v;
        if has_half {
            match (part, v) {
                (Hour, Some(h)) => parts[Hour as usize] = Some(h % 12 + 12 * half),
                (Half, Some(h)) => parts[Hour as usize] = parts[Hour as usize].map(|v| v % 12 + 12 * h),
                _ => {}
            }
        }
        self.set = Some(parts);
    }

    /// A digit for the active part. Returns whether it was taken.
    pub fn digit(&mut self, k: Kind, value: &str, order: &[(Part, &str)], d: u32) -> bool {
        let Some(&(part, _)) = order.get(self.active) else { return false };
        if part == Half {
            return false;
        }
        let has_half = order.iter().any(|p| p.0 == Half);
        let (_, max) = Self::limits(part, has_half);
        let old = self.parts(k, value)[part as usize].filter(|_| self.typed > 0).unwrap_or(0);
        let old = if part == Hour && has_half { old % 12 } else { old };
        let v = if old * 10 + d > max { d } else { old * 10 + d };
        self.typed += 1;
        self.put(k, value, order, part, Some(v));
        let len = if part == Year { 4 } else { 2 };
        if self.typed >= len || v * 10 > max {
            self.move_by(order, 1);
        }
        true
    }

    /// `a` and `p` for the half of the day.
    pub fn letter(&mut self, k: Kind, value: &str, order: &[(Part, &str)], c: char) -> bool {
        let is_half = order.get(self.active).is_some_and(|p| p.0 == Half);
        let v = match c.to_ascii_lowercase() {
            'a' if is_half => 0,
            'p' if is_half => 1,
            _ => return false,
        };
        self.put(k, value, order, Half, Some(v));
        true
    }

    /// Goes to another part. Returns whether there is one.
    pub fn move_by(&mut self, order: &[(Part, &str)], by: isize) -> bool {
        self.typed = 0;
        match self.active.checked_add_signed(by).filter(|i| *i < order.len()) {
            Some(i) => {
                self.active = i;
                true
            }
            None => false,
        }
    }

    /// Whether anything has been entered that is not in the value yet.
    pub fn is_set(&self) -> bool {
        self.set.is_some()
    }

    /// A sign between two parts ends the first one.
    pub fn end_part(&mut self, order: &[(Part, &str)]) {
        if self.typed > 0 {
            self.move_by(order, 1);
        }
    }

    pub fn clear_part(&mut self, k: Kind, value: &str, order: &[(Part, &str)]) {
        if let Some(&(part, _)) = order.get(self.active) {
            self.typed = 0;
            self.put(k, value, order, part, None);
        }
    }

    /// Makes the active part larger or smaller, going round. `today` is for empty parts.
    pub fn spin(&mut self, k: Kind, value: &str, order: &[(Part, &str)], by: i32, today: (i64, u32, u32)) {
        let Some(&(part, _)) = order.get(self.active) else { return };
        let has_half = order.iter().any(|p| p.0 == Half);
        let (min, max) = Self::limits(part, has_half);
        let old = self.parts(k, value)[part as usize];
        let old = if part == Hour && has_half { old.map(|h| (h + 11) % 12 + 1) } else { old };
        let v = match old {
            Some(v) => (v as i32 - min as i32 + by).rem_euclid(max as i32 - min as i32 + 1) + min as i32,
            None => match part {
                Year => today.0 as i32,
                Month => today.1 as i32,
                Day => today.2 as i32,
                _ if by > 0 => min as i32,
                _ => max as i32,
            },
        };
        self.typed = 0;
        self.put(k, value, order, part, Some(v as u32));
    }

    /// The value of everything that has been entered: empty if parts are missing. The flag
    /// tells whether there are some, but not all.
    pub fn value(&self, k: Kind, order: &[(Part, &str)]) -> (String, bool) {
        let Some(p) = self.set else { return (String::new(), false) };
        let filled = order.iter().filter(|o| p[o.0 as usize].is_some()).count();
        let get = |part: Part| p[part as usize].unwrap_or(0);
        if filled < order.len() {
            return (String::new(), filled > 0);
        }
        let date = format!("{:04}-{:02}-{:02}", get(Year), get(Month), get(Day));
        let mut time = format!("{:02}:{:02}", get(Hour), get(Minute));
        if order.iter().any(|o| o.0 == Second) {
            time += &format!(":{:02}", get(Second));
        }
        let text = match k {
            Kind::Date => date,
            Kind::Month => date[..7].to_string(),
            Kind::DateTime => format!("{date}T{time}"),
            Kind::Week => format!("{:04}-W{:02}", get(Year), get(Week)),
            _ => time,
        };
        // There is no 30th of February.
        if read(k, &text).is_some() { (text, false) } else { (String::new(), true) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        for (k, text, number) in [
            (Kind::Date, "1970-01-02", 86_400_000.0),
            (Kind::Date, "2024-02-29", 1_709_164_800_000.0),
            (Kind::Month, "2024-05", 652.0),
            (Kind::Time, "12:30", 45_000_000.0),
            (Kind::Time, "12:30:15.5", 45_015_500.0),
            (Kind::DateTime, "2024-05-01T10:20", 1_714_558_800_000.0),
            (Kind::Week, "2024-W18", 1_714_348_800_000.0),
            (Kind::Week, "2020-W53", 1_609_113_600_000.0),
        ] {
            assert_eq!(parse(k, text), Some(number), "{text}");
            assert_eq!(format(k, number).as_deref(), Some(text));
        }
        for (k, text) in [(Kind::Date, "2023-02-29"), (Kind::Week, "2024-W53"), (Kind::Time, "24:00")] {
            assert_eq!(parse(k, text), None, "{text}");
        }
        for d in (-200_000..200_000).step_by(37) {
            let (y, m, dd) = civil(d);
            assert_eq!(days(y, m, dd), d);
        }
    }

    #[test]
    fn entering() {
        let k = Kind::Date;
        let o = order(k, "en-US", false);
        let mut d = Dates::default();
        assert_eq!(d.text(k, "", &o).0, "mm/dd/yyyy");
        for c in [5, 1, 2, 2, 0, 2, 4] {
            assert!(d.digit(k, "", &o, c));
        }
        assert_eq!(d.text(k, "", &o).0, "05/12/2024");
        assert_eq!(d.value(k, &o), ("2024-05-12".to_string(), false));
        assert_eq!(d.active, 2);
        d.clear_part(k, "", &o);
        assert_eq!(d.value(k, &o), (String::new(), true));

        let k = Kind::Time;
        let o = order(k, "en-US", false);
        let mut d = Dates::default();
        assert_eq!(d.text(k, "15:04", &o).0, "03:04 PM");
        d.spin(k, "15:04", &o, 1, (0, 0, 0));
        assert_eq!(d.value(k, &o).0, "16:04");
        d.active = 2;
        assert!(d.letter(k, "", &o, 'a'));
        assert_eq!(d.value(k, &o).0, "04:04");
    }
}
