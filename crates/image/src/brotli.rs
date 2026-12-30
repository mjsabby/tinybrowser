//! Decompression of Brotli data (RFC 7932), which WOFF2 fonts and web servers use.

use crate::Error;
use crate::brotli_tables::{LUT0, LUT1, LUT2, TRANSFORMS};
use crate::inflate::{Bits, Huffman, inflate_zlib};
use std::sync::OnceLock;

const BAD: Error = Error("damaged Brotli data");

/// The words every decoder knows, sorted by length.
fn dictionary() -> &'static [u8] {
    static WORDS: OnceLock<Vec<u8>> = OnceLock::new();
    WORDS.get_or_init(|| inflate_zlib(include_bytes!("brotli_dictionary.bin"), 1 << 17).unwrap_or_default())
}

/// Number of bits of the index for words of every length.
const WORD_BITS: [u32; 25] = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];

/// Lengths of insertions: smallest value and extra bits.
const INSERT: [(u32, u32); 24] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 1),
    (8, 1),
    (10, 2),
    (14, 2),
    (18, 3),
    (26, 3),
    (34, 4),
    (50, 4),
    (66, 5),
    (98, 5),
    (130, 6),
    (194, 7),
    (322, 8),
    (578, 9),
    (1090, 10),
    (2114, 12),
    (6210, 14),
    (22594, 24),
];
const COPY: [(u32, u32); 24] = [
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 1),
    (12, 1),
    (14, 2),
    (18, 2),
    (22, 3),
    (30, 3),
    (38, 4),
    (54, 4),
    (70, 5),
    (102, 5),
    (134, 6),
    (198, 7),
    (326, 8),
    (582, 9),
    (1094, 10),
    (2118, 24),
];
const BLOCK: [(u32, u32); 26] = [
    (1, 2),
    (5, 2),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 3),
    (41, 3),
    (49, 4),
    (65, 4),
    (81, 4),
    (97, 4),
    (113, 5),
    (145, 5),
    (177, 5),
    (209, 5),
    (241, 6),
    (305, 6),
    (369, 7),
    (497, 8),
    (753, 9),
    (1265, 10),
    (2289, 11),
    (4337, 12),
    (8433, 13),
    (16625, 24),
];

struct Reader<'a> {
    bits: Bits<'a>,
}

impl Reader<'_> {
    fn take(&mut self, n: u32) -> u32 {
        if n == 0 { 0 } else { self.bits.take(n) }
    }
    /// A number from 1 to 256 (types of blocks and trees).
    fn count(&mut self) -> usize {
        if self.take(1) == 0 {
            return 1;
        }
        let n = self.take(3);
        (1 << n) + self.take(n) as usize + 1
    }

    fn symbol(&mut self, code: &Huffman) -> Result<usize, Error> {
        self.bits.refill();
        code.decode(&mut self.bits).map(usize::from).ok_or(BAD)
    }

    fn code(&mut self, alphabet: usize) -> Result<Huffman, Error> {
        let mut lengths = vec![0u8; alphabet];
        let skip = self.take(2);
        if skip == 1 {
            let width = usize::BITS - (alphabet - 1).leading_zeros();
            let n = self.take(2) as usize + 1;
            let mut symbols = [0; 4];
            for s in &mut symbols[..n] {
                *s = self.take(width) as usize;
                if *s >= alphabet {
                    return Err(BAD);
                }
            }
            let shape: &[u8] = match n {
                1 => &[0],
                2 => &[1, 1],
                3 => &[1, 2, 2],
                _ if self.take(1) == 0 => &[2, 2, 2, 2],
                _ => &[1, 2, 3, 3],
            };
            if n == 1 {
                return Ok(Huffman::single(symbols[0] as u16));
            }
            for (s, l) in symbols.iter().zip(shape) {
                if lengths[*s] != 0 {
                    return Err(BAD);
                }
                lengths[*s] = *l;
            }
            return Huffman::new(&lengths, false).ok_or(BAD);
        }

        // The lengths of the code for the lengths have a code of their own.
        const ORDER: [usize; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let mut meta = [0u8; 18];
        let mut space = 32i32;
        let mut used = 0;
        for &i in &ORDER[skip as usize..] {
            self.bits.refill();
            let (len, value) = match self.bits.peek(4) {
                v if v & 3 == 0 => (2, 0),
                v if v & 3 == 2 => (2, 3),
                v if v & 3 == 1 => (2, 4),
                v if v & 7 == 3 => (3, 2),
                7 => (4, 1),
                _ => (4, 5),
            };
            self.bits.skip(len);
            meta[i] = value;
            if value != 0 {
                space -= 32 >> value;
                used += 1;
                if space <= 0 {
                    break;
                }
            }
        }
        let single = if used == 1 { meta.iter().position(|&l| l != 0) } else { None };
        let meta = match single {
            Some(s) => Huffman::single(s as u16),
            None => Huffman::new(&meta, false).ok_or(BAD)?,
        };
        let mut space = 32768i32;
        let (mut at, mut previous) = (0, 8u8);
        let (mut repeat, mut repeated) = (0usize, 0u8);
        while at < alphabet && space > 0 {
            if self.bits.is_exhausted() {
                return Err(BAD);
            }
            let s = self.symbol(&meta)? as u8;
            if s < 16 {
                repeat = 0;
                lengths[at] = s;
                at += 1;
                if s != 0 {
                    previous = s;
                    space -= 32768 >> s;
                }
                continue;
            }
            let (extra, value) = if s == 16 { (2, previous) } else { (3, 0) };
            if repeated != value {
                (repeat, repeated) = (0, value);
            }
            let old = repeat;
            if repeat > 0 {
                repeat = (repeat - 2) << extra;
            }
            repeat += self.take(extra) as usize + 3;
            let n = repeat - old;
            if at + n > alphabet {
                return Err(BAD);
            }
            lengths[at..at + n].fill(value);
            at += n;
            if value != 0 {
                space -= (n as i32) << (15 - value);
            }
        }
        if space != 0 {
            return Err(BAD);
        }
        Huffman::new(&lengths, false).ok_or(BAD)
    }

    /// Which tree to use for every context, and the number of trees.
    fn context_map(&mut self, size: usize) -> Result<(Vec<u8>, usize), Error> {
        let trees = self.count();
        let mut map = vec![0u8; size];
        if trees == 1 {
            return Ok((map, 1));
        }
        let longest = if self.take(1) == 1 { self.take(4) as usize + 1 } else { 0 };
        let code = self.code(trees + longest)?;
        let mut at = 0;
        while at < size {
            let s = self.symbol(&code)?;
            if s == 0 {
                at += 1;
            } else if s <= longest {
                at += (1 << s) + self.take(s as u32) as usize;
                if at > size {
                    return Err(BAD);
                }
            } else {
                map[at] = (s - longest) as u8;
                at += 1;
            }
            if self.bits.is_exhausted() {
                return Err(BAD);
            }
        }
        if self.take(1) == 1 {
            // Undoes a move-to-front transform.
            let mut order: [u8; 256] = std::array::from_fn(|i| i as u8);
            for v in &mut map {
                let i = *v as usize;
                *v = order[i];
                order.copy_within(0..i, 1);
                order[0] = *v;
            }
        }
        Ok((map, trees))
    }
}

/// Blocks of one kind of symbol take turns using different codes.
struct Blocks {
    types: usize,
    codes: Option<(Huffman, Huffman)>,
    left: u32,
    current: usize,
    last: usize,
}

impl Blocks {
    fn new(r: &mut Reader) -> Result<Self, Error> {
        let types = r.count();
        let mut b = Self { types, codes: None, left: 1 << 28, current: 0, last: 1 };
        if types > 1 {
            let codes = (r.code(types + 2)?, r.code(26)?);
            b.left = Self::length(r, &codes.1)?;
            b.codes = Some(codes);
        }
        Ok(b)
    }
    fn length(r: &mut Reader, code: &Huffman) -> Result<u32, Error> {
        let (base, extra) = BLOCK[r.symbol(code)?];
        Ok(base + r.take(extra))
    }
    /// Counts a symbol. Returns true if another block has begun.
    #[inline]
    fn next(&mut self, r: &mut Reader) -> Result<bool, Error> {
        if self.left > 0 {
            self.left -= 1;
            return Ok(false);
        }
        let Some(codes) = &self.codes else { return Err(BAD) };
        let new = match r.symbol(&codes.0)? {
            0 => self.last,
            1 => (self.current + 1) % self.types,
            n => n - 2,
        };
        (self.last, self.current) = (self.current, new);
        self.left = Self::length(r, &codes.1)? - 1;
        Ok(true)
    }
}

/// Decompresses up to `limit` bytes.
pub fn unbrotli(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut r = Reader { bits: Bits::new(data) };
    let mut out: Vec<u8> = Vec::new();
    let window = match r.take(1) {
        0 => 16,
        _ => match r.take(3) {
            0 => match r.take(3) {
                0 => 17,
                1 => return Err(BAD),
                n => 8 + n,
            },
            n => 17 + n,
        },
    };
    let window = (1usize << window) - 16;
    let mut recent = [4usize, 11, 15, 16];
    loop {
        let last = r.take(1) == 1;
        if last && r.take(1) == 1 {
            break;
        }
        let nibbles = r.take(2) + 4;
        if nibbles == 7 {
            // Data for others.
            let reserved = r.take(1);
            let bytes = r.take(2);
            let skip = if bytes == 0 { 0 } else { r.take(bytes * 8) as usize + 1 };
            if reserved != 0 || last {
                return Err(BAD);
            }
            r.bits.bytes(skip).ok_or(BAD)?;
            continue;
        }
        let length = r.take(nibbles * 4) as usize + 1;
        if out.len() + length > limit {
            return Err(Error("too much data"));
        }
        if !last && r.take(1) == 1 {
            out.extend_from_slice(r.bits.bytes(length).ok_or(BAD)?);
            continue;
        }
        let end = out.len() + length;
        out.reserve(length);
        meta_block(&mut r, &mut out, end, window, &mut recent)?;
        if last {
            break;
        }
    }
    if r.bits.is_exhausted() { Err(BAD) } else { Ok(out) }
}

fn meta_block(
    r: &mut Reader,
    out: &mut Vec<u8>,
    end: usize,
    window: usize,
    recent: &mut [usize; 4],
) -> Result<(), Error> {
    let mut literals = Blocks::new(r)?;
    let mut commands = Blocks::new(r)?;
    let mut distances = Blocks::new(r)?;
    let postfix = r.take(2);
    let direct = (r.take(4) << postfix) as usize;
    let modes: Vec<u32> = (0..literals.types).map(|_| r.take(2)).collect();
    let (literal_map, literal_trees) = r.context_map(literals.types * 64)?;
    let (distance_map, distance_trees) = r.context_map(distances.types * 4)?;
    let codes = |r: &mut Reader, n: usize, alphabet: usize| -> Result<Vec<Huffman>, Error> {
        (0..n).map(|_| r.code(alphabet)).collect()
    };
    let literal_codes = codes(r, literal_trees, 256)?;
    let command_codes = codes(r, commands.types, 704)?;
    let distance_codes = codes(r, distance_trees, 16 + direct + (48 << postfix))?;

    let context = |mode: u32, out: &[u8]| -> usize {
        let n = out.len();
        let p1 = if n > 0 { out[n - 1] } else { 0 };
        let p2 = if n > 1 { out[n - 2] } else { 0 };
        (match mode {
            0 => p1 & 63,
            1 => p1 >> 2,
            2 => LUT0[p1 as usize] | LUT1[p2 as usize],
            _ => LUT2[p1 as usize] << 3 | LUT2[p2 as usize],
        }) as usize
    };
    while out.len() < end {
        if r.bits.is_exhausted() {
            return Err(BAD);
        }
        commands.next(r)?;
        let command = r.symbol(&command_codes[commands.current])?;
        let (insert, copy) = match command >> 6 {
            0 | 2 => (0, 0),
            1 | 3 => (0, 8),
            4 => (8, 0),
            5 => (8, 8),
            6 => (0, 16),
            7 => (16, 0),
            8 => (8, 16),
            9 => (16, 8),
            _ => (16, 16),
        };
        let (insert_base, insert_bits) = INSERT[insert + (command >> 3 & 7)];
        let (copy_base, copy_bits) = COPY[copy + (command & 7)];
        let insert = (insert_base + r.take(insert_bits)) as usize;
        let mut copy = (copy_base + r.take(copy_bits)) as usize;
        if out.len() + insert > end {
            return Err(BAD);
        }
        for _ in 0..insert {
            literals.next(r)?;
            let c = context(modes[literals.current], out);
            let tree = literal_map[literals.current * 64 + c] as usize;
            let b = r.symbol(&literal_codes[tree])?;
            out.push(b as u8);
        }
        if out.len() == end {
            break;
        }
        let mut symbol = 0;
        if command >= 128 {
            distances.next(r)?;
            let c = copy.min(5) - 2;
            let tree = distance_map[distances.current * 4 + c] as usize;
            symbol = r.symbol(&distance_codes[tree])?;
        }
        let reach = out.len().min(window);
        let distance = match symbol {
            0..=3 => recent[symbol],
            4..=15 => {
                let (base, k) = if symbol < 10 { (recent[0], symbol - 4) } else { (recent[1], symbol - 10) };
                let step = k / 2 + 1;
                let d = if k % 2 == 0 { base.checked_sub(step) } else { Some(base + step) };
                d.filter(|&d| d > 0).ok_or(BAD)?
            }
            _ if symbol < 16 + direct => symbol - 15,
            _ => {
                let s = symbol - 16 - direct;
                let bits = 1 + (s >> (postfix + 1)) as u32;
                let high = s >> postfix;
                let low = s & ((1 << postfix) - 1);
                let offset = ((2 + (high & 1)) << bits) - 4;
                ((offset + r.take(bits) as usize) << postfix) + low + direct + 1
            }
        };
        if distance <= reach {
            if symbol != 0 {
                *recent = [distance, recent[0], recent[1], recent[2]];
            }
            copy = copy.min(end - out.len());
            let from = out.len() - distance;
            if distance >= copy {
                out.extend_from_within(from..from + copy);
            } else {
                for i in from..from + copy {
                    out.push(out[i]);
                }
            }
        } else {
            word(out, copy, distance - reach - 1)?;
            if out.len() > end {
                return Err(BAD);
            }
        }
    }
    Ok(())
}

/// Adds a word of the dictionary, changed in one of many ways.
fn word(out: &mut Vec<u8>, length: usize, id: usize) -> Result<(), Error> {
    if !(4..=24).contains(&length) {
        return Err(BAD);
    }
    let bits = WORD_BITS[length];
    let first: usize = (4..length).map(|l| l << WORD_BITS[l]).sum();
    let at = first + (id & ((1 << bits) - 1)) * length;
    let word = dictionary().get(at..at + length).ok_or(BAD)?;
    let &(before, kind, after) = TRANSFORMS.get(id >> bits).ok_or(BAD)?;
    out.extend(before);
    let from = out.len();
    match kind {
        0..=9 => out.extend(&word[..length - (kind as usize).min(length)]),
        10 | 11 => {
            out.extend(word);
            let mut i = from;
            while i < out.len() {
                // Meant for UTF-8 but very simple.
                i += match out[i] {
                    b @ 0..0xc0 => {
                        out[i] = b.to_ascii_uppercase();
                        1
                    }
                    0xc0..0xe0 => {
                        if let Some(b) = out.get_mut(i + 1) {
                            *b ^= 32;
                        }
                        2
                    }
                    _ => {
                        if let Some(b) = out.get_mut(i + 2) {
                            *b ^= 5;
                        }
                        3
                    }
                };
                if kind == 10 {
                    break;
                }
            }
        }
        _ => out.extend(&word[(kind as usize - 11).min(length)..]),
    }
    out.extend(after);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_streams() {
        // Made with the reference encoder.
        assert_eq!(unbrotli(&[0x3b], 10).unwrap(), b"");
        assert_eq!(unbrotli(&[0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03], 10).unwrap(), b"hello");
        assert_eq!(dictionary().len(), 122_784);
        assert_eq!(crate::deflate::crc32(dictionary()), 0x5136_cb04);
    }
}
