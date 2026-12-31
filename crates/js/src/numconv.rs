//! Conversions between numbers and text, with ECMAScript formatting rules.

use crate::string::{StrView, is_space};

/// Shortest round-trip digits and the decimal exponent `n` such that the value
/// is `0.d1d2… × 10ⁿ`. `d` must be finite and positive.
fn shortest_digits(d: f64) -> (Vec<u8>, i32) {
    let s = format!("{d:e}");
    split_exponential(&s)
}

/// Splits Rust's `d.ddde±x` output into digits and exponent.
fn split_exponential(s: &str) -> (Vec<u8>, i32) {
    let (mantissa, exp) = s.split_once('e').unwrap_or((s, "0"));
    let digits = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    (digits, exp.parse::<i32>().unwrap_or(0) + 1)
}

/// The text of a number, without memory of its own.
pub struct NumberText {
    bytes: [u8; 40],
    len: usize,
}

impl NumberText {
    pub fn new(d: f64) -> NumberText {
        let mut out = NumberText { bytes: [0; 40], len: 0 };
        if d.is_nan() {
            out.push(b"NaN");
            return out;
        }
        if d < 0.0 {
            out.push(b"-");
        }
        let d = d.abs();
        if d == d.trunc() && d < 1e15 {
            out.push_int(d as u64);
        } else if d.is_infinite() {
            out.push(b"Infinity");
        } else if !out.push_simple(d) {
            out.push_any(d);
        }
        out
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn push(&mut self, b: &[u8]) {
        // The longest ones have 25 characters.
        if let Some(to) = self.bytes.get_mut(self.len..self.len + b.len()) {
            to.copy_from_slice(b);
            self.len += b.len();
        }
    }

    fn push_int(&mut self, mut n: u64) {
        let mut digits = [0; 20];
        let mut at = digits.len();
        while n > 0 || at == digits.len() {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        self.push(&digits[at..]);
    }

    /// Numbers with few digits after the point, which are very common, without looking for the
    /// shortest text: there cannot be a shorter one if none has fewer digits after the point.
    fn push_simple(&mut self, d: f64) -> bool {
        if !(1e-3..1e9).contains(&d) {
            return false;
        }
        for (digits, scale) in [(1, 10u32), (2, 100), (3, 1000), (4, 10_000)] {
            let n = (d * f64::from(scale)).round();
            if n / f64::from(scale) == d {
                let n = n as u64;
                self.push_int(n / u64::from(scale));
                self.push(b".");
                let mut rest = [b'0'; 4];
                let mut r = n % u64::from(scale);
                for b in rest[..digits].iter_mut().rev() {
                    *b += (r % 10) as u8;
                    r /= 10;
                }
                self.push(&rest[..digits]);
                return true;
            }
        }
        false
    }

    fn push_any(&mut self, d: f64) {
        use std::fmt::Write;
        let mut text = NumberText { bytes: [0; 40], len: 0 };
        // Writing to it cannot fail. This gives `d.ddde±x`.
        let _ = write!(text, "{d:e}");
        let text = text.as_bytes();
        let e = text.iter().position(|b| *b == b'e').unwrap_or(text.len());
        let exp = std::str::from_utf8(text.get(e + 1..).unwrap_or(b"")).unwrap_or("").parse::<i32>().unwrap_or(0);
        // The digits without the point.
        let mut digits = [0; 20];
        let mut k = 0;
        for b in text[..e].iter().filter(|b| b.is_ascii_digit()).take(20) {
            digits[k] = *b;
            k += 1;
        }
        let n = exp + 1;
        // So many binary, and with that decimal, digits after the point are needed for the exact
        // value, the last of them being 5. With one less there are two that are equally close.
        let exponent = ((d.to_bits() >> 52) as i32 - 1075).max(-1074);
        let mantissa = d.to_bits() & ((1 << 52) - 1) | 1 << 52;
        let places = -(exponent + mantissa.trailing_zeros() as i32);
        if k > 0 && digits[k - 1] % 2 == 1 && k as i32 - n == places - 1 {
            let mut exact = NumberText { bytes: [0; 40], len: 0 };
            let _ = write!(exact, "{d:.k$e}");
            // The point is behind the first digit.
            let last = exact.as_bytes()[if k > 1 { k } else { 0 }];
            digits[k - 1] = last + last % 2;
        }
        let digits = &digits[..k];
        let zeros = |n: i32| &b"000000000000000000000"[..n.clamp(0, 21) as usize];
        if k as i32 <= n && n <= 21 {
            self.push(digits);
            self.push(zeros(n - k as i32));
        } else if 0 < n && n <= 21 {
            self.push(&digits[..n as usize]);
            self.push(b".");
            self.push(&digits[n as usize..]);
        } else if -6 < n && n <= 0 {
            self.push(b"0.");
            self.push(zeros(-n));
            self.push(digits);
        } else {
            self.push(&digits[..1]);
            if k > 1 {
                self.push(b".");
                self.push(&digits[1..]);
            }
            self.push(if exp < 0 { b"e-" } else { b"e+" });
            self.push_int(exp.unsigned_abs().into());
        }
    }
}

impl std::fmt::Write for NumberText {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push(s.as_bytes());
        Ok(())
    }
}

pub fn number_to_string(d: f64) -> String {
    NumberText::new(d).as_bytes().iter().map(|b| *b as char).collect()
}

fn push_exponential(out: &mut String, digits: &str, e: i32) {
    out.push_str(&digits[..1]);
    if digits.len() > 1 {
        out.push('.');
        out.push_str(&digits[1..]);
    }
    out.push('e');
    out.push(if e < 0 { '-' } else { '+' });
    out.push_str(&e.abs().to_string());
}

/// Decimal digits of `|d|` rounded half away from zero at `places` fractional
/// digits. Rust rounds exact ties to even, so those are nudged.
fn round_half_up(d: f64, places: usize) -> String {
    let d = d.abs();
    let longer = format!("{:.*}", places + 1, d);
    if longer.ends_with('5') {
        // Only an exactly representable tie needs correcting: the printed value
        // then has no further non-zero digits.
        let exact = format!("{:.*}", places + 60, d);
        let tie = exact[longer.len()..].bytes().all(|b| b == b'0');
        if tie {
            return increment_decimal(&longer[..longer.len() - 1]);
        }
    }
    format!("{d:.places$}")
}

/// Adds one unit in the last place to a decimal string.
fn increment_decimal(s: &str) -> String {
    let mut b = s.trim_end_matches('.').as_bytes().to_vec();
    for i in (0..b.len()).rev() {
        match b[i] {
            b'.' => {}
            b'9' => b[i] = b'0',
            _ => {
                b[i] += 1;
                return String::from_utf8(b).unwrap_or_default();
            }
        }
    }
    b.insert(0, b'1');
    String::from_utf8(b).unwrap_or_default()
}

pub fn to_fixed(d: f64, places: usize) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.abs() >= 1e21 {
        return number_to_string(d);
    }
    let s = round_half_up(d, places);
    // A negative value that rounds to zero keeps its sign; negative zero has none.
    if d < 0.0 { format!("-{s}") } else { s }
}

/// `places`: fractional digits, or `None` for as many as necessary.
pub fn to_exponential(d: f64, places: Option<usize>) -> String {
    if !d.is_finite() {
        return number_to_string(d);
    }
    let mut out = String::new();
    if d < 0.0 {
        out.push('-');
    }
    let (digits, n) = match places {
        None if d == 0.0 => (vec![b'0'], 1),
        None => shortest_digits(d.abs()),
        Some(p) => significant(d.abs(), p + 1),
    };
    push_exponential(&mut out, std::str::from_utf8(&digits).unwrap_or("0"), n - 1);
    out
}

/// Exactly `p` significant digits, rounding ties up.
fn significant(d: f64, p: usize) -> (Vec<u8>, i32) {
    if d == 0.0 {
        return (vec![b'0'; p], 1);
    }
    let (mut digits, mut n) = split_exponential(&format!("{:.*e}", p - 1, d));
    let (longer, _) = split_exponential(&format!("{:.*e}", p + 60, d));
    if longer.get(p) == Some(&b'5') && longer[p + 1..].iter().all(|&c| c == b'0') {
        let up = increment_decimal(std::str::from_utf8(&longer[..p]).unwrap_or("0"));
        digits = up.into_bytes();
        if digits.len() > p {
            digits.pop();
            n = split_exponential(&format!("{d:e}")).1 + 1;
        }
    }
    (digits, n)
}

pub fn to_precision(d: f64, p: usize) -> String {
    if !d.is_finite() {
        return number_to_string(d);
    }
    let mut out = String::new();
    if d < 0.0 {
        out.push('-');
    }
    let (digits, n) = significant(d.abs(), p);
    let digits = std::str::from_utf8(&digits).unwrap_or("0");
    let e = n - 1;
    if e < -6 || e >= p as i32 {
        push_exponential(&mut out, digits, e);
    } else if e == p as i32 - 1 {
        out.push_str(digits);
    } else if e >= 0 {
        out.push_str(&digits[..e as usize + 1]);
        out.push('.');
        out.push_str(&digits[e as usize + 1..]);
    } else {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-e - 1) as usize));
        out.push_str(digits);
    }
    out
}

/// `Number.prototype.toString` for radices other than ten.
pub fn to_radix(d: f64, radix: u32) -> String {
    if !d.is_finite() || radix == 10 {
        return number_to_string(d);
    }
    let r = radix as f64;
    let v = d.abs();
    let mut int = v.floor();
    let mut frac = v - int;
    let digit = |n: u32| std::char::from_digit(n, radix).unwrap_or('0');
    // Emit fraction digits only while they are significant.
    let mut delta = (0.5 * (next_up(v) - v)).max(next_up(0.0));
    let mut fraction = String::new();
    if frac >= delta {
        loop {
            frac *= r;
            delta *= r;
            let n = frac as u32;
            fraction.push(digit(n));
            frac -= n as f64;
            if frac > 0.5 || (frac == 0.5 && n & 1 == 1) {
                if frac + delta > 1.0 {
                    // Round up, carrying into the integer part if needed.
                    loop {
                        match fraction.pop() {
                            None => {
                                int += 1.0;
                                break;
                            }
                            Some(c) => {
                                let n = c.to_digit(radix).unwrap_or(0) + 1;
                                if n < radix {
                                    fraction.push(digit(n));
                                    break;
                                }
                            }
                        }
                    }
                    break;
                }
            }
            if frac < delta {
                break;
            }
        }
    }
    let mut int_digits = Vec::new();
    // Beyond 2⁵³ low digits carry no information; print zeros for them.
    while int >= 9007199254740992.0 * r {
        int /= r;
        int_digits.push('0');
    }
    loop {
        let rem = int % r;
        int_digits.push(digit(rem as u32));
        int = (int - rem) / r;
        if int <= 0.0 {
            break;
        }
    }
    let mut out = String::new();
    if d < 0.0 {
        out.push('-');
    }
    out.extend(int_digits.iter().rev());
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(&fraction);
    }
    out
}

fn next_up(d: f64) -> f64 {
    if d == 0.0 { f64::from_bits(1) } else { f64::from_bits(d.to_bits() + 1) }
}

/// `StringToNumber`.
pub fn string_to_number(v: StrView<'_>) -> f64 {
    let (a, b) = v.trim_range(true, true);
    let narrow: Vec<u8>;
    let b = match v.slice(a, b) {
        StrView::Latin1(b) => b,
        // Exotic white space around a number makes the whole string wide.
        StrView::Wide(w) if w.iter().all(|&u| u < 128) => {
            narrow = w.iter().map(|&u| u as u8).collect();
            &narrow
        }
        StrView::Wide(_) => return f64::NAN,
    };
    if b.is_empty() {
        return 0.0;
    }
    // Short plain integers are by far the most common input.
    if b.len() <= 15 && b.iter().all(u8::is_ascii_digit) {
        return b.iter().fold(0u64, |n, c| n * 10 + (c - b'0') as u64) as f64;
    }
    if b.len() > 2 && b[0] == b'0' {
        let radix = match b[1] | 0x20 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 0,
        };
        if radix != 0 {
            let digits = std::str::from_utf8(&b[2..]).unwrap_or("?");
            if digits.chars().all(|c| c.is_digit(radix)) {
                return crate::syntax::lexer::parse_radix(digits, radix);
            }
            return f64::NAN;
        }
    }
    match b {
        b"Infinity" | b"+Infinity" => return f64::INFINITY,
        b"-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if !b.iter().all(|c| matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')) {
        return f64::NAN;
    }
    std::str::from_utf8(b).ok().and_then(|s| s.parse().ok()).unwrap_or(f64::NAN)
}

/// `parseFloat`: the longest numeric prefix.
pub fn parse_float(v: StrView<'_>) -> f64 {
    let start = v.trim_range(true, false).0;
    let mut text = String::new();
    let (mut seen_dot, mut seen_digit) = (false, false);
    let mut i = start;
    let at = |i: usize| v.get(i).map_or(0, |u| if u < 128 { u as u8 } else { 0 });
    if matches!(at(i), b'+' | b'-') {
        text.push(at(i) as char);
        i += 1;
    }
    if v.slice(i.min(v.len()), v.len()).starts_with_at(StrView::Latin1(b"Infinity"), 0) {
        return if text == "-" { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    loop {
        let c = at(i);
        match c {
            b'0'..=b'9' => seen_digit = true,
            b'.' if !seen_dot => seen_dot = true,
            _ => break,
        }
        text.push(c as char);
        i += 1;
    }
    if !seen_digit {
        return f64::NAN;
    }
    if at(i) | 0x20 == b'e' {
        let mut j = i + 1;
        let mut exp = String::from("e");
        if matches!(at(j), b'+' | b'-') {
            exp.push(at(j) as char);
            j += 1;
        }
        if at(j).is_ascii_digit() {
            while at(j).is_ascii_digit() {
                exp.push(at(j) as char);
                j += 1;
            }
            text.push_str(&exp);
        }
    }
    text.parse().unwrap_or(f64::NAN)
}

/// `parseInt`. `radix` 0 means automatic.
pub fn parse_int(v: StrView<'_>, radix: i32) -> f64 {
    let mut i = 0;
    while i < v.len() && is_space(v.at(i)) {
        i += 1;
    }
    let mut neg = false;
    if let Some(c @ (0x2b | 0x2d)) = v.get(i) {
        neg = c == 0x2d;
        i += 1;
    }
    let mut radix = radix;
    if radix != 0 && !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    if (radix == 0 || radix == 16) && v.get(i) == Some(0x30) && matches!(v.get(i + 1), Some(0x78 | 0x58)) {
        i += 2;
        radix = 16;
    }
    let radix = if radix == 0 { 10 } else { radix as u32 };
    let start = i;
    let mut digits = String::new();
    while let Some(d) = v.get(i).and_then(|u| char::from_u32(u as u32)).filter(|c| c.is_digit(radix)) {
        digits.push(d);
        i += 1;
    }
    if i == start {
        return f64::NAN;
    }
    let n = if radix == 10 {
        digits.parse().unwrap_or(f64::NAN)
    } else {
        crate::syntax::lexer::parse_radix(&digits, radix)
    };
    if neg { -n } else { n }
}

/// `ToInt32`.
#[inline]
pub fn to_int32(d: f64) -> i32 {
    let i = d as i32;
    if i as f64 == d {
        return i;
    }
    to_int32_slow(d)
}

#[cold]
fn to_int32_slow(d: f64) -> i32 {
    if !d.is_finite() {
        return 0;
    }
    let t = d.trunc();
    if t.abs() < 9.2e18 {
        return t as i64 as i32;
    }
    t.rem_euclid(4294967296.0) as u64 as u32 as i32
}

#[inline]
pub fn to_uint32(d: f64) -> u32 {
    to_int32(d) as u32
}

/// `ToIntegerOrInfinity`.
#[inline]
pub fn to_integer(d: f64) -> f64 {
    if d.is_nan() { 0.0 } else { d.trunc() + 0.0 }
}

pub fn f16_to_f64(h: u16) -> f64 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (h >> 10) & 0x1f;
    let frac = (h & 0x3ff) as f64;
    match exp {
        0 => sign * frac * 2f64.powi(-24),
        31 if frac == 0.0 => sign * f64::INFINITY,
        31 => f64::NAN,
        e => sign * (1.0 + frac / 1024.0) * 2f64.powi(e as i32 - 15),
    }
}

pub fn f64_to_f16(d: f64) -> u16 {
    if d.is_nan() {
        return 0x7e00;
    }
    let sign = if d.is_sign_negative() { 0x8000 } else { 0 };
    let a = d.abs();
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    if a < 2f64.powi(-14) {
        // Subnormal: scale and round half to even.
        return sign | round_even(a * 2f64.powi(24)) as u16;
    }
    let e = (a.to_bits() >> 52) as i32 - 1023;
    let m = round_even((a / 2f64.powi(e) - 1.0) * 1024.0) as u32;
    sign | ((((e + 15) as u32) << 10) + m) as u16
}

pub fn round_even(d: f64) -> f64 {
    d.round_ties_even()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_string() {
        let cases: [(f64, &str); 16] = [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (123456789012345680000.0, "123456789012345680000"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (4294967296.5, "4294967296.5"),
            (-1e-7, "-1e-7"),
            (1e15, "1000000000000000"),
            (1234.5678, "1234.5678"),
        ];
        for (d, s) in cases {
            assert_eq!(number_to_string(d), s);
        }
    }

    #[test]
    fn fixed_and_precision() {
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(-1.5, 0), "-2");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(9.5, 0), "10");
        assert_eq!(to_fixed(1.45, 1), "1.4");
        assert_eq!(to_fixed(8.345, 2), "8.35");
        assert_eq!(to_fixed(123.456, 2), "123.46");
        assert_eq!(to_precision(123.456, 4), "123.5");
        assert_eq!(to_precision(0.000001, 2), "0.0000010");
        assert_eq!(to_precision(1e21, 3), "1.00e+21");
        assert_eq!(to_precision(1234.0, 2), "1.2e+3");
        assert_eq!(to_precision(25.0, 1), "3e+1");
        assert_eq!(to_exponential(12345.0, Some(2)), "1.23e+4");
        assert_eq!(to_exponential(0.0, None), "0e+0");
        assert_eq!(to_exponential(9.5, Some(0)), "1e+1");
    }

    #[test]
    fn radix() {
        assert_eq!(to_radix(255.0, 16), "ff");
        assert_eq!(to_radix(-255.0, 2), "-11111111");
        assert_eq!(to_radix(0.5, 2), "0.1");
        assert_eq!(to_radix(0.1, 3), "0.0022002200220022002200220022002201");
        assert_eq!(to_radix(1e21, 16), "3635c9adc5dea00000");
    }

    #[test]
    fn parsing() {
        let n = |s: &str| string_to_number(StrView::Latin1(s.as_bytes()));
        assert_eq!(n("  42 "), 42.0);
        assert_eq!(n(""), 0.0);
        assert_eq!(n("0x1F"), 31.0);
        assert_eq!(n("1e3"), 1000.0);
        assert!(n("inf").is_nan() && n("nan").is_nan() && n("1px").is_nan());
        let f = |s: &str| parse_float(StrView::Latin1(s.as_bytes()));
        assert_eq!(f("2.75abc"), 2.75);
        assert_eq!(f("-.5e"), -0.5);
        assert!(f("abc").is_nan());
        let i = |s: &str, r| parse_int(StrView::Latin1(s.as_bytes()), r);
        assert_eq!(i("0xff", 0), 255.0);
        assert_eq!(i("-12px", 10), -12.0);
        assert_eq!(i("101", 2), 5.0);
        assert_eq!(to_int32(4294967295.0), -1);
        assert_eq!(to_int32(1e10), 1410065408);
        assert_eq!(f16_to_f64(f64_to_f16(1.5)), 1.5);
        assert_eq!(f64_to_f16(65504.0), 0x7bff);
    }
}
