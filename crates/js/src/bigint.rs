//! Arbitrary-precision integers (sign and magnitude, 32-bit limbs).

use std::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BigInt {
    neg: bool,
    /// Little endian, no trailing zero limbs. Zero is empty and never negative.
    mag: Vec<u32>,
}

fn trim(v: &mut Vec<u32>) {
    while v.last() == Some(&0) {
        v.pop();
    }
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = 0u64;
    for i in 0..a.len() {
        let s = a[i] as u64 + b.get(i).copied().unwrap_or(0) as u64 + carry;
        out.push(s as u32);
        carry = s >> 32;
    }
    if carry > 0 {
        out.push(carry as u32);
    }
    out
}

/// `a - b` for `a >= b`.
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for i in 0..a.len() {
        let mut d = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 - borrow;
        borrow = (d < 0) as i64;
        if d < 0 {
            d += 1 << 32;
        }
        out.push(d as u32);
    }
    trim(&mut out);
    out
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            let t = x as u64 * y as u64 + out[i + j] as u64 + carry;
            out[i + j] = t as u32;
            carry = t >> 32;
        }
        out[i + b.len()] = carry as u32;
    }
    trim(&mut out);
    out
}

fn divrem_small(a: &[u32], d: u32) -> (Vec<u32>, u32) {
    let mut out = vec![0; a.len()];
    let mut rem = 0u64;
    for i in (0..a.len()).rev() {
        let cur = rem << 32 | a[i] as u64;
        out[i] = (cur / d as u64) as u32;
        rem = cur % d as u64;
    }
    trim(&mut out);
    (out, rem as u32)
}

/// Knuth's algorithm D.
fn divrem_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() == 1 {
        let (q, r) = divrem_small(a, b[0]);
        return (q, if r == 0 { Vec::new() } else { vec![r] });
    }
    let shift = b[b.len() - 1].leading_zeros();
    let v = shl_mag(b, shift as usize);
    let mut u = shl_mag(a, shift as usize);
    if u.len() == a.len() {
        u.push(0);
    }
    let n = v.len();
    let m = u.len() - n - 1;
    let mut q = vec![0u32; m + 1];
    let (v1, v2) = (v[n - 1] as u64, v[n - 2] as u64);
    for j in (0..=m).rev() {
        let num = (u[j + n] as u64) << 32 | u[j + n - 1] as u64;
        let mut qhat = num / v1;
        let mut rhat = num % v1;
        while qhat >> 32 != 0 || qhat * v2 > (rhat << 32 | u[j + n - 2] as u64) {
            qhat -= 1;
            rhat += v1;
            if rhat >> 32 != 0 {
                break;
            }
        }
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * v[i] as u64 + carry;
            carry = p >> 32;
            let t = u[i + j] as i64 - borrow - (p & 0xffff_ffff) as i64;
            u[i + j] = t as u32;
            borrow = (t < 0) as i64;
        }
        let t = u[j + n] as i64 - borrow - carry as i64;
        u[j + n] = t as u32;
        if t < 0 {
            qhat -= 1;
            let mut c = 0u64;
            for i in 0..n {
                let s = u[i + j] as u64 + v[i] as u64 + c;
                u[i + j] = s as u32;
                c = s >> 32;
            }
            u[j + n] = (u[j + n] as u64 + c) as u32;
        }
        q[j] = qhat as u32;
    }
    trim(&mut q);
    u.truncate(n);
    trim(&mut u);
    let r = shr_mag(&u, shift as usize);
    (q, r)
}

fn shl_mag(a: &[u32], n: usize) -> Vec<u32> {
    if a.is_empty() {
        return Vec::new();
    }
    let (limbs, bits) = (n / 32, n % 32);
    let mut out = vec![0; limbs];
    let mut carry = 0u32;
    for &x in a {
        out.push(if bits == 0 { x } else { x << bits | carry });
        carry = if bits == 0 { 0 } else { x >> (32 - bits) };
    }
    if carry != 0 {
        out.push(carry);
    }
    out
}

fn shr_mag(a: &[u32], n: usize) -> Vec<u32> {
    let (limbs, bits) = (n / 32, n % 32);
    if limbs >= a.len() {
        return Vec::new();
    }
    let a = &a[limbs..];
    let mut out: Vec<u32> = (0..a.len())
        .map(|i| {
            if bits == 0 { a[i] } else { a[i] >> bits | a.get(i + 1).map_or(0, |&h| h << (32 - bits)) }
        })
        .collect();
    trim(&mut out);
    out
}

impl BigInt {
    fn from_mag(neg: bool, mut mag: Vec<u32>) -> BigInt {
        trim(&mut mag);
        BigInt { neg: neg && !mag.is_empty(), mag }
    }
    pub fn from_i64(v: i64) -> BigInt {
        let u = v.unsigned_abs();
        BigInt::from_mag(v < 0, vec![u as u32, (u >> 32) as u32])
    }
    pub fn from_u64(u: u64) -> BigInt {
        BigInt::from_mag(false, vec![u as u32, (u >> 32) as u32])
    }
    /// Exact value of an integral double.
    pub fn from_f64(d: f64) -> Option<BigInt> {
        if !d.is_finite() || d.trunc() != d {
            return None;
        }
        let bits = d.abs().to_bits();
        let exp = (bits >> 52) as i32 - 1075;
        let m = if d == 0.0 { 0 } else { (bits & ((1 << 52) - 1)) | (1 << 52) };
        let base = BigInt::from_u64(m).mag;
        let mag = if exp >= 0 { shl_mag(&base, exp as usize) } else { shr_mag(&base, -exp as usize) };
        Some(BigInt::from_mag(d < 0.0, mag))
    }
    pub fn parse_radix(digits: &str, radix: u32) -> Option<BigInt> {
        let mut mag: Vec<u32> = Vec::new();
        for c in digits.chars() {
            let mut carry = c.to_digit(radix)? as u64;
            for limb in mag.iter_mut() {
                let t = *limb as u64 * radix as u64 + carry;
                *limb = t as u32;
                carry = t >> 32;
            }
            if carry > 0 {
                mag.push(carry as u32);
            }
        }
        Some(BigInt::from_mag(false, mag))
    }
    /// `StringToBigInt`: optional radix prefix or signed decimal, trimmed.
    pub fn parse(s: &str) -> Option<BigInt> {
        let s = s.trim();
        if s.is_empty() {
            return Some(BigInt::default());
        }
        for (p, r) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
            if let Some(d) = s.strip_prefix(p) {
                return if d.is_empty() { None } else { BigInt::parse_radix(d, r) };
            }
        }
        let (neg, d) = match s.as_bytes()[0] {
            b'-' => (true, &s[1..]),
            b'+' => (false, &s[1..]),
            _ => (false, s),
        };
        if d.is_empty() {
            return None;
        }
        BigInt::parse_radix(d, 10).map(|b| BigInt::from_mag(neg, b.mag))
    }
    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.mag.is_empty() {
            return "0".into();
        }
        // Peel off chunks of digits that fit in one limb.
        let mut chunk = radix;
        let mut width = 1;
        while let Some(c) = chunk.checked_mul(radix) {
            chunk = c;
            width += 1;
        }
        let mut mag = self.mag.clone();
        let mut out: Vec<u8> = Vec::new();
        while !mag.is_empty() {
            let (q, mut r) = divrem_small(&mag, chunk);
            mag = q;
            for _ in 0..width {
                if mag.is_empty() && r == 0 {
                    break;
                }
                out.push(std::char::from_digit(r % radix, radix).unwrap_or('0') as u8);
                r /= radix;
            }
        }
        if self.neg {
            out.push(b'-');
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    }
    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }
    pub fn is_negative(&self) -> bool {
        self.neg
    }
    pub(crate) fn byte_size(&self) -> usize {
        self.mag.len() * 4
    }
    fn bit_len(&self) -> usize {
        self.mag.last().map_or(0, |t| self.mag.len() * 32 - t.leading_zeros() as usize)
    }
    /// Nearest double, ties to even.
    pub fn to_f64(&self) -> f64 {
        let n = self.bit_len();
        let v = if n <= 64 {
            self.low_u64() as f64
        } else if n > 1024 {
            f64::INFINITY
        } else {
            // Keep 64 significant bits, folding the rest into a sticky bit.
            let shift = n - 64;
            let top = BigInt::from_mag(false, shr_mag(&self.mag, shift)).low_u64();
            let sticky = shl_mag(&shr_mag(&self.mag, shift), shift) != self.mag;
            (top | sticky as u64) as f64 * 2f64.powi(shift as i32)
        };
        if self.neg { -v } else { v }
    }
    fn low_u64(&self) -> u64 {
        self.mag.first().copied().unwrap_or(0) as u64 | (self.mag.get(1).copied().unwrap_or(0) as u64) << 32
    }
    /// Low 64 bits in two's complement.
    pub fn to_u64_wrapping(&self) -> u64 {
        let v = self.low_u64();
        if self.neg { v.wrapping_neg() } else { v }
    }

    pub fn neg(&self) -> BigInt {
        BigInt::from_mag(!self.neg, self.mag.clone())
    }
    pub fn add(&self, o: &BigInt) -> BigInt {
        if self.neg == o.neg {
            return BigInt::from_mag(self.neg, add_mag(&self.mag, &o.mag));
        }
        match cmp_mag(&self.mag, &o.mag) {
            Ordering::Less => BigInt::from_mag(o.neg, sub_mag(&o.mag, &self.mag)),
            _ => BigInt::from_mag(self.neg, sub_mag(&self.mag, &o.mag)),
        }
    }
    pub fn sub(&self, o: &BigInt) -> BigInt {
        self.add(&o.neg())
    }
    pub fn mul(&self, o: &BigInt) -> BigInt {
        BigInt::from_mag(self.neg != o.neg, mul_mag(&self.mag, &o.mag))
    }
    /// Truncating division; `None` for division by zero.
    pub fn divrem(&self, o: &BigInt) -> Option<(BigInt, BigInt)> {
        if o.is_zero() {
            return None;
        }
        let (q, r) = divrem_mag(&self.mag, &o.mag);
        Some((BigInt::from_mag(self.neg != o.neg, q), BigInt::from_mag(self.neg, r)))
    }
    /// `None` if the exponent is negative or the result absurdly large.
    pub fn pow(&self, e: &BigInt) -> Option<BigInt> {
        if e.neg {
            return None;
        }
        let mut n = if e.mag.len() > 1 {
            // Only 0, 1 and -1 stay representable.
            if self.mag.len() <= 1 && self.mag.first().is_none_or(|&m| m == 1) {
                (e.mag[0] & 1) as u64 + 2
            } else {
                return None;
            }
        } else {
            e.low_u64()
        };
        if self.bit_len() as u64 * n > 1 << 30 {
            return None;
        }
        let mut base = self.clone();
        let mut acc = BigInt::from_i64(1);
        while n > 0 {
            if n & 1 == 1 {
                acc = acc.mul(&base);
            }
            n >>= 1;
            if n > 0 {
                base = base.mul(&base);
            }
        }
        Some(acc)
    }
    /// Left shift by `n` bits (right shift, rounding down, when negative).
    pub fn shl(&self, n: &BigInt) -> Option<BigInt> {
        if n.mag.len() > 1 || n.low_u64() > 1 << 30 {
            return if n.neg {
                Some(if self.neg { BigInt::from_i64(-1) } else { BigInt::default() })
            } else if self.is_zero() {
                Some(BigInt::default())
            } else {
                None
            };
        }
        let k = n.low_u64() as usize;
        if !n.neg {
            return Some(BigInt::from_mag(self.neg, shl_mag(&self.mag, k)));
        }
        let q = shr_mag(&self.mag, k);
        let exact = shl_mag(&q, k) == self.mag;
        let r = BigInt::from_mag(self.neg, q);
        Some(if self.neg && !exact { r.sub(&BigInt::from_i64(1)) } else { r })
    }
    /// Two's complement limbs, sign-extended to `n` limbs.
    fn twos(&self, n: usize) -> Vec<u32> {
        let mut v = self.mag.clone();
        v.resize(n, 0);
        if self.neg {
            let mut carry = 1u64;
            for x in &mut v {
                let t = !*x as u64 + carry;
                *x = t as u32;
                carry = t >> 32;
            }
        }
        v
    }
    fn from_twos(mut v: Vec<u32>) -> BigInt {
        let neg = v.last().is_some_and(|&t| t >> 31 == 1);
        if neg {
            let mut carry = 1u64;
            for x in &mut v {
                let t = !*x as u64 + carry;
                *x = t as u32;
                carry = t >> 32;
            }
        }
        BigInt::from_mag(neg, v)
    }
    pub fn bitop(&self, o: &BigInt, f: impl Fn(u32, u32) -> u32) -> BigInt {
        let n = self.mag.len().max(o.mag.len()) + 1;
        let (a, b) = (self.twos(n), o.twos(n));
        BigInt::from_twos(a.iter().zip(&b).map(|(&x, &y)| f(x, y)).collect())
    }
    pub fn not(&self) -> BigInt {
        self.neg().sub(&BigInt::from_i64(1))
    }
    /// `BigInt.asUintN` / `BigInt.asIntN`.
    pub fn wrap(&self, bits: usize, signed: bool) -> BigInt {
        if bits == 0 {
            return BigInt::default();
        }
        let n = (bits / 32 + 2).max(self.mag.len() + 1);
        let mut v = self.twos(n);
        v.truncate(bits.div_ceil(32));
        if bits % 32 != 0 {
            let last = v.len() - 1;
            v[last] &= (1u32 << (bits % 32)) - 1;
        }
        let u = BigInt::from_mag(false, v);
        if signed && u.bit_len() == bits {
            let modulus = BigInt::from_mag(false, shl_mag(&[1], bits));
            return u.sub(&modulus);
        }
        u
    }
    pub fn cmp_f64(&self, d: f64) -> Option<Ordering> {
        if d.is_nan() {
            return None;
        }
        if d.is_infinite() {
            return Some(if d > 0.0 { Ordering::Less } else { Ordering::Greater });
        }
        let t = BigInt::from_f64(d.trunc())?;
        Some(self.cmp(&t).then_with(|| 0.0f64.partial_cmp(&(d - d.trunc())).unwrap_or(Ordering::Equal)))
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for BigInt {
    fn cmp(&self, o: &Self) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(&self.mag, &o.mag),
            (true, true) => cmp_mag(&o.mag, &self.mag),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> BigInt {
        BigInt::parse(s).unwrap()
    }
    fn s(v: &BigInt) -> String {
        v.to_string_radix(10)
    }

    #[test]
    fn arithmetic() {
        let big = b("123456789012345678901234567890");
        assert_eq!(s(&big.mul(&big)), "15241578753238836750495351562536198787501905199875019052100");
        let (q, r) = big.divrem(&b("987654321098765")).unwrap();
        assert_eq!(s(&q.mul(&b("987654321098765")).add(&r)), s(&big));
        assert_eq!(s(&b("-7").divrem(&b("2")).unwrap().0), "-3");
        assert_eq!(s(&b("-7").divrem(&b("2")).unwrap().1), "-1");
        assert_eq!(s(&b("2").pow(&b("100")).unwrap()), "1267650600228229401496703205376");
        assert_eq!(s(&b("-5").shl(&b("-1")).unwrap()), "-3");
        assert_eq!(s(&b("1").shl(&b("70")).unwrap()), "1180591620717411303424");
        assert_eq!(b("0xff").to_string_radix(2), "11111111");
        assert!(b("1").divrem(&b("0")).is_none());
    }

    #[test]
    fn bitwise_and_wrap() {
        assert_eq!(s(&b("-1").bitop(&b("255"), |x, y| x & y)), "255");
        assert_eq!(s(&b("-6").bitop(&b("3"), |x, y| x | y)), "-5");
        assert_eq!(s(&b("5").not()), "-6");
        assert_eq!(s(&b("255").wrap(8, true)), "-1");
        assert_eq!(s(&b("-1").wrap(64, false)), "18446744073709551615");
        assert_eq!(b("-1").to_u64_wrapping(), u64::MAX);
    }

    #[test]
    fn doubles() {
        assert_eq!(b("9007199254740993").to_f64(), 9007199254740992.0);
        assert_eq!(b("36893488147419103233").to_f64(), 36893488147419103232.0);
        assert_eq!(s(&BigInt::from_f64(1e21).unwrap()), "1000000000000000000000");
        assert_eq!(b("2").cmp_f64(2.5), Some(Ordering::Less));
        assert_eq!(b("-2").cmp_f64(-2.5), Some(Ordering::Greater));
        assert!(BigInt::parse("12x").is_none());
    }
}
