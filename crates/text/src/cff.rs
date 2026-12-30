//! PostScript outlines: the `CFF` and `CFF2` tables.

use crate::data::*;
use crate::var::Scalars;
use tb_gfx::{Path, Point, pt};

/// A list of byte strings.
#[derive(Clone, Copy, Debug, Default)]
struct Index {
    /// Position of the offsets; the data starts one byte before `data + 1`.
    offsets: usize,
    count: usize,
    size: usize,
    data: usize,
    end: usize,
}

impl Index {
    fn new(d: &[u8], at: usize, wide: bool) -> Self {
        let (count, header) = if wide { (u32(d, at) as usize, 4) } else { (u16(d, at) as usize, 2) };
        if count == 0 || at >= d.len() || count > d.len() {
            return Self { end: at + header, ..Default::default() };
        }
        let size = u8(d, at + header) as usize;
        let offsets = at + header + 1;
        let data = offsets + (count + 1) * size - 1;
        let end = data + uint(d, offsets + count * size, size.min(4)) as usize;
        Self { offsets, count, size: size.min(4), data, end }
    }
    fn get<'a>(&self, d: &'a [u8], i: usize) -> &'a [u8] {
        if i >= self.count {
            return &[];
        }
        let at = |i: usize| self.data + uint(d, self.offsets + i * self.size, self.size) as usize;
        d.get(at(i)..at(i + 1)).unwrap_or(&[])
    }
}

/// The settings a group of glyphs shares.
#[derive(Clone, Copy, Debug, Default)]
struct Private {
    subrs: Index,
    default_width: f32,
    nominal_width: f32,
    /// Which regions of the variation store `blend` uses at first.
    vsindex: u16,
}

#[derive(Debug, Default)]
pub(crate) struct Cff {
    charstrings: Index,
    global: Index,
    privates: Vec<Private>,
    /// Which of `privates` a glyph uses; 0 if there is only one.
    select: usize,
    matrix: Option<[f32; 6]>,
    /// Position of the variation store in CFF2.
    store: usize,
    pub v2: bool,
    /// Glyphs by the codes of the standard encoding, for accented letters.
    charset: usize,
}

/// Reads the numbers and operators of a dictionary.
fn dict(d: &[u8], mut f: impl FnMut(u16, &[f32])) {
    let mut args: Vec<f32> = Vec::new();
    let mut at = 0;
    while at < d.len() {
        let b = d[at];
        at += 1;
        match b {
            12 => {
                f(0xc00 | u8(d, at) as u16, &args);
                at += 1;
                args.clear();
            }
            0..=27 => {
                f(b as u16, &args);
                args.clear();
            }
            28 => {
                args.push(i16(d, at) as f32);
                at += 2;
            }
            29 => {
                args.push(u32(d, at) as i32 as f32);
                at += 4;
            }
            30 => {
                let mut text = String::new();
                'number: while at < d.len() {
                    let b = d[at];
                    at += 1;
                    for n in [b >> 4, b & 15] {
                        match n {
                            0..=9 => text.push((b'0' + n) as char),
                            10 => text.push('.'),
                            11 => text.push('E'),
                            12 => text.push_str("E-"),
                            14 => text.push('-'),
                            _ => break 'number,
                        }
                    }
                }
                args.push(text.parse().unwrap_or(0.0));
            }
            32..=246 => args.push(b as f32 - 139.0),
            247..=250 => {
                args.push((b as f32 - 247.0) * 256.0 + u8(d, at) as f32 + 108.0);
                at += 1;
            }
            251..=254 => {
                args.push(-(b as f32 - 251.0) * 256.0 - u8(d, at) as f32 - 108.0);
                at += 1;
            }
            _ => {}
        }
        if args.len() > 513 {
            return;
        }
    }
}

impl Cff {
    pub fn parse(d: &[u8]) -> Option<Self> {
        let v2 = u8(d, 0) == 2;
        let header = u8(d, 2) as usize;
        let mut cff = Self { v2, ..Default::default() };
        let top: &[u8];
        if v2 {
            let size = u16(d, 3) as usize;
            top = slice(d, header, size);
            cff.global = Index::new(d, header + size, true);
        } else {
            let names = Index::new(d, header, false);
            let tops = Index::new(d, names.end, false);
            top = tops.get(d, 0);
            let strings = Index::new(d, tops.end, false);
            cff.global = Index::new(d, strings.end, false);
        }
        let (mut fonts, mut select, mut private) = (0, 0, (0, 0));
        let mut charstrings = 0;
        dict(top, |op, args| {
            let arg = |i: usize| args.get(i).copied().unwrap_or(0.0);
            match op {
                15 => cff.charset = arg(0) as usize,
                17 => charstrings = arg(0) as usize,
                18 => private = (arg(0) as usize, arg(1) as usize),
                24 => cff.store = arg(0) as usize,
                0xc07 => cff.matrix = Some([arg(0), arg(1), arg(2), arg(3), arg(4), arg(5)]),
                0xc24 => fonts = arg(0) as usize,
                0xc25 => select = arg(0) as usize,
                _ => {}
            }
        });
        if charstrings == 0 {
            return None;
        }
        cff.charstrings = Index::new(d, charstrings, v2);
        cff.select = select;
        let read = |(size, at): (usize, usize)| {
            let mut p = Private::default();
            dict(slice(d, at, size), |op, args| {
                let arg = args.first().copied().unwrap_or(0.0);
                match op {
                    19 => p.subrs = Index::new(d, at + arg as usize, v2),
                    20 => p.default_width = arg,
                    21 => p.nominal_width = arg,
                    22 => p.vsindex = arg as u16,
                    _ => {}
                }
            });
            p
        };
        if fonts != 0 {
            let fonts = Index::new(d, fonts, v2);
            for i in 0..fonts.count.min(256) {
                let mut private = (0, 0);
                dict(fonts.get(d, i), |op, args| {
                    if let (18, &[size, at, ..]) = (op, args) {
                        private = (size as usize, at as usize);
                    }
                    if let (0xc07, &[a, b, c, e, x, y, ..], None) = (op, args, cff.matrix) {
                        cff.matrix = Some([a, b, c, e, x, y]);
                    }
                });
                cff.privates.push(read(private));
            }
        } else {
            cff.privates.push(read(private));
        }
        Some(cff)
    }

    pub fn glyph_count(&self) -> usize {
        self.charstrings.count
    }

    fn private(&self, d: &[u8], glyph: u16) -> Private {
        let at = self.select;
        let index = if at == 0 {
            0
        } else {
            match u8(d, at) {
                0 => u8(d, at + 1 + glyph as usize) as usize,
                3 => {
                    let count = u16(d, at + 1) as usize;
                    let first = |i: usize| u16(d, at + 3 + i * 3);
                    let (mut lo, mut hi) = (0, count);
                    while lo + 1 < hi {
                        let mid = (lo + hi) / 2;
                        if first(mid) <= glyph { lo = mid } else { hi = mid }
                    }
                    u8(d, at + 5 + lo * 3) as usize
                }
                4 => {
                    let count = u32(d, at + 1) as usize;
                    let first = |i: usize| u32(d, at + 5 + i * 6);
                    let (mut lo, mut hi) = (0, count.min(d.len()));
                    while lo + 1 < hi {
                        let mid = (lo + hi) / 2;
                        if first(mid) <= glyph as u32 { lo = mid } else { hi = mid }
                    }
                    u16(d, at + 9 + lo * 6) as usize
                }
                _ => 0,
            }
        };
        self.privates.get(index).copied().unwrap_or_default()
    }

    /// The store of deltas of a variable font.
    pub fn store<'a>(&self, d: &'a [u8]) -> &'a [u8] {
        if self.store == 0 { &[] } else { from(d, self.store + 2) }
    }

    /// The outline in font units with the y axis pointing up.
    pub fn outline(&self, d: &[u8], glyph: u16, scalars: &Scalars, units: f32) -> Path {
        let mut run = Interpreter {
            cff: self,
            d,
            private: self.private(d, glyph),
            stack: Vec::with_capacity(48),
            path: Path::new(),
            at: pt(0.0, 0.0),
            open: false,
            hints: 0,
            width_seen: self.v2,
            steps: 0,
            scalars,
            factors: None,
            saved: [0.0; 32],
        };
        run.call(self.charstrings.get(d, glyph as usize), 0);
        if run.open {
            run.path.close();
        }
        let mut path = run.path;
        if let Some([a, b, c, e, x, y]) = self.matrix {
            let m = [a * units, b * units, c * units, e * units, x * units, y * units];
            if m != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] && m[0] != 0.0 {
                path = path.transform(&tb_gfx::Transform::new(m[0], m[1], m[2], m[3], m[4], m[5]));
            }
        }
        path
    }

    /// The glyph for a code of the standard encoding.
    fn standard_glyph(&self, d: &[u8], code: usize) -> u16 {
        // Strings 1 to 149 follow the order of the encoding with gaps.
        let sid = match code {
            32..=126 => code - 31,
            161..=175 => code - 65,
            177..=180 => code - 66,
            182..=189 => code - 67,
            191 => 123,
            193..=200 => code - 69,
            202 | 203 => code - 70,
            205..=208 => code - 71,
            225 => 138,
            227 => 139,
            232..=235 => code - 92,
            241 => 144,
            245 => 145,
            248..=251 => code - 102,
            _ => 0,
        } as u16;
        if self.charset <= 2 {
            return sid;
        }
        let at = self.charset;
        let count = self.charstrings.count;
        match u8(d, at) {
            0 => (1..count).find(|&g| u16(d, at + 1 + (g - 1) * 2) == sid).unwrap_or(0) as u16,
            format => {
                let (mut g, mut at) = (1, at + 1);
                while g < count && at < d.len() {
                    let first = u16(d, at);
                    let left = if format == 1 { u8(d, at + 2) as u16 } else { u16(d, at + 2) };
                    if sid >= first && sid - first <= left {
                        return (g + (sid - first) as usize) as u16;
                    }
                    g += left as usize + 1;
                    at += if format == 1 { 3 } else { 4 };
                }
                0
            }
        }
    }
}

struct Interpreter<'a> {
    cff: &'a Cff,
    d: &'a [u8],
    private: Private,
    stack: Vec<f32>,
    path: Path,
    at: Point,
    open: bool,
    hints: usize,
    width_seen: bool,
    steps: usize,
    scalars: &'a Scalars,
    /// Factors for `blend`.
    factors: Option<Vec<f32>>,
    saved: [f32; 32],
}

impl Interpreter<'_> {
    fn arg(&self, i: usize) -> f32 {
        self.stack.get(i).copied().unwrap_or(0.0)
    }
    /// The width may precede the arguments of the first operator.
    fn width(&mut self, extra: bool) {
        if !self.width_seen {
            self.width_seen = true;
            if extra && !self.stack.is_empty() {
                self.stack.remove(0);
            }
        }
    }
    fn move_by(&mut self, dx: f32, dy: f32) {
        if self.open {
            self.path.close();
        }
        self.at = self.at + pt(dx, dy);
        self.path.move_to(self.at);
        self.open = true;
    }
    fn line_by(&mut self, dx: f32, dy: f32) {
        self.at = self.at + pt(dx, dy);
        self.path.line_to(self.at);
    }
    fn curve_by(&mut self, c: [f32; 6]) {
        let a = self.at + pt(c[0], c[1]);
        let b = a + pt(c[2], c[3]);
        self.at = b + pt(c[4], c[5]);
        self.path.cubic_to(a, b, self.at);
    }

    /// Runs a program. Returns true once the glyph is complete.
    fn call(&mut self, code: &[u8], depth: usize) -> bool {
        if depth > 12 {
            return true;
        }
        let mut i = 0;
        while i < code.len() {
            self.steps += 1;
            if self.steps > 1_000_000 || self.stack.len() > 600 {
                return true;
            }
            let b = code[i];
            i += 1;
            match b {
                28 => {
                    self.stack.push(i16(code, i) as f32);
                    i += 2;
                    continue;
                }
                32..=246 => {
                    self.stack.push(b as f32 - 139.0);
                    continue;
                }
                247..=250 => {
                    self.stack.push((b as f32 - 247.0) * 256.0 + u8(code, i) as f32 + 108.0);
                    i += 1;
                    continue;
                }
                251..=254 => {
                    self.stack.push(-(b as f32 - 251.0) * 256.0 - u8(code, i) as f32 - 108.0);
                    i += 1;
                    continue;
                }
                255 => {
                    self.stack.push(fixed(code, i));
                    i += 4;
                    continue;
                }
                10 | 29 => {
                    let subrs = if b == 10 { self.private.subrs } else { self.cff.global };
                    let bias = match subrs.count {
                        0..=1239 => 107,
                        1240..=33899 => 1131,
                        _ => 32768,
                    };
                    let n = self.stack.pop().unwrap_or(0.0) as i32 + bias;
                    if n >= 0 && self.call(subrs.get(self.d, n as usize), depth + 1) {
                        return true;
                    }
                    continue;
                }
                11 => return false,
                14 => {
                    self.width(matches!(self.stack.len(), 1 | 5));
                    if self.stack.len() >= 4 && depth < 11 {
                        self.accented(depth);
                    }
                    return true;
                }
                15 => {
                    self.private.vsindex = self.stack.pop().unwrap_or(0.0) as u16;
                    self.factors = None;
                }
                16 => {
                    self.blend();
                    continue;
                }
                1 | 3 | 18 | 23 => {
                    self.width(self.stack.len() % 2 == 1);
                    self.hints += self.stack.len() / 2;
                }
                19 | 20 => {
                    self.width(self.stack.len() % 2 == 1);
                    self.hints += self.stack.len() / 2;
                    i += self.hints.div_ceil(8);
                }
                21 => {
                    self.width(self.stack.len() > 2);
                    self.move_by(self.arg(0), self.arg(1));
                }
                22 => {
                    self.width(self.stack.len() > 1);
                    self.move_by(self.arg(0), 0.0);
                }
                4 => {
                    self.width(self.stack.len() > 1);
                    self.move_by(0.0, self.arg(0));
                }
                _ => self.draw(b, code, &mut i),
            }
            self.stack.clear();
        }
        // The programs of CFF2 have no operator for their end.
        depth == 0
    }

    fn draw(&mut self, op: u8, code: &[u8], i: &mut usize) {
        let s = std::mem::take(&mut self.stack);
        match op {
            5 => s.chunks_exact(2).for_each(|c| self.line_by(c[0], c[1])),
            6 | 7 => {
                for (k, &v) in s.iter().enumerate() {
                    if (k % 2 == 0) == (op == 6) { self.line_by(v, 0.0) } else { self.line_by(0.0, v) }
                }
            }
            8 => s.chunks_exact(6).for_each(|c| self.curve_by([c[0], c[1], c[2], c[3], c[4], c[5]])),
            24 => {
                let n = s.len().saturating_sub(2) / 6 * 6;
                s[..n].chunks_exact(6).for_each(|c| self.curve_by([c[0], c[1], c[2], c[3], c[4], c[5]]));
                if let Some(&[x, y]) = s.get(n..n + 2) {
                    self.line_by(x, y);
                }
            }
            25 => {
                let n = s.len().saturating_sub(6) / 2 * 2;
                s[..n].chunks_exact(2).for_each(|c| self.line_by(c[0], c[1]));
                if let Some(&[a, b, c, d, e, f]) = s.get(n..n + 6) {
                    self.curve_by([a, b, c, d, e, f]);
                }
            }
            26 | 27 => {
                let odd = s.len() % 4;
                let mut first = if odd == 1 { s[0] } else { 0.0 };
                for c in s[usize::from(odd == 1)..].chunks_exact(4) {
                    if op == 26 {
                        self.curve_by([first, c[0], c[1], c[2], 0.0, c[3]]);
                    } else {
                        self.curve_by([c[0], first, c[1], c[2], c[3], 0.0]);
                    }
                    first = 0.0;
                }
            }
            30 | 31 => {
                let mut horizontal = op == 31;
                let n = s.len() / 4;
                for (k, c) in s.chunks_exact(4).enumerate() {
                    let last = if k + 1 == n && s.len() % 4 == 1 { s[s.len() - 1] } else { 0.0 };
                    if horizontal {
                        self.curve_by([c[0], 0.0, c[1], c[2], last, c[3]]);
                    } else {
                        self.curve_by([0.0, c[0], c[1], c[2], c[3], last]);
                    }
                    horizontal = !horizontal;
                }
            }
            12 => {
                let op = u8(code, *i);
                *i += 1;
                self.stack = s;
                self.escape(op);
            }
            _ => {}
        }
    }

    fn escape(&mut self, op: u8) {
        let s = std::mem::take(&mut self.stack);
        let a = |i: usize| s.get(i).copied().unwrap_or(0.0);
        match op {
            // Two curves that may be drawn as a line at small sizes.
            35 => {
                self.curve_by([a(0), a(1), a(2), a(3), a(4), a(5)]);
                self.curve_by([a(6), a(7), a(8), a(9), a(10), a(11)]);
            }
            34 => {
                self.curve_by([a(0), 0.0, a(1), a(2), a(3), 0.0]);
                self.curve_by([a(4), 0.0, a(5), -a(2), a(6), 0.0]);
            }
            36 => {
                self.curve_by([a(0), a(1), a(2), a(3), a(4), 0.0]);
                self.curve_by([a(5), 0.0, a(6), a(7), a(8), -(a(1) + a(3) + a(7))]);
            }
            37 => {
                let dx = a(0) + a(2) + a(4) + a(6) + a(8);
                let dy = a(1) + a(3) + a(5) + a(7) + a(9);
                self.curve_by([a(0), a(1), a(2), a(3), a(4), a(5)]);
                let (x, y) = if dx.abs() > dy.abs() { (a(10), -dy) } else { (-dx, a(10)) };
                self.curve_by([a(6), a(7), a(8), a(9), x, y]);
            }
            _ => {
                self.stack = s;
                self.arithmetic(op);
            }
        }
    }

    /// Calculations, which hardly any font uses.
    fn arithmetic(&mut self, op: u8) {
        let mut pop = || self.stack.pop().unwrap_or(0.0);
        let v = match op {
            9 => pop().abs(),
            10 => pop() + pop(),
            11 => -pop() + pop(),
            12 => {
                let b = pop();
                pop() / if b == 0.0 { 1.0 } else { b }
            }
            14 => -pop(),
            15 => f32::from(pop() == pop()),
            18 => {
                pop();
                return;
            }
            20 => {
                let (i, v) = (pop(), pop());
                if let Some(s) = self.saved.get_mut(i as usize) {
                    *s = v;
                }
                return;
            }
            21 => {
                let i = pop();
                self.saved.get(i as usize).copied().unwrap_or(0.0)
            }
            22 => {
                let (v2, v1, s2, s1) = (pop(), pop(), pop(), pop());
                if v1 <= v2 { s1 } else { s2 }
            }
            24 => pop() * pop(),
            26 => pop().max(0.0).sqrt(),
            27 => {
                let v = pop();
                self.stack.push(v);
                v
            }
            28 => {
                let (b, a) = (pop(), pop());
                self.stack.push(b);
                a
            }
            _ => return,
        };
        self.stack.push(v);
    }

    /// An accented letter made of two glyphs.
    fn accented(&mut self, depth: usize) {
        let n = self.stack.len();
        let [dx, dy, base, accent] = [n - 4, n - 3, n - 2, n - 1].map(|i| self.stack[i]);
        for (code, at) in [(base, pt(0.0, 0.0)), (accent, pt(dx, dy))] {
            let glyph = self.cff.standard_glyph(self.d, code as usize);
            if self.open {
                self.path.close();
                self.open = false;
            }
            self.stack.clear();
            self.at = at;
            self.hints = 0;
            self.width_seen = false;
            let code = self.cff.charstrings.get(self.d, glyph as usize);
            self.call(code, depth + 2);
        }
    }

    fn blend(&mut self) {
        let cff = self.cff;
        let factors =
            self.factors.get_or_insert_with(|| self.scalars.of_block(cff.store(self.d), self.private.vsindex));
        let n = self.stack.pop().unwrap_or(0.0).max(0.0) as usize;
        let k = factors.len();
        let Some(from) = self.stack.len().checked_sub(n * (k + 1)) else { return };
        for i in 0..n {
            for (r, f) in factors.iter().enumerate() {
                self.stack[from + i] += self.stack[from + n + i * k + r] * f;
            }
        }
        self.stack.truncate(from + n);
    }
}
