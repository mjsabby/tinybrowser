//! JPEG images: baseline and progressive, with Huffman coding.
//!
//! The arithmetic follows the reference implementation, so that decoded pixels
//! are the same as those of other programs.

use crate::*;

const BAD: Error = Error("damaged JPEG image");
const SHORT: Error = Error("JPEG image ends too early");

pub(crate) const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

const FAST: u32 = 9;

struct Huffman {
    /// Length and symbol for all codes of up to `FAST` bits.
    fast: Vec<(u8, u8)>,
    /// First code beyond each length, aligned to 16 bits.
    limit: [u32; 18],
    /// What to subtract from a code to get the position of its symbol.
    offset: [i32; 17],
    symbols: Vec<u8>,
}

impl Huffman {
    fn new(counts: &[u8], symbols: &[u8]) -> Result<Huffman, Error> {
        let mut h =
            Huffman { fast: vec![(0, 0); 1 << FAST], limit: [0; 18], offset: [0; 17], symbols: symbols.to_vec() };
        let (mut code, mut i) = (0u32, 0usize);
        for len in 1..=16u32 {
            h.offset[len as usize] = i as i32 - code as i32;
            for _ in 0..counts[len as usize - 1] {
                if code >= 1 << len {
                    return Err(BAD);
                }
                if len <= FAST {
                    let first = (code << (FAST - len)) as usize;
                    h.fast[first..first + (1 << (FAST - len))].fill((len as u8, symbols[i]));
                }
                code += 1;
                i += 1;
            }
            h.limit[len as usize] = code << (16 - len);
            code <<= 1;
        }
        h.limit[17] = u32::MAX;
        Ok(h)
    }
}

/// Reads the entropy-coded data, highest bit first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u64,
    count: u32,
    /// A marker was reached; only zeros follow.
    ended: bool,
}

impl Bits<'_> {
    fn refill(&mut self) {
        while self.count <= 56 {
            let mut byte = 0;
            if !self.ended {
                match self.data.get(self.at) {
                    Some(0xff) => {
                        if self.data.get(self.at + 1) == Some(&0) {
                            byte = 0xff;
                            self.at += 2;
                        } else {
                            self.ended = true;
                        }
                    }
                    Some(&b) => {
                        byte = b;
                        self.at += 1;
                    }
                    None => self.ended = true,
                }
            }
            self.buffer |= (byte as u64) << (56 - self.count);
            self.count += 8;
        }
    }
    #[inline]
    fn take(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        if self.count < n {
            self.refill();
        }
        let v = (self.buffer >> (64 - n)) as i32;
        self.buffer <<= n;
        self.count -= n;
        v
    }
    /// A number of `n` bits whose highest tells the sign.
    #[inline]
    fn signed(&mut self, n: u32) -> i32 {
        let v = self.take(n);
        if n > 0 && v < 1 << (n - 1) { v - (1 << n) + 1 } else { v }
    }
    #[inline]
    fn symbol(&mut self, h: &Huffman) -> Result<u8, Error> {
        if self.count < 16 {
            self.refill();
        }
        let (len, s) = h.fast[(self.buffer >> (64 - FAST)) as usize];
        if len > 0 {
            self.buffer <<= len;
            self.count -= len as u32;
            return Ok(s);
        }
        let v = (self.buffer >> 48) as u32;
        let len = (FAST as usize + 1..=17).find(|&l| v < h.limit[l]).unwrap_or(17);
        if len > 16 {
            return Err(BAD);
        }
        self.buffer <<= len;
        self.count -= len as u32;
        let i = (v >> (16 - len)) as i32 + h.offset[len];
        h.symbols.get(i as usize).copied().ok_or(BAD)
    }
    /// Continues after a restart marker, if there is one.
    fn restart(&mut self) {
        (self.buffer, self.count, self.ended) = (0, 0, false);
        // Skips damaged data in front of the marker.
        while let Some(b) = self.data.get(self.at..self.at + 2) {
            if b[0] == 0xff && b[1] != 0 && b[1] != 0xff {
                if (0xd0..=0xd7).contains(&b[1]) {
                    self.at += 2;
                } else {
                    self.ended = true;
                }
                return;
            }
            self.at += 1;
        }
        self.ended = true;
    }
}

struct Component {
    id: u8,
    /// Sampling factors.
    h: usize,
    v: usize,
    quant: usize,
    /// Blocks that contain a part of the image, and blocks stored.
    size: (usize, usize),
    stored: (usize, usize),
    /// Coefficients of all blocks in natural order.
    coefficients: Vec<i16>,
    prediction: i32,
}

#[derive(Default)]
struct Decoder {
    width: usize,
    height: usize,
    components: Vec<Component>,
    /// Largest sampling factors.
    h: usize,
    v: usize,
    progressive: bool,
    quant: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    interval: usize,
    /// Colour transform according to an Adobe marker.
    adobe: Option<u8>,
    jfif: bool,
    orientation: u8,
    scans: usize,
}

/// What a scan contains.
struct Scan {
    /// Component and its tables for DC and AC.
    parts: Vec<(usize, usize, usize)>,
    first: usize,
    last: usize,
    high: u32,
    low: u32,
}

fn word(b: &[u8], i: usize) -> Result<usize, Error> {
    Ok(u16::from_be_bytes([*b.get(i).ok_or(SHORT)?, *b.get(i + 1).ok_or(SHORT)?]) as usize)
}

/// Goes through the markers up to the next scan and calls `f` with the kind and
/// content of each until it returns `false`.
fn segments(data: &[u8], at: &mut usize, mut f: impl FnMut(u8, &[u8]) -> Result<bool, Error>) -> Result<(), Error> {
    loop {
        // Tolerates garbage between the segments.
        while *data.get(*at).ok_or(SHORT)? != 0xff {
            *at += 1;
        }
        while *data.get(*at).ok_or(SHORT)? == 0xff {
            *at += 1;
        }
        let kind = data[*at];
        *at += 1;
        if matches!(kind, 0 | 1 | 0xd0..=0xd8) {
            continue;
        }
        if kind == 0xd9 {
            f(kind, &[])?;
            return Ok(());
        }
        let n = word(data, *at)?;
        let body = data.get(*at + 2..(*at + n).max(*at + 2)).ok_or(SHORT)?;
        *at += n.max(2);
        if !f(kind, body)? {
            return Ok(());
        }
    }
}

fn is_frame(kind: u8) -> bool {
    matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc)
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let (mut found, mut orientation) = (None, 1);
    let r = segments(data, &mut 2, |kind, b| {
        if kind == 0xe1 {
            orientation = exif_orientation(b).unwrap_or(orientation);
        }
        if is_frame(kind) {
            found = Some((word(b, 3)? as u32, word(b, 1)? as u32));
        }
        Ok(found.is_none() && kind != 0xda)
    });
    let (w, h) = found.filter(|_| r.is_ok())?;
    Some(if orientation >= 5 { (h, w) } else { (w, h) })
}

pub(crate) fn decode(data: &[u8]) -> Result<Picture, Error> {
    let mut d = Decoder { orientation: 1, ..Decoder::default() };
    let mut at = 2;
    loop {
        let mut scan = None;
        let r = segments(data, &mut at, |kind, b| {
            match kind {
                0xda => scan = Some(d.scan_header(b)?),
                _ => d.segment(kind, b)?,
            }
            Ok(kind != 0xda)
        });
        match (r, scan) {
            (Ok(()), Some(s)) => {
                d.scans += 1;
                let mut bits = Bits { data, at, buffer: 0, count: 0, ended: false };
                // Damage in the middle leaves the rest of the image grey.
                let _ = d.scan(&s, &mut bits);
                at = bits.at;
            }
            (Err(e), _) if d.scans == 0 => return Err(e),
            _ => break,
        }
    }
    if d.scans == 0 {
        return Err(SHORT);
    }
    d.picture()
}

impl Decoder {
    fn segment(&mut self, kind: u8, b: &[u8]) -> Result<(), Error> {
        match kind {
            0xdb => {
                let mut b = b;
                while !b.is_empty() {
                    let (wide, id) = (b[0] >> 4 != 0, (b[0] & 15) as usize);
                    let n = if wide { 128 } else { 64 };
                    let values = b.get(1..1 + n).ok_or(SHORT)?;
                    let mut t = [0; 64];
                    for i in 0..64 {
                        t[ZIGZAG[i] as usize] = if wide {
                            u16::from_be_bytes([values[i * 2], values[i * 2 + 1]])
                        } else {
                            values[i] as u16
                        };
                    }
                    *self.quant.get_mut(id).ok_or(BAD)? = Some(t);
                    b = &b[1 + n..];
                }
            }
            0xc4 => {
                let mut b = b;
                while !b.is_empty() {
                    let counts = b.get(1..17).ok_or(SHORT)?;
                    let n: usize = counts.iter().map(|&c| c as usize).sum();
                    let table = Huffman::new(counts, b.get(17..17 + n).ok_or(SHORT)?)?;
                    let tables = if b[0] >> 4 == 0 { &mut self.dc } else { &mut self.ac };
                    *tables.get_mut((b[0] & 15) as usize).ok_or(BAD)? = Some(table);
                    b = &b[17 + n..];
                }
            }
            0xdd => self.interval = word(b, 0)?,
            0xe0 => self.jfif |= b.starts_with(b"JFIF"),
            0xe1 => self.orientation = exif_orientation(b).unwrap_or(self.orientation),
            0xee if b.starts_with(b"Adobe") => self.adobe = b.get(11).copied(),
            k if is_frame(k) => return self.frame(k, b),
            _ => {}
        }
        Ok(())
    }

    fn frame(&mut self, kind: u8, b: &[u8]) -> Result<(), Error> {
        if !self.components.is_empty() {
            return Err(BAD);
        }
        if !matches!(kind, 0xc0..=0xc2) || *b.first().ok_or(SHORT)? != 8 {
            return Err(Error("this kind of JPEG image is not supported"));
        }
        self.progressive = kind == 0xc2;
        (self.height, self.width) = (word(b, 1)?, word(b, 3)?);
        check_size(self.width as u32, self.height as u32)?;
        let n = *b.get(5).ok_or(SHORT)? as usize;
        if !matches!(n, 1 | 3 | 4) || b.len() < 6 + n * 3 {
            return Err(BAD);
        }
        for c in b[6..6 + n * 3].chunks_exact(3) {
            let (h, v) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) || c[2] > 3 {
                return Err(BAD);
            }
            // A single component has no use for its factors.
            let (h, v) = if n == 1 { (1, 1) } else { (h, v) };
            (self.h, self.v) = (self.h.max(h), self.v.max(v));
            self.components.push(Component {
                id: c[0],
                h,
                v,
                quant: c[2] as usize,
                size: (0, 0),
                stored: (0, 0),
                coefficients: Vec::new(),
                prediction: 0,
            });
        }
        let units = (self.width.div_ceil(8 * self.h), self.height.div_ceil(8 * self.v));
        for c in &mut self.components {
            c.size = ((self.width * c.h).div_ceil(8 * self.h), (self.height * c.v).div_ceil(8 * self.v));
            c.stored = (units.0 * c.h, units.1 * c.v);
            c.coefficients = vec![0; c.stored.0 * c.stored.1 * 64];
        }
        Ok(())
    }

    fn scan_header(&self, b: &[u8]) -> Result<Scan, Error> {
        let n = *b.first().ok_or(SHORT)? as usize;
        if b.len() < 4 + n * 2 || n == 0 || self.components.is_empty() {
            return Err(BAD);
        }
        let mut parts = Vec::new();
        for p in b[1..1 + n * 2].chunks_exact(2) {
            let i = self.components.iter().position(|c| c.id == p[0]).ok_or(BAD)?;
            parts.push((i, (p[1] >> 4) as usize & 3, (p[1] & 15) as usize & 3));
        }
        let t = &b[1 + n * 2..];
        let s = Scan {
            parts,
            first: t[0] as usize,
            last: t[1] as usize,
            high: (t[2] >> 4) as u32,
            low: (t[2] & 15) as u32,
        };
        if !self.progressive {
            return Ok(Scan { first: 0, last: 63, high: 0, low: 0, ..s });
        }
        if s.first > s.last || s.last > 63 || s.low > 13 || (s.first == 0) != (s.last == 0) || (s.first > 0 && n > 1) {
            return Err(BAD);
        }
        Ok(s)
    }

    fn scan(&mut self, s: &Scan, bits: &mut Bits) -> Result<(), Error> {
        // The number of blocks still without further coefficients.
        let mut skip = 0u32;
        let mut left = self.interval;
        for c in &mut self.components {
            c.prediction = 0;
        }
        let single = s.parts.len() == 1;
        let (w, h) = if single {
            self.components[s.parts[0].0].size
        } else {
            (self.width.div_ceil(8 * self.h), self.height.div_ceil(8 * self.v))
        };
        for y in 0..h {
            for x in 0..w {
                if self.interval > 0 && left == 0 {
                    bits.restart();
                    left = self.interval;
                    skip = 0;
                    for c in &mut self.components {
                        c.prediction = 0;
                    }
                }
                left = left.wrapping_sub(1);
                for &(i, dc, ac) in &s.parts {
                    let c = &mut self.components[i];
                    let (bw, bh) = if single { (1, 1) } else { (c.h, c.v) };
                    for by in 0..bh {
                        for bx in 0..bw {
                            let at = ((y * bh + by) * c.stored.0 + x * bw + bx) * 64;
                            let Some(block) = c.coefficients.get_mut(at..at + 64) else { return Err(BAD) };
                            let (dc, ac) = (&self.dc[dc], &self.ac[ac]);
                            if !self.progressive {
                                let (dc, ac) = (dc.as_ref().ok_or(BAD)?, ac.as_ref().ok_or(BAD)?);
                                baseline(bits, block, dc, ac, &mut c.prediction)?;
                            } else if s.first == 0 {
                                if s.high == 0 {
                                    let n = bits.symbol(dc.as_ref().ok_or(BAD)?)? as u32;
                                    c.prediction = c.prediction.wrapping_add(bits.signed(n.min(16)));
                                    block[0] = (c.prediction << s.low) as i16;
                                } else if bits.take(1) == 1 {
                                    block[0] |= 1 << s.low;
                                }
                            } else if s.high == 0 {
                                first_pass(bits, block, ac.as_ref().ok_or(BAD)?, s, &mut skip)?;
                            } else {
                                refine(bits, block, ac.as_ref().ok_or(BAD)?, s, &mut skip)?;
                            }
                        }
                    }
                }
            }
            if bits.ended && bits.data.len() <= bits.at {
                return Err(SHORT);
            }
        }
        Ok(())
    }

    /// Puts the components together.
    fn picture(mut self) -> Result<Picture, Error> {
        let (w, h) = (self.width, self.height);
        let mut planes = Vec::new();
        for c in &mut self.components {
            let quant = self.quant[c.quant].ok_or(BAD)?;
            let plane = samples(c, &quant);
            let (cw, ch) = ((w * c.h).div_ceil(self.h), (h * c.v).div_ceil(self.v));
            planes.push(Plane { data: plane, stride: c.stored.0 * 8, w: cw, h: ch, x: self.h / c.h, y: self.v / c.v });
            c.coefficients = Vec::new();
        }
        let ids: Vec<u8> = self.components.iter().map(|c| c.id).collect();
        let ycc = match (planes.len(), self.adobe) {
            (3, Some(t)) if !self.jfif => t != 0,
            (3, _) => self.jfif || ids != *b"RGB",
            (4, t) => t == Some(2),
            _ => false,
        };
        let mut out = vec![0u32; w * h];
        let mut rows = vec![vec![0u8; w + 8]; planes.len()];
        for y in 0..h {
            for (p, row) in planes.iter().zip(&mut rows) {
                p.row(y, row);
            }
            let line = &mut out[y * w..][..w];
            let pack = |r: u8, g: u8, b: u8| u32::from_le_bytes([r, g, b, 255]);
            match &rows[..] {
                [g] => line.iter_mut().zip(g).for_each(|(o, &g)| *o = pack(g, g, g)),
                [a, b, c] => {
                    for (i, o) in line.iter_mut().enumerate() {
                        let [r, g, b] = if ycc { rgb(a[i], b[i], c[i]) } else { [a[i], b[i], c[i]] };
                        *o = pack(r, g, b);
                    }
                }
                [a, b, c, k] => {
                    for (i, o) in line.iter_mut().enumerate() {
                        // Files by Adobe programs store the inks inverted.
                        let k = if self.adobe.is_some() { k[i] } else { 255 - k[i] };
                        let ink = if ycc { rgb(a[i], b[i], c[i]) } else { [a[i], b[i], c[i]] };
                        let f = |v: u8| {
                            let v = if self.adobe.is_some() && !ycc { v } else { 255 - v };
                            ((v as u32 * k as u32 + 127) / 255) as u8
                        };
                        *o = pack(f(ink[0]), f(ink[1]), f(ink[2]));
                    }
                }
                _ => {}
            }
        }
        let (w, h, out) = orient(w, h, out, self.orientation);
        Ok(Picture::still(w as u32, h as u32, out))
    }
}

fn baseline(bits: &mut Bits, block: &mut [i16], dc: &Huffman, ac: &Huffman, prediction: &mut i32) -> Result<(), Error> {
    let n = bits.symbol(dc)? as u32;
    *prediction = prediction.wrapping_add(bits.signed(n.min(16)));
    block[0] = *prediction as i16;
    let mut k = 1;
    while k < 64 {
        let s = bits.symbol(ac)?;
        let (run, n) = ((s >> 4) as usize, (s & 15) as u32);
        if n == 0 {
            if run < 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += run;
        let v = bits.signed(n);
        *block.get_mut(*ZIGZAG.get(k).ok_or(BAD)? as usize).ok_or(BAD)? = v as i16;
        k += 1;
    }
    Ok(())
}

fn first_pass(bits: &mut Bits, block: &mut [i16], ac: &Huffman, s: &Scan, skip: &mut u32) -> Result<(), Error> {
    if *skip > 0 {
        *skip -= 1;
        return Ok(());
    }
    let mut k = s.first;
    while k <= s.last {
        let sym = bits.symbol(ac)?;
        let (run, n) = ((sym >> 4) as u32, (sym & 15) as u32);
        if n == 0 {
            if run < 15 {
                *skip = (1 << run) - 1 + bits.take(run) as u32;
                break;
            }
            k += 16;
            continue;
        }
        k += run as usize;
        let v = bits.signed(n) << s.low;
        block[*ZIGZAG.get(k).ok_or(BAD)? as usize] = v as i16;
        k += 1;
    }
    Ok(())
}

/// Adds one bit of precision to coefficients known already and finds new ones.
fn refine(bits: &mut Bits, block: &mut [i16], ac: &Huffman, s: &Scan, skip: &mut u32) -> Result<(), Error> {
    let bit = 1i16 << s.low;
    let correct = |bits: &mut Bits, v: &mut i16| {
        if bits.take(1) == 1 && *v & bit == 0 {
            *v += if *v > 0 { bit } else { -bit };
        }
    };
    let mut k = s.first;
    if *skip == 0 {
        while k <= s.last {
            let sym = bits.symbol(ac)?;
            let (mut run, n) = ((sym >> 4) as u32, sym & 15);
            let mut value = 0;
            if n == 0 {
                if run < 15 {
                    *skip = (1 << run) + bits.take(run) as u32;
                    break;
                }
            } else {
                value = if bits.take(1) == 1 { bit } else { -bit };
            }
            while k <= s.last {
                let v = &mut block[ZIGZAG[k] as usize];
                k += 1;
                if *v != 0 {
                    correct(bits, v);
                } else if run == 0 {
                    *v = value;
                    break;
                } else {
                    run -= 1;
                }
            }
        }
    }
    if *skip > 0 {
        for &z in ZIGZAG.get(k..=s.last).unwrap_or(&[]) {
            let v = &mut block[z as usize];
            if *v != 0 {
                correct(bits, v);
            }
        }
        *skip -= 1;
    }
    Ok(())
}

/// The samples of a component.
fn samples(c: &Component, quant: &[u16; 64]) -> Vec<u8> {
    let stride = c.stored.0 * 8;
    let mut out = vec![0; stride * c.stored.1 * 8];
    for (i, block) in c.coefficients.chunks_exact(64).enumerate() {
        let (x, y) = (i % c.stored.0, i / c.stored.0);
        inverse_dct(block, quant, &mut out[y * 8 * stride + x * 8..], stride);
    }
    out
}

/// One dimension of the transform, scaled by 2^13.
#[inline(always)]
fn dct_line(i: [i32; 8]) -> [i32; 8] {
    let z1 = (i[2] + i[6]) * 4433;
    let t2 = z1 - i[6] * 15137;
    let t3 = z1 + i[2] * 6270;
    let t0 = (i[0] + i[4]) << 13;
    let t1 = (i[0] - i[4]) << 13;
    let (a0, a3, a1, a2) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
    let (b0, b1, b2, b3) = (i[7], i[5], i[3], i[1]);
    let z5 = (b0 + b2 + b1 + b3) * 9633;
    let z1 = (b0 + b3) * -7373;
    let z2 = (b1 + b2) * -20995;
    let z3 = (b0 + b2) * -16069 + z5;
    let z4 = (b1 + b3) * -3196 + z5;
    let b0 = b0 * 2446 + z1 + z3;
    let b1 = b1 * 16819 + z2 + z4;
    let b2 = b2 * 25172 + z2 + z3;
    let b3 = b3 * 12299 + z1 + z4;
    [a0 + b3, a1 + b2, a2 + b1, a3 + b0, a3 - b0, a2 - b1, a1 - b2, a0 - b3]
}

fn inverse_dct(block: &[i16], quant: &[u16; 64], out: &mut [u8], stride: usize) {
    if block[1..].iter().all(|&c| c == 0) {
        let v = (block[0] as i32).wrapping_mul(quant[0] as i32);
        let v = ((v.wrapping_add(4) >> 3) + 128).clamp(0, 255) as u8;
        for row in out.chunks_mut(stride).take(8) {
            row[..8].fill(v);
        }
        return;
    }
    // Damaged files can hold huge values; the limit keeps the sums in range.
    let get = |i: usize| (block[i] as i32 * quant[i] as i32).clamp(-20_000, 20_000);
    let mut work = [0i32; 64];
    for x in 0..8 {
        let line = dct_line(std::array::from_fn(|y| get(y * 8 + x)));
        for y in 0..8 {
            work[y * 8 + x] = (line[y] + (1 << 10)) >> 11;
        }
    }
    for (row, o) in work.chunks_exact(8).zip(out.chunks_mut(stride)) {
        let line = dct_line(std::array::from_fn(|x| row[x].clamp(-60_000, 60_000)));
        for (o, v) in o[..8].iter_mut().zip(line) {
            *o = (((v + (1 << 17)) >> 18) + 128).clamp(0, 255) as u8;
        }
    }
}

struct Plane {
    data: Vec<u8>,
    stride: usize,
    /// Size without the padding.
    w: usize,
    h: usize,
    /// How often every sample is repeated.
    x: usize,
    y: usize,
}

impl Plane {
    fn line(&self, y: usize) -> &[u8] {
        &self.data[y.min(self.h - 1) * self.stride..][..self.w]
    }

    /// A row in full resolution. Between samples half a pixel apart, values are
    /// interpolated.
    fn row(&self, y: usize, out: &mut [u8]) {
        let n = self.w;
        match (self.x, self.y) {
            (1, 1) => out[..n].copy_from_slice(self.line(y)),
            (2, 1) if n > 2 => {
                let s = self.line(y);
                let s = |i: usize| s[i] as u32;
                put(out, 0, s(0) as u8, ((s(0) * 3 + s(1) + 2) >> 2) as u8);
                for i in 1..n - 1 {
                    put(out, i, ((s(i) * 3 + s(i - 1) + 1) >> 2) as u8, ((s(i) * 3 + s(i + 1) + 2) >> 2) as u8);
                }
                put(out, n - 1, ((s(n - 1) * 3 + s(n - 2) + 1) >> 2) as u8, s(n - 1) as u8);
            }
            (2, 2) if n > 2 => {
                let near = self.line(y / 2);
                let far = if y % 2 == 0 { self.line((y / 2).saturating_sub(1)) } else { self.line(y / 2 + 1) };
                let s = |i: usize| near[i] as u32 * 3 + far[i] as u32;
                put(out, 0, ((s(0) * 4 + 8) >> 4) as u8, ((s(0) * 3 + s(1) + 7) >> 4) as u8);
                for i in 1..n - 1 {
                    put(out, i, ((s(i) * 3 + s(i - 1) + 8) >> 4) as u8, ((s(i) * 3 + s(i + 1) + 7) >> 4) as u8);
                }
                let l = n - 1;
                put(out, l, ((s(l) * 3 + s(l - 1) + 8) >> 4) as u8, ((s(l) * 4 + 7) >> 4) as u8);
            }
            (1, 2) => {
                let near = self.line(y / 2);
                let (far, bias) =
                    if y % 2 == 0 { (self.line((y / 2).saturating_sub(1)), 1) } else { (self.line(y / 2 + 1), 2) };
                for ((o, a), b) in out.iter_mut().zip(near).zip(far) {
                    *o = ((*a as u32 * 3 + *b as u32 + bias) >> 2) as u8;
                }
            }
            (x, v) => {
                let line = self.line(y / v);
                for (i, o) in out.iter_mut().enumerate() {
                    *o = line[(i / x).min(n - 1)];
                }
            }
        }
    }
}

fn put(out: &mut [u8], i: usize, a: u8, b: u8) {
    out[i * 2] = a;
    out[i * 2 + 1] = b;
}

fn rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (y as i32, cb as i32 - 128, cr as i32 - 128);
    let r = y + ((91881 * cr + 32768) >> 16);
    let g = y + ((-22554 * cb - 46802 * cr + 32768) >> 16);
    let b = y + ((116130 * cb + 32768) >> 16);
    [r, g, b].map(|v| v.clamp(0, 255) as u8)
}

/// How the camera was held, from the Exif data.
fn exif_orientation(b: &[u8]) -> Option<u8> {
    let t = b.strip_prefix(b"Exif\0\0")?;
    let little = t.starts_with(b"II");
    let n16 = |i: usize| {
        let b = [*t.get(i)?, *t.get(i + 1)?];
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) } as usize)
    };
    let n32 = |i: usize| Some(if little { n16(i)? | n16(i + 2)? << 16 } else { n16(i)? << 16 | n16(i + 2)? });
    let dir = n32(4)?;
    (0..n16(dir)?).map(|i| dir + 2 + i * 12).find(|&e| n16(e) == Some(0x112)).and_then(|e| n16(e + 8)).map(|v| v as u8)
}

fn orient(w: usize, h: usize, pixels: Vec<u32>, orientation: u8) -> (usize, usize, Vec<u32>) {
    if !(2..=8).contains(&orientation) {
        return (w, h, pixels);
    }
    let (nw, nh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(pixels.len());
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            out.push(pixels[sy * w + sx]);
        }
    }
    (nw, nh, out)
}
