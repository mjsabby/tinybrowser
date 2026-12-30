//! The lossy half of WebP: key frames of VP8 (RFC 6386).

use crate::vp8_tables::*;
use crate::{Error, check_size};

const BAD: Error = Error("damaged WebP image");
const SHORT: Error = Error("WebP image ends too early");

/// The arithmetic decoder.
struct Bool<'a> {
    data: &'a [u8],
    at: usize,
    value: u64,
    range: u32,
    /// Bits of `value` beyond the eight being compared.
    bits: i32,
}

impl<'a> Bool<'a> {
    fn new(data: &'a [u8]) -> Bool<'a> {
        Bool { data, at: 0, value: 0, range: 255, bits: -8 }
    }
    #[cold]
    fn refill(&mut self) {
        for _ in 0..6 {
            self.value = self.value << 8 | self.data.get(self.at).copied().unwrap_or(0) as u64;
            self.at += 1;
            self.bits += 8;
        }
    }
    /// Decodes a bit that is 0 with a probability of `p` / 256.
    #[inline(always)]
    fn bit(&mut self, p: u8) -> bool {
        if self.bits < 0 {
            self.refill();
        }
        let split = 1 + (((self.range - 1) * p as u32) >> 8);
        let big = (split as u64) << self.bits;
        let one = self.value >= big;
        if one {
            self.value -= big;
            self.range -= split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() as i32 - 24;
        self.range <<= shift;
        self.bits -= shift;
        one
    }
    fn flag(&mut self) -> bool {
        self.bit(128)
    }
    fn number(&mut self, n: u32) -> i32 {
        (0..n).fold(0, |v, _| v << 1 | self.flag() as i32)
    }
    /// A number followed by its sign.
    fn signed(&mut self, n: u32) -> i32 {
        let v = self.number(n);
        if self.flag() { -v } else { v }
    }
    fn optional(&mut self, n: u32) -> Option<i32> {
        self.flag().then(|| self.signed(n))
    }
}

// Prediction modes of whole blocks…
const DC: u8 = 0;
const VERTICAL: u8 = 1;
const HORIZONTAL: u8 = 2;
const TRUE_MOTION: u8 = 3;
/// The sixteen subblocks have modes of their own.
const SPLIT: u8 = 4;
// … and those of subblocks, in the order of the probability tables.
const B_DC: u8 = 0;
const B_TM: u8 = 1;
const B_VE: u8 = 2;
const B_HE: u8 = 3;
const B_LD: u8 = 4;
const B_RD: u8 = 5;
const B_VR: u8 = 6;
const B_VL: u8 = 7;
const B_HD: u8 = 8;
const B_HU: u8 = 9;

const BANDS: [u8; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
/// Probabilities of the extra bits of large coefficients.
const EXTRA: [&[u8]; 4] = [
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];

#[derive(Clone, Copy, Default)]
struct Segment {
    quant: i32,
    filter: i32,
    // Steps for the first and the other coefficients.
    y: [i32; 2],
    y2: [i32; 2],
    uv: [i32; 2],
}

#[derive(Clone, Copy, Default)]
struct Filter {
    level: i32,
    interior: i32,
    /// Whether the edges between subblocks are smoothed, too.
    inner: bool,
}

/// Decoded samples, padded to whole blocks.
pub(crate) struct Planes {
    pub width: usize,
    pub height: usize,
    stride: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let b = data.get(..10)?;
    if b[0] & 1 != 0 || b[3..6] != [0x9d, 1, 0x2a] {
        return None;
    }
    let n = |i: usize| (u16::from_le_bytes([b[i], b[i + 1]]) & 0x3fff) as u32;
    Some((n(6), n(8)))
}

type Coefficients = [[[[u8; 11]; 3]; 8]; 4];

pub(crate) fn decode(data: &[u8]) -> Result<Planes, Error> {
    let (w, h) = size(data).ok_or(BAD)?;
    check_size(w, h)?;
    let first = (data[0] as usize | (data[1] as usize) << 8 | (data[2] as usize) << 16) >> 5;
    let rest = data.get(10 + first..).ok_or(SHORT)?;
    let mut b = Bool::new(&data[10..10 + first]);
    b.number(2);

    let mut segments = [Segment::default(); 4];
    let segmented = b.flag();
    let mut tree: Option<[u8; 3]> = None;
    let mut absolute = false;
    if segmented {
        let (map, values) = (b.flag(), b.flag());
        if values {
            absolute = b.flag();
            segments.iter_mut().for_each(|s| s.quant = b.optional(7).unwrap_or(0));
            segments.iter_mut().for_each(|s| s.filter = b.optional(6).unwrap_or(0));
        }
        if map {
            tree = Some(std::array::from_fn(|_| if b.flag() { b.number(8) as u8 } else { 255 }));
        }
    }
    let simple = b.flag();
    let (level, sharpness) = (b.number(6), b.number(3));
    let (mut intra_delta, mut split_delta) = (0, 0);
    if b.flag() && b.flag() {
        for i in 0..8 {
            if let Some(v) = b.optional(6) {
                match i {
                    0 => intra_delta = v,
                    4 => split_delta = v,
                    _ => {}
                }
            }
        }
    }
    let parts = 1 << b.number(2);
    let base = b.number(7);
    let deltas: [i32; 5] = std::array::from_fn(|_| b.optional(4).unwrap_or(0));
    for s in &mut segments {
        let q = if !segmented || !absolute { s.quant + base } else { s.quant };
        let pick = |t: &[i16; 128], d: i32| t[(q + d).clamp(0, 127) as usize] as i32;
        s.y = [pick(&DC_QUANT, deltas[0]), pick(&AC_QUANT, 0)];
        s.y2 = [pick(&DC_QUANT, deltas[1]) * 2, (pick(&AC_QUANT, deltas[2]) * 155 / 100).max(8)];
        s.uv = [pick(&DC_QUANT, deltas[3]).min(132), pick(&AC_QUANT, deltas[4])];
        s.filter = if !segmented || !absolute { s.filter + level } else { s.filter };
    }
    b.flag();
    let mut probs: Box<Coefficients> = Box::new(COEFFICIENTS);
    for (p, u) in probs.as_flattened_mut().iter_mut().flatten().zip(COEFFICIENT_UPDATES.as_flattened().iter().flatten())
    {
        for (p, u) in p.iter_mut().zip(u) {
            if b.bit(*u) {
                *p = b.number(8) as u8;
            }
        }
    }
    let skip = b.flag().then(|| b.number(8) as u8);

    // The coefficients are spread over several streams that take turns by row.
    let sizes = rest.get(..3 * (parts - 1)).ok_or(SHORT)?;
    let mut body = &rest[3 * (parts - 1)..];
    let mut streams = Vec::new();
    for s in sizes.chunks_exact(3) {
        let n = (s[0] as usize | (s[1] as usize) << 8 | (s[2] as usize) << 16).min(body.len());
        streams.push(Bool::new(&body[..n]));
        body = &body[n..];
    }
    streams.push(Bool::new(body));

    let (w, h) = (w as usize, h as usize);
    let (mw, mh) = (w.div_ceil(16), h.div_ceil(16));
    let stride = mw * 16;
    let mut f = Frame {
        planes: [Plane::new(stride, mh * 16), Plane::new(stride / 2, mh * 8), Plane::new(stride / 2, mh * 8)],
        above_modes: vec![B_DC; mw * 4],
        above: vec![[0; 9]; mw],
    };
    let mut filters = vec![Filter::default(); mw * mh];
    for my in 0..mh {
        let stream = &mut streams[my % parts];
        let mut left_modes = [B_DC; 4];
        let mut left = [0u8; 9];
        for mx in 0..mw {
            let s = match &tree {
                Some(p) if !b.bit(p[0]) => b.bit(p[1]) as usize,
                Some(p) => 2 + b.bit(p[2]) as usize,
                None => 0,
            };
            let s = &segments[s];
            let skipped = skip.is_some_and(|p| b.bit(p));
            let mode = if !b.bit(145) {
                SPLIT
            } else if !b.bit(156) {
                if b.bit(163) { VERTICAL } else { DC }
            } else if b.bit(128) {
                TRUE_MOTION
            } else {
                HORIZONTAL
            };
            let mut modes = [0u8; 16];
            let above_modes = &mut f.above_modes[mx * 4..][..4];
            for i in 0..16 {
                let (x, y) = (i % 4, i / 4);
                let m = match mode {
                    SPLIT => subblock_mode(&mut b, &SUBBLOCK_MODES[above_modes[x] as usize][left_modes[y] as usize]),
                    DC => B_DC,
                    VERTICAL => B_VE,
                    HORIZONTAL => B_HE,
                    _ => B_TM,
                };
                (modes[i], above_modes[x], left_modes[y]) = (m, m, m);
            }
            let uv_mode = if !b.bit(142) {
                DC
            } else if !b.bit(114) {
                VERTICAL
            } else if b.bit(183) {
                TRUE_MOTION
            } else {
                HORIZONTAL
            };
            let mut c = [[0i16; 16]; 24];
            let mut any = false;
            let above = &mut f.above[mx];
            if skipped {
                above[..8].fill(0);
                left[..8].fill(0);
                if mode != SPLIT {
                    (above[8], left[8]) = (0, 0);
                }
            } else {
                any = residue(stream, &probs, s, mode != SPLIT, &mut c, above, &mut left);
            }
            f.predict(mx, my, mode, &modes, uv_mode, &c, mx + 1 == mw);
            let mut l = s.filter + intra_delta + if mode == SPLIT { split_delta } else { 0 };
            l = l.clamp(0, 63);
            let mut interior = l;
            if sharpness > 0 {
                interior = (interior >> if sharpness > 4 { 2 } else { 1 }).min(9 - sharpness);
            }
            filters[my * mw + mx] = Filter { level: l, interior: interior.max(1), inner: any || mode == SPLIT };
        }
    }
    if level > 0 {
        for (i, k) in filters.iter().enumerate().filter(|(_, k)| k.level > 0) {
            smooth(&mut f.planes, i % mw, i / mw, k, simple);
        }
    }
    let [y, u, v] = f.planes.map(|p| p.data);
    Ok(Planes { width: w, height: h, stride, y, u, v })
}

fn subblock_mode(b: &mut Bool, p: &[u8; 9]) -> u8 {
    if !b.bit(p[0]) {
        B_DC
    } else if !b.bit(p[1]) {
        B_TM
    } else if !b.bit(p[2]) {
        B_VE
    } else if !b.bit(p[3]) {
        if !b.bit(p[4]) {
            B_HE
        } else if !b.bit(p[5]) {
            B_RD
        } else {
            B_VR
        }
    } else if !b.bit(p[6]) {
        B_LD
    } else if !b.bit(p[7]) {
        B_VL
    } else if !b.bit(p[8]) {
        B_HD
    } else {
        B_HU
    }
}

/// Reads all coefficients of a macroblock and says whether there are any.
/// `above` and `left` tell which neighbouring subblocks had some: four for luma,
/// two for each chroma plane and one for the block of averages.
fn residue(
    b: &mut Bool,
    probs: &Coefficients,
    s: &Segment,
    averages: bool,
    c: &mut [[i16; 16]; 24],
    above: &mut [u8; 9],
    left: &mut [u8; 9],
) -> bool {
    let mut any = false;
    let mut start = 0;
    if averages {
        let mut y2 = [0i16; 16];
        let n = block(b, &probs[1], above[8] + left[8], 0, s.y2, &mut y2);
        (above[8], left[8]) = ((n > 0) as u8, (n > 0) as u8);
        if n > 0 {
            for (c, v) in c.iter_mut().zip(inverse_wht(&y2)) {
                c[0] = v;
                any |= v != 0;
            }
        }
        start = 1;
    }
    let kind = if averages { &probs[0] } else { &probs[3] };
    for i in 0..16 {
        let (x, y) = (i % 4, i / 4);
        let n = block(b, kind, above[x] + left[y], start, s.y, &mut c[i]);
        any |= n > 0;
        (above[x], left[y]) = ((n > 0) as u8, (n > 0) as u8);
    }
    for i in 0..8 {
        let (x, y) = (4 + i / 4 * 2 + i % 2, 4 + i / 4 * 2 + i / 2 % 2);
        let n = block(b, &probs[2], above[x] + left[y], 0, s.uv, &mut c[16 + i]);
        any |= n > 0;
        (above[x], left[y]) = ((n > 0) as u8, (n > 0) as u8);
    }
    any
}

/// Reads the coefficients of a subblock; returns the position after the last or 0
/// if there are none.
fn block(b: &mut Bool, probs: &[[[u8; 11]; 3]; 8], ctx: u8, start: usize, quant: [i32; 2], c: &mut [i16; 16]) -> usize {
    let mut i = start;
    let mut p = &probs[BANDS[i] as usize][ctx as usize];
    while i < 16 {
        if !b.bit(p[0]) {
            return if i == start { 0 } else { i };
        }
        while !b.bit(p[1]) {
            i += 1;
            if i == 16 {
                return 16;
            }
            p = &probs[BANDS[i] as usize][0];
        }
        let mut next = 2;
        let v = if !b.bit(p[2]) {
            next = 1;
            1
        } else if !b.bit(p[3]) {
            if !b.bit(p[4]) { 2 } else { 3 + b.bit(p[5]) as i32 }
        } else if !b.bit(p[6]) {
            if !b.bit(p[7]) { 5 + b.bit(159) as i32 } else { 7 + 2 * b.bit(165) as i32 + b.bit(145) as i32 }
        } else {
            let hi = b.bit(p[8]);
            let k = 2 * hi as usize + b.bit(p[9 + hi as usize]) as usize;
            3 + (8 << k) + EXTRA[k].iter().fold(0, |v, &p| v << 1 | b.bit(p) as i32)
        };
        let v = if b.flag() { -v } else { v };
        c[ZIGZAG[i]] = (v * quant[(i > 0) as usize]) as i16;
        i += 1;
        p = &probs[BANDS[i] as usize][next];
    }
    16
}

fn inverse_wht(c: &[i16; 16]) -> [i16; 16] {
    let mut t = [0i32; 16];
    for i in 0..4 {
        let (a, b) = (c[i] as i32 + c[12 + i] as i32, c[4 + i] as i32 + c[8 + i] as i32);
        let (d, e) = (c[4 + i] as i32 - c[8 + i] as i32, c[i] as i32 - c[12 + i] as i32);
        (t[i], t[4 + i], t[8 + i], t[12 + i]) = (a + b, d + e, a - b, e - d);
    }
    let mut out = [0; 16];
    for i in (0..16).step_by(4) {
        let (a, b) = (t[i] + t[i + 3], t[i + 1] + t[i + 2]);
        let (d, e) = (t[i + 1] - t[i + 2], t[i] - t[i + 3]);
        for (o, v) in out[i..].iter_mut().zip([a + b, d + e, a - b, e - d]) {
            *o = ((v + 3) >> 3) as i16;
        }
    }
    out
}

/// Adds the inverse transform of a subblock to the prediction.
fn add_dct(c: &[i16; 16], out: &mut [u8], stride: usize) {
    if c.iter().all(|&v| v == 0) {
        return;
    }
    let line = |a: i32, b: i32, c: i32, d: i32| {
        let sin = |v: i32| (v * 35468) >> 16;
        let cos = |v: i32| v + ((v * 20091) >> 16);
        let (e, f) = (a + c, a - c);
        let (g, h) = (sin(b) - cos(d), cos(b) + sin(d));
        [e + h, f + g, f - g, e - h]
    };
    let mut t = [0i32; 16];
    for i in 0..4 {
        let v = line(c[i] as i32, c[4 + i] as i32, c[8 + i] as i32, c[12 + i] as i32);
        for y in 0..4 {
            t[y * 4 + i] = v[y];
        }
    }
    for y in 0..4 {
        let v = line(t[y * 4], t[y * 4 + 1], t[y * 4 + 2], t[y * 4 + 3]);
        for (o, v) in out[y * stride..][..4].iter_mut().zip(v) {
            *o = (*o as i32 + ((v + 4) >> 3)).clamp(0, 255) as u8;
        }
    }
}

struct Plane {
    data: Vec<u8>,
    stride: usize,
}

impl Plane {
    fn new(stride: usize, h: usize) -> Plane {
        Plane { data: vec![0; stride * h], stride }
    }

    /// Predicts a square block at pixel `x`, `y` from its neighbours.
    fn predict<const N: usize>(&mut self, x: usize, y: usize, mode: u8) {
        let s = self.stride;
        let at = y * s + x;
        let above: [u8; N] = std::array::from_fn(|i| if y > 0 { self.data[at - s + i] } else { 127 });
        let left: [u8; N] = std::array::from_fn(|i| if x > 0 { self.data[at + i * s - 1] } else { 129 });
        let average = || {
            let sum = |v: &[u8; N]| v.iter().map(|&v| v as usize).sum::<usize>();
            match (y > 0, x > 0) {
                (true, true) => (sum(&above) + sum(&left) + N) / (2 * N),
                (true, false) => (sum(&above) + N / 2) / N,
                (false, true) => (sum(&left) + N / 2) / N,
                _ => 128,
            }
        };
        let corner = self.corner(x, y);
        let dc = if mode == DC { average() as u8 } else { 0 };
        for (i, row) in self.data[at..].chunks_mut(s).take(N).enumerate() {
            let row = &mut row[..N];
            match mode {
                DC => row.fill(dc),
                VERTICAL => row.copy_from_slice(&above),
                HORIZONTAL => row.fill(left[i]),
                _ => {
                    for (o, a) in row.iter_mut().zip(above) {
                        *o = (left[i] as i32 + a as i32 - corner).clamp(0, 255) as u8;
                    }
                }
            }
        }
    }

    fn corner(&self, x: usize, y: usize) -> i32 {
        match (x, y) {
            (_, 0) => 127,
            (0, _) => 129,
            _ => self.data[(y - 1) * self.stride + x - 1] as i32,
        }
    }

    /// Predicts a subblock; `right` are the four pixels above and to the right.
    fn predict_subblock(&mut self, x: usize, y: usize, mode: u8, right: [u8; 4]) {
        let s = self.stride;
        let at = y * s + x;
        // The edge from the lower left over the corner to the upper right.
        let mut e = [0i32; 13];
        for i in 0..4 {
            e[3 - i] = if x > 0 { self.data[at + i * s - 1] as i32 } else { 129 };
            e[5 + i] = if y > 0 { self.data[at - s + i] as i32 } else { 127 };
            e[9 + i] = right[i] as i32;
        }
        e[4] = self.corner(x, y);
        let avg3 = |i: usize| ((e[i - 1] + 2 * e[i] + e[i + 1] + 2) >> 2) as u8;
        let avg2 = |i: usize| ((e[i] + e[i + 1] + 1) >> 1) as u8;
        let mut p = [[0u8; 4]; 4];
        // Fills a diagonal pattern from a function of row and column.
        let mut fill = |f: &dyn Fn(usize, usize) -> u8| {
            for (y, row) in p.iter_mut().enumerate() {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = f(y, x);
                }
            }
        };
        match mode {
            B_DC => {
                let v = ((e[..4].iter().sum::<i32>() + e[5..9].iter().sum::<i32>() + 4) >> 3) as u8;
                fill(&|_, _| v);
            }
            B_TM => fill(&|y, x| (e[3 - y] + e[5 + x] - e[4]).clamp(0, 255) as u8),
            B_VE => fill(&|_, x| avg3(5 + x)),
            B_HE => fill(&|y, _| if y == 3 { ((e[1] + 3 * e[0] + 2) >> 2) as u8 } else { avg3(3 - y) }),
            B_LD => fill(&|y, x| if x + y == 6 { ((e[11] + 3 * e[12] + 2) >> 2) as u8 } else { avg3(6 + x + y) }),
            B_RD => fill(&|y, x| avg3(4 + x - y)),
            B_VR => fill(&|y, x| match (y, x) {
                (3, 0) => avg3(2),
                (2, 0) => avg3(3),
                (y, x) if y % 2 == 0 => avg2(4 + x - y / 2),
                (y, x) => avg3(4 + x - y / 2),
            }),
            B_VL => fill(&|y, x| match (y, x) {
                (2, 3) => avg3(10),
                (3, 3) => avg3(11),
                (y, x) if y % 2 == 0 => avg2(5 + x + y / 2),
                (y, x) => avg3(6 + x + y / 2),
            }),
            B_HD => fill(&|y, x| match (y, x) {
                (0, 2) => avg3(5),
                (0, 3) => avg3(6),
                (y, x) if x % 2 == 0 => avg2(3 + x / 2 - y),
                (y, x) => avg3(4 + x / 2 - y),
            }),
            _ => fill(&|y, x| match 2 * y + x {
                5 => ((e[1] + 3 * e[0] + 2) >> 2) as u8,
                i if i > 5 => e[0] as u8,
                i if i % 2 == 0 => avg2(2 - i / 2),
                i => avg3(2 - i / 2),
            }),
        }
        for (row, p) in self.data[at..].chunks_mut(s).zip(p) {
            row[..4].copy_from_slice(&p);
        }
    }
}

struct Frame {
    planes: [Plane; 3],
    above_modes: Vec<u8>,
    above: Vec<[u8; 9]>,
}

impl Frame {
    fn predict(&mut self, mx: usize, my: usize, mode: u8, modes: &[u8; 16], uv: u8, c: &[[i16; 16]; 24], last: bool) {
        let (x, y) = (mx * 16, my * 16);
        let p = &mut self.planes[0];
        let s = p.stride;
        if mode == SPLIT {
            // What lies above and to the right of the macroblock serves all of its
            // rows; it does not exist yet further down.
            let mut beyond = [127u8; 4];
            if my > 0 {
                let row = &p.data[(y - 1) * s..][..s];
                beyond = if last { [row[x + 15]; 4] } else { std::array::from_fn(|i| row[x + 16 + i]) };
            }
            for i in 0..16 {
                let (bx, by) = (x + i % 4 * 4, y + i / 4 * 4);
                let right = if i % 4 == 3 {
                    beyond
                } else if by == 0 {
                    [127; 4]
                } else {
                    std::array::from_fn(|k| p.data[(by - 1) * s + bx + 4 + k])
                };
                p.predict_subblock(bx, by, modes[i], right);
                add_dct(&c[i], &mut p.data[by * s + bx..], s);
            }
        } else {
            p.predict::<16>(x, y, mode);
            for i in 0..16 {
                add_dct(&c[i], &mut p.data[(y + i / 4 * 4) * s + x + i % 4 * 4..], s);
            }
        }
        for (k, p) in self.planes[1..].iter_mut().enumerate() {
            let (x, y, s) = (x / 2, y / 2, p.stride);
            p.predict::<8>(x, y, uv);
            for i in 0..4 {
                add_dct(&c[16 + k * 4 + i], &mut p.data[(y + i / 2 * 4) * s + x + i % 2 * 4..], s);
            }
        }
    }
}

// ---- smoothing of block edges --------------------------------------------------

fn clamp(v: i32) -> i32 {
    v.clamp(-128, 127)
}

fn smooth(planes: &mut [Plane; 3], mx: usize, my: usize, f: &Filter, simple: bool) {
    let inner = f.level * 2 + f.interior;
    let outer = inner + 4;
    let hev = (f.level >= 15) as i32 + (f.level >= 40) as i32;
    for (k, p) in planes.iter_mut().enumerate() {
        if simple && k > 0 {
            break;
        }
        let n = if k == 0 { 16 } else { 8 };
        let s = p.stride;
        let at = my * n * s + mx * n;
        let d = &mut p.data;
        let mut edge = |at: usize, step: usize, along: usize, limit: i32, whole: bool| {
            for i in 0..n {
                let at = at + i * along;
                if simple {
                    simple_edge(d, at, step, limit);
                } else {
                    normal_edge(d, at, step, limit, f.interior, hev, whole);
                }
            }
        };
        if mx > 0 {
            edge(at, 1, s, outer, true);
        }
        if f.inner {
            (4..n).step_by(4).for_each(|i| edge(at + i, 1, s, inner, false));
        }
        if my > 0 {
            edge(at, s, 1, outer, true);
        }
        if f.inner {
            (4..n).step_by(4).for_each(|i| edge(at + i * s, s, 1, inner, false));
        }
    }
}

/// Moves the two pixels at the edge towards each other; returns by how much.
fn adjust(d: &mut [u8], at: usize, step: usize, outer: bool) -> i32 {
    let g = |i: usize| d[i] as i32 - 128;
    let (p1, p0, q0, q1) = (g(at - 2 * step), g(at - step), g(at), g(at + step));
    let a = clamp(if outer { clamp(p1 - q1) } else { 0 } + 3 * (q0 - p0));
    let (f, b) = (clamp(a + 4) >> 3, clamp(a + 3) >> 3);
    d[at] = (clamp(q0 - f) + 128) as u8;
    d[at - step] = (clamp(p0 + b) + 128) as u8;
    f
}

fn simple_edge(d: &mut [u8], at: usize, step: usize, limit: i32) {
    let g = |i: usize| d[i] as i32;
    let (p1, p0, q0, q1) = (g(at - 2 * step), g(at - step), g(at), g(at + step));
    if (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 <= limit {
        adjust(d, at, step, true);
    }
}

#[inline]
fn normal_edge(d: &mut [u8], at: usize, step: usize, limit: i32, interior: i32, hev: i32, whole: bool) {
    let p: [i32; 4] = std::array::from_fn(|i| d[at - (i + 1) * step] as i32);
    let q: [i32; 4] = std::array::from_fn(|i| d[at + i * step] as i32);
    let calm = |v: &[i32; 4]| v.windows(2).all(|w| (w[0] - w[1]).abs() <= interior);
    if (p[0] - q[0]).abs() * 2 + (p[1] - q[1]).abs() / 2 > limit || !calm(&p) || !calm(&q) {
        return;
    }
    let sharp = (p[1] - p[0]).abs() > hev || (q[1] - q[0]).abs() > hev;
    if sharp {
        adjust(d, at, step, true);
    } else if whole {
        let w = clamp(clamp(p[1] - q[1]) + 3 * (q[0] - p[0]));
        for (i, k) in [27, 18, 9].into_iter().enumerate() {
            let a = clamp((k * w + 63) >> 7);
            d[at + i * step] = (clamp(q[i] - 128 - a) + 128) as u8;
            d[at - (i + 1) * step] = (clamp(p[i] - 128 + a) + 128) as u8;
        }
    } else {
        let a = (adjust(d, at, step, false) + 1) >> 1;
        d[at + step] = (clamp(q[1] - 128 - a) + 128) as u8;
        d[at - 2 * step] = (clamp(p[1] - 128 + a) + 128) as u8;
    }
}

// ---- conversion ----------------------------------------------------------------

fn pixel(y: u8, u: i32, v: i32) -> u32 {
    let hi = |v: i32, k: i32| (v * k) >> 8;
    let y = hi(y as i32, 19077);
    let clip = |v: i32| (v >> 6).clamp(0, 255) as u8;
    let r = clip(y + hi(v, 26149) - 14234);
    let g = clip(y - hi(u, 6419) - hi(v, 13320) + 8708);
    let b = clip(y + hi(u, 33050) - 17685);
    u32::from_le_bytes([r, g, b, 255])
}

impl Planes {
    /// Colours of all pixels, with the chroma planes interpolated.
    pub fn to_pixels(&self) -> Vec<u32> {
        let (w, h) = (self.width, self.height);
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let near = (y / 2).min(ch - 1);
            let far = if y % 2 == 0 { near.saturating_sub(1) } else { (near + 1).min(ch - 1) };
            let row = |p: &'_ [u8], y: usize| y * self.stride / 2..y * self.stride / 2 + cw.min(p.len());
            let rows = [&self.u, &self.v].map(|p| (&p[row(p, near)], &p[row(p, far)]));
            let luma = &self.y[y * self.stride..][..w];
            for (x, &l) in luma.iter().enumerate() {
                let i = x / 2;
                let j = if x % 2 == 0 { i.wrapping_sub(1) } else { i + 1 };
                let c = rows.map(|(near, far)| {
                    let g = |r: &[u8], i: usize| r[i] as i32;
                    // At the left and right border there is no neighbour.
                    if j >= cw {
                        return (3 * g(near, i) + g(far, i) + 2) >> 2;
                    }
                    let (a, b, c, d) = (g(near, i), g(near, j), g(far, i), g(far, j));
                    let sum = a + b + c + d + 8;
                    ((sum + 2 * (b + c)) / 8 + a) >> 1
                });
                out.push(pixel(l, c[0], c[1]));
            }
        }
        out
    }
}
