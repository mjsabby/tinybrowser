//! The lossless half of WebP.

use crate::inflate::{Bits, Huffman};
use crate::{Error, check_size};

const BAD: Error = Error("damaged WebP image");
const SHORT: Error = Error("WebP image ends too early");

/// Offsets for the shortest distance codes, nearest first.
#[rustfmt::skip]
const NEAR: [(i8, i8); 120] = [
    (0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2), (2, 1), (-2, 1), (2, 2), (-2, 2), (0, 3), (3, 0),
    (1, 3), (-1, 3), (3, 1), (-3, 1), (2, 3), (-2, 3), (3, 2), (-3, 2), (0, 4), (4, 0), (1, 4), (-1, 4), (4, 1), (-4, 1),
    (3, 3), (-3, 3), (2, 4), (-2, 4), (4, 2), (-4, 2), (0, 5), (3, 4), (-3, 4), (4, 3), (-4, 3), (5, 0), (1, 5), (-1, 5),
    (5, 1), (-5, 1), (2, 5), (-2, 5), (5, 2), (-5, 2), (4, 4), (-4, 4), (3, 5), (-3, 5), (5, 3), (-5, 3), (0, 6), (6, 0),
    (1, 6), (-1, 6), (6, 1), (-6, 1), (2, 6), (-2, 6), (6, 2), (-6, 2), (4, 5), (-4, 5), (5, 4), (-5, 4), (3, 6), (-3, 6),
    (6, 3), (-6, 3), (0, 7), (7, 0), (1, 7), (-1, 7), (5, 5), (-5, 5), (7, 1), (-7, 1), (4, 6), (-4, 6), (6, 4), (-6, 4),
    (2, 7), (-2, 7), (7, 2), (-7, 2), (3, 7), (-3, 7), (7, 3), (-7, 3), (5, 6), (-5, 6), (6, 5), (-6, 5), (8, 0), (4, 7),
    (-4, 7), (7, 4), (-7, 4), (8, 1), (8, 2), (6, 6), (-6, 6), (8, 3), (5, 7), (-5, 7), (7, 5), (-7, 5), (8, 4), (6, 7),
    (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7),
];
const ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

enum Code {
    /// Takes no bits at all.
    Single(u16),
    Table(Huffman),
}

impl Code {
    fn read(bits: &mut Bits, size: usize) -> Result<Code, Error> {
        let mut lengths = vec![0u8; size];
        if bits.take(1) == 1 {
            let two = bits.take(1) == 1;
            let wide = bits.take(1) == 1;
            let a = bits.take(if wide { 8 } else { 1 }) as usize;
            let b = if two { bits.take(8) as usize } else { a };
            if !two || a == b {
                return if a < size { Ok(Code::Single(a as u16)) } else { Err(BAD) };
            }
            *lengths.get_mut(a).ok_or(BAD)? = 1;
            *lengths.get_mut(b).ok_or(BAD)? = 1;
        } else {
            let n = bits.take(4) as usize + 4;
            let mut l = [0u8; 19];
            for &i in &ORDER[..n] {
                l[i] = bits.take(3) as u8;
            }
            let code = Code::new(&l)?;
            let mut left = size;
            if bits.take(1) == 1 {
                let n = 2 + 2 * bits.take(3);
                left = 2 + bits.take(n) as usize;
            }
            let (mut i, mut last) = (0, 8);
            while i < size && left > 0 {
                left -= 1;
                let s = code.decode(bits)?;
                let (v, n) = match s {
                    0..=15 => (s as u8, 1),
                    16 => (last, 3 + bits.take(2) as usize),
                    17 => (0, 3 + bits.take(3) as usize),
                    _ => (0, 11 + bits.take(7) as usize),
                };
                if v != 0 {
                    last = v;
                }
                lengths.get_mut(i..i + n).ok_or(BAD)?.fill(v);
                i += n;
            }
        }
        if bits.is_exhausted() {
            return Err(SHORT);
        }
        Code::new(&lengths)
    }

    fn new(lengths: &[u8]) -> Result<Code, Error> {
        let mut used = lengths.iter().enumerate().filter(|(_, l)| **l > 0);
        match (used.next(), used.next()) {
            (Some((i, _)), None) => Ok(Code::Single(i as u16)),
            _ => Huffman::new(lengths, false).map(Code::Table).ok_or(BAD),
        }
    }

    #[inline(always)]
    fn decode(&self, bits: &mut Bits) -> Result<u16, Error> {
        match self {
            Code::Single(s) => Ok(*s),
            Code::Table(t) => {
                bits.refill();
                t.decode(bits).ok_or(BAD)
            }
        }
    }
}

/// Green and lengths, red, blue, alpha, distances.
type Group = [Code; 5];

/// A length or distance: the code gives the magnitude, more bits the rest.
#[inline]
fn magnitude(bits: &mut Bits, code: u32) -> usize {
    if code < 4 {
        return code as usize + 1;
    }
    let extra = (code - 2) >> 1;
    ((2 + (code & 1)) << extra) as usize + bits.take(extra) as usize + 1
}

/// Pixels are kept as alpha, red, green and blue from the highest byte on.
fn image(bits: &mut Bits, w: usize, h: usize, main: bool) -> Result<Vec<u32>, Error> {
    let cache_bits = if bits.take(1) == 1 { bits.take(4) } else { 0 };
    if cache_bits > 11 {
        return Err(BAD);
    }
    let (mut tile, mut groups_at) = (0, Vec::new());
    if main && bits.take(1) == 1 {
        tile = bits.take(3) + 2;
        let (tw, th) = (w.div_ceil(1 << tile), h.div_ceil(1 << tile));
        groups_at = image(bits, tw, th, false)?;
        groups_at.iter_mut().for_each(|p| *p = *p >> 8 & 0xffff);
    }
    let n = groups_at.iter().max().map_or(1, |m| *m as usize + 1);
    let green = 256 + 24 + if cache_bits > 0 { 1 << cache_bits } else { 0 };
    let mut groups: Vec<Group> = Vec::new();
    for _ in 0..n {
        groups.push([
            Code::read(bits, green)?,
            Code::read(bits, 256)?,
            Code::read(bits, 256)?,
            Code::read(bits, 256)?,
            Code::read(bits, 40)?,
        ]);
    }
    let mut cache = vec![0u32; if cache_bits > 0 { 1 << cache_bits } else { 0 }];
    let hash = |p: u32| (p.wrapping_mul(0x1e35_a7bd) >> (32 - cache_bits)) as usize;
    let tw = w.div_ceil(1 << tile);
    let total = w * h;
    let mut out: Vec<u32> = Vec::with_capacity(total);
    let mut cached = 0;
    let mut group = &groups[0];
    while out.len() < total {
        let i = out.len();
        if !groups_at.is_empty() {
            let (x, y) = (i % w, i / w);
            group = &groups[groups_at[(y >> tile) * tw + (x >> tile)] as usize];
        }
        let s = group[0].decode(bits)? as usize;
        if s < 256 {
            let r = group[1].decode(bits)? as u32;
            let b = group[2].decode(bits)? as u32;
            let a = group[3].decode(bits)? as u32;
            out.push(a << 24 | r << 16 | (s as u32) << 8 | b);
        } else if s < 280 {
            let len = magnitude(bits, s as u32 - 256);
            let d = group[4].decode(bits)? as u32;
            let d = magnitude(bits, d);
            let d = match NEAR.get(d - 1) {
                Some(&(x, y)) => (x as isize + y as isize * w as isize).max(1) as usize,
                None => d - NEAR.len(),
            };
            if d > i || bits.is_exhausted() {
                return Err(BAD);
            }
            for k in i..(i + len).min(total) {
                out.push(out[k - d]);
            }
        } else {
            // Colours enter the cache only now that they are needed.
            while cached < i {
                cache[hash(out[cached])] = out[cached];
                cached += 1;
            }
            out.push(*cache.get(s - 280).ok_or(BAD)?);
        }
    }
    if bits.is_exhausted() { Err(SHORT) } else { Ok(out) }
}

enum Transform {
    Predictor(u32, Vec<u32>),
    Color(u32, Vec<u32>),
    SubtractGreen,
    /// Width before pixels were packed, and the colours.
    Palette(usize, Vec<u32>),
}

/// Adds the channels separately, without carry between them.
#[inline(always)]
fn add(a: u32, b: u32) -> u32 {
    let ag = (a & 0xff00_ff00).wrapping_add(b & 0xff00_ff00) & 0xff00_ff00;
    let rb = (a & 0x00ff_00ff).wrapping_add(b & 0x00ff_00ff) & 0x00ff_00ff;
    ag | rb
}
#[inline(always)]
fn average(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xfefe_fefe) >> 1) + (a & b)
}
fn channels(p: u32) -> [i32; 4] {
    p.to_le_bytes().map(|v| v as i32)
}
fn join(c: [i32; 4]) -> u32 {
    u32::from_le_bytes(c.map(|v| v.clamp(0, 255) as u8))
}

fn predict(mode: u32, l: u32, t: u32, tl: u32, tr: u32) -> u32 {
    match mode {
        1 => l,
        2 => t,
        3 => tr,
        4 => tl,
        5 => average(average(l, tr), t),
        6 => average(l, tl),
        7 => average(l, t),
        8 => average(tl, t),
        9 => average(t, tr),
        10 => average(average(l, tl), average(t, tr)),
        11 => {
            // Whichever is closer to left + top - corner.
            let (cl, ct, cc) = (channels(l), channels(t), channels(tl));
            let distance = |a: [i32; 4]| (0..4).map(|i| (a[i] - cc[i]).abs()).sum::<i32>();
            if distance(ct) < distance(cl) { l } else { t }
        }
        12 => {
            let (cl, ct, cc) = (channels(l), channels(t), channels(tl));
            join(std::array::from_fn(|i| cl[i] + ct[i] - cc[i]))
        }
        13 => {
            let (a, c) = (channels(average(l, t)), channels(tl));
            join(std::array::from_fn(|i| a[i] + (a[i] - c[i]) / 2))
        }
        _ => 0xff00_0000,
    }
}

impl Transform {
    fn undo(&self, w: usize, pixels: Vec<u32>) -> Vec<u32> {
        let mut p = pixels;
        match self {
            Transform::SubtractGreen => {
                for v in &mut p {
                    let g = *v >> 8 & 255;
                    *v = (*v & 0xff00_ff00) | ((*v & 0x00ff_00ff).wrapping_add(g << 16 | g) & 0x00ff_00ff);
                }
            }
            Transform::Predictor(bits, modes) => {
                let tw = w.div_ceil(1 << bits);
                for i in 0..p.len() {
                    let (x, y) = (i % w, i / w);
                    let guess = match (x, y) {
                        (0, 0) => 0xff00_0000,
                        (_, 0) => p[i - 1],
                        (0, _) => p[i - w],
                        // To the right of the last pixel lies the first of its row.
                        _ => {
                            let mode = modes[(y >> bits) * tw + (x >> bits)] >> 8 & 15;
                            predict(mode, p[i - 1], p[i - w], p[i - w - 1], p[i - w + 1])
                        }
                    };
                    p[i] = add(p[i], guess);
                }
            }
            Transform::Color(bits, factors) => {
                let tw = w.div_ceil(1 << bits);
                let delta = |f: u32, c: u32| (f as u8 as i8 as i32 * c as u8 as i8 as i32) >> 5;
                for (i, v) in p.iter_mut().enumerate() {
                    let f = factors[(i / w >> bits) * tw + (i % w >> bits)];
                    let g = *v >> 8;
                    let red = ((*v >> 16) as i32 + delta(f, g)) as u32 & 255;
                    let blue = (*v as i32 + delta(f >> 8, g) + delta(f >> 16, red)) as u32 & 255;
                    *v = (*v & 0xff00_ff00) | red << 16 | blue;
                }
            }
            Transform::Palette(full, colors) => {
                let shift = pack_bits(colors.len());
                let (per, depth) = (1usize << shift, 8 >> shift);
                let mut out = Vec::with_capacity(p.len() / w.max(1) * full);
                for row in p.chunks(w) {
                    for x in 0..*full {
                        let i = row[x >> shift] >> 8 >> (depth * (x % per)) & ((1u32 << depth) - 1);
                        out.push(colors.get(i as usize).copied().unwrap_or(0));
                    }
                }
                p = out;
            }
        }
        p
    }
}

/// How many pixels (as a power of two) share one if there are so few colours.
fn pack_bits(colors: usize) -> u32 {
    match colors {
        0..=2 => 3,
        3..=4 => 2,
        5..=16 => 1,
        _ => 0,
    }
}

/// Decodes the data after the size.
pub(crate) fn stream(data: &[u8], w: usize, h: usize) -> Result<Vec<u32>, Error> {
    let mut bits = Bits::new(data);
    decode_stream(&mut bits, w, h)
}

fn decode_stream(bits: &mut Bits, w: usize, h: usize) -> Result<Vec<u32>, Error> {
    let mut transforms = Vec::new();
    let mut width = w;
    while bits.take(1) == 1 {
        if transforms.len() >= 4 {
            return Err(BAD);
        }
        let kind = bits.take(2);
        let t = match kind {
            0 | 1 => {
                let size = bits.take(3) + 2;
                let data = image(bits, width.div_ceil(1 << size), h.div_ceil(1 << size), false)?;
                if kind == 0 { Transform::Predictor(size, data) } else { Transform::Color(size, data) }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let n = bits.take(8) as usize + 1;
                let mut colors = image(bits, n, 1, false)?;
                for i in 1..n {
                    colors[i] = add(colors[i], colors[i - 1]);
                }
                let t = Transform::Palette(width, colors);
                width = width.div_ceil(1 << pack_bits(n));
                t
            }
        };
        transforms.push(t);
    }
    let mut pixels = image(bits, width, h, true)?;
    for t in transforms.iter().rev() {
        pixels = t.undo(width, pixels);
        if let Transform::Palette(full, _) = t {
            width = *full;
        }
    }
    Ok(pixels)
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let b = data.get(..5)?;
    if b[0] != 0x2f {
        return None;
    }
    let v = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
    Some(((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1))
}

/// Decodes an image to pixels with red in the lowest byte.
pub(crate) fn decode(data: &[u8]) -> Result<(u32, u32, Vec<u32>), Error> {
    let (w, h) = size(data).ok_or(BAD)?;
    check_size(w, h)?;
    if data[4] >> 5 != 0 {
        return Err(BAD);
    }
    let has_alpha = data[4] >> 4 & 1 == 1;
    let mut p = stream(&data[5..], w as usize, h as usize)?;
    for v in &mut p {
        *v = (*v & 0xff00_ff00) | (*v >> 16 & 255) | (*v & 255) << 16;
        if !has_alpha {
            *v |= 0xff00_0000;
        }
    }
    Ok((w, h, p))
}
