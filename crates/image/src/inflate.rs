//! Decompression of deflate data (RFC 1951) and its zlib and gzip wrappers.

use crate::Error;

/// Reads bits starting with the lowest of every byte.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u64,
    count: u32,
    /// Bits handed out beyond the end of the data.
    missing: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0, buffer: 0, count: 0, missing: 0 }
    }

    #[inline]
    pub fn refill(&mut self) {
        if let Some(b) = self.data.get(self.pos..self.pos + 8) {
            let mut v = [0; 8];
            v.copy_from_slice(b);
            self.buffer |= u64::from_le_bytes(v) << self.count;
            let n = (63 - self.count) / 8;
            self.pos += n as usize;
            self.count += n * 8;
            return;
        }
        while self.count <= 56 {
            match self.data.get(self.pos) {
                Some(b) => {
                    self.buffer |= (*b as u64) << self.count;
                    self.pos += 1;
                }
                None => self.missing += 8,
            }
            self.count += 8;
        }
    }

    /// The next bits without consuming them; needs a `refill` before.
    #[inline(always)]
    pub fn peek(&self, n: u32) -> u32 {
        (self.buffer & ((1u64 << n) - 1)) as u32
    }
    #[inline(always)]
    pub fn skip(&mut self, n: u32) {
        self.buffer >>= n;
        self.count -= n;
    }
    /// Up to 32 bits.
    #[inline]
    pub fn take(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.refill();
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }
    /// Whether more was read than there is.
    pub fn is_exhausted(&self) -> bool {
        self.missing > self.count
    }
    /// Bytes stored as they are, after the rest of the current byte.
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.is_exhausted() {
            return None;
        }
        let at = self.align();
        let bytes = self.data.get(at..at.checked_add(n)?)?;
        self.pos = at + n;
        Some(bytes)
    }
    /// Goes on to the next whole byte and returns its position.
    fn align(&mut self) -> usize {
        self.skip(self.count % 8);
        let whole = self.pos - (self.count.saturating_sub(self.missing) / 8) as usize;
        (self.buffer, self.count, self.missing) = (0, 0, 0);
        self.pos = whole;
        whole
    }
}

const FAST: u32 = 10;

/// A prefix code. Codes of up to `FAST` bits are looked up directly.
pub(crate) struct Huffman {
    /// Symbol shifted by 4 and the length; 0 for longer codes.
    fast: Vec<u16>,
    /// For longer codes: number of codes of every length, and all symbols in
    /// ascending order of their codes. A code of length 0 is the only one.
    count: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    /// From the lengths of all codes, 0 for symbols not used. An incomplete code
    /// is accepted if `lenient`, or if it has a single symbol.
    pub fn new(lengths: &[u8], lenient: bool) -> Option<Huffman> {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let used = lengths.len() as u16 - count[0];
        count[0] = 0;
        let mut left = 1i32;
        for c in &count[1..] {
            left = left * 2 - *c as i32;
            if left < 0 {
                return None;
            }
        }
        if left > 0 && used > 1 && !lenient {
            return None;
        }
        let mut start = [0u16; 16];
        for i in 1..16 {
            start[i] = start[i - 1] + count[i - 1];
        }
        let mut symbols = vec![0; used as usize];
        for (s, &l) in lengths.iter().enumerate() {
            if l > 0 {
                symbols[start[l as usize] as usize] = s as u16;
                start[l as usize] += 1;
            }
        }
        let mut fast = vec![0u16; 1 << FAST];
        let (mut code, mut i) = (0u32, 0);
        for len in 1..=FAST {
            for _ in 0..count[len as usize] {
                let reversed = code.reverse_bits() >> (32 - len);
                let entry = symbols[i] << 4 | len as u16;
                for slot in fast[reversed as usize..].iter_mut().step_by(1 << len) {
                    *slot = entry;
                }
                code += 1;
                i += 1;
            }
            code <<= 1;
        }
        Some(Huffman { fast, count, symbols })
    }

    /// A code with one symbol, which takes no bits.
    pub fn single(symbol: u16) -> Huffman {
        let mut count = [0; 16];
        count[0] = 1;
        Huffman { fast: vec![symbol << 4; 1 << FAST], count, symbols: vec![symbol] }
    }

    /// Decodes a symbol; there must be 15 bits in the buffer.
    #[inline(always)]
    pub fn decode(&self, bits: &mut Bits) -> Option<u16> {
        let e = self.fast[bits.peek(FAST) as usize];
        if e != 0 {
            bits.skip((e & 15) as u32);
            return Some(e >> 4);
        }
        self.decode_long(bits)
    }

    fn decode_long(&self, bits: &mut Bits) -> Option<u16> {
        if self.count[0] == 1 {
            return self.symbols.first().copied();
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        let v = bits.peek(15);
        for len in 1..16 {
            code |= (v >> (len - 1) & 1) as i32;
            let count = self.count[len] as i32;
            if code - count < first {
                bits.skip(len as u32);
                return self.symbols.get((index + code - first) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];
const DISTANCES: [(u16, u8); 30] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
];
pub(crate) const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

const BAD: Error = Error("damaged compressed data");

/// Decompresses raw deflate data, up to `limit` bytes. Returns the data and the
/// number of bytes read.
pub fn inflate(data: &[u8], limit: usize) -> Result<(Vec<u8>, usize), Error> {
    let mut out = Vec::with_capacity(limit.min(data.len().saturating_mul(4)));
    let mut bits = Bits::new(data);
    loop {
        let last = bits.take(1) == 1;
        match bits.take(2) {
            0 => {
                let at = bits.align();
                let head = data.get(at..at + 4).ok_or(BAD)?;
                let n = u16::from_le_bytes([head[0], head[1]]);
                if n != !u16::from_le_bytes([head[2], head[3]]) {
                    return Err(BAD);
                }
                let body = data.get(at + 4..at + 4 + n as usize).ok_or(BAD)?;
                if out.len() + body.len() > limit {
                    return Err(Error("too much compressed data"));
                }
                out.extend_from_slice(body);
                bits.pos = at + 4 + n as usize;
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                let lit = Huffman::new(&l, false).ok_or(BAD)?;
                let dist = Huffman::new(&[5; 30], true).ok_or(BAD)?;
                block(&mut bits, &lit, &dist, &mut out, limit)?;
            }
            2 => {
                let (lit, dist) = dynamic(&mut bits)?;
                block(&mut bits, &lit, &dist, &mut out, limit)?;
            }
            _ => return Err(BAD),
        }
        if bits.is_exhausted() {
            return Err(Error("compressed data ends too early"));
        }
        if last {
            break;
        }
    }
    Ok((out, bits.align()))
}

fn dynamic(bits: &mut Bits) -> Result<(Huffman, Huffman), Error> {
    let (n_lit, n_dist, n_code) = (bits.take(5) as usize + 257, bits.take(5) as usize + 1, bits.take(4) as usize + 4);
    let mut lengths = [0u8; 19];
    for &i in &ORDER[..n_code] {
        lengths[i] = bits.take(3) as u8;
    }
    let codes = Huffman::new(&lengths, false).ok_or(BAD)?;
    let mut l = [0u8; 320];
    let total = n_lit + n_dist;
    let mut i = 0;
    while i < total {
        bits.refill();
        let (value, n) = match codes.decode(bits).ok_or(BAD)? {
            s @ 0..=15 => (s as u8, 1),
            16 => (*l[..i].last().ok_or(BAD)?, bits.take(2) as usize + 3),
            17 => (0, bits.take(3) as usize + 3),
            _ => (0, bits.take(7) as usize + 11),
        };
        l.get_mut(i..i + n).filter(|_| i + n <= total).ok_or(BAD)?.fill(value);
        i += n;
    }
    let lit = Huffman::new(&l[..n_lit], false).ok_or(BAD)?;
    let dist = Huffman::new(&l[n_lit..total], true).ok_or(BAD)?;
    Ok((lit, dist))
}

fn block(bits: &mut Bits, lit: &Huffman, dist: &Huffman, out: &mut Vec<u8>, limit: usize) -> Result<(), Error> {
    loop {
        // Enough for a length and a distance with their extra bits.
        bits.refill();
        let s = lit.decode(bits).ok_or(BAD)? as usize;
        if s < 256 {
            if out.len() >= limit {
                return Err(Error("too much compressed data"));
            }
            out.push(s as u8);
            continue;
        }
        if s == 256 {
            return Ok(());
        }
        let (base, extra) = *LENGTHS.get(s - 257).ok_or(BAD)?;
        let len = base as usize + bits.take(extra as u32) as usize;
        let (base, extra) = *DISTANCES.get(dist.decode(bits).ok_or(BAD)? as usize).ok_or(BAD)?;
        let d = base as usize + bits.take(extra as u32) as usize;
        if d > out.len() || bits.is_exhausted() {
            return Err(BAD);
        }
        if out.len() + len > limit {
            return Err(Error("too much compressed data"));
        }
        let start = out.len() - d;
        if d >= len {
            out.extend_from_within(start..start + len);
        } else {
            // Overlapping: repeats what it has just written.
            for i in 0..len {
                out.push(out[start + i]);
            }
        }
    }
}

/// Decompresses zlib data (RFC 1950).
pub fn inflate_zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let head = data.get(..2).ok_or(BAD)?;
    if head[0] & 15 != 8 || u16::from_be_bytes([head[0], head[1]]) % 31 != 0 || head[1] & 32 != 0 {
        return Err(BAD);
    }
    let (out, n) = inflate(&data[2..], limit)?;
    match data.get(2 + n..6 + n) {
        Some(sum) if sum != crate::deflate::adler32(&out).to_be_bytes() => Err(Error("wrong checksum")),
        _ => Ok(out),
    }
}

/// Decompresses gzip data (RFC 1952), including several members in a row.
pub fn inflate_gzip(mut data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    loop {
        let head = data.get(..10).ok_or(BAD)?;
        if head[..3] != [0x1f, 0x8b, 8] {
            // Padding after the last member is common.
            return if out.is_empty() { Err(BAD) } else { Ok(out) };
        }
        let flags = head[3];
        let mut at = 10;
        if flags & 4 != 0 {
            let n = data.get(at..at + 2).ok_or(BAD)?;
            at += 2 + u16::from_le_bytes([n[0], n[1]]) as usize;
        }
        for _ in 0..(flags >> 3 & 1) + (flags >> 4 & 1) {
            at += data.get(at..).and_then(|d| d.iter().position(|&b| b == 0)).ok_or(BAD)? + 1;
        }
        at += if flags & 2 != 0 { 2 } else { 0 };
        let (part, n) = inflate(data.get(at..).ok_or(BAD)?, limit - out.len())?;
        let end = at + n;
        let sum = data.get(end..end + 4).ok_or(BAD)?;
        if sum != crate::deflate::crc32(&part).to_le_bytes() {
            return Err(Error("wrong checksum"));
        }
        out.extend(part);
        data = data.get(end + 8..).unwrap_or(&[]);
        if data.len() < 10 {
            return Ok(out);
        }
    }
}
