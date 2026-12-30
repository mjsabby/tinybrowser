//! Compression to deflate data and the checksums that go with it.

const WINDOW: usize = 32 * 1024;
const MIN: usize = 4;
const MAX: usize = 258;
/// How many earlier occurrences are tried.
const TRIES: usize = 32;
const HASH_BITS: u32 = 15;
/// Symbols per block.
const BLOCK: usize = 32 * 1024;

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &v in chunk {
            a += v as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

const fn crc_table() -> [[u32; 256]; 4] {
    let mut t = [[0u32; 256]; 4];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut k = 1;
        while k < 4 {
            let c = t[k - 1][i];
            t[k][i] = t[0][(c & 255) as usize] ^ (c >> 8);
            k += 1;
        }
        i += 1;
    }
    t
}
static CRC: [[u32; 256]; 4] = crc_table();

pub fn crc32(data: &[u8]) -> u32 {
    crc32_more(0, data)
}

/// Continues a checksum with more data.
pub fn crc32_more(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    let mut words = data.chunks_exact(4);
    for w in &mut words {
        c ^= u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        c = CRC[3][(c & 255) as usize]
            ^ CRC[2][(c >> 8 & 255) as usize]
            ^ CRC[1][(c >> 16 & 255) as usize]
            ^ CRC[0][(c >> 24) as usize];
    }
    for &b in words.remainder() {
        c = CRC[0][((c ^ b as u32) & 255) as usize] ^ (c >> 8);
    }
    !c
}

struct Writer {
    out: Vec<u8>,
    buffer: u64,
    count: u32,
}

impl Writer {
    fn put(&mut self, value: u32, n: u32) {
        self.buffer |= (value as u64) << self.count;
        self.count += n;
        while self.count >= 8 {
            self.out.push(self.buffer as u8);
            self.buffer >>= 8;
            self.count -= 8;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.buffer as u8);
        }
        self.out
    }
}

/// Lengths of an optimal prefix code with at most `limit` bits per symbol.
fn code_lengths(freq: &[u32], limit: u8) -> Vec<u8> {
    let mut lengths = vec![0u8; freq.len()];
    let mut leaves: Vec<(u64, usize)> =
        freq.iter().enumerate().filter(|(_, f)| **f > 0).map(|(i, f)| (*f as u64, i)).collect();
    if leaves.len() <= 1 {
        // Decoders want at least one code of one bit.
        lengths[leaves.first().map_or(0, |l| l.1)] = 1;
        return lengths;
    }
    leaves.sort();
    // Package-merge: every round pairs up the packages of the one before; the
    // number of times a leaf is among those chosen at the end is its length.
    let mut packages: Vec<(u64, Vec<u16>)> = Vec::new();
    for _ in 0..limit {
        let mut paired = Vec::with_capacity(packages.len() / 2);
        for p in packages.chunks_exact(2) {
            let mut all = p[0].1.clone();
            all.extend_from_slice(&p[1].1);
            paired.push((p[0].0 + p[1].0, all));
        }
        packages = leaves.iter().map(|&(f, i)| (f, vec![i as u16])).chain(paired).collect();
        packages.sort_by_key(|p| p.0);
    }
    for (_, items) in &packages[..2 * leaves.len() - 2] {
        for &i in items {
            lengths[i as usize] += 1;
        }
    }
    lengths
}

/// The codes for given lengths, with their bits in reverse, as they are written.
fn codes(lengths: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u32; 17];
    for i in 1..16 {
        next[i + 1] = (next[i] + count[i]) << 1;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            c.reverse_bits() >> (32 - l as u32)
        })
        .collect()
}

/// Symbol, number of extra bits and their value for a match length.
fn length_symbol(len: usize) -> (usize, u32, u32) {
    if len == MAX {
        return (285, 0, 0);
    }
    let v = (len - 3) as u32;
    if v < 8 {
        return (257 + v as usize, 0, 0);
    }
    let extra = 29 - v.leading_zeros();
    ((257 + 4 * extra + 4 + ((v >> extra) & 3)) as usize, extra, v & ((1 << extra) - 1))
}
fn distance_symbol(d: usize) -> (usize, u32, u32) {
    let v = (d - 1) as u32;
    if v < 4 {
        return (v as usize, 0, 0);
    }
    let extra = 30 - v.leading_zeros();
    ((2 * extra + 2 + ((v >> extra) & 1)) as usize, extra, v & ((1 << extra) - 1))
}

/// Compresses to raw deflate data.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut w = Writer { out: Vec::with_capacity(data.len() / 3 + 64), buffer: 0, count: 0 };
    let hash = |i: usize| {
        let v = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        (v.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
    };
    // Last position with a hash, and for every position the one before it with the
    // same; positions are one too high so that 0 means none.
    let mut head = vec![0u32; 1 << HASH_BITS];
    let mut prev = vec![0u32; WINDOW];
    let find = |head: &[u32], prev: &[u32], i: usize, least: usize| {
        let mut best = (least, 0);
        if i + MIN > data.len() {
            return best;
        }
        let max = MAX.min(data.len() - i);
        let mut at = head[hash(i)] as usize;
        for _ in 0..TRIES {
            if at == 0 || i + 1 - at > WINDOW || best.0 >= max {
                break;
            }
            let p = at - 1;
            if data[p + best.0] == data[i + best.0] {
                let n = data[p..].iter().zip(&data[i..i + max]).take_while(|(a, b)| a == b).count();
                if n > best.0 {
                    best = (n, i - p);
                }
            }
            at = prev[p % WINDOW] as usize;
        }
        best
    };
    let insert = |head: &mut [u32], prev: &mut [u32], i: usize| {
        if i + MIN <= data.len() {
            let h = hash(i);
            prev[i % WINDOW] = head[h];
            head[h] = i as u32 + 1;
        }
    };
    let mut symbols: Vec<(u16, u16)> = Vec::with_capacity(BLOCK);
    let mut i = 0;
    while i < data.len() {
        let (mut len, mut dist) = find(&head, &prev, i, MIN - 1);
        insert(&mut head, &mut prev, i);
        if dist != 0 && len < 64 {
            // A longer match may start at the next byte.
            let next = find(&head, &prev, i + 1, len);
            if next.1 != 0 {
                symbols.push((data[i] as u16, 0));
                i += 1;
                insert(&mut head, &mut prev, i);
                (len, dist) = next;
            }
        }
        if dist == 0 {
            symbols.push((data[i] as u16, 0));
            i += 1;
        } else {
            symbols.push((len as u16, dist as u16));
            for k in i + 1..i + len {
                insert(&mut head, &mut prev, k);
            }
            i += len;
        }
        if symbols.len() >= BLOCK {
            write_block(&mut w, &symbols, i >= data.len());
            symbols.clear();
        }
    }
    if !symbols.is_empty() || data.is_empty() {
        write_block(&mut w, &symbols, true);
    }
    w.finish()
}

fn write_block(w: &mut Writer, symbols: &[(u16, u16)], last: bool) {
    let (mut lit, mut dist) = ([0u32; 286], [0u32; 30]);
    for &(v, d) in symbols {
        if d == 0 {
            lit[v as usize] += 1;
        } else {
            lit[length_symbol(v as usize).0] += 1;
            dist[distance_symbol(d as usize).0] += 1;
        }
    }
    lit[256] = 1;
    let (ll, dl) = (code_lengths(&lit, 15), code_lengths(&dist, 15));
    let (lc, dc) = (codes(&ll), codes(&dl));
    let trim = |l: &[u8], min: usize| l.iter().rposition(|&v| v > 0).map_or(min, |i| (i + 1).max(min));
    let (n_lit, n_dist) = (trim(&ll, 257), trim(&dl, 1));
    // Run-length code of the lengths.
    let all: Vec<u8> = ll[..n_lit].iter().chain(&dl[..n_dist]).copied().collect();
    let mut runs: Vec<(u8, u32, u32)> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut n = all[i..].iter().take_while(|&&l| l == v).count();
        i += n;
        if v == 0 {
            while n >= 3 {
                let k = n.min(138);
                runs.push(if k > 10 { (18, k as u32 - 11, 7) } else { (17, k as u32 - 3, 3) });
                n -= k;
            }
        } else {
            runs.push((v, 0, 0));
            n -= 1;
            while n >= 3 {
                let k = n.min(6);
                runs.push((16, k as u32 - 3, 2));
                n -= k;
            }
        }
        runs.extend(std::iter::repeat_n((v, 0, 0), n));
    }
    let mut freq = [0u32; 19];
    for r in &runs {
        freq[r.0 as usize] += 1;
    }
    let cl = code_lengths(&freq, 7);
    let cc = codes(&cl);
    let order = crate::inflate::ORDER;
    let n_code = order.iter().rposition(|&i| cl[i] > 0).map_or(4, |i| (i + 1).max(4));
    w.put(last as u32 | 2 << 1, 3);
    w.put(n_lit as u32 - 257, 5);
    w.put(n_dist as u32 - 1, 5);
    w.put(n_code as u32 - 4, 4);
    for &i in &order[..n_code] {
        w.put(cl[i] as u32, 3);
    }
    for (s, extra, n) in runs {
        w.put(cc[s as usize], cl[s as usize] as u32);
        w.put(extra, n);
    }
    for &(v, d) in symbols {
        if d == 0 {
            w.put(lc[v as usize], ll[v as usize] as u32);
            continue;
        }
        let (s, n, extra) = length_symbol(v as usize);
        w.put(lc[s], ll[s] as u32);
        w.put(extra, n);
        let (s, n, extra) = distance_symbol(d as usize);
        w.put(dc[s], dl[s] as u32);
        w.put(extra, n);
    }
    w.put(lc[256], ll[256] as u32);
}

pub fn deflate_zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x9c];
    out.extend(deflate(data));
    out.extend(adler32(data).to_be_bytes());
    out
}

pub fn deflate_gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    out.extend(deflate(data));
    out.extend(crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inflate::*;

    #[test]
    fn checksums() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32_more(crc32(b"1234"), b"56789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn round_trips() {
        let mut seed = 1u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };
        let mut samples: Vec<Vec<u8>> = vec![vec![], vec![7], vec![0; 100_000], b"abcabcabcabcabcabcabcx".to_vec()];
        samples.push((0..200_000).map(|_| random(256) as u8).collect());
        samples.push((0..200_000).map(|_| random(4) as u8 * 60).collect());
        samples.push((0..300_000u32).map(|i| (i / 700 % 251) as u8 ^ (random(50) == 0) as u8).collect());
        // Frequencies that would need codes of more than 15 bits.
        samples.push((0..22u8).flat_map(|i| std::iter::repeat_n(i, 1usize << i.min(17))).collect());
        for s in samples {
            let packed = deflate(&s);
            assert_eq!(inflate(&packed, s.len()), Ok((s.clone(), packed.len())));
            assert!(packed.len() <= s.len() + s.len() / 100 + 100);
            assert_eq!(inflate_zlib(&deflate_zlib(&s), s.len()).as_ref(), Ok(&s));
            let mut two = deflate_gzip(&s);
            two.extend(deflate_gzip(b"more"));
            assert_eq!(inflate_gzip(&two, s.len() + 4), Ok([&s[..], b"more"].concat()));
        }
    }

    #[test]
    fn damaged_data_is_refused() {
        let good = deflate(&b"The quick brown fox jumps over the lazy dog. The quick brown fox.".repeat(20));
        for i in 0..good.len() {
            assert!(inflate(&good[..i], 10_000).is_err(), "{i}");
            // Anything may come out, but nothing may go wrong.
            let mut bad = good.clone();
            bad[i] ^= 0x55;
            let _ = inflate(&bad, 10_000);
        }
        assert!(inflate(&good, 100).is_err());
    }
}
