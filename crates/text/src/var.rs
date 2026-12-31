//! Variable fonts: axes, normalised positions and the store of deltas.

use crate::data::*;
use crate::font::Tag;

#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    pub tag: Tag,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

pub(crate) fn axes(fvar: &[u8]) -> Vec<Axis> {
    let at = u16(fvar, 4) as usize;
    let (count, size) = (u16(fvar, 8) as usize, u16(fvar, 10) as usize);
    if size < 20 {
        return Vec::new();
    }
    (0..count.min(64))
        .map(|i| from(fvar, at + i * size))
        .filter(|a| a.len() >= 20)
        .map(|a| Axis { tag: Tag(u32(a, 0)), min: fixed(a, 4), default: fixed(a, 8), max: fixed(a, 12) })
        .collect()
}

/// Turns values on the axes into positions between -1 and 1.
pub(crate) fn normalize(axes: &[Axis], avar: &[u8], settings: &[(Tag, f32)]) -> Vec<f32> {
    let mut at = 8;
    let has_avar = avar.len() > 8 && u16(avar, 6) as usize == axes.len();
    axes.iter()
        .map(|a| {
            let v = settings.iter().rev().find(|s| s.0 == a.tag).map_or(a.default, |s| s.1);
            let v = v.max(a.min).min(a.max);
            let mut n = if v < a.default && a.default > a.min {
                (v - a.default) / (a.default - a.min)
            } else if v > a.default && a.max > a.default {
                (v - a.default) / (a.max - a.default)
            } else {
                0.0
            };
            if has_avar {
                let count = u16(avar, at) as usize;
                let map = |i: usize| (f2dot14(avar, at + 2 + i * 4), f2dot14(avar, at + 4 + i * 4));
                for i in 1..count {
                    let ((x0, y0), (x1, y1)) = (map(i - 1), map(i));
                    if n >= x0 && n <= x1 && x1 > x0 {
                        n = y0 + (y1 - y0) * (n - x0) / (x1 - x0);
                        break;
                    }
                }
                at += 2 + count * 4;
            }
            // Positions are stored with this precision.
            (n.clamp(-1.0, 1.0) * 16384.0).round() / 16384.0
        })
        .collect()
}

/// How much a region counts at a position, for one axis.
#[inline]
pub(crate) fn axis_scalar(v: f32, start: f32, peak: f32, end: f32) -> f32 {
    if peak == 0.0 || start > peak || peak > end || (start < 0.0 && end > 0.0) || v == peak {
        1.0
    } else if v <= start || v >= end {
        0.0
    } else if v < peak {
        (v - start) / (peak - start)
    } else {
        (end - v) / (end - peak)
    }
}

/// The factors of all regions of an item variation store at one position.
#[derive(Default, Debug)]
pub(crate) struct Scalars(Vec<f32>);

impl Scalars {
    pub fn new(store: &[u8], coords: &[f32]) -> Self {
        let Some(regions) = offset32(store, 2) else { return Self::default() };
        let (axes, count) = (u16(regions, 0) as usize, u16(regions, 2) as usize);
        let scalar = |r: usize| {
            (0..axes).fold(1.0, |s, a| {
                let at = 4 + (r * axes + a) * 6;
                let v = coords.get(a).copied().unwrap_or(0.0);
                s * axis_scalar(v, f2dot14(regions, at), f2dot14(regions, at + 2), f2dot14(regions, at + 4))
            })
        };
        Self((0..count).map(scalar).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The change of a value of the store.
    pub fn delta(&self, store: &[u8], outer: u16, inner: u16) -> f32 {
        if outer == 0xffff && inner == 0xffff || outer >= u16(store, 6) {
            return 0.0;
        }
        let Some(data) = offset32(store, 8 + outer as usize * 4) else { return 0.0 };
        let (items, words, regions) = (u16(data, 0), u16(data, 2), u16(data, 4) as usize);
        if inner >= items {
            return 0.0;
        }
        let long = words & 0x8000 != 0;
        let words = (words & 0x7fff) as usize;
        let (wide, narrow) = if long { (4, 2) } else { (2, 1) };
        let row_size = words * wide + regions.saturating_sub(words) * narrow;
        let mut at = 6 + regions * 2 + inner as usize * row_size;
        let mut sum = 0.0;
        for r in 0..regions {
            let v = match (r < words, long) {
                (true, true) => u32(data, at) as i32 as f32,
                (true, false) | (false, true) => i16(data, at) as f32,
                (false, false) => u8(data, at) as i8 as f32,
            };
            at += if r < words { wide } else { narrow };
            if v != 0.0 {
                sum += v * self.0.get(u16(data, 6 + r * 2) as usize).copied().unwrap_or(0.0);
            }
        }
        sum
    }

    /// The factors of the regions one block of data uses (for CFF2).
    pub fn of_block(&self, store: &[u8], outer: u16) -> Vec<f32> {
        let Some(data) = offset32(store, 8 + outer as usize * 4) else { return Vec::new() };
        let regions = u16(data, 4) as usize;
        (0..regions.min(1024)).map(|r| self.0.get(u16(data, 6 + r * 2) as usize).copied().unwrap_or(0.0)).collect()
    }
}

/// Looks up the pair of indices for a glyph in a delta set index map.
pub(crate) fn map_index(map: Option<&[u8]>, index: u32) -> (u16, u16) {
    let Some(map) = map else { return ((index >> 16) as u16, index as u16) };
    let (format, entry) = (u8(map, 0), u8(map, 1));
    let (count, at) = if format == 0 { (u16(map, 2) as u32, 4) } else { (u32(map, 2), 6) };
    if count == 0 {
        return (0xffff, 0xffff);
    }
    let size = (entry >> 4 & 3) as usize + 1;
    let bits = (entry & 15) + 1;
    let v = uint(map, at + index.min(count - 1) as usize * size, size);
    ((v >> bits) as u16, (v & ((1 << bits) - 1)) as u16)
}

/// The variation store of a table with an `HVAR`-like header.
pub(crate) fn store_of(table: &[u8]) -> &[u8] {
    offset32(table, 4).unwrap_or(&[])
}

/// Reads the numbers of points in packed form: `None` stands for all points.
pub(crate) fn packed_points(d: &[u8], at: &mut usize) -> Option<Vec<u16>> {
    let mut count = u8(d, *at) as usize;
    *at += 1;
    if count == 0 {
        return None;
    }
    if count & 0x80 != 0 {
        count = (count & 0x7f) << 8 | u8(d, *at) as usize;
        *at += 1;
    }
    let mut points = Vec::with_capacity(count);
    let mut last = 0u16;
    while points.len() < count && *at < d.len() {
        let control = u8(d, *at);
        *at += 1;
        let run = (control & 0x7f) as usize + 1;
        for _ in 0..run.min(count - points.len()) {
            let step = if control & 0x80 != 0 {
                *at += 2;
                u16(d, *at - 2)
            } else {
                *at += 1;
                u8(d, *at - 1) as u16
            };
            last = last.wrapping_add(step);
            points.push(last);
        }
    }
    Some(points)
}

pub(crate) fn packed_deltas(d: &[u8], at: &mut usize, count: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(count.min(1 << 16));
    while out.len() < count && *at < d.len() {
        let control = u8(d, *at);
        *at += 1;
        let run = ((control & 0x3f) as usize + 1).min(count - out.len());
        for _ in 0..run {
            out.push(match control >> 6 {
                0 => {
                    *at += 1;
                    u8(d, *at - 1) as i8 as f32
                }
                1 => {
                    *at += 2;
                    i16(d, *at - 2) as f32
                }
                2 => 0.0,
                _ => {
                    *at += 4;
                    u32(d, *at - 4) as i32 as f32
                }
            });
        }
    }
    out.resize(count, 0.0);
    out
}

/// One set of deltas that applies in part of the design space.
pub(crate) struct Tuple<'a> {
    pub scalar: f32,
    /// Points, then deltas, in packed form.
    pub data: &'a [u8],
    pub own_points: bool,
}

/// Splits the variation data of a glyph (or of `cvar`) into the sets that count at
/// a position.
pub(crate) fn tuples<'a>(data: &'a [u8], shared: &[u8], coords: &[f32]) -> (Vec<Tuple<'a>>, Option<Vec<u16>>) {
    let axes = coords.len();
    let flags = u16(data, 0);
    let count = (flags & 0xfff) as usize;
    let mut body = u16(data, 2) as usize;
    let mut common = None;
    if flags & 0x8000 != 0 {
        common = packed_points(data, &mut body);
    }
    let mut at = 4;
    let mut out = Vec::new();
    for _ in 0..count {
        let (size, index) = (u16(data, at) as usize, u16(data, at + 2));
        at += 4;
        if at >= data.len() {
            break;
        }
        let peak_at = |i: usize| -> f32 {
            if index & 0x8000 != 0 {
                f2dot14(data, at + i * 2)
            } else {
                f2dot14(shared, ((index & 0xfff) as usize * axes + i) * 2)
            }
        };
        let after = if index & 0x8000 != 0 { at + axes * 2 } else { at };
        let mut scalar = 1.0;
        for (i, &v) in coords.iter().enumerate() {
            let peak = peak_at(i);
            let (start, end) = if index & 0x4000 != 0 {
                (f2dot14(data, after + i * 2), f2dot14(data, after + (axes + i) * 2))
            } else {
                (peak.min(0.0), peak.max(0.0))
            };
            // Without a range the region ends at the peak and goes on at full strength.
            scalar *= if index & 0x4000 != 0 {
                axis_scalar(v, start, peak, end)
            } else if peak == 0.0 || v == peak {
                1.0
            } else if v == 0.0 || v < start || v > end {
                0.0
            } else {
                v / peak
            };
        }
        at = if index & 0x4000 != 0 { after + axes * 4 } else { after };
        if scalar != 0.0 {
            out.push(Tuple { scalar, data: slice(data, body, size), own_points: index & 0x2000 != 0 });
        }
        body += size;
    }
    (out, common)
}
