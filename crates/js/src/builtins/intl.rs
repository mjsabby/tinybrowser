//! A compact `Intl`: numbers, dates, plurals, lists, relative times, collation
//! and segmentation. Formatting follows CLDR for the locales in [`LOCALES`];
//! words (as opposed to numbers and dates) are English only.

use super::date::{Fields, TimeZone};
use super::*;
use std::cmp::Ordering;

// ---- locale data -----------------------------------------------------------

struct Locale {
    tag: &'static str,
    decimal: char,
    group: char,
    /// Digits before the first group separator is used: 1 means from 1,000 on.
    min_group: usize,
    /// Placement of currency symbol and percent sign: prefix or suffix with space.
    currency_after: bool,
    percent_space: bool,
    hour12: bool,
    /// Numeric date: `y`/`m`/`d`, doubled when always two digits.
    numeric: &'static str,
    /// Date with a month name.
    worded: &'static str,
    months: &'static str,
    months_short: &'static str,
    weekdays: &'static str,
    weekdays_short: &'static str,
}

const EN_MONTHS: &str = "January|February|March|April|May|June|July|August|September|October|November|December";
const EN_SHORT: &str = "Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec";
const EN_DAYS: &str = "Sunday|Monday|Tuesday|Wednesday|Thursday|Friday|Saturday";
const EN_DAYS_SHORT: &str = "Sun|Mon|Tue|Wed|Thu|Fri|Sat";
const DE_MONTHS: &str = "Januar|Februar|März|April|Mai|Juni|Juli|August|September|Oktober|November|Dezember";
const DE_SHORT: &str = "Jan.|Feb.|März|Apr.|Mai|Juni|Juli|Aug.|Sept.|Okt.|Nov.|Dez.";
const DE_DAYS: &str = "Sonntag|Montag|Dienstag|Mittwoch|Donnerstag|Freitag|Samstag";
const DE_DAYS_SHORT: &str = "So|Mo|Di|Mi|Do|Fr|Sa";
const ES_MONTHS: &str = "enero|febrero|marzo|abril|mayo|junio|julio|agosto|septiembre|octubre|noviembre|diciembre";
const ES_SHORT: &str = "ene|feb|mar|abr|may|jun|jul|ago|sept|oct|nov|dic";
const ES_DAYS: &str = "domingo|lunes|martes|miércoles|jueves|viernes|sábado";
const ES_DAYS_SHORT: &str = "dom|lun|mar|mié|jue|vie|sáb";
const CJK_MONTHS: &str = "1月|2月|3月|4月|5月|6月|7月|8月|9月|10月|11月|12月";

macro_rules! locale {
    ($tag:literal $dec:literal $group:literal $min:literal $cur:literal $pct:literal $h12:literal
     $num:literal $word:literal $m:expr, $ms:expr, $d:expr, $ds:expr) => {
        Locale {
            tag: $tag,
            decimal: $dec,
            group: $group,
            min_group: $min,
            currency_after: $cur,
            percent_space: $pct,
            hour12: $h12,
            numeric: $num,
            worded: $word,
            months: $m,
            months_short: $ms,
            weekdays: $d,
            weekdays_short: $ds,
        }
    };
}

/// The first locale is the default. `w` stands for the weekday.
const LOCALES: &[Locale] = &[
    locale!("en-US" '.' ',' 1 false false true "m/d/y" "w, m d, y"
        EN_MONTHS, EN_SHORT, EN_DAYS, EN_DAYS_SHORT),
    locale!("en-GB" '.' ',' 1 false false false "dd/mm/y" "w d m y"
        EN_MONTHS, "Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sept|Oct|Nov|Dec", EN_DAYS, EN_DAYS_SHORT),
    locale!("en-IN" '.' ',' 1 false false true "d/m/y" "w d m y"
        EN_MONTHS, EN_SHORT, EN_DAYS, EN_DAYS_SHORT),
    locale!("de-DE" ',' '.' 1 true true false "d.m.y" "w, d. m y"
        DE_MONTHS, DE_SHORT, DE_DAYS, DE_DAYS_SHORT),
    locale!("de-CH" '.' '\'' 1 false false false "d.m.y" "w, d. m y"
        DE_MONTHS, DE_SHORT, DE_DAYS, DE_DAYS_SHORT),
    locale!("fr-FR" ',' '\u{202f}' 1 true true false "dd/mm/y" "w d m y"
        "janvier|février|mars|avril|mai|juin|juillet|août|septembre|octobre|novembre|décembre",
        "janv.|févr.|mars|avr.|mai|juin|juil.|août|sept.|oct.|nov.|déc.",
        "dimanche|lundi|mardi|mercredi|jeudi|vendredi|samedi", "dim.|lun.|mar.|mer.|jeu.|ven.|sam."),
    locale!("es-ES" ',' '.' 2 true true false "d/m/y" "w, d de m de y"
        ES_MONTHS, ES_SHORT, ES_DAYS, ES_DAYS_SHORT),
    locale!("es-MX" '.' ',' 1 false false false "d/m/y" "w, d de m de y"
        ES_MONTHS, ES_SHORT, ES_DAYS, ES_DAYS_SHORT),
    locale!("it-IT" ',' '.' 1 true false false "d/m/y" "w d m y"
        "gennaio|febbraio|marzo|aprile|maggio|giugno|luglio|agosto|settembre|ottobre|novembre|dicembre",
        "gen|feb|mar|apr|mag|giu|lug|ago|set|ott|nov|dic",
        "domenica|lunedì|martedì|mercoledì|giovedì|venerdì|sabato", "dom|lun|mar|mer|gio|ven|sab"),
    locale!("pt-BR" ',' '.' 1 false false false "dd/mm/y" "w, d de m de y"
        "janeiro|fevereiro|março|abril|maio|junho|julho|agosto|setembro|outubro|novembro|dezembro",
        "jan.|fev.|mar.|abr.|mai.|jun.|jul.|ago.|set.|out.|nov.|dez.",
        "domingo|segunda-feira|terça-feira|quarta-feira|quinta-feira|sexta-feira|sábado",
        "dom.|seg.|ter.|qua.|qui.|sex.|sáb."),
    locale!("nl-NL" ',' '.' 1 false false false "d-m-y" "w d m y"
        "januari|februari|maart|april|mei|juni|juli|augustus|september|oktober|november|december",
        "jan|feb|mrt|apr|mei|jun|jul|aug|sep|okt|nov|dec",
        "zondag|maandag|dinsdag|woensdag|donderdag|vrijdag|zaterdag", "zo|ma|di|wo|do|vr|za"),
    locale!("sv-SE" ',' '\u{a0}' 1 true true false "y-mm-dd" "w d m y"
        "januari|februari|mars|april|maj|juni|juli|augusti|september|oktober|november|december",
        "jan.|feb.|mars|apr.|maj|juni|juli|aug.|sep.|okt.|nov.|dec.",
        "söndag|måndag|tisdag|onsdag|torsdag|fredag|lördag", "sön|mån|tis|ons|tors|fre|lör"),
    locale!("pl-PL" ',' '\u{a0}' 2 true false false "d.mm.y" "w, d m y"
        "stycznia|lutego|marca|kwietnia|maja|czerwca|lipca|sierpnia|września|października|listopada|grudnia",
        "sty|lut|mar|kwi|maj|cze|lip|sie|wrz|paź|lis|gru",
        "niedziela|poniedziałek|wtorek|środa|czwartek|piątek|sobota", "niedz.|pon.|wt.|śr.|czw.|pt.|sob."),
    locale!("ru-RU" ',' '\u{a0}' 1 true true false "dd.mm.y" "w, d m y г."
        "января|февраля|марта|апреля|мая|июня|июля|августа|сентября|октября|ноября|декабря",
        "янв.|февр.|мар.|апр.|мая|июн.|июл.|авг.|сент.|окт.|нояб.|дек.",
        "воскресенье|понедельник|вторник|среда|четверг|пятница|суббота", "вс|пн|вт|ср|чт|пт|сб"),
    locale!("ja-JP" '.' ',' 1 false false false "y/m/d" "y年md日w"
        CJK_MONTHS, CJK_MONTHS, "日曜日|月曜日|火曜日|水曜日|木曜日|金曜日|土曜日", "(日)|(月)|(火)|(水)|(木)|(金)|(土)"),
    locale!("zh-CN" '.' ',' 1 false false false "y/m/d" "y年md日w"
        CJK_MONTHS, CJK_MONTHS, "星期日|星期一|星期二|星期三|星期四|星期五|星期六", "周日|周一|周二|周三|周四|周五|周六"),
    locale!("ko-KR" '.' ',' 1 false false true "y. m. d." "y년 m d일 w"
        "1월|2월|3월|4월|5월|6월|7월|8월|9월|10월|11월|12월", "1월|2월|3월|4월|5월|6월|7월|8월|9월|10월|11월|12월",
        "일요일|월요일|화요일|수요일|목요일|금요일|토요일", "(일)|(월)|(화)|(수)|(목)|(금)|(토)"),
];

fn nth(list: &str, i: usize) -> &str {
    list.split('|').nth(i).unwrap_or("")
}

/// The entry of [`LOCALES`] closest to a language tag.
fn find_locale(tag: &str) -> Option<usize> {
    let lang = tag.split(['-', '_']).next()?;
    let exact = LOCALES.iter().position(|l| l.tag.eq_ignore_ascii_case(tag));
    if exact.is_some() {
        return exact;
    }
    if lang.eq_ignore_ascii_case("en") && !["en", "en-US", "en-CA"].iter().any(|t| t.eq_ignore_ascii_case(tag)) {
        return Some(1);
    }
    LOCALES.iter().position(|l| l.tag.split('-').next().is_some_and(|x| x.eq_ignore_ascii_case(lang)))
}

/// The names of months and days in a language, for calendars.
pub struct DateNames {
    pub months: Vec<&'static str>,
    pub months_short: Vec<&'static str>,
    /// From Sunday on.
    pub days_short: Vec<&'static str>,
}

pub fn date_names(tag: &str) -> DateNames {
    let l = &LOCALES[find_locale(tag).unwrap_or(0)];
    let list = |s: &'static str| s.split('|').collect();
    DateNames { months: list(l.months), months_short: list(l.months_short), days_short: list(l.weekdays_short) }
}

fn valid_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    parts.next().is_some_and(|l| (2..=8).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphabetic()))
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Requested locale: its tag as asked for, and the data to use.
fn resolve_locale(vm: &mut Vm, v: Value) -> JsResult<(String, usize)> {
    let mut wanted = Vec::new();
    if v.is_string() {
        wanted.push(vm.to_text(v)?);
    } else if !v.is_undefined() {
        for l in vm.list_from_array_like(v)? {
            wanted.push(vm.to_text(l)?);
        }
    }
    for tag in &wanted {
        if !valid_tag(tag) {
            return vm.range_error(format!("Incorrect locale information provided: {tag}"));
        }
    }
    let default = vm.locale.clone();
    for tag in wanted.iter().chain([&default]) {
        if let Some(i) = find_locale(tag) {
            return Ok((tag.clone(), i));
        }
    }
    Ok(("en-US".into(), 0))
}

// ---- options ---------------------------------------------------------------

fn opt(vm: &mut Vm, options: Value, name: &str) -> JsResult<Option<Value>> {
    if options.is_undefined() {
        return Ok(None);
    }
    let v = vm.get_str(options, name)?;
    Ok(if v.is_undefined() { None } else { Some(v) })
}
fn opt_text(vm: &mut Vm, options: Value, name: &str, allowed: &[&str]) -> JsResult<Option<String>> {
    let Some(v) = opt(vm, options, name)? else { return Ok(None) };
    let t = vm.to_text(v)?;
    if !allowed.is_empty() && !allowed.contains(&t.as_str()) {
        return vm.range_error(format!("Value {t} out of range for Intl options property {name}"));
    }
    Ok(Some(t))
}
fn opt_int(vm: &mut Vm, options: Value, name: &str, min: f64, max: f64) -> JsResult<Option<usize>> {
    let Some(v) = opt(vm, options, name)? else { return Ok(None) };
    let n = vm.to_num(v)?;
    if !(min..=max).contains(&n) {
        return vm.range_error(format!("{name} value is out of range."));
    }
    Ok(Some(n as usize))
}

type Part = (&'static str, String);

fn join_parts(p: &[Part]) -> String {
    p.iter().map(|p| p.1.as_str()).collect()
}

fn parts_array(vm: &mut Vm, parts: Vec<Part>) -> Value {
    let mut list = Vec::with_capacity(parts.len());
    for (ty, text) in parts {
        let o = vm.new_object();
        let (ty, text) = (vm.str(ty), vm.str(&text));
        vm.heap.put(o, "type", ty);
        vm.heap.put(o, "value", text);
        list.push(Value::object(o));
    }
    vm.new_array(list)
}

// ---- number formatting -----------------------------------------------------

#[derive(Clone, PartialEq)]
enum Style {
    Decimal,
    Percent,
    Currency { code: String, display: String, accounting: bool },
    Unit { unit: String, display: String },
}

#[derive(Clone, PartialEq)]
enum Notation {
    Standard,
    Scientific,
    Engineering,
    Compact { long: bool },
}

pub struct NumberFormat {
    tag: String,
    locale: usize,
    style: Style,
    notation: Notation,
    min_int: usize,
    /// Fraction digits; ignored when significant digits are set.
    fraction: (usize, usize),
    significant: Option<(usize, usize)>,
    /// Compact notation without explicit digits rounds to two significant ones.
    auto_round: bool,
    grouping: String,
    sign: String,
    rounding: String,
    strip_zeros: bool,
}

/// Fraction digits of currencies that do not use two.
fn currency_digits(code: &str) -> usize {
    match code {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "XAF" | "XOF" | "XPF" | "PYG" | "UGX" | "RWF" | "KMF" | "GNF"
        | "DJF" | "BIF" | "VUV" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        _ => 2,
    }
}

fn currency_symbol(code: &str, locale: &str, narrow: bool) -> String {
    let own = match locale {
        "ja-JP" => "JPY",
        "zh-CN" => "CNY",
        "pt-BR" => "BRL",
        "ru-RU" => "RUB",
        "pl-PL" => "PLN",
        "sv-SE" => "SEK",
        _ => "",
    };
    let narrow = narrow || own == code;
    let s = match code {
        "USD" => {
            if locale == "en-US" || narrow || locale == "de-DE" || locale == "it-IT" {
                "$"
            } else {
                "US$"
            }
        }
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => {
            if locale == "ja-JP" {
                "￥"
            } else {
                "¥"
            }
        }
        "INR" => "₹",
        "CNY" => {
            if narrow {
                "¥"
            } else {
                "CN¥"
            }
        }
        "KRW" => "₩",
        "BRL" => "R$",
        "CAD" => {
            if narrow {
                "$"
            } else {
                "CA$"
            }
        }
        "AUD" => {
            if narrow {
                "$"
            } else {
                "A$"
            }
        }
        "NZD" => {
            if narrow {
                "$"
            } else {
                "NZ$"
            }
        }
        "HKD" => {
            if narrow {
                "$"
            } else {
                "HK$"
            }
        }
        "MXN" => {
            if narrow {
                "$"
            } else {
                "MX$"
            }
        }
        "ILS" => "₪",
        "VND" => "₫",
        "PHP" => "₱",
        "RUB" => {
            if narrow {
                "₽"
            } else {
                "RUB"
            }
        }
        "PLN" => {
            if narrow {
                "zł"
            } else {
                "PLN"
            }
        }
        "SEK" => {
            if narrow {
                "kr"
            } else {
                "SEK"
            }
        }
        _ => code,
    };
    s.to_owned()
}

/// Symbol (short form) and English singular and plural of a unit.
fn unit_names(unit: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match unit {
        "percent" => ("%", "percent", "percent"),
        "byte" => ("byte", "byte", "bytes"),
        "kilobyte" => ("kB", "kilobyte", "kilobytes"),
        "megabyte" => ("MB", "megabyte", "megabytes"),
        "gigabyte" => ("GB", "gigabyte", "gigabytes"),
        "terabyte" => ("TB", "terabyte", "terabytes"),
        "petabyte" => ("PB", "petabyte", "petabytes"),
        "bit" => ("bit", "bit", "bits"),
        "kilobit" => ("kb", "kilobit", "kilobits"),
        "megabit" => ("Mb", "megabit", "megabits"),
        "gigabit" => ("Gb", "gigabit", "gigabits"),
        "terabit" => ("Tb", "terabit", "terabits"),
        "nanosecond" => ("ns", "nanosecond", "nanoseconds"),
        "microsecond" => ("μs", "microsecond", "microseconds"),
        "millisecond" => ("ms", "millisecond", "milliseconds"),
        "second" => ("sec", "second", "seconds"),
        "minute" => ("min", "minute", "minutes"),
        "hour" => ("hr", "hour", "hours"),
        "day" => ("day", "day", "days"),
        "week" => ("wk", "week", "weeks"),
        "month" => ("mth", "month", "months"),
        "year" => ("yr", "year", "years"),
        "millimeter" => ("mm", "millimeter", "millimeters"),
        "centimeter" => ("cm", "centimeter", "centimeters"),
        "meter" => ("m", "meter", "meters"),
        "kilometer" => ("km", "kilometer", "kilometers"),
        "inch" => ("in", "inch", "inches"),
        "foot" => ("ft", "foot", "feet"),
        "yard" => ("yd", "yard", "yards"),
        "mile" => ("mi", "mile", "miles"),
        "mile-scandinavian" => ("smi", "mile-scandinavian", "miles-scandinavian"),
        "gram" => ("g", "gram", "grams"),
        "kilogram" => ("kg", "kilogram", "kilograms"),
        "ounce" => ("oz", "ounce", "ounces"),
        "pound" => ("lb", "pound", "pounds"),
        "liter" => ("L", "liter", "liters"),
        "milliliter" => ("mL", "milliliter", "milliliters"),
        "fluid-ounce" => ("fl oz", "fluid ounce", "fluid ounces"),
        "stone" => ("st", "stone", "stones"),
        "gallon" => ("gal", "gallon", "gallons"),
        "celsius" => ("°C", "degree Celsius", "degrees Celsius"),
        "fahrenheit" => ("°F", "degree Fahrenheit", "degrees Fahrenheit"),
        "degree" => ("deg", "degree", "degrees"),
        "acre" => ("ac", "acre", "acres"),
        "hectare" => ("ha", "hectare", "hectares"),
        _ => return None,
    })
}

/// A finite non-negative decimal: digits, and how many of them precede the point.
struct Decimal {
    digits: Vec<u8>,
    point: i32,
}

impl Decimal {
    /// Shortest digits that identify the double, as numbers print in script.
    fn new(d: f64) -> Decimal {
        if d == 0.0 {
            return Decimal { digits: Vec::new(), point: 0 };
        }
        let s = format!("{d:e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let digits = m.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
        Decimal { digits, point: e.parse::<i32>().unwrap_or(0) + 1 }
    }
    fn from_text(s: &str) -> Decimal {
        let digits: Vec<u8> = s.bytes().map(|b| b - b'0').collect();
        let point = digits.len() as i32;
        Decimal { digits, point }
    }
    fn is_zero(&self) -> bool {
        self.digits.iter().all(|d| *d == 0)
    }
    /// Rounds so that `keep` digits remain (counted from the first digit).
    fn round(&mut self, keep: i32, mode: &str, negative: bool) {
        if keep >= self.digits.len() as i32 {
            return;
        }
        let k = keep.max(0) as usize;
        let rest = if keep < 0 { &[][..] } else { &self.digits[k..] };
        let any = if keep < 0 { !self.is_zero() } else { rest.iter().any(|d| *d != 0) };
        let first = rest.first().copied().unwrap_or(0);
        let tie = first == 5 && rest[1..].iter().all(|d| *d == 0);
        let half_up = first >= 5;
        let even = k == 0 || self.digits[k - 1] % 2 == 0;
        let up = match mode {
            "ceil" => any && !negative,
            "floor" => any && negative,
            "expand" => any,
            "trunc" => false,
            "halfCeil" => {
                if tie {
                    !negative
                } else {
                    half_up
                }
            }
            "halfFloor" => {
                if tie {
                    negative
                } else {
                    half_up
                }
            }
            "halfTrunc" => half_up && !tie,
            "halfEven" => half_up && !(tie && even),
            _ => half_up,
        };
        self.digits.truncate(k);
        if keep < 0 {
            // The rounding position lies above the leading digit.
            self.point -= keep;
        }
        if up {
            for d in self.digits.iter_mut().rev() {
                if *d == 9 {
                    *d = 0;
                } else {
                    *d += 1;
                    return;
                }
            }
            self.digits.insert(0, 1);
            self.point += 1;
        }
    }
    /// Integer and fraction digits with the given minimum lengths.
    fn split(&self, min_int: usize, min_frac: usize) -> (String, String) {
        let at = |i: i32| if i < 0 { 0 } else { self.digits.get(i as usize).copied().unwrap_or(0) };
        let mut int: String = (0..self.point.max(0)).map(|i| (at(i) + b'0') as char).collect();
        let trimmed = int.trim_start_matches('0');
        int = format!("{}{trimmed}", "0".repeat(min_int.saturating_sub(trimmed.len())));
        let end = (self.digits.len() as i32 - self.point).max(0);
        let mut frac: String = (0..end).map(|i| (at(self.point + i) + b'0') as char).collect();
        while frac.len() > min_frac && frac.ends_with('0') {
            frac.pop();
        }
        while frac.len() < min_frac {
            frac.push('0');
        }
        (int, frac)
    }
}

const ROUNDING: [&str; 9] =
    ["halfExpand", "ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfTrunc", "halfEven"];

impl NumberFormat {
    pub(crate) fn new(vm: &mut Vm, locales: Value, o: Value) -> JsResult<NumberFormat> {
        let (tag, locale) = resolve_locale(vm, locales)?;
        if o.is_null() {
            return vm.type_error("Cannot convert undefined or null to object");
        }
        let style = opt_text(vm, o, "style", &["decimal", "percent", "currency", "unit"])?;
        let currency = opt_text(vm, o, "currency", &[])?;
        let display = opt_text(vm, o, "currencyDisplay", &["symbol", "narrowSymbol", "code", "name"])?;
        let accounting = opt_text(vm, o, "currencySign", &["standard", "accounting"])?;
        let unit = opt_text(vm, o, "unit", &[])?;
        let unit_display = opt_text(vm, o, "unitDisplay", &["short", "narrow", "long"])?;
        let style = match style.as_deref() {
            Some("percent") => Style::Percent,
            Some("currency") => match currency {
                Some(c) if c.len() == 3 && c.bytes().all(|b| b.is_ascii_alphabetic()) => Style::Currency {
                    code: c.to_ascii_uppercase(),
                    display: display.unwrap_or("symbol".into()),
                    accounting: accounting.as_deref() == Some("accounting"),
                },
                Some(c) => return vm.range_error(format!("Invalid currency code : {c}")),
                None => return vm.type_error("Currency code is required with currency style."),
            },
            Some("unit") => match unit {
                Some(u) if u.split("-per-").all(|p| unit_names(p).is_some()) => {
                    Style::Unit { unit: u, display: unit_display.unwrap_or("short".into()) }
                }
                Some(u) => return vm.range_error(format!("Invalid unit argument for Intl.NumberFormat() '{u}'")),
                None => return vm.type_error("Unit is required with unit style."),
            },
            _ => Style::Decimal,
        };
        let notation = opt_text(vm, o, "notation", &["standard", "scientific", "engineering", "compact"])?;
        let long = opt_text(vm, o, "compactDisplay", &["short", "long"])?.as_deref() == Some("long");
        let notation = match notation.as_deref() {
            Some("compact") => Notation::Compact { long },
            Some("scientific") => Notation::Scientific,
            Some("engineering") => Notation::Engineering,
            _ => Notation::Standard,
        };
        let min_int = opt_int(vm, o, "minimumIntegerDigits", 1.0, 21.0)?.unwrap_or(1);
        let min_f = opt_int(vm, o, "minimumFractionDigits", 0.0, 100.0)?;
        let max_f = opt_int(vm, o, "maximumFractionDigits", 0.0, 100.0)?;
        let min_s = opt_int(vm, o, "minimumSignificantDigits", 1.0, 21.0)?;
        let max_s = opt_int(vm, o, "maximumSignificantDigits", 1.0, 21.0)?;
        let (def_min, def_max) = match &style {
            Style::Currency { code, .. } if notation == Notation::Standard => {
                (currency_digits(code), currency_digits(code))
            }
            Style::Percent => (0, 0),
            _ if matches!(notation, Notation::Compact { .. }) => (0, 0),
            _ => (0, 3),
        };
        let fraction = match (min_f, max_f) {
            (None, None) => (def_min, def_max),
            (Some(a), None) => (a, def_max.max(a)),
            (None, Some(b)) => (def_min.min(b), b),
            (Some(a), Some(b)) if a <= b => (a, b),
            _ => return vm.range_error("maximumFractionDigits value is out of range."),
        };
        let significant = match (min_s, max_s) {
            (None, None) => None,
            (a, b) if a.unwrap_or(1) <= b.unwrap_or(21) => Some((a.unwrap_or(1), b.unwrap_or(21))),
            _ => return vm.range_error("maximumSignificantDigits value is out of range."),
        };
        let compact = matches!(notation, Notation::Compact { .. });
        let grouping = match opt(vm, o, "useGrouping")? {
            None if compact => "min2".into(),
            None => "auto".into(),
            Some(v) if v.is_true() => "always".into(),
            Some(v) if v.is_bool() => "false".into(),
            Some(v) => vm.to_text(v)?,
        };
        let sign = opt_text(vm, o, "signDisplay", &["auto", "never", "always", "exceptZero", "negative"])?;
        let rounding = opt_text(vm, o, "roundingMode", &ROUNDING)?;
        let zeros = opt_text(vm, o, "trailingZeroDisplay", &["auto", "stripIfInteger"])?;
        Ok(NumberFormat {
            tag,
            locale,
            style,
            notation,
            min_int,
            fraction,
            significant,
            auto_round: compact && min_f.is_none() && max_f.is_none() && significant.is_none(),
            grouping,
            sign: sign.unwrap_or("auto".into()),
            rounding: rounding.unwrap_or("halfExpand".into()),
            strip_zeros: zeros.as_deref() == Some("stripIfInteger"),
        })
    }

    fn data(&self) -> &'static Locale {
        &LOCALES[self.locale]
    }

    fn round(&self, d: &mut Decimal, negative: bool) {
        let keep = if let Some((_, max)) = self.significant {
            max as i32
        } else if self.auto_round {
            // Two significant digits, but never dropping integer digits.
            (d.point.max(2)).min(if d.point >= 2 { d.point } else { 2 })
        } else {
            d.point + self.fraction.1 as i32
        };
        d.round(keep, &self.rounding, negative);
    }

    /// Integer and fraction parts of an already rounded number.
    fn digits(&self, d: &Decimal) -> (String, String) {
        let min_frac = match self.significant {
            Some((min, _)) => {
                let lead = d.digits.iter().take_while(|x| **x == 0).count() as i32;
                let point = if d.is_zero() { 1 } else { d.point - lead };
                (min as i32 - point).max(0) as usize
            }
            None if self.auto_round => 0,
            None => self.fraction.0,
        };
        let (int, mut frac) = d.split(self.min_int, min_frac);
        if self.strip_zeros && frac.bytes().all(|b| b == b'0') {
            frac.clear();
        }
        (int, frac)
    }

    fn push_number(&self, out: &mut Vec<Part>, int: &str, frac: &str) {
        let l = self.data();
        let min = match self.grouping.as_str() {
            "false" => usize::MAX,
            "always" => 1,
            "min2" => 2,
            _ => l.min_group,
        };
        let n = int.len();
        if min != usize::MAX && n >= 3 + min {
            // Beyond the thousands, India groups by two digits.
            let size = if l.tag == "en-IN" { 2 } else { 3 };
            let mut at = (n - 4) % size + 1;
            out.push(("integer", int[..at].to_owned()));
            while at < n {
                let next = if at == n - 3 { n } else { at + size };
                out.push(("group", l.group.to_string()));
                out.push(("integer", int[at..next].to_owned()));
                at = next;
            }
        } else {
            out.push(("integer", int.to_owned()));
        }
        if !frac.is_empty() {
            out.push(("decimal", l.decimal.to_string()));
            out.push(("fraction", frac.to_owned()));
        }
    }

    pub(crate) fn parts(&self, n: f64, big: Option<&str>) -> Vec<Part> {
        let l = self.data();
        let negative = match big {
            Some(b) => b.starts_with('-'),
            None => n.is_sign_negative() && !n.is_nan(),
        };
        let mut core: Vec<Part> = Vec::new();
        let mut zero = false;
        let mut one = false;
        let mut suffix = "";
        if n.is_nan() {
            core.push(("nan", "NaN".into()));
        } else if n.is_infinite() && big.is_none() {
            core.push(("infinity", "∞".into()));
        } else {
            let mut d = match big {
                Some(b) => Decimal::from_text(b.trim_start_matches('-')),
                None => Decimal::new(n.abs()),
            };
            if self.style == Style::Percent && !d.is_zero() {
                d.point += 2;
            }
            match self.notation {
                Notation::Standard => {
                    self.round(&mut d, negative);
                    let (int, frac) = self.digits(&d);
                    self.push_number(&mut core, &int, &frac);
                    one = int == "1" && frac.is_empty();
                }
                Notation::Compact { long } => {
                    let mut shift = 0;
                    if !d.is_zero() {
                        for _ in 0..2 {
                            // Rounding may carry into the next magnitude.
                            let mut t = Decimal { digits: d.digits.clone(), point: d.point - shift };
                            shift = ((d.point - 1).max(0) / 3 * 3).min(12).max(shift);
                            t.point = d.point - shift;
                            self.round(&mut t, negative);
                            if t.point > 3 && shift < 12 && t.digits.first() == Some(&1) && t.is_power_of_ten() {
                                shift += 3;
                            }
                        }
                    }
                    d.point -= shift;
                    self.round(&mut d, negative);
                    let (int, frac) = self.digits(&d);
                    self.push_number(&mut core, &int, &frac);
                    suffix = match (shift, long) {
                        (3, false) => "K",
                        (6, false) => "M",
                        (9, false) => "B",
                        (12, false) => "T",
                        (3, true) => " thousand",
                        (6, true) => " million",
                        (9, true) => " billion",
                        (12, true) => " trillion",
                        _ => "",
                    };
                }
                _ => {
                    let mut e = if d.is_zero() { 0 } else { d.point - 1 };
                    if self.notation == Notation::Engineering {
                        e = e.div_euclid(3) * 3;
                    }
                    d.point -= e;
                    let before = d.point;
                    self.round(&mut d, negative);
                    if d.point > before && self.notation == Notation::Scientific {
                        d.point -= 1;
                        e += 1;
                    }
                    let (int, frac) = self.digits(&d);
                    self.push_number(&mut core, &int, &frac);
                    core.push(("exponentSeparator", "E".into()));
                    if e < 0 {
                        core.push(("exponentMinusSign", "-".into()));
                    }
                    core.push(("exponentInteger", e.abs().to_string()));
                }
            }
            zero = core
                .iter()
                .filter(|p| p.0 != "exponentInteger")
                .all(|p| !p.1.bytes().any(|b| (b'1'..=b'9').contains(&b)));
        }
        if !suffix.is_empty() {
            if let Some(s) = suffix.strip_prefix(' ') {
                core.push(("literal", " ".into()));
                core.push(("compact", s.into()));
            } else {
                core.push(("compact", suffix.into()));
            }
        }
        let sign = match self.sign.as_str() {
            "never" => "",
            "always" => {
                if negative {
                    "-"
                } else {
                    "+"
                }
            }
            "exceptZero" => {
                if zero || n.is_nan() {
                    ""
                } else if negative {
                    "-"
                } else {
                    "+"
                }
            }
            "negative" => {
                if negative && !zero {
                    "-"
                } else {
                    ""
                }
            }
            _ => {
                if negative {
                    "-"
                } else {
                    ""
                }
            }
        };
        let mut out: Vec<Part> = Vec::new();
        let sign_part = (if sign == "+" { "plusSign" } else { "minusSign" }, sign.to_owned());
        match &self.style {
            Style::Currency { code, display, accounting } => {
                let after = l.currency_after || display == "name";
                let symbol = match display.as_str() {
                    "code" => code.clone(),
                    "name" => currency_name(code, one),
                    d => currency_symbol(code, l.tag, d == "narrowSymbol"),
                };
                let parens = *accounting && sign == "-" && !after;
                if parens {
                    out.push(("literal", "(".into()));
                } else if !sign.is_empty() {
                    out.push(sign_part);
                }
                if after {
                    out.extend(core);
                    out.push(("literal", if display == "name" { " " } else { "\u{a0}" }.into()));
                    out.push(("currency", symbol));
                } else {
                    // Letters need a space between them and the digits.
                    let spaced = symbol.chars().all(|c| c.is_ascii_alphabetic()) || matches!(l.tag, "pt-BR" | "nl-NL");
                    out.push(("currency", symbol));
                    if spaced {
                        out.push(("literal", "\u{a0}".into()));
                    }
                    out.extend(core);
                }
                if parens {
                    out.push(("literal", ")".into()));
                }
            }
            style => {
                if !sign.is_empty() {
                    out.push(sign_part);
                }
                out.extend(core);
                match style {
                    Style::Percent => {
                        if l.percent_space {
                            out.push(("literal", "\u{a0}".into()));
                        }
                        out.push(("percentSign", "%".into()));
                    }
                    Style::Unit { unit, display } => {
                        let text = unit_text(unit, display, one);
                        match text.strip_prefix(' ') {
                            Some(t) => {
                                out.push(("literal", " ".into()));
                                out.push(("unit", t.to_owned()));
                            }
                            None => out.push(("unit", text)),
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    pub(crate) fn format(&self, n: f64) -> String {
        join_parts(&self.parts(n, None))
    }
}

impl Decimal {
    fn is_power_of_ten(&self) -> bool {
        self.digits.first() == Some(&1) && self.digits[1..].iter().all(|d| *d == 0)
    }
}

fn currency_name(code: &str, one: bool) -> String {
    let (s, p) = match code {
        "USD" => ("US dollar", "US dollars"),
        "EUR" => ("euro", "euros"),
        "GBP" => ("British pound", "British pounds"),
        "JPY" => ("Japanese yen", "Japanese yen"),
        "CNY" => ("Chinese yuan", "Chinese yuan"),
        "INR" => ("Indian rupee", "Indian rupees"),
        "CAD" => ("Canadian dollar", "Canadian dollars"),
        "AUD" => ("Australian dollar", "Australian dollars"),
        "CHF" => ("Swiss franc", "Swiss francs"),
        _ => return code.to_owned(),
    };
    if one { s.into() } else { p.into() }
}

fn unit_text(unit: &str, display: &str, one: bool) -> String {
    let mut parts = unit.split("-per-");
    let name = |u: &str, one: bool| {
        let (short, s, p) = unit_names(u).unwrap_or(("", "", ""));
        match display {
            "long" => if one { s } else { p }.to_owned(),
            "narrow" => match u {
                "second" => "s".into(),
                "minute" => "m".into(),
                "hour" => "h".into(),
                "day" => "d".into(),
                "week" => "w".into(),
                "month" => "m".into(),
                "year" => "y".into(),
                "byte" => "B".into(),
                "celsius" | "fahrenheit" | "degree" => short.replace("deg", "°"),
                _ => short.to_owned(),
            },
            _ => match (u, one) {
                ("day", false) => "days".into(),
                ("week", false) => "wks".into(),
                ("month", false) => "mths".into(),
                ("year", false) => "yrs".into(),
                _ => short.to_owned(),
            },
        }
    };
    let first = parts.next().unwrap_or("");
    let mut out = name(first, one);
    let tight = display == "narrow" || (display == "short" && matches!(first, "percent" | "celsius" | "fahrenheit"));
    if let Some(p) = parts.next() {
        out = match (display, unit) {
            ("long", _) => format!("{out} per {}", name(p, true)),
            (_, "kilometer-per-hour") => "km/h".into(),
            (_, "mile-per-hour") => "mph".into(),
            _ => {
                let p = if p == "second" {
                    "s".into()
                } else if p == "hour" {
                    "h".into()
                } else {
                    name(p, true)
                };
                format!("{out}/{p}")
            }
        };
    }
    if tight { out } else { format!(" {out}") }
}

/// `toLocaleString` for numbers and BigInts.
pub(super) fn format_number_value(vm: &mut Vm, v: Value, locales: Value, options: Value) -> JsResult<Value> {
    let f = NumberFormat::new(vm, locales, options)?;
    let parts = number_parts(vm, &f, v)?;
    Ok(vm.str(&join_parts(&parts)))
}

fn number_parts(vm: &mut Vm, f: &NumberFormat, v: Value) -> JsResult<Vec<Part>> {
    let v = vm.to_numeric(v)?;
    Ok(match v.as_bigint() {
        Some(b) => {
            let s = vm.heap[b].to_string_radix(10);
            f.parts(0.0, Some(&s))
        }
        None => f.parts(v.as_num(), None),
    })
}

// ---- date formatting -------------------------------------------------------

#[derive(Default)]
pub struct DateFormat {
    tag: String,
    locale: usize,
    zone: Option<TimeZone>,
    zone_name: String,
    weekday: Option<String>,
    era: bool,
    year: Option<String>,
    month: Option<String>,
    day: Option<String>,
    hour: Option<String>,
    minute: Option<String>,
    second: Option<String>,
    fraction: usize,
    hour12: bool,
    tz_name: Option<String>,
    date_style: Option<String>,
    time_style: Option<String>,
}

impl DateFormat {
    /// `date` / `time`: which fields to default to when none are requested.
    /// Unless `any`, fields of only that kind count as a request.
    pub(crate) fn new(
        vm: &mut Vm,
        locales: Value,
        o: Value,
        date: bool,
        time: bool,
        any: bool,
    ) -> JsResult<DateFormat> {
        let (tag, locale) = resolve_locale(vm, locales)?;
        if o.is_null() {
            return vm.type_error("Cannot convert undefined or null to object");
        }
        let mut f = DateFormat { tag, locale, ..DateFormat::default() };
        let words = &["narrow", "short", "long"][..];
        let nums = &["2-digit", "numeric"][..];
        f.weekday = opt_text(vm, o, "weekday", words)?;
        f.era = opt_text(vm, o, "era", words)?.is_some();
        f.year = opt_text(vm, o, "year", nums)?;
        f.month = opt_text(vm, o, "month", &["2-digit", "numeric", "narrow", "short", "long"])?;
        f.day = opt_text(vm, o, "day", nums)?;
        f.hour = opt_text(vm, o, "hour", nums)?;
        f.minute = opt_text(vm, o, "minute", nums)?;
        f.second = opt_text(vm, o, "second", nums)?;
        f.fraction = opt_int(vm, o, "fractionalSecondDigits", 1.0, 3.0)?.unwrap_or(0);
        f.tz_name = opt_text(vm, o, "timeZoneName", &[])?;
        let styles = &["full", "long", "medium", "short"][..];
        f.date_style = opt_text(vm, o, "dateStyle", styles)?;
        f.time_style = opt_text(vm, o, "timeStyle", styles)?;
        let cycle = opt_text(vm, o, "hourCycle", &["h11", "h12", "h23", "h24"])?;
        f.hour12 = match (opt(vm, o, "hour12")?, cycle.as_deref()) {
            (Some(v), _) => vm.truthy(v),
            (None, Some(c)) => c == "h12" || c == "h11",
            _ => LOCALES[locale].hour12,
        };
        f.zone_name = vm.timezone.name().to_owned();
        if let Some(name) = opt_text(vm, o, "timeZone", &[])? {
            match TimeZone::load(&name) {
                Some(z) => {
                    f.zone_name = z.name().to_owned();
                    f.zone = Some(z);
                }
                None => return vm.range_error(format!("Invalid time zone specified: {name}")),
            }
        }
        let has_date = f.weekday.is_some() || f.year.is_some() || f.month.is_some() || f.day.is_some();
        let has_time = f.hour.is_some() || f.minute.is_some() || f.second.is_some() || f.fraction > 0;
        let numeric = || Some("numeric".to_owned());
        if f.date_style.is_some() || f.time_style.is_some() {
            if has_date || has_time {
                return vm.type_error("Can't set option when dateStyle or timeStyle is used");
            }
            f.apply_styles();
        } else if !((date || any) && has_date || (time || any) && has_time) {
            if date {
                (f.year, f.month, f.day) = (numeric(), numeric(), numeric());
            }
            if time {
                (f.hour, f.minute, f.second) = (numeric(), numeric(), numeric());
            }
        }
        Ok(f)
    }

    fn apply_styles(&mut self) {
        let some = |s: &str| Some(s.to_owned());
        match self.date_style.as_deref() {
            Some("full") => {
                (self.weekday, self.month) = (some("long"), some("long"));
                (self.year, self.day) = (some("numeric"), some("numeric"));
            }
            Some("long") => (self.month, self.year, self.day) = (some("long"), some("numeric"), some("numeric")),
            Some("medium") => (self.month, self.year, self.day) = (some("short"), some("numeric"), some("numeric")),
            Some(_) => (self.month, self.year, self.day) = (some("numeric"), some("2-digit"), some("numeric")),
            None => {}
        }
        if let Some(t) = self.time_style.clone() {
            (self.hour, self.minute) = (some("numeric"), some("2-digit"));
            if t != "short" {
                self.second = some("2-digit");
            }
            if t == "full" || t == "long" {
                self.tz_name = some(if t == "full" { "long" } else { "short" });
            }
        }
    }

    pub(crate) fn format(&self, vm: &Vm, t: f64) -> String {
        join_parts(&self.parts(vm, t))
    }

    fn parts(&self, vm: &Vm, t: f64) -> Vec<Part> {
        let zone = self.zone.as_ref().unwrap_or(&vm.timezone);
        let f = Fields::new(t + zone.offset(t));
        let mut out = self.date_parts(&f);
        let time = self.time_parts(&f);
        let gap = if time.is_empty() { ", " } else { " " };
        if !time.is_empty() {
            if !out.is_empty() {
                let wordy = self.date_style.as_deref().is_some_and(|s| s == "full" || s == "long");
                let sep = match LOCALES[self.locale].tag {
                    "en-US" | "en-GB" if wordy => " at ",
                    "ja-JP" | "zh-CN" | "ko-KR" | "sv-SE" | "fr-FR" => " ",
                    _ => ", ",
                };
                out.push(("literal", sep.into()));
            }
            out.extend(time);
        }
        if let Some(style) = &self.tz_name {
            if !out.is_empty() {
                out.push(("literal", gap.into()));
            }
            let tag = LOCALES[self.locale].tag;
            let text = match style.as_str() {
                "longOffset" => zone_offset(zone, t, "GMT", true),
                "shortOffset" => zone_offset(zone, t, "GMT", false),
                "long" | "longGeneric" => zone.long_name(t).unwrap_or_else(|| zone_offset(zone, t, "GMT", true)),
                _ => zone_name(zone, t, tag),
            };
            out.push(("timeZoneName", text));
        }
        out
    }

    fn date_parts(&self, f: &Fields) -> Vec<Part> {
        let l = &LOCALES[self.locale];
        let two = |n: i64| format!("{n:02}");
        let mut out: Vec<Part> = Vec::new();
        let worded = matches!(self.month.as_deref(), Some("long" | "short" | "narrow"));
        let year = self.year.as_ref().map(|y| {
            let n = if self.era && f.year <= 0 { 1 - f.year } else { f.year };
            if y == "2-digit" { two(n.rem_euclid(100)) } else { n.to_string() }
        });
        let weekday = self.weekday.as_ref().map(|w| {
            let i = f.weekday as usize;
            match w.as_str() {
                "long" => nth(l.weekdays, i).to_owned(),
                "short" => nth(l.weekdays_short, i).to_owned(),
                _ => nth(l.weekdays, i).chars().take(1).collect(),
            }
        });
        let month_name = |m: &str| {
            let i = f.month as usize;
            match m {
                "long" => nth(l.months, i).to_owned(),
                "short" => nth(l.months_short, i).to_owned(),
                _ => nth(l.months, i).chars().take(1).collect(),
            }
        };
        // Walk the locale's pattern, dropping fields that were not asked for along
        // with the punctuation leading up to them.
        let numeric_only = !worded;
        let pattern = if numeric_only { l.numeric } else { l.worded };
        let doubled = |c: char| pattern.contains(&format!("{c}{c}"));
        let mut pending = String::new();
        let mut chars = pattern.chars().peekable();
        let mut fields: Vec<(String, &'static str, String)> = Vec::new();
        while let Some(c) = chars.next() {
            if chars.peek() == Some(&c) && matches!(c, 'm' | 'd') {
                chars.next();
            }
            let field: Option<Part> = match c {
                'y' => Some(("year", year.clone().unwrap_or_default())),
                'm' => Some((
                    "month",
                    match self.month.as_deref() {
                        None => String::new(),
                        Some(m) if !numeric_only => month_name(m),
                        Some("2-digit") => two(f.month + 1),
                        Some(_) if doubled('m') && self.day.is_some() => two(f.month + 1),
                        Some(_) => (f.month + 1).to_string(),
                    },
                )),
                'd' => Some((
                    "day",
                    match self.day.as_deref() {
                        None => String::new(),
                        Some("2-digit") => two(f.day),
                        Some(_) if numeric_only && doubled('d') && self.month.is_some() => two(f.day),
                        Some(_) => f.day.to_string(),
                    },
                )),
                'w' => Some(("weekday", weekday.clone().unwrap_or_default())),
                _ => None,
            };
            match field {
                None => pending.push(c),
                Some((ty, text)) => {
                    fields.push((std::mem::take(&mut pending), ty, text));
                }
            }
        }
        if numeric_only {
            if let Some(w) = weekday.filter(|_| self.day.is_some() || self.month.is_some() || self.year.is_some()) {
                out.push(("weekday", w));
                out.push(("literal", ", ".into()));
            } else if let Some(w) = &self.weekday {
                let i = f.weekday as usize;
                let t = match w.as_str() {
                    "long" => nth(l.weekdays, i).to_owned(),
                    "short" => nth(l.weekdays_short, i).to_owned(),
                    _ => nth(l.weekdays, i).chars().take(1).collect(),
                };
                out.push(("weekday", t));
                return out;
            }
        }
        let lone = fields.iter().filter(|x| !x.2.is_empty()).count() == 1;
        let start = out.len();
        let mut skipped: Option<String> = None;
        for (lead, ty, text) in fields {
            if text.is_empty() {
                // Keep the punctuation that followed the last field shown, except
                // that a day's comma goes away together with the day.
                if skipped.is_none() && out.len() > start {
                    skipped = Some(lead);
                }
                continue;
            }
            if out.len() > start {
                let lead = match skipped.take() {
                    Some(_) if l.tag.starts_with("en") && worded => " ".into(),
                    _ => lead,
                };
                if !lead.is_empty() {
                    out.push(("literal", lead));
                }
            }
            skipped = None;
            out.push((ty, text));
        }
        if !lone || matches!(l.tag, "ja-JP" | "zh-CN") {
            if !pending.is_empty() && out.last().is_some_and(|p| p.0 != "literal") {
                let last = out.last().map(|p| p.0);
                if pattern.ends_with(&pending) && (last == Some("year") || last == Some("day")) {
                    out.push(("literal", pending));
                }
            }
        }
        if self.era && !out.is_empty() {
            out.push(("literal", " ".into()));
            out.push(("era", if f.year <= 0 { "BC" } else { "AD" }.into()));
        }
        out
    }

    fn time_parts(&self, f: &Fields) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        let two = |n: i64| format!("{n:02}");
        if let Some(h) = &self.hour {
            let n = if self.hour12 { (f.hour + 11) % 12 + 1 } else { f.hour };
            let pad = h == "2-digit" || (!self.hour12 && LOCALES[self.locale].tag != "es-ES");
            out.push(("hour", if pad { two(n) } else { n.to_string() }));
        }
        if let Some(m) = &self.minute {
            if !out.is_empty() {
                out.push(("literal", ":".into()));
            }
            let pad = !out.is_empty() || (m == "2-digit" && self.second.is_some()) || self.second.is_some();
            out.push(("minute", if pad { two(f.minute) } else { f.minute.to_string() }));
        }
        if self.second.is_some() {
            if !out.is_empty() {
                out.push(("literal", ":".into()));
            }
            let pad = !out.is_empty();
            out.push(("second", if pad { two(f.second) } else { f.second.to_string() }));
        }
        if self.fraction > 0 {
            if !out.is_empty() {
                out.push(("literal", LOCALES[self.locale].decimal.to_string()));
            }
            out.push(("fractionalSecond", format!("{:03}", f.ms)[..self.fraction].to_owned()));
        }
        if self.hour.is_some() && self.hour12 {
            out.push(("literal", " ".into()));
            out.push(("dayPeriod", if f.hour < 12 { "AM" } else { "PM" }.into()));
        }
        out
    }
}

// ---- collation -------------------------------------------------------------

#[derive(Clone, Default)]
pub struct CollatorOptions {
    numeric: bool,
    /// 1 base letters, 2 adds accents, 3 adds case.
    strength: u8,
    /// `sensitivity: "case"`: letters and case but not accents.
    skip_accents: bool,
    upper_first: bool,
    ignore_punctuation: bool,
}

impl CollatorOptions {
    pub(crate) fn from_args(vm: &mut Vm, o: Value) -> JsResult<CollatorOptions> {
        let mut c = CollatorOptions { strength: 3, ..CollatorOptions::default() };
        if let Some(v) = opt(vm, o, "numeric")? {
            c.numeric = vm.truthy(v);
        }
        match opt_text(vm, o, "sensitivity", &["base", "accent", "case", "variant"])?.as_deref() {
            Some("base") => c.strength = 1,
            Some("accent") => c.strength = 2,
            Some("case") => c.skip_accents = true,
            _ => {}
        }
        c.upper_first = opt_text(vm, o, "caseFirst", &["upper", "lower", "false"])?.as_deref() == Some("upper");
        if let Some(v) = opt(vm, o, "ignorePunctuation")? {
            c.ignore_punctuation = vm.truthy(v);
        }
        Ok(c)
    }
}

/// Order of characters at the primary level: spaces, punctuation, symbols,
/// digits, then letters by script.
fn primary(cp: u32) -> (u8, u32) {
    if cp < 0x80 {
        let c = cp as u8;
        return match c {
            b'a'..=b'z' => (4, cp),
            b'0'..=b'9' => (3, cp),
            b'\t'..=b'\r' | b' ' => (0, cp),
            _ => {
                const ORDER: &[u8] = b"_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
                (1, ORDER.iter().position(|x| *x == c).unwrap_or(99) as u32)
            }
        };
    }
    use tb_unicode::Category as C;
    match tb_unicode::category(cp) {
        C::Zs | C::Zl | C::Zp | C::Cc => (0, cp),
        C::Pc | C::Pd | C::Ps | C::Pe | C::Pi | C::Pf | C::Po => (1, cp),
        C::Sm | C::Sc | C::Sk | C::So => (2, cp),
        C::Nd | C::Nl | C::No => (3, cp),
        _ => (4, cp),
    }
}

/// Compares strings the way people sort words: letters first, then accents,
/// then case.
pub(super) fn collate(vm: &mut Vm, a: StrId, b: StrId, o: &CollatorOptions) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    vm.heap.flatten(a);
    vm.heap.flatten(b);
    let (x, y) = (vm.heap[a].view(), vm.heap[b].view());
    let split = |v: StrView<'_>| -> Vec<u32> {
        if v.is_ascii() {
            return v.units().map(|u| u as u32).collect();
        }
        tb_unicode::normalize(v.code_points(), tb_unicode::NormalizationForm::Nfd)
    };
    let (x, y) = (split(x), split(y));
    let is_mark = |c: u32| c >= 0x300 && tb_unicode::combining_class(c) != 0;
    let skip = |c: u32| is_mark(c) || (o.ignore_punctuation && primary(c).0 <= 1);
    let (mut i, mut j) = (0, 0);
    let lower = |c: u32| if c < 0x80 { (c as u8).to_ascii_lowercase() as u32 } else { tb_unicode::simple_fold(c) };
    loop {
        while i < x.len() && skip(x[i]) {
            i += 1;
        }
        while j < y.len() && skip(y[j]) {
            j += 1;
        }
        match (x.get(i), y.get(j)) {
            (None, None) => break,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(&c), Some(&d)) => {
                let digit = |c: u32| (0x30..0x3a).contains(&c);
                if o.numeric && digit(c) && digit(d) {
                    let run = |v: &[u32], at: &mut usize| {
                        while *at < v.len() && v[*at] == 0x30 {
                            *at += 1;
                        }
                        let from = *at;
                        while *at < v.len() && digit(v[*at]) {
                            *at += 1;
                        }
                        v[from..*at].to_vec()
                    };
                    let (p, q) = (run(&x, &mut i), run(&y, &mut j));
                    match p.len().cmp(&q.len()).then(p.cmp(&q)) {
                        Ordering::Equal => continue,
                        o => return o,
                    }
                }
                let (p, q) = (primary(lower(c)), primary(lower(d)));
                if p != q {
                    return p.cmp(&q);
                }
                i += 1;
                j += 1;
            }
        }
    }
    if o.strength >= 2 && !o.skip_accents {
        let marks = |v: &[u32]| -> Vec<(usize, u32)> {
            let mut n = 0;
            let mut out = Vec::new();
            for &c in v {
                if is_mark(c) { out.push((n, c)) } else { n += 1 }
            }
            out
        };
        let (p, q) = (marks(&x), marks(&y));
        if p != q {
            // An accent makes a word sort later at the first difference.
            let at = p.iter().zip(&q).take_while(|(a, b)| a == b).count();
            return match (p.get(at), q.get(at)) {
                (None, _) => Ordering::Less,
                (_, None) => Ordering::Greater,
                (Some(a), Some(b)) => b.0.cmp(&a.0).then(a.1.cmp(&b.1)),
            };
        }
    }
    if o.strength >= 3 {
        for (&c, &d) in x.iter().filter(|c| !is_mark(**c)).zip(y.iter().filter(|c| !is_mark(**c))) {
            if c != d && lower(c) == lower(d) {
                let c_lower = lower(c) == c;
                let first = if o.upper_first { !c_lower } else { c_lower };
                return if first { Ordering::Less } else { Ordering::Greater };
            }
        }
    }
    Ordering::Equal
}

// ---- plural rules ----------------------------------------------------------

/// Plural category of an integer or decimal in the languages known here.
fn plural(lang: &str, n: f64, int: &str, frac: &str, ordinal: bool) -> &'static str {
    let i: u64 = int.parse().unwrap_or(u64::MAX);
    let whole = frac.is_empty();
    if ordinal {
        if lang == "en" {
            let (a, b) = (i % 10, i % 100);
            return match (a, b) {
                (1, x) if x != 11 => "one",
                (2, x) if x != 12 => "two",
                (3, x) if x != 13 => "few",
                _ => "other",
            };
        }
        return "other";
    }
    match lang {
        "ja" | "zh" | "ko" => "other",
        "fr" | "pt" => {
            if i < 2 {
                "one"
            } else {
                "other"
            }
        }
        "es" => {
            if n == 1.0 {
                "one"
            } else {
                "other"
            }
        }
        "ru" => match (i % 10, i % 100) {
            _ if !whole => "other",
            (1, x) if x != 11 => "one",
            (2..=4, x) if !(12..=14).contains(&x) => "few",
            _ => "many",
        },
        "pl" => match (i % 10, i % 100) {
            _ if !whole => "other",
            _ if i == 1 => "one",
            (2..=4, x) if !(12..=14).contains(&x) => "few",
            _ => "many",
        },
        _ => {
            if i == 1 && whole {
                "one"
            } else {
                "other"
            }
        }
    }
}

// ---- objects ---------------------------------------------------------------

/// What an `Intl` object does; held by the object itself.
pub enum Service {
    Number(NumberFormat),
    Date(DateFormat),
    Collator(CollatorOptions, String),
    Plural(NumberFormat, bool),
    Relative { tag: String, auto: bool, style: String },
    List { tag: String, kind: String, style: String },
    Segmenter { tag: String, granularity: String },
}

fn install(vm: &mut Vm, intl: ObjId, name: &str, make: NativeFn, methods: &[(&str, u8, NativeFn)]) -> ObjId {
    let p = vm.new_object();
    let c = vm.native_fn(name, 0, make, true);
    vm.heap.define(c, names::PROTOTYPE.into(), Value::object(p), 0);
    vm.heap.define(p, names::CONSTRUCTOR.into(), Value::object(c), attr::HIDDEN);
    vm.methods(p, methods);
    vm.tag(p, &format!("Intl.{name}"));
    vm.methods(
        c,
        &[("supportedLocalesOf", 1, |vm, a| {
            let v = a.get(vm, 0);
            let list = if v.is_string() { vec![v] } else { vm.list_from_array_like(v)? };
            let mut out = Vec::new();
            for l in list {
                let t = vm.to_text(l)?;
                if find_locale(&t).is_some() {
                    out.push(vm.str(&t));
                }
            }
            Ok(vm.new_array(out))
        })],
    );
    let key = vm.heap.key(name);
    vm.heap.define(intl, key, Value::object(c), attr::HIDDEN);
    p
}

/// Creates the object for a constructor call.
fn new_service(vm: &mut Vm, a: Args, s: Service) -> JsResult<Value> {
    let c = if a.is_construct() { a.new_target() } else { a.callee(vm) };
    let object = vm.realm.object_proto;
    let p = vm.proto_from(c, object)?;
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Intl(std::rc::Rc::new(s)))))
}

fn service(vm: &mut Vm, a: Args) -> JsResult<std::rc::Rc<Service>> {
    match a.this(vm).as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Intl(s)) => Ok(s.clone()),
        _ => vm.type_error("Method called on incompatible receiver"),
    }
}

/// A `format`-like getter: returns a function bound to the object.
fn bound(vm: &mut Vm, a: Args, len: u8, f: NativeFn) -> JsResult<Value> {
    service(vm, a)?;
    let me = a.this(vm);
    Ok(vm.native_closure("", len, f, vec![me]))
}
fn bound_service(vm: &mut Vm, a: Args) -> Option<std::rc::Rc<Service>> {
    match vm.captured(a, 0).as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Intl(s)) => Some(s.clone()),
        _ => None,
    }
}

fn date_arg(vm: &mut Vm, v: Value) -> JsResult<f64> {
    let t = if v.is_undefined() {
        vm.host.now().floor()
    } else {
        match v.as_object().map(|o| &vm.heap[o].kind) {
            Some(Kind::Date(t)) => *t,
            _ => vm.to_num(v)?,
        }
    };
    if !t.is_finite() || t.abs() > 8.64e15 {
        return vm.range_error("Invalid time value");
    }
    Ok(t)
}

fn options_object(vm: &mut Vm, list: &[(&str, Option<Value>)]) -> Value {
    let o = vm.new_object();
    for (k, v) in list {
        if let Some(v) = v {
            vm.heap.put(o, k, *v);
        }
    }
    Value::object(o)
}

/// The difference of a zone to UTC in words.
fn zone_offset(zone: &TimeZone, t: f64, base: &str, long: bool) -> String {
    let seconds = (zone.offset(t) / 1000.0) as i64;
    let (h, m, s) = (seconds.abs() / 3600, seconds.abs() / 60 % 60, seconds.abs() % 60);
    if seconds == 0 {
        return base.to_owned();
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let mut out = if long { format!("{base}{sign}{h:02}:{m:02}") } else { format!("{base}{sign}{h}") };
    if !long && m + s != 0 {
        out += &format!(":{m:02}");
    }
    if s != 0 {
        out += &format!(":{s:02}");
    }
    out
}

/// The short name of a zone. Each language only uses those that are familiar where it is spoken.
fn zone_name(zone: &TimeZone, t: f64, tag: &str) -> String {
    let name = zone.name();
    let short = zone.abbreviation(t).unwrap_or("");
    if name == "UTC" {
        return "UTC".into();
    }
    let in_america = name.starts_with("America/") || name.starts_with("US/") || name == "Pacific/Honolulu";
    let is_european = matches!(short, "CET" | "CEST" | "WET" | "WEST" | "EET" | "EEST");
    let known = match tag {
        "en-US" | "nl-NL" if in_america => {
            matches!(
                &short[..short.len().max(1) - 1],
                "ES" | "ED" | "CS" | "CD" | "MS" | "MD" | "PS" | "PD" | "AS" | "AD"
            ) || matches!(short, "AKST" | "AKDT" | "HST")
        }
        "en-GB" => is_european || name == "Europe/London" && short == "BST",
        "es-ES" | "it-IT" | "nl-NL" | "sv-SE" | "pl-PL" => is_european,
        "de-DE" if is_european => {
            return short.replace("CE", "ME").replace("EE", "OE").replace("ST", "SZ").replace('T', "Z");
        }
        "ja-JP" => short == "JST",
        _ => false,
    };
    if known {
        return short.to_owned();
    }
    let base = if tag == "fr-FR" { "UTC" } else { "GMT" };
    if zone.offset(t) != 0.0 {
        let offset = zone_offset(zone, t, base, false);
        return if matches!(tag, "fr-FR" | "sv-SE") { offset.replace('-', "−") } else { offset };
    }
    let is_plain = short == "GMT" && matches!(tag, "en-US" | "en-GB" | "es-ES" | "nl-NL" | "sv-SE");
    if is_plain { "GMT".into() } else { format!("{base}+0") }
}

/// Codes of currencies that are in use.
const CURRENCIES: &str = "AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BRL BSD BTN BWP BYN BZD CAD CDF \
     CHF CLP CNY COP CRC CUC CUP CVE CZK DJF DKK DOP DZD EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD \
     HKD HNL HRK HTG HUF IDR ILS INR IQD IRR ISK JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD \
     LSL LYD MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP \
     PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SLL SOS SRD SSP STN SVC SYP SZL THB TJS TMT \
     TND TOP TRY TTD TWD TZS UAH UGX USD UYU UZS VES VND VUV WST XAF XCD XCG XDR XOF XPF XSU YER ZAR ZMW ZWG ZWL";

const UNITS: &str = "acre bit byte celsius centimeter day degree fahrenheit fluid-ounce foot gallon gigabit gigabyte gram hectare \
     hour inch kilobit kilobyte kilogram kilometer liter megabit megabyte meter microsecond mile \
     mile-scandinavian milliliter millimeter millisecond minute month nanosecond ounce percent petabyte pound \
     second stone terabit terabyte week yard year";

/// Names that can be used in options.
fn supported_values(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let v = a.get(vm, 0);
    let what = vm.to_text(v)?;
    let mut list: Vec<&str> = match &*what {
        "timeZone" => zones::all().collect(),
        "calendar" => vec!["gregory", "iso8601"],
        "collation" => vec!["emoji", "eor"],
        "numberingSystem" => vec!["latn"],
        "currency" => CURRENCIES.split(' ').collect(),
        "unit" => UNITS.split(' ').collect(),
        _ => return vm.range_error(format!("Invalid key : {what}")),
    };
    list.sort_unstable();
    let list = list.into_iter().map(|s| vm.str(s)).collect();
    Ok(vm.new_array(list))
}

pub(super) fn init(vm: &mut Vm) {
    let intl = vm.new_object();
    vm.tag(intl, "Intl");
    vm.set_global("Intl", Value::object(intl));
    vm.methods(intl, &[("supportedValuesOf", 1, supported_values)]);
    vm.methods(
        intl,
        &[("getCanonicalLocales", 1, |vm, a| {
            let v = a.get(vm, 0);
            let list = if v.is_string() {
                vec![v]
            } else if v.is_undefined() {
                Vec::new()
            } else {
                vm.list_from_array_like(v)?
            };
            let mut out = Vec::new();
            for l in list {
                let t = vm.to_text(l)?;
                if !valid_tag(&t) {
                    return vm.range_error(format!("Incorrect locale information provided: {t}"));
                }
                let mut parts = t.split('-').map(str::to_owned).collect::<Vec<_>>();
                parts[0].make_ascii_lowercase();
                for p in &mut parts[1..] {
                    if p.len() == 2 {
                        p.make_ascii_uppercase();
                    }
                }
                out.push(vm.str(&parts.join("-")));
            }
            Ok(vm.new_array(out))
        })],
    );

    // NumberFormat
    let p = install(
        vm,
        intl,
        "NumberFormat",
        |vm, a| {
            let f = NumberFormat::new(vm, a.get(vm, 0), a.get(vm, 1))?;
            new_service(vm, a, Service::Number(f))
        },
        &[
            ("formatToParts", 1, |vm, a| {
                let s = service(vm, a)?;
                let v = a.get(vm, 0);
                let Service::Number(f) = &*s else { return Ok(Value::UNDEFINED) };
                let p = number_parts(vm, f, v)?;
                Ok(parts_array(vm, p))
            }),
            ("formatRange", 2, |vm, a| {
                let s = service(vm, a)?;
                let (x, y) = (a.get(vm, 0), a.get(vm, 1));
                let Service::Number(f) = &*s else { return Ok(Value::UNDEFINED) };
                let x = join_parts(&number_parts(vm, f, x)?);
                let y = join_parts(&number_parts(vm, f, y)?);
                Ok(vm.str(&if x == y { format!("~{x}") } else { format!("{x} – {y}") }))
            }),
            ("resolvedOptions", 0, |vm, a| {
                let s = service(vm, a)?;
                let Service::Number(f) = &*s else { return Ok(Value::UNDEFINED) };
                let style = match &f.style {
                    Style::Decimal => "decimal",
                    Style::Percent => "percent",
                    Style::Currency { .. } => "currency",
                    Style::Unit { .. } => "unit",
                };
                let list = [
                    ("locale", Some(vm.str(&f.tag))),
                    ("numberingSystem", Some(vm.str("latn"))),
                    ("style", Some(vm.str(style))),
                    (
                        "currency",
                        match &f.style {
                            Style::Currency { code, .. } => Some(vm.str(code)),
                            _ => None,
                        },
                    ),
                    ("minimumIntegerDigits", Some(Value::index(f.min_int))),
                    ("minimumFractionDigits", Some(Value::index(f.fraction.0))),
                    ("maximumFractionDigits", Some(Value::index(f.fraction.1))),
                    ("minimumSignificantDigits", f.significant.map(|s| Value::index(s.0))),
                    ("maximumSignificantDigits", f.significant.map(|s| Value::index(s.1))),
                    ("useGrouping", Some(vm.str(&f.grouping))),
                    ("signDisplay", Some(vm.str(&f.sign))),
                    ("roundingMode", Some(vm.str(&f.rounding))),
                ];
                Ok(options_object(vm, &list))
            }),
        ],
    );
    let getter: NativeFn = |vm, a| {
        bound(vm, a, 1, |vm, a| {
            let v = a.get(vm, 0);
            let Some(s) = bound_service(vm, a) else { return Ok(Value::UNDEFINED) };
            let Service::Number(f) = &*s else { return Ok(Value::UNDEFINED) };
            let p = number_parts(vm, f, v)?;
            Ok(vm.str(&join_parts(&p)))
        })
    };
    vm.accessor(p, "format", getter, None, attr::C);

    // DateTimeFormat
    let p = install(
        vm,
        intl,
        "DateTimeFormat",
        |vm, a| {
            let f = DateFormat::new(vm, a.get(vm, 0), a.get(vm, 1), true, false, true)?;
            new_service(vm, a, Service::Date(f))
        },
        &[
            ("formatToParts", 1, |vm, a| {
                let s = service(vm, a)?;
                let v = a.get(vm, 0);
                let t = date_arg(vm, v)?;
                let Service::Date(f) = &*s else { return Ok(Value::UNDEFINED) };
                let p = f.parts(vm, t);
                Ok(parts_array(vm, p))
            }),
            ("formatRange", 2, |vm, a| {
                let s = service(vm, a)?;
                let (x, y) = (a.get(vm, 0), a.get(vm, 1));
                let (x, y) = (date_arg(vm, x)?, date_arg(vm, y)?);
                let Service::Date(f) = &*s else { return Ok(Value::UNDEFINED) };
                let (x, y) = (f.format(vm, x), f.format(vm, y));
                Ok(vm.str(&if x == y { x } else { format!("{x} – {y}") }))
            }),
            ("resolvedOptions", 0, |vm, a| {
                let s = service(vm, a)?;
                let Service::Date(f) = &*s else { return Ok(Value::UNDEFINED) };
                let mut text = |t: &Option<String>| t.as_ref().map(|t| vm.str(t));
                let (weekday, year, month, day) = (text(&f.weekday), text(&f.year), text(&f.month), text(&f.day));
                let (hour, minute, second) = (text(&f.hour), text(&f.minute), text(&f.second));
                let list = [
                    ("locale", Some(vm.str(&f.tag))),
                    ("calendar", Some(vm.str("gregory"))),
                    ("numberingSystem", Some(vm.str("latn"))),
                    ("timeZone", Some(vm.str(&f.zone_name))),
                    ("hour12", hour.map(|_| Value::bool(f.hour12))),
                    ("weekday", weekday),
                    ("year", year),
                    ("month", month),
                    ("day", day),
                    ("hour", hour),
                    ("minute", minute),
                    ("second", second),
                ];
                Ok(options_object(vm, &list))
            }),
        ],
    );
    let getter: NativeFn = |vm, a| {
        bound(vm, a, 1, |vm, a| {
            let v = a.get(vm, 0);
            let t = date_arg(vm, v)?;
            let Some(s) = bound_service(vm, a) else { return Ok(Value::UNDEFINED) };
            let Service::Date(f) = &*s else { return Ok(Value::UNDEFINED) };
            let text = f.format(vm, t);
            Ok(vm.str(&text))
        })
    };
    vm.accessor(p, "format", getter, None, attr::C);

    // Collator
    let p = install(
        vm,
        intl,
        "Collator",
        |vm, a| {
            let (tag, _) = resolve_locale(vm, a.get(vm, 0))?;
            let o = CollatorOptions::from_args(vm, a.get(vm, 1))?;
            new_service(vm, a, Service::Collator(o, tag))
        },
        &[("resolvedOptions", 0, |vm, a| {
            let s = service(vm, a)?;
            let Service::Collator(o, tag) = &*s else { return Ok(Value::UNDEFINED) };
            let sensitivity = match (o.strength, o.skip_accents) {
                (_, true) => "case",
                (1, _) => "base",
                (2, _) => "accent",
                _ => "variant",
            };
            let list = [
                ("locale", Some(vm.str(tag))),
                ("usage", Some(vm.str("sort"))),
                ("sensitivity", Some(vm.str(sensitivity))),
                ("ignorePunctuation", Some(Value::bool(o.ignore_punctuation))),
                ("numeric", Some(Value::bool(o.numeric))),
            ];
            Ok(options_object(vm, &list))
        })],
    );
    let getter: NativeFn = |vm, a| {
        bound(vm, a, 2, |vm, a| {
            let (x, y) = (a.get(vm, 0), a.get(vm, 1));
            let (x, y) = (vm.to_str(x)?, vm.to_str(y)?);
            let Some(s) = bound_service(vm, a) else { return Ok(Value::UNDEFINED) };
            let Service::Collator(o, _) = &*s else { return Ok(Value::UNDEFINED) };
            Ok(Value::int(collate(vm, x, y, o) as i32))
        })
    };
    vm.accessor(p, "compare", getter, None, attr::C);

    install(
        vm,
        intl,
        "PluralRules",
        |vm, a| {
            let ordinal = opt_text(vm, a.get(vm, 1), "type", &["cardinal", "ordinal"])?;
            let f = NumberFormat::new(vm, a.get(vm, 0), a.get(vm, 1))?;
            new_service(vm, a, Service::Plural(f, ordinal.as_deref() == Some("ordinal")))
        },
        &[
            ("select", 1, |vm, a| {
                let s = service(vm, a)?;
                let v = a.get(vm, 0);
                let n = vm.to_num(v)?;
                let Service::Plural(f, ordinal) = &*s else { return Ok(Value::UNDEFINED) };
                if !n.is_finite() {
                    return Ok(vm.str("other"));
                }
                let mut d = Decimal::new(n.abs());
                f.round(&mut d, n < 0.0);
                let (int, frac) = f.digits(&d);
                let lang = LOCALES[f.locale].tag.split('-').next().unwrap_or("en");
                Ok(vm.str(plural(lang, n.abs(), &int, &frac, *ordinal)))
            }),
            ("resolvedOptions", 0, plain_options),
        ],
    );

    install(
        vm,
        intl,
        "RelativeTimeFormat",
        |vm, a| {
            let (tag, _) = resolve_locale(vm, a.get(vm, 0))?;
            let auto = opt_text(vm, a.get(vm, 1), "numeric", &["always", "auto"])?.as_deref() == Some("auto");
            let style = opt_text(vm, a.get(vm, 1), "style", &["long", "short", "narrow"])?;
            new_service(vm, a, Service::Relative { tag, auto, style: style.unwrap_or("long".into()) })
        },
        &[("format", 2, relative_format), ("resolvedOptions", 0, plain_options)],
    );

    install(
        vm,
        intl,
        "ListFormat",
        |vm, a| {
            let (tag, _) = resolve_locale(vm, a.get(vm, 0))?;
            let kind = opt_text(vm, a.get(vm, 1), "type", &["conjunction", "disjunction", "unit"])?;
            let style = opt_text(vm, a.get(vm, 1), "style", &["long", "short", "narrow"])?;
            let kind = kind.unwrap_or("conjunction".into());
            new_service(vm, a, Service::List { tag, kind, style: style.unwrap_or("long".into()) })
        },
        &[("format", 1, list_format), ("resolvedOptions", 0, plain_options)],
    );

    install(
        vm,
        intl,
        "Segmenter",
        |vm, a| {
            let (tag, _) = resolve_locale(vm, a.get(vm, 0))?;
            let g = opt_text(vm, a.get(vm, 1), "granularity", &["grapheme", "word", "sentence"])?;
            new_service(vm, a, Service::Segmenter { tag, granularity: g.unwrap_or("grapheme".into()) })
        },
        &[("segment", 1, segment), ("resolvedOptions", 0, plain_options)],
    );
}

fn plain_options(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let s = service(vm, a)?;
    let list: Vec<(&str, &str)> = match &*s {
        Service::Plural(f, ordinal) => {
            vec![("locale", &f.tag), ("type", if *ordinal { "ordinal" } else { "cardinal" })]
        }
        Service::Relative { tag, auto, style } => {
            vec![("locale", tag), ("style", style), ("numeric", if *auto { "auto" } else { "always" })]
        }
        Service::List { tag, kind, style } => vec![("locale", tag), ("type", kind), ("style", style)],
        Service::Segmenter { tag, granularity } => vec![("locale", tag), ("granularity", granularity)],
        _ => Vec::new(),
    };
    let o = vm.new_object();
    for (k, v) in list {
        let v = vm.str(v);
        vm.heap.put(o, k, v);
    }
    Ok(Value::object(o))
}

fn relative_format(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let s = service(vm, a)?;
    let (n, unit) = (a.get(vm, 0), a.get(vm, 1));
    let n = vm.to_num(n)?;
    let unit = vm.to_text(unit)?;
    let unit = unit.strip_suffix('s').unwrap_or(&unit);
    let Service::Relative { auto, style, .. } = &*s else { return Ok(Value::UNDEFINED) };
    if !["second", "minute", "hour", "day", "week", "month", "quarter", "year"].contains(&unit) {
        return vm.range_error(format!("Invalid unit argument for format() '{unit}'"));
    }
    if !n.is_finite() {
        return vm.range_error("Invalid time value");
    }
    let past = n < 0.0 || (n == 0.0 && n.is_sign_negative());
    if *auto {
        let word = match (unit, n as i64, n.fract() == 0.0) {
            ("day", 0, true) => Some("today".to_owned()),
            ("day", 1, true) => Some("tomorrow".into()),
            ("day", -1, true) => Some("yesterday".into()),
            ("second", 0, true) => Some("now".into()),
            (u, 0, true) => Some(format!("this {u}")),
            (u @ ("week" | "month" | "quarter" | "year"), 1, true) => Some(format!("next {u}")),
            (u @ ("week" | "month" | "quarter" | "year"), -1, true) => Some(format!("last {u}")),
            _ => None,
        };
        if let Some(w) = word {
            return Ok(vm.str(&w));
        }
    }
    let f = NumberFormat::new(vm, Value::UNDEFINED, Value::UNDEFINED)?;
    let number = f.format(n.abs());
    let one = number == "1";
    if style == "narrow" {
        let short = match unit {
            "minute" => "min",
            "month" => "mo",
            u => &u[..1],
        };
        return Ok(vm.str(&if past { format!("{number}{short} ago") } else { format!("in {number}{short}") }));
    }
    let name = if style == "long" {
        format!("{unit}{}", if one { "" } else { "s" })
    } else {
        let short = match unit {
            "second" => "sec.",
            "minute" => "min.",
            "hour" => "hr.",
            "day" => {
                if one {
                    "day"
                } else {
                    "days"
                }
            }
            "week" => "wk.",
            "month" => "mo.",
            "quarter" => {
                if one {
                    "qtr."
                } else {
                    "qtrs."
                }
            }
            _ => "yr.",
        };
        short.to_owned()
    };
    Ok(vm.str(&if past { format!("{number} {name} ago") } else { format!("in {number} {name}") }))
}

fn list_format(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let s = service(vm, a)?;
    let v = a.get(vm, 0);
    let mut items = Vec::new();
    for v in vm.iterate_to_vec(v)? {
        if !v.is_string() {
            return vm.type_error("Iterable yielded a non-string value");
        }
        items.push(vm.to_text(v)?);
    }
    let Service::List { kind, style, .. } = &*s else { return Ok(Value::UNDEFINED) };
    let word = match (kind.as_str(), style.as_str()) {
        ("disjunction", _) => "or",
        ("unit", _) => "",
        (_, "long") => "and",
        (_, "short") => "&",
        _ => "",
    };
    let narrow = kind == "unit" && style == "narrow";
    let text = match items.as_slice() {
        [] => String::new(),
        [x] => x.clone(),
        _ if narrow => items.join(" "),
        _ if word.is_empty() => items.join(", "),
        [x, y] => format!("{x} {word} {y}"),
        [head @ .., last] => format!("{}, {word} {last}", head.join(", ")),
    };
    Ok(vm.str(&text))
}

fn segment(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let s = service(vm, a)?;
    let v = a.get(vm, 0);
    let text = vm.to_str(v)?;
    let Service::Segmenter { granularity, .. } = &*s else { return Ok(Value::UNDEFINED) };
    let rust = vm.heap.str_to_rust(text);
    // Boundaries in UTF-8 bytes, then converted to UTF-16 offsets.
    let mut cuts = vec![0];
    match granularity.as_str() {
        "grapheme" => cuts.extend(tb_unicode::grapheme_boundaries(&rust)),
        "word" => {
            let mut at = 0;
            while at < rust.len() {
                let (_, end) = tb_unicode::word_at(&rust, at);
                let next = rust[at..].chars().next().map_or(1, char::len_utf8);
                at = end.max(at + next);
                cuts.push(at);
            }
        }
        _ => {
            let mut last = ' ';
            for (i, c) in rust.char_indices() {
                if last.is_whitespace() && !c.is_whitespace() && i > 0 {
                    let before = rust[..i].trim_end();
                    if before.ends_with(['.', '!', '?', '…']) {
                        cuts.push(i);
                    }
                }
                last = c;
            }
        }
    }
    cuts.push(rust.len());
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    let mut at = 0;
    for w in cuts.windows(2) {
        let piece = &rust[w[0]..w[1]];
        let n = piece.encode_utf16().count();
        let o = vm.new_object();
        let seg = Value::string(vm.heap.substr(text, at, at + n));
        vm.heap.put(o, "segment", seg);
        vm.heap.put(o, "index", Value::index(at));
        vm.heap.put(o, "input", Value::string(text));
        if granularity == "word" {
            let like = piece.chars().any(char::is_alphanumeric);
            vm.heap.put(o, "isWordLike", Value::bool(like));
        }
        out.push(Value::object(o));
        at += n;
    }
    let list = vm.new_array(out);
    // `Segments` objects are iterable and offer `containing()`.
    if let Some(o) = list.as_object() {
        let f = vm.native("containing", 1, |vm, a| {
            let (me, i) = (a.this(vm), a.get(vm, 0));
            let i = vm.to_integer(i)?;
            for s in vm.list_from_array_like(me)? {
                let from = vm.get_str(s, "index")?.as_num();
                let text = vm.get_str(s, "segment")?;
                let len = text.as_string().map_or(0, |t| vm.heap[t].len()) as f64;
                if i >= from && i < from + len {
                    return Ok(s);
                }
            }
            Ok(Value::UNDEFINED)
        });
        let key = vm.heap.key("containing");
        vm.heap.define(o, key, Value::object(f), attr::HIDDEN);
    }
    Ok(list)
}
