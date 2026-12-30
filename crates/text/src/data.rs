//! Reading numbers from font tables. Fonts store everything in big-endian order.
//! Reading past the end gives zero, so damaged fonts cannot cause a panic.

pub fn u8(d: &[u8], at: usize) -> u8 {
    d.get(at).copied().unwrap_or(0)
}

#[inline]
pub fn u16(d: &[u8], at: usize) -> u16 {
    match d.get(at..at.wrapping_add(2)) {
        Some(&[a, b]) => u16::from_be_bytes([a, b]),
        _ => 0,
    }
}

#[inline]
pub fn i16(d: &[u8], at: usize) -> i16 {
    u16(d, at) as i16
}

pub fn u24(d: &[u8], at: usize) -> u32 {
    (u16(d, at) as u32) << 8 | u8(d, at.wrapping_add(2)) as u32
}

#[inline]
pub fn u32(d: &[u8], at: usize) -> u32 {
    match d.get(at..at.wrapping_add(4)) {
        Some(&[a, b, c, e]) => u32::from_be_bytes([a, b, c, e]),
        _ => 0,
    }
}

/// An unsigned number of 1 to 4 bytes.
pub fn uint(d: &[u8], at: usize, size: usize) -> u32 {
    (0..size).fold(0, |v, i| v << 8 | u8(d, at.wrapping_add(i)) as u32)
}

/// A fixed-point number with 14 bits after the point.
pub fn f2dot14(d: &[u8], at: usize) -> f32 {
    i16(d, at) as f32 / 16384.0
}

/// A fixed-point number with 16 bits after the point.
pub fn fixed(d: &[u8], at: usize) -> f32 {
    u32(d, at) as i32 as f32 / 65536.0
}

/// Everything from a position on; empty past the end.
#[inline]
pub fn from(d: &[u8], at: usize) -> &[u8] {
    d.get(at..).unwrap_or(&[])
}

pub fn slice(d: &[u8], at: usize, len: usize) -> &[u8] {
    d.get(at..at.wrapping_add(len)).unwrap_or(&[])
}

/// The part of a table a 16-bit offset points at. Zero means that it is absent.
#[inline]
pub fn offset16(d: &[u8], at: usize) -> Option<&[u8]> {
    match u16(d, at) {
        0 => None,
        o => d.get(o as usize..),
    }
}

pub fn offset32(d: &[u8], at: usize) -> Option<&[u8]> {
    match u32(d, at) {
        0 => None,
        o => d.get(o as usize..),
    }
}

/// The index of a key in sorted records of equal size.
#[inline]
pub fn search<K: Ord>(count: usize, key: K, mut get: impl FnMut(usize) -> K) -> Option<usize> {
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match get(mid).cmp(&key) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Some(mid),
        }
    }
    None
}
