//! `Date` and time zones.

use super::*;
use crate::names::sym;
use crate::vm::Hint;
use std::rc::Rc;

const DAY: f64 = 86_400_000.0;
const MAX_TIME: f64 = 8.64e15;

// ---- calendar arithmetic ---------------------------------------------------

/// Days since the epoch of a proleptic Gregorian date; `month` counts from 0
/// and may be out of range.
pub(crate) fn days_from_civil(year: f64, month: f64, day: f64) -> f64 {
    let y = year + (month / 12.0).floor();
    let m = month.rem_euclid(12.0) + 1.0;
    // Shift the year to start in March so that leap days come last.
    let y = if m <= 2.0 { y - 1.0 } else { y };
    let era = (y / 400.0).floor();
    let yoe = y - era * 400.0;
    let doy = ((153.0 * (m + if m > 2.0 { -3.0 } else { 9.0 }) + 2.0) / 5.0).floor();
    let doe = yoe * 365.0 + (yoe / 4.0).floor() - (yoe / 100.0).floor() + doy;
    era * 146097.0 + doe - 719468.0 + day - 1.0
}

/// A point in time broken into calendar fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fields {
    pub year: i64,
    /// 0–11.
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub ms: i64,
    /// 0 is Sunday.
    pub weekday: i64,
}

impl Fields {
    pub(crate) fn new(t: f64) -> Fields {
        let t = t as i64;
        let day = t.div_euclid(86_400_000);
        let rest = t.rem_euclid(86_400_000);
        let z = day + 719468;
        let era = z.div_euclid(146097);
        let doe = z.rem_euclid(146097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        Fields {
            year: yoe + era * 400 + (month <= 2) as i64,
            month: month - 1,
            day: doy - (153 * mp + 2) / 5 + 1,
            hour: rest / 3_600_000,
            minute: rest / 60_000 % 60,
            second: rest / 1000 % 60,
            ms: rest % 1000,
            weekday: (day + 4).rem_euclid(7),
        }
    }
}

fn time_clip(t: f64) -> f64 {
    if t.abs() <= MAX_TIME { t.trunc() + 0.0 } else { f64::NAN }
}

pub(crate) fn iso_string(t: f64) -> String {
    let f = Fields::new(t);
    let year = if (0..=9999).contains(&f.year) {
        format!("{:04}", f.year)
    } else {
        format!("{}{:06}", if f.year < 0 { '-' } else { '+' }, f.year.abs())
    };
    format!("{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", f.month + 1, f.day, f.hour, f.minute, f.second, f.ms)
}

// ---- time zones ------------------------------------------------------------

/// Rule for one half of the year, from a POSIX TZ string.
#[derive(Clone, Copy, Debug)]
enum Rule {
    /// Month 1–12, week 1–5 (5 is the last), weekday; seconds after midnight.
    Nth(i64, i64, i64, i64),
    /// Day of the year from 0, counting leap days.
    Day(i64, i64),
    /// Day of the year from 1, never counting February 29th.
    Julian(i64, i64),
}

#[derive(Clone, Debug)]
pub(super) struct Posix {
    std: (i64, String),
    dst: Option<(i64, String, Rule, Rule)>,
}

#[derive(Default, Debug)]
pub(super) struct Table {
    /// UTC seconds at which each period starts, with an index into `types`.
    pub transitions: Vec<(i64, u8)>,
    /// Offset from UTC in seconds, and abbreviation.
    pub types: Vec<(i64, String)>,
    pub tail: Option<Posix>,
}

#[derive(Clone)]
enum Zone {
    /// Seconds east of UTC.
    Fixed(i64),
    Table(Rc<Table>),
    /// Asks the embedder: milliseconds since the epoch to offset in seconds.
    Host(Rc<dyn Fn(f64) -> i64>),
}

/// The rules converting between UTC and local time.
#[derive(Clone)]
pub struct TimeZone {
    name: String,
    zone: Zone,
}

/// Zones sharing a name, that name, and the name (or word) used in summer.
const ZONE_NAMES: &[(&str, &str, &str)] = &[
    ("UTC Etc/UTC", "Coordinated Universal Time", ""),
    (
        "America/New_York America/Detroit America/Toronto America/Indiana/Indianapolis America/Kentucky/Louisville \
         America/Nassau America/Panama America/Jamaica America/Cancun US/Eastern",
        "Eastern Standard Time",
        "Daylight",
    ),
    (
        "America/Chicago America/Winnipeg America/Mexico_City America/Costa_Rica America/Guatemala America/Regina \
         America/El_Salvador America/Menominee US/Central",
        "Central Standard Time",
        "Daylight",
    ),
    ("America/Denver America/Edmonton America/Boise America/Phoenix US/Mountain", "Mountain Standard Time", "Daylight"),
    ("America/Los_Angeles America/Vancouver America/Tijuana US/Pacific", "Pacific Standard Time", "Daylight"),
    ("America/Anchorage America/Juneau", "Alaska Standard Time", "Daylight"),
    ("Pacific/Honolulu", "Hawaii-Aleutian Standard Time", ""),
    ("America/Halifax America/Puerto_Rico Atlantic/Bermuda", "Atlantic Standard Time", "Daylight"),
    ("America/St_Johns", "Newfoundland Standard Time", "Daylight"),
    ("America/Sao_Paulo", "Brasilia Standard Time", ""),
    ("America/Argentina/Buenos_Aires America/Buenos_Aires", "Argentina Standard Time", ""),
    ("America/Santiago", "Chile Standard Time", "Summer"),
    ("America/Bogota", "Colombia Standard Time", ""),
    ("America/Lima", "Peru Standard Time", ""),
    ("America/Caracas", "Venezuela Time", ""),
    ("Europe/London", "Greenwich Mean Time", "British Summer Time"),
    ("Europe/Dublin", "Greenwich Mean Time", "Irish Standard Time"),
    ("Africa/Abidjan Africa/Accra Africa/Dakar Atlantic/Reykjavik", "Greenwich Mean Time", ""),
    ("Europe/Lisbon Atlantic/Canary Atlantic/Madeira", "Western European Standard Time", "Summer"),
    (
        "Europe/Paris Europe/Berlin Europe/Madrid Europe/Rome Europe/Amsterdam Europe/Brussels Europe/Vienna \
         Europe/Zurich Europe/Stockholm Europe/Oslo Europe/Copenhagen Europe/Warsaw Europe/Prague Europe/Budapest \
         Europe/Belgrade Europe/Zagreb Europe/Ljubljana Europe/Bratislava Europe/Luxembourg Europe/Malta \
         Europe/Tirane Europe/Sarajevo Europe/Skopje Africa/Tunis Africa/Algiers",
        "Central European Standard Time",
        "Summer",
    ),
    (
        "Europe/Athens Europe/Helsinki Europe/Kiev Europe/Kyiv Europe/Bucharest Europe/Sofia Europe/Riga \
         Europe/Tallinn Europe/Vilnius Europe/Chisinau Asia/Beirut Asia/Nicosia Africa/Cairo Africa/Tripoli",
        "Eastern European Standard Time",
        "Summer",
    ),
    ("Europe/Moscow", "Moscow Standard Time", ""),
    ("Africa/Johannesburg", "South Africa Standard Time", ""),
    ("Africa/Nairobi Africa/Addis_Ababa Africa/Kampala Africa/Dar_es_Salaam", "East Africa Time", ""),
    ("Africa/Lagos Africa/Kinshasa Africa/Luanda", "West Africa Standard Time", ""),
    ("Africa/Harare Africa/Maputo Africa/Khartoum Africa/Kigali Africa/Lusaka", "Central Africa Time", ""),
    ("Asia/Kolkata Asia/Calcutta Asia/Colombo", "India Standard Time", ""),
    ("Asia/Karachi", "Pakistan Standard Time", ""),
    ("Asia/Dhaka", "Bangladesh Standard Time", ""),
    ("Asia/Kathmandu Asia/Katmandu", "Nepal Time", ""),
    ("Asia/Tehran", "Iran Standard Time", ""),
    ("Asia/Riyadh Asia/Baghdad Asia/Kuwait Asia/Qatar Asia/Bahrain", "Arabian Standard Time", ""),
    ("Asia/Dubai Asia/Muscat", "Gulf Standard Time", ""),
    ("Asia/Jerusalem", "Israel Standard Time", "Daylight"),
    ("Asia/Shanghai", "China Standard Time", ""),
    ("Asia/Taipei", "Taipei Standard Time", ""),
    ("Asia/Hong_Kong", "Hong Kong Standard Time", ""),
    ("Asia/Singapore", "Singapore Standard Time", ""),
    ("Asia/Kuala_Lumpur", "Malaysia Time", ""),
    ("Asia/Manila", "Philippine Standard Time", ""),
    ("Asia/Bangkok Asia/Ho_Chi_Minh Asia/Saigon Asia/Phnom_Penh", "Indochina Time", ""),
    ("Asia/Jakarta", "Western Indonesia Time", ""),
    ("Asia/Tokyo", "Japan Standard Time", ""),
    ("Asia/Seoul", "Korean Standard Time", ""),
    (
        "Australia/Sydney Australia/Melbourne Australia/Hobart Australia/Brisbane Australia/Canberra",
        "Australian Eastern Standard Time",
        "Daylight",
    ),
    ("Australia/Adelaide Australia/Darwin", "Australian Central Standard Time", "Daylight"),
    ("Australia/Perth", "Australian Western Standard Time", ""),
    ("Pacific/Auckland", "New Zealand Standard Time", "Daylight"),
];

impl TimeZone {
    pub fn utc() -> TimeZone {
        TimeZone { name: "UTC".into(), zone: Zone::Fixed(0) }
    }
    pub fn fixed(name: &str, minutes_east: i32) -> TimeZone {
        TimeZone { name: name.into(), zone: Zone::Fixed(minutes_east as i64 * 60) }
    }
    /// A zone whose offset (seconds east of UTC) the embedder computes from a
    /// time in milliseconds since the epoch.
    pub fn from_fn(name: &str, offset: impl Fn(f64) -> i64 + 'static) -> TimeZone {
        TimeZone { name: name.into(), zone: Zone::Host(Rc::new(offset)) }
    }
    /// Parses the contents of a TZif file.
    pub fn from_tzif(name: &str, data: &[u8]) -> Option<TimeZone> {
        Some(TimeZone { name: name.into(), zone: Zone::Table(Rc::new(parse_tzif(data)?)) })
    }

    pub(super) fn from_table(name: &str, table: Table) -> TimeZone {
        TimeZone { name: name.into(), zone: Zone::Table(Rc::new(table)) }
    }

    /// The IANA name for what Windows calls a time zone, such as `W. Europe Standard Time`.
    pub fn name_from_windows(name: &str) -> Option<&'static str> {
        zones::from_windows(name)
    }

    /// The zone the operating system is set to, or UTC if that is unknown.
    pub fn system() -> TimeZone {
        if let Ok(tz) = std::env::var("TZ") {
            let tz = tz.trim_start_matches(':');
            if tz.is_empty() {
                return TimeZone::utc();
            }
            if let Some(z) = TimeZone::load(tz) {
                return z;
            }
            if let Some(p) = parse_posix(tz) {
                let t = Table { types: vec![p.std.clone()], tail: Some(p), ..Table::default() };
                return TimeZone { name: tz.into(), zone: Zone::Table(Rc::new(t)) };
            }
        }
        #[cfg(windows)]
        if let Some(z) = windows_zone().and_then(|n| TimeZone::load(&n)) {
            return z;
        }
        let link = std::fs::read_link("/etc/localtime").ok();
        let linked = link.as_ref().and_then(|p| p.to_str()?.split_once("zoneinfo/").map(|n| n.1.to_owned()));
        let name = linked.or_else(|| Some(std::fs::read_to_string("/etc/timezone").ok()?.trim().to_owned()));
        let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| "UTC".into());
        let data = std::fs::read("/etc/localtime").ok();
        data.and_then(|d| TimeZone::from_tzif(&name, &d)).unwrap_or_else(TimeZone::utc)
    }

    /// Looks a zone up by its IANA name.
    pub fn load(name: &str) -> Option<TimeZone> {
        if name.eq_ignore_ascii_case("utc") || name.eq_ignore_ascii_case("gmt") {
            return Some(TimeZone::utc());
        }
        if let Some(sign) = name.strip_prefix(['+', '-']) {
            let digits: String = sign.chars().filter(|c| *c != ':').collect();
            if digits.len() == 4 {
                let n: i32 = digits.parse().ok()?;
                let m = n / 100 * 60 + n % 100;
                return Some(TimeZone::fixed(name, if name.starts_with('-') { -m } else { m }));
            }
        }
        if name.contains("..") || !name.chars().all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c)) {
            return None;
        }
        let name = zones::find(name).unwrap_or(name);
        // What the system has can be newer.
        let dirs = ["/usr/share/zoneinfo", "/var/db/timezone/zoneinfo", "/usr/share/lib/zoneinfo"];
        let own = || zones::load(name).map(|t| TimeZone::from_table(name, t));
        dirs.iter().find_map(|d| TimeZone::from_tzif(name, &std::fs::read(format!("{d}/{name}")).ok()?)).or_else(own)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Offset in seconds and abbreviation at a UTC time in milliseconds.
    fn at(&self, utc: f64) -> (i64, Option<&str>) {
        match &self.zone {
            Zone::Fixed(s) => (*s, None),
            Zone::Host(f) => (f(utc), None),
            Zone::Table(t) => {
                let secs = (utc / 1000.0).floor() as i64;
                let i = t.transitions.partition_point(|x| x.0 <= secs);
                if i == t.transitions.len() {
                    if let Some(p) = &t.tail {
                        return p.at(secs);
                    }
                }
                let first = t.types.iter().position(|_| true).unwrap_or(0) as u8;
                let ty = if i == 0 { first } else { t.transitions[i - 1].1 };
                t.types.get(ty as usize).map_or((0, None), |t| (t.0, Some(t.1.as_str())))
            }
        }
    }
    /// Offset from UTC in milliseconds at a UTC time.
    pub fn offset(&self, utc: f64) -> f64 {
        if utc.is_nan() { 0.0 } else { self.at(utc).0 as f64 * 1000.0 }
    }
    /// Short name such as `CET`, if the zone data has a proper one.
    pub(crate) fn abbreviation(&self, utc: f64) -> Option<&str> {
        self.at(utc).1.filter(|a| a.chars().all(|c| c.is_ascii_alphabetic()))
    }

    /// English name such as `Central European Summer Time`.
    pub(crate) fn long_name(&self, utc: f64) -> Option<String> {
        let (_, standard, summer) = ZONE_NAMES.iter().find(|z| z.0.split(' ').any(|n| n == self.name()))?;
        let offset = self.offset(utc);
        let year = Fields::new(utc).year as f64;
        let is_summer = [0.0, 6.0].iter().any(|m| offset > self.offset(days_from_civil(year, *m, 15.0) * DAY));
        Some(match *summer {
            "" => (*standard).to_owned(),
            // A lone word replaces the one before `Time`.
            word if !word.contains(' ') => {
                let base = standard.strip_suffix(" Standard Time").unwrap_or(standard);
                format!("{base} {} Time", if is_summer { word } else { "Standard" })
            }
            whole => (if is_summer { whole } else { standard }).to_owned(),
        })
    }

    /// Converts local to UTC time. Times skipped or repeated by a clock change are
    /// read with the offset in force before it.
    pub fn to_utc(&self, local: f64) -> f64 {
        if !local.is_finite() {
            return f64::NAN;
        }
        let before = self.offset(local - DAY);
        let after = self.offset(local + DAY);
        if before == after {
            return local - before;
        }
        let utc = local - before;
        if self.offset(utc) != before && self.offset(local - after) == after { local - after } else { utc }
    }
}

/// The time zone of Windows. Asking the system itself would need unsafe code, so that a program
/// that comes with it is asked. Applications can avoid this by setting a time zone.
#[cfg(windows)]
fn windows_zone() -> Option<String> {
    use std::os::windows::process::CommandExt;
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let ask = || {
        const NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tzutil").arg("/g").creation_flags(NO_WINDOW).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        zones::from_windows(text.trim_end_matches("_dstoff")).map(|n| n.to_string())
    };
    NAME.get_or_init(ask).clone()
}

impl Posix {
    fn at(&self, secs: i64) -> (i64, Option<&str>) {
        let std = (self.std.0, Some(self.std.1.as_str()));
        let Some((offset, name, start, end)) = &self.dst else { return std };
        let year = Fields::new((secs + self.std.0) as f64 * 1000.0).year;
        let on = start.seconds(year) - self.std.0;
        let off = end.seconds(year) - offset;
        let active = if on < off { secs >= on && secs < off } else { secs >= on || secs < off };
        if active { (*offset, Some(name)) } else { std }
    }
}

impl Rule {
    /// Local time of the change in a given year, as seconds since the epoch.
    fn seconds(&self, year: i64) -> i64 {
        let first = |month: i64| days_from_civil(year as f64, (month - 1) as f64, 1.0) as i64;
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        match *self {
            Rule::Nth(m, w, d, t) => {
                let start = first(m);
                let mut day = (d - (start + 4)).rem_euclid(7) + (w - 1) * 7;
                let len = first(m + 1) - start;
                while day >= len {
                    day -= 7;
                }
                (start + day) * 86400 + t
            }
            Rule::Day(d, t) => (first(1) + d) * 86400 + t,
            Rule::Julian(d, t) => (first(1) + d - 1 + (leap && d >= 60) as i64) * 86400 + t,
        }
    }
}

pub(super) fn parse_posix(s: &str) -> Option<Posix> {
    fn name(s: &str) -> Option<(String, &str)> {
        if let Some(r) = s.strip_prefix('<') {
            let (n, r) = r.split_once('>')?;
            return Some((n.into(), r));
        }
        let n = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
        if n < 3 { None } else { Some((s[..n].into(), &s[n..])) }
    }
    /// `[+-]hh[:mm[:ss]]` in seconds.
    fn time(s: &str) -> Option<(i64, &str)> {
        let (sign, s) = match s.as_bytes().first()? {
            b'-' => (-1, &s[1..]),
            b'+' => (1, &s[1..]),
            _ => (1, s),
        };
        let n = s.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(s.len());
        let mut total = 0;
        let mut unit = 3600;
        for p in s[..n].split(':') {
            total += p.parse::<i64>().ok()? * unit;
            unit /= 60;
        }
        Some((sign * total, &s[n..]))
    }
    fn rule(s: &str) -> Option<Rule> {
        let (date, t) = match s.split_once('/') {
            Some((d, t)) => (d, time(t)?.0),
            None => (s, 7200),
        };
        if let Some(m) = date.strip_prefix('M') {
            let p: Vec<i64> = m.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            return if let [m, w, d] = p[..] { Some(Rule::Nth(m, w, d, t)) } else { None };
        }
        match date.strip_prefix('J') {
            Some(d) => Some(Rule::Julian(d.parse().ok()?, t)),
            None => Some(Rule::Day(date.parse().ok()?, t)),
        }
    }
    let (std_name, rest) = name(s)?;
    let (west, rest) = time(rest)?;
    let std = (-west, std_name);
    if rest.is_empty() {
        return Some(Posix { std, dst: None });
    }
    let (dst_name, rest) = name(rest)?;
    let (offset, rest) = if rest.starts_with(',') { (std.0 + 3600, rest) } else { time(rest).map(|(w, r)| (-w, r))? };
    let (a, b) = rest.strip_prefix(',')?.split_once(',')?;
    Some(Posix { std, dst: Some((offset, dst_name, rule(a)?, rule(b)?)) })
}

fn parse_tzif(data: &[u8]) -> Option<Table> {
    let be = |at: usize, n: usize| Some(data.get(at..at + n)?.iter().fold(0u64, |a, &b| a << 8 | b as u64));
    let header = |at: usize| -> Option<[usize; 6]> {
        if data.get(at..at + 4)? != b"TZif" {
            return None;
        }
        let mut c = [0; 6];
        for (i, c) in c.iter_mut().enumerate() {
            *c = be(at + 20 + i * 4, 4)? as usize;
        }
        Some(c)
    };
    // Counts: UT/local flags, standard flags, leap seconds, transitions, types, characters.
    let size = |c: &[usize; 6], w: usize| c[3] * w + c[3] + c[4] * 6 + c[5] + c[2] * (w + 4) + c[1] + c[0];
    let first = header(0)?;
    let modern = data[4] >= b'2';
    let (at, width) = if modern { (44 + size(&first, 4), 8) } else { (0, 4) };
    let c = header(at)?;
    let times = at + 44;
    let kinds = times + c[3] * width;
    let types = kinds + c[3];
    let names = types + c[4] * 6;
    let mut table = Table::default();
    for i in 0..c[3] {
        let raw = be(times + i * width, width)?;
        let t = if width == 8 { raw as i64 } else { raw as u32 as i32 as i64 };
        table.transitions.push((t, *data.get(kinds + i)?));
    }
    for i in 0..c[4] {
        let offset = be(types + i * 6, 4)? as u32 as i32 as i64;
        let from = names + *data.get(types + i * 6 + 5)? as usize;
        let name: String = data.get(from..)?.iter().take_while(|b| **b != 0).map(|&b| b as char).collect();
        table.types.push((offset, name));
    }
    if table.types.is_empty() {
        return None;
    }
    if modern {
        let foot = data.get(at + size(&c, 8) + 44..)?;
        let text = std::str::from_utf8(foot).ok()?.trim_matches('\n');
        table.tail = parse_posix(text);
    }
    Some(table)
}

// ---- parsing ---------------------------------------------------------------

/// Parses the ISO format, or failing that a number of common notations.
pub(crate) fn parse_date(s: &str, tz: &TimeZone) -> f64 {
    let s = s.trim();
    time_clip(parse_iso(s, tz).or_else(|| parse_loose(s, tz)).unwrap_or(f64::NAN))
}

fn parse_iso(s: &str, tz: &TimeZone) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, n: usize| -> Option<f64> {
        let t = s.get(*i..*i + n)?;
        *i += n;
        if t.bytes().all(|c| c.is_ascii_digit()) { t.parse().ok() } else { None }
    };
    let eat = |i: &mut usize, c: u8| {
        let hit = b.get(*i) == Some(&c);
        *i += hit as usize;
        hit
    };
    let year = match b.first()? {
        b'+' | b'-' => {
            i = 1;
            let y = digits(&mut i, 6)?;
            if b[0] == b'-' {
                if y == 0.0 {
                    return None;
                }
                -y
            } else {
                y
            }
        }
        _ => digits(&mut i, 4)?,
    };
    let (mut month, mut day) = (1.0, 1.0);
    if eat(&mut i, b'-') {
        month = digits(&mut i, 2)?;
        if eat(&mut i, b'-') {
            day = digits(&mut i, 2)?;
        }
    }
    if !(1.0..=12.0).contains(&month) || !(1.0..=31.0).contains(&day) {
        return None;
    }
    // Like V8, let the 30th of February roll over into March.
    let date = days_from_civil(year, month - 1.0, day) * DAY;
    if i == b.len() {
        return Some(date);
    }
    if !(eat(&mut i, b'T') || eat(&mut i, b't') || eat(&mut i, b' ')) {
        return None;
    }
    let hour = digits(&mut i, 2)?;
    if !eat(&mut i, b':') {
        return None;
    }
    let minute = digits(&mut i, 2)?;
    let (mut second, mut ms) = (0.0, 0.0);
    if eat(&mut i, b':') {
        second = digits(&mut i, 2)?;
        if eat(&mut i, b'.') || eat(&mut i, b',') {
            let from = i;
            while b.get(i).is_some_and(|c| c.is_ascii_digit()) {
                i += 1;
            }
            if from == i {
                return None;
            }
            ms = (format!("0.{}", &s[from..i]).parse::<f64>().ok()? * 1000.0 + 1e-7).floor();
        }
    }
    if hour > 24.0 || minute > 59.0 || second > 59.0 || (hour == 24.0 && minute + second + ms > 0.0) {
        return None;
    }
    let local = date + hour * 3.6e6 + minute * 6e4 + second * 1e3 + ms;
    if i == b.len() {
        return Some(tz.to_utc(local));
    }
    if eat(&mut i, b'Z') || eat(&mut i, b'z') {
        return if i == b.len() { Some(local) } else { None };
    }
    let sign = if eat(&mut i, b'+') {
        1.0
    } else if eat(&mut i, b'-') {
        -1.0
    } else {
        return None;
    };
    let h = digits(&mut i, 2)?;
    eat(&mut i, b':');
    let m = digits(&mut i, 2)?;
    if i != b.len() || h > 23.0 || m > 59.0 { None } else { Some(local - sign * (h * 3.6e6 + m * 6e4)) }
}

pub(crate) const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
pub(crate) const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// `Mar 1, 2022 10:00`, `1 March 2022`, `3/1/2022`, `Tue Mar 01 2022 10:00:00 GMT+0100 (CET)`…
fn parse_loose(s: &str, tz: &TimeZone) -> Option<f64> {
    let mut text = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => text.push(c),
            _ => {}
        }
    }
    let (mut month, mut numbers, mut clock) = (None, Vec::new(), None);
    let mut offset = None;
    let b: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut slashes = false;
    while i < b.len() {
        let c = b[i];
        let from = i;
        if c.is_ascii_alphabetic() {
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            let w: String = b[from..i].iter().collect::<String>().to_ascii_lowercase();
            if matches!(w.as_str(), "z" | "gmt" | "utc" | "ut") {
                offset = Some(0.0);
            } else if w == "am" || w == "pm" {
                let (h, m, sec): (f64, f64, f64) = clock?;
                if !(1.0..=12.0).contains(&h) {
                    return None;
                }
                clock = Some((h % 12.0 + if w == "pm" { 12.0 } else { 0.0 }, m, sec));
            } else if w == "t" && !numbers.is_empty()
                || (w.len() < 3 && matches!(w.as_str(), "st" | "nd" | "rd" | "th"))
            {
            } else if let Some(m) = MONTHS.iter().position(|m| w.len() >= 3 && m.to_ascii_lowercase().starts_with(&w)) {
                month = Some(m as f64);
            } else if !WEEKDAYS.iter().any(|d| w.len() >= 3 && d.to_ascii_lowercase().starts_with(&w)) {
                return None;
            }
            continue;
        }
        if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == ':' || (b[i] == '.' && clock.is_none())) {
                i += 1;
            }
            let t: String = b[from..i].iter().collect();
            if t.contains(':') {
                let p: Vec<f64> = t.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
                if p.len() > 3 || p[0] > 24.0 || p[1] >= 60.0 || p.get(2).is_some_and(|s| *s >= 60.0) {
                    return None;
                }
                clock = Some((p[0], p[1], p.get(2).copied().unwrap_or(0.0)));
            } else {
                numbers.push((t.trim_end_matches('.').parse::<f64>().ok()?, t.len()));
            }
            continue;
        }
        if (c == '+' || c == '-') && (offset.is_some() || clock.is_some()) {
            i += 1;
            let at = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == ':') {
                i += 1;
            }
            let t: String = b[at..i].iter().filter(|c| **c != ':').collect();
            let n: f64 = t.parse().ok()?;
            let m = if t.len() <= 2 { n * 60.0 } else { (n / 100.0).floor() * 60.0 + n % 100.0 };
            offset = Some(if c == '-' { -m } else { m });
            continue;
        }
        slashes |= c == '/';
        i += 1;
    }
    let (year, month, day) = match (month, numbers.as_slice()) {
        (Some(m), [(d, _), (y, _)]) if *d <= 31.0 => (*y, m, *d),
        (Some(m), [(y, _), (d, _)]) if *d <= 31.0 => (*y, m, *d),
        (Some(m), [(y, n)]) if *n >= 3 => (*y, m, 1.0),
        (Some(m), [(d, _)]) if *d <= 31.0 => (2001.0, m, *d),
        (None, [(y, 4), (m, _), (d, _)]) => (*y, m - 1.0, *d),
        (None, [(m, _), (d, _), (y, _)]) if slashes || *m <= 12.0 => (*y, m - 1.0, *d),
        (None, [(y, 4), (m, _)]) => (*y, m - 1.0, 1.0),
        _ => return None,
    };
    if !(0.0..12.0).contains(&month) || !(1.0..=31.0).contains(&day) {
        return None;
    }
    let year = if year < 50.0 {
        year + 2000.0
    } else if year < 100.0 {
        year + 1900.0
    } else {
        year
    };
    let (h, m, sec) = clock.unwrap_or((0.0, 0.0, 0.0));
    let local = days_from_civil(year, month, day) * DAY + h * 3.6e6 + m * 6e4 + (sec * 1000.0).floor();
    Some(match offset {
        Some(o) => local - o * 6e4,
        None => tz.to_utc(local),
    })
}

// ---- the Date object -------------------------------------------------------

fn this_time(vm: &mut Vm, a: Args) -> JsResult<f64> {
    match a.this(vm).as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Date(t)) => Ok(*t),
        _ => vm.type_error("this is not a Date object."),
    }
}
fn set_time(vm: &mut Vm, a: Args, t: f64) -> JsResult<Value> {
    let t = time_clip(t);
    if let Some(o) = a.this(vm).as_object() {
        vm.heap[o].kind = Kind::Date(t);
    }
    Ok(Value::num(t))
}

/// Reads a component, in local time unless `utc`.
fn get(vm: &mut Vm, a: Args, utc: bool, f: fn(&Fields) -> i64) -> JsResult<Value> {
    let t = this_time(vm, a)?;
    if t.is_nan() {
        return Ok(Value::NAN);
    }
    let t = if utc { t } else { t + vm.timezone.offset(t) };
    Ok(Value::num(f(&Fields::new(t)) as f64))
}

/// Time value from date-time components, as `Date.UTC` computes it.
fn from_parts(p: &[f64; 7]) -> f64 {
    if p.iter().any(|x| !x.is_finite()) {
        return f64::NAN;
    }
    let p = p.map(f64::trunc);
    if p[0].abs() > 400_000.0 || p[1].abs() > 5e6 {
        return f64::NAN;
    }
    days_from_civil(p[0], p[1], p[2]) * DAY + p[3] * 3.6e6 + p[4] * 6e4 + p[5] * 1e3 + p[6]
}

/// Overwrites components starting at index `first`, taking them from the arguments.
fn set(vm: &mut Vm, a: Args, utc: bool, first: usize, max: usize) -> JsResult<Value> {
    let t = this_time(vm, a)?;
    let mut given = Vec::new();
    for i in 0..a.len().clamp(1, max) {
        let v = a.get(vm, i);
        given.push(vm.to_num(v)?);
    }
    let t = match (t.is_nan(), first) {
        (false, _) => t,
        (true, 0) => 0.0,
        _ => return Ok(Value::NAN),
    };
    let local = if utc || t == 0.0 && first == 0 { t } else { t + vm.timezone.offset(t) };
    let local = if utc { t } else { local };
    let f = Fields::new(local);
    let mut p = [f.year, f.month, f.day, f.hour, f.minute, f.second, f.ms].map(|x| x as f64);
    for (i, v) in given.into_iter().enumerate() {
        p[first + i] = v;
    }
    let r = from_parts(&p);
    let r = if utc { r } else { vm.timezone.to_utc(r) };
    set_time(vm, a, r)
}

fn components(vm: &mut Vm, a: Args) -> JsResult<f64> {
    let mut p = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for i in 0..a.len().min(7) {
        let v = a.get(vm, i);
        p[i] = vm.to_num(v)?;
    }
    if (0.0..100.0).contains(&p[0].trunc()) {
        p[0] = p[0].trunc() + 1900.0;
    }
    Ok(from_parts(&p))
}

fn construct(vm: &mut Vm, a: Args) -> JsResult<Value> {
    if !a.is_construct() {
        let t = vm.host.now().floor();
        let s = to_text(vm, t, true, true);
        return Ok(vm.str(&s));
    }
    let t = match a.len() {
        0 => vm.host.now().floor(),
        1 => {
            let v = a.get(vm, 0);
            match v.as_object().map(|o| &vm.heap[o].kind) {
                Some(Kind::Date(t)) => *t,
                _ => {
                    let p = vm.to_primitive(v, Hint::Default)?;
                    if p.is_string() {
                        let s = vm.to_text(p)?;
                        parse_date(&s, &vm.timezone)
                    } else {
                        vm.to_num(p)?
                    }
                }
            }
        }
        _ => {
            let local = components(vm, a)?;
            vm.timezone.to_utc(local)
        }
    };
    let p = vm.realm.date_proto;
    let p = vm.proto_from(a.new_target(), p)?;
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Date(time_clip(t)))))
}

/// `Tue Mar 01 2022 10:00:00 GMT+0100 (CET)`, or parts of it.
fn to_text(vm: &Vm, t: f64, date: bool, time: bool) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let offset = vm.timezone.offset(t);
    let f = Fields::new(t + offset);
    let mut out = String::new();
    if date {
        let year = if f.year < 0 { format!("-{:04}", -f.year) } else { format!("{:04}", f.year) };
        out = format!("{} {} {:02} {year}", &WEEKDAYS[f.weekday as usize][..3], &MONTHS[f.month as usize][..3], f.day);
    }
    if time {
        if date {
            out.push(' ');
        }
        let m = (offset / 60_000.0) as i64;
        out.push_str(&format!(
            "{:02}:{:02}:{:02} GMT{}{:02}{:02}",
            f.hour,
            f.minute,
            f.second,
            if m < 0 { '-' } else { '+' },
            m.abs() / 60,
            m.abs() % 60
        ));
        let long = vm.timezone.long_name(t);
        let name = long.as_deref().or(vm.timezone.abbreviation(t)).unwrap_or(vm.timezone.name());
        out.push_str(&format!(" ({name})"));
    }
    out
}

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.date_proto;
    let c = vm.constructor("Date", 7, construct, p);
    vm.methods(
        c,
        &[
            ("now", 0, |vm, _| Ok(Value::num(vm.host.now().floor()))),
            ("parse", 1, |vm, a| {
                let s = a.get(vm, 0);
                let s = vm.to_text(s)?;
                Ok(Value::num(parse_date(&s, &vm.timezone)))
            }),
            ("UTC", 7, |vm, a| Ok(Value::num(time_clip(components(vm, a)?)))),
        ],
    );
    macro_rules! getters {
        ($($local:literal $utc:literal $field:expr;)*) => {
            vm.methods(p, &[$(
                ($local, 0, |vm, a| get(vm, a, false, $field)),
                ($utc, 0, |vm, a| get(vm, a, true, $field)),
            )*]);
        };
    }
    getters! {
        "getFullYear" "getUTCFullYear" |f| f.year;
        "getMonth" "getUTCMonth" |f| f.month;
        "getDate" "getUTCDate" |f| f.day;
        "getDay" "getUTCDay" |f| f.weekday;
        "getHours" "getUTCHours" |f| f.hour;
        "getMinutes" "getUTCMinutes" |f| f.minute;
        "getSeconds" "getUTCSeconds" |f| f.second;
        "getMilliseconds" "getUTCMilliseconds" |f| f.ms;
    }
    macro_rules! setters {
        ($($local:literal $utc:literal $first:literal $max:literal;)*) => {
            vm.methods(p, &[$(
                ($local, $max, |vm, a| set(vm, a, false, $first, $max)),
                ($utc, $max, |vm, a| set(vm, a, true, $first, $max)),
            )*]);
        };
    }
    setters! {
        "setFullYear" "setUTCFullYear" 0 3;
        "setMonth" "setUTCMonth" 1 2;
        "setDate" "setUTCDate" 2 1;
        "setHours" "setUTCHours" 3 4;
        "setMinutes" "setUTCMinutes" 4 3;
        "setSeconds" "setUTCSeconds" 5 2;
        "setMilliseconds" "setUTCMilliseconds" 6 1;
    }
    vm.methods(
        p,
        &[
            ("getTime", 0, |vm, a| Ok(Value::num(this_time(vm, a)?))),
            ("setTime", 1, |vm, a| {
                this_time(vm, a)?;
                let t = a.get(vm, 0);
                let t = vm.to_num(t)?;
                set_time(vm, a, t)
            }),
            ("getTimezoneOffset", 0, |vm, a| {
                let t = this_time(vm, a)?;
                if t.is_nan() {
                    return Ok(Value::NAN);
                }
                Ok(Value::num(-vm.timezone.offset(t) / 60_000.0 + 0.0))
            }),
            ("toISOString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                if t.is_nan() {
                    return vm.range_error("Invalid time value");
                }
                Ok(vm.str(&iso_string(t)))
            }),
            ("toJSON", 1, |vm, a| {
                let v = a.this(vm);
                let p = vm.to_primitive(v, Hint::Number)?;
                if p.is_number() && !p.as_num().is_finite() {
                    return Ok(Value::NULL);
                }
                vm.invoke(v, "toISOString", &[])
            }),
            ("toString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                let s = to_text(vm, t, true, true);
                Ok(vm.str(&s))
            }),
            ("toDateString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                let s = to_text(vm, t, true, false);
                Ok(vm.str(&s))
            }),
            ("toTimeString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                let s = to_text(vm, t, false, true);
                Ok(vm.str(&s))
            }),
            ("toUTCString", 0, |vm, a| {
                let t = this_time(vm, a)?;
                if t.is_nan() {
                    return Ok(Value::string(names::INVALID_DATE));
                }
                let f = Fields::new(t);
                let year = if f.year < 0 { format!("-{:04}", -f.year) } else { format!("{:04}", f.year) };
                let s = format!(
                    "{}, {:02} {} {year} {:02}:{:02}:{:02} GMT",
                    &WEEKDAYS[f.weekday as usize][..3],
                    f.day,
                    &MONTHS[f.month as usize][..3],
                    f.hour,
                    f.minute,
                    f.second
                );
                Ok(vm.str(&s))
            }),
            ("toLocaleString", 0, |vm, a| locale_text(vm, a, true, true)),
            ("toLocaleDateString", 0, |vm, a| locale_text(vm, a, true, false)),
            ("toLocaleTimeString", 0, |vm, a| locale_text(vm, a, false, true)),
        ],
    );
    vm.realm.date_value_of = vm.native("valueOf", 0, |vm, a| Ok(Value::num(this_time(vm, a)?)));
    let v = Value::object(vm.realm.date_value_of);
    vm.heap.define(p, names::VALUE_OF.into(), v, attr::HIDDEN);
    let f = vm.native("[Symbol.toPrimitive]", 1, |vm, a| {
        let (v, h) = (a.this(vm), a.get(vm, 0));
        if !v.is_object() {
            return vm.type_error("Date.prototype[Symbol.toPrimitive] called on non-object");
        }
        let hint = match h.as_string() {
            Some(s) if vm.heap.view(s).eq_str("number") => Hint::Number,
            Some(s) if vm.heap.view(s).eq_str("string") || vm.heap.view(s).eq_str("default") => Hint::String,
            _ => return vm.type_error("Invalid hint"),
        };
        vm.ordinary_to_primitive(v, hint)
    });
    vm.realm.date_to_primitive = f;
    vm.heap.define(p, sym::TO_PRIMITIVE.into(), Value::object(f), attr::C);
}

fn locale_text(vm: &mut Vm, a: Args, date: bool, time: bool) -> JsResult<Value> {
    let t = this_time(vm, a)?;
    if t.is_nan() {
        return Ok(Value::string(names::INVALID_DATE));
    }
    let f = intl::DateFormat::new(vm, a.get(vm, 0), a.get(vm, 1), date, time, date && time)?;
    let s = f.format(vm, t);
    Ok(vm.str(&s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        assert_eq!(days_from_civil(1970.0, 0.0, 1.0), 0.0);
        assert_eq!(days_from_civil(2000.0, 1.0, 29.0), 11016.0);
        assert_eq!(days_from_civil(1969.0, 11.0, 31.0), -1.0);
        for d in (-800_000..800_000).step_by(137) {
            let f = Fields::new(d as f64 * DAY);
            assert_eq!(days_from_civil(f.year as f64, f.month as f64, f.day as f64), d as f64);
        }
        assert_eq!(iso_string(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_string(-1.0), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso_string(8.64e15), "+275760-09-13T00:00:00.000Z");
    }

    #[test]
    fn posix_rules() {
        let z = |s: &str| {
            let p = parse_posix(s).unwrap();
            let t = Table { types: vec![p.std.clone()], tail: Some(p), ..Table::default() };
            TimeZone { name: s.into(), zone: Zone::Table(Rc::new(t)) }
        };
        let cet = z("CET-1CEST,M3.5.0,M10.5.0/3");
        let at = |s: &str| parse_date(s, &TimeZone::utc());
        assert_eq!(cet.offset(at("2024-03-31T00:59:59Z")), 3.6e6);
        assert_eq!(cet.offset(at("2024-03-31T01:00:00Z")), 7.2e6);
        assert_eq!(cet.offset(at("2024-10-27T00:59:59Z")), 7.2e6);
        assert_eq!(cet.offset(at("2024-10-27T01:00:00Z")), 3.6e6);
        // Skipped and repeated local times.
        assert_eq!(parse_date("2024-03-31T02:30:00", &cet), at("2024-03-31T01:30:00Z"));
        assert_eq!(parse_date("2024-10-27T02:30:00", &cet), at("2024-10-27T00:30:00Z"));
        let south = z("AEST-10AEDT,M10.1.0,M4.1.0/3");
        assert_eq!(south.offset(at("2024-01-15T00:00:00Z")), 11.0 * 3.6e6);
        assert_eq!(south.offset(at("2024-07-15T00:00:00Z")), 10.0 * 3.6e6);
    }

    #[test]
    fn parsing() {
        let utc = TimeZone::utc();
        let p = |s: &str| parse_date(s, &utc);
        assert_eq!(p("2024-02-29"), 1709164800000.0);
        assert_eq!(p("2024-02-29T12:30:15.250+02:00"), 1709202615250.0);
        assert_eq!(p("Feb 29, 2024"), 1709164800000.0);
        assert_eq!(p("29 February 2024 01:02:03"), 1709168523000.0);
        assert_eq!(p("2/29/2024"), 1709164800000.0);
        assert_eq!(p("2024/02/29"), 1709164800000.0);
        assert_eq!(p("Thu Feb 29 2024 02:00:00 GMT+0200 (EET)"), 1709164800000.0);
        assert_eq!(p("Thu, 29 Feb 2024 00:00:00 GMT"), 1709164800000.0);
        assert_eq!(p("2/29/24 1:05 PM"), 1709211900000.0);
        assert_eq!(p("2024-02-30"), p("2024-03-01"));
        for bad in ["", "hello", "2024-13-01", "2024-02-32", "2024-01-01T25:00:00Z"] {
            assert!(p(bad).is_nan(), "{bad}");
        }
    }
}
