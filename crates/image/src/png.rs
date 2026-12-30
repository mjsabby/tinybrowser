//! PNG images.

use crate::deflate::{crc32, crc32_more, deflate_zlib};
use crate::inflate::inflate_zlib;
use crate::*;

pub(crate) const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
const BAD: Error = Error("damaged PNG image");

struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
    interlaced: bool,
}

impl Header {
    fn channels(&self) -> usize {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }
    /// Bytes for a row of so many pixels.
    fn row(&self, width: usize) -> usize {
        (width * self.channels() * self.depth as usize).div_ceil(8)
    }
}

fn header(body: &[u8]) -> Result<Header, Error> {
    if body.len() != 13 {
        return Err(BAD);
    }
    let n = |i: usize| u32::from_be_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
    let h = Header { width: n(0), height: n(4), depth: body[8], color: body[9], interlaced: body[12] == 1 };
    let valid = match h.color {
        0 => matches!(h.depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(h.depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(h.depth, 8 | 16),
        _ => false,
    };
    if !valid || h.width == 0 || h.height == 0 || body[10] != 0 || body[11] != 0 || body[12] > 1 {
        return Err(BAD);
    }
    Ok(h)
}

/// Goes through the chunks of the file.
fn chunks(data: &[u8]) -> impl Iterator<Item = Result<([u8; 4], &[u8]), Error>> {
    let mut at = SIGNATURE.len();
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut next = || {
            let head = data.get(at..at + 8)?;
            let n = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let kind = [head[4], head[5], head[6], head[7]];
            let body = data.get(at + 8..(at + 8).checked_add(n)?)?;
            at += n + 12;
            Some((kind, body))
        };
        let r = next();
        done = r.is_none_or(|(k, _)| &k == b"IEND");
        Some(r.ok_or(Error("PNG image ends too early")))
    })
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    match chunks(data).next()?.ok()? {
        (kind, body) if &kind == b"IHDR" => header(body).ok().map(|h| (h.width, h.height)),
        _ => None,
    }
}

pub(crate) fn decode(data: &[u8]) -> Result<Picture, Error> {
    let mut head = None;
    let (mut palette, mut alpha, mut packed): (&[u8], Option<&[u8]>, Vec<u8>) = (&[], None, Vec::new());
    for c in chunks(data) {
        // What has arrived of an incomplete file can still be shown.
        let Ok((kind, body)) = c else { break };
        match &kind {
            b"IHDR" => head = Some(header(body)?),
            b"PLTE" => palette = body,
            b"tRNS" => alpha = Some(body),
            b"IDAT" => packed.extend_from_slice(body),
            // An upper case letter marks what must be understood.
            k if k[0] & 0x20 == 0 && k != b"IEND" => return Err(Error("unknown critical chunk in PNG image")),
            _ => {}
        }
    }
    let h = head.ok_or(BAD)?;
    check_size(h.width, h.height)?;
    let (w, rows) = (h.width as usize, h.height as usize);
    // Start, step and size of the seven passes of an interlaced image.
    let passes: Vec<[usize; 6]> = if h.interlaced {
        [[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]]
            .iter()
            .map(|&[x, y, dx, dy]| {
                [x, y, dx, dy, w.saturating_sub(x).div_ceil(dx), rows.saturating_sub(y).div_ceil(dy)]
            })
            .filter(|p| p[4] > 0 && p[5] > 0)
            .collect()
    } else {
        vec![[0, 0, 1, 1, w, rows]]
    };
    let total = passes.iter().map(|p| (h.row(p[4]) + 1) * p[5]).sum();
    let mut raw = inflate_zlib(&packed, total)?;
    if raw.len() < total {
        return Err(Error("PNG image ends too early"));
    }
    let bpp = (h.channels() * h.depth as usize).div_ceil(8);
    let colors = Colors::new(&h, palette, alpha)?;
    let mut out = vec![0u32; w * rows];
    let mut at = 0;
    for [x0, y0, dx, dy, pw, ph] in passes {
        let len = h.row(pw) + 1;
        let part = &mut raw[at..at + len * ph];
        at += len * ph;
        for y in 0..ph {
            let (before, rest) = part.split_at_mut(y * len);
            let prev = if y > 0 { &before[(y - 1) * len + 1..] } else { &[][..] };
            unfilter(&mut rest[..len], prev, bpp)?;
            let line = &mut out[(y0 + y * dy) * w..][..w];
            let row = &rest[1..len];
            if dx == 1 {
                colors.convert(row, line.iter_mut());
            } else {
                colors.convert(row, line[x0..].iter_mut().step_by(dx));
            }
        }
    }
    Ok(Picture::still(h.width, h.height, out))
}

fn unfilter(row: &mut [u8], prev: &[u8], bpp: usize) -> Result<(), Error> {
    let (kind, row) = row.split_first_mut().ok_or(BAD)?;
    let n = row.len();
    match (*kind, prev.is_empty()) {
        (0, _) | (2, true) => {}
        (1, _) | (4, true) => {
            for i in bpp..n {
                row[i] = row[i].wrapping_add(row[i - bpp]);
            }
        }
        (2, _) => {
            for (r, p) in row.iter_mut().zip(prev) {
                *r = r.wrapping_add(*p);
            }
        }
        (3, _) => {
            let up = |i: usize| if prev.is_empty() { 0 } else { prev[i] as u32 };
            for i in 0..n {
                let left = if i >= bpp { row[i - bpp] as u32 } else { 0 };
                row[i] = row[i].wrapping_add(((left + up(i)) / 2) as u8);
            }
        }
        (4, _) => {
            for i in 0..bpp.min(n) {
                row[i] = row[i].wrapping_add(prev[i]);
            }
            for i in bpp..n {
                row[i] = row[i].wrapping_add(paeth(row[i - bpp], prev[i], prev[i - bpp]));
            }
        }
        _ => return Err(BAD),
    }
    Ok(())
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (pa, pb) = (b as i32 - c as i32, a as i32 - c as i32);
    let pc = (pa + pb).abs();
    let (pa, pb) = (pa.abs(), pb.abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Turns samples into pixels.
struct Colors {
    depth: u8,
    color: u8,
    palette: Vec<u32>,
    /// The colour that stands for transparency, as stored in the file.
    key: Option<[u16; 3]>,
}

impl Colors {
    fn new(h: &Header, palette: &[u8], alpha: Option<&[u8]>) -> Result<Colors, Error> {
        let mut out = Colors { depth: h.depth, color: h.color, palette: Vec::new(), key: None };
        let n = |a: &[u8], i: usize| u16::from_be_bytes([a[i], a[i + 1]]);
        match (h.color, alpha) {
            (0, Some(a)) if a.len() >= 2 => out.key = Some([n(a, 0); 3]),
            (2, Some(a)) if a.len() >= 6 => out.key = Some([n(a, 0), n(a, 2), n(a, 4)]),
            (3, _) => {
                if palette.is_empty() || palette.len() > 768 {
                    return Err(BAD);
                }
                let a = alpha.unwrap_or(&[]);
                out.palette = palette
                    .chunks_exact(3)
                    .enumerate()
                    .map(|(i, c)| u32::from_le_bytes([c[0], c[1], c[2], a.get(i).copied().unwrap_or(255)]))
                    .collect();
                // Colours that do not exist show as black.
                out.palette.resize(256, 0xff00_0000);
            }
            _ => {}
        }
        Ok(out)
    }

    fn convert<'a>(&self, row: &[u8], out: impl Iterator<Item = &'a mut u32>) {
        let px = |r: u8, g: u8, b: u8, a: u8| u32::from_le_bytes([r, g, b, a]);
        let wide = |c: &[u8], i: usize| u16::from_be_bytes([c[i], c[i + 1]]);
        match (self.color, self.depth) {
            (6, 8) => {
                for (o, c) in out.zip(row.chunks_exact(4)) {
                    *o = px(c[0], c[1], c[2], c[3]);
                }
            }
            (2, 8) => {
                let key = self.key.map(|k| k.map(|v| v as u8));
                for (o, c) in out.zip(row.chunks_exact(3)) {
                    *o = px(c[0], c[1], c[2], if key == Some([c[0], c[1], c[2]]) { 0 } else { 255 });
                }
            }
            (4, 8) => {
                for (o, c) in out.zip(row.chunks_exact(2)) {
                    *o = px(c[0], c[0], c[0], c[1]);
                }
            }
            (6, _) => {
                for (o, c) in out.zip(row.chunks_exact(8)) {
                    *o = px(narrow(wide(c, 0)), narrow(wide(c, 2)), narrow(wide(c, 4)), narrow(wide(c, 6)));
                }
            }
            (2, _) => {
                for (o, c) in out.zip(row.chunks_exact(6)) {
                    let v = [wide(c, 0), wide(c, 2), wide(c, 4)];
                    let a = if self.key == Some(v) { 0 } else { 255 };
                    *o = px(narrow(v[0]), narrow(v[1]), narrow(v[2]), a);
                }
            }
            (4, _) => {
                for (o, c) in out.zip(row.chunks_exact(4)) {
                    let g = narrow(wide(c, 0));
                    *o = px(g, g, g, narrow(wide(c, 2)));
                }
            }
            (0, 16) => {
                for (o, c) in out.zip(row.chunks_exact(2)) {
                    let (v, g) = (wide(c, 0), narrow(wide(c, 0)));
                    *o = px(g, g, g, if self.key.is_some_and(|k| k[0] == v) { 0 } else { 255 });
                }
            }
            (color, depth) => {
                // One sample of up to 8 bits.
                let mask = (1u32 << depth) - 1;
                let per = 8 / depth as usize;
                let scale = 255 / mask;
                for (i, o) in out.enumerate() {
                    let v = row[i / per] as u32 >> (8 - depth as usize * (i % per + 1)) & mask;
                    *o = if color == 3 {
                        self.palette[v as usize]
                    } else {
                        let g = (v * scale) as u8;
                        px(g, g, g, if self.key.is_some_and(|k| k[0] as u32 == v) { 0 } else { 255 })
                    };
                }
            }
        }
    }
}

/// The nearest 8-bit value.
fn narrow(v: u16) -> u8 {
    ((v as u32 * 255 + 32895) >> 16) as u8
}

/// Writes an image; pixels are red, green, blue and alpha bytes, not
/// premultiplied.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    assert_eq!(rgba.len(), w * h * 4, "size of image");
    let opaque = rgba.chunks_exact(4).all(|c| c[3] == 255);
    let bpp = if opaque { 3 } else { 4 };
    let stride = w * bpp;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    let mut prev = vec![0u8; stride];
    let mut row = vec![0u8; stride];
    let mut tried = vec![0u8; stride];
    let mut best = vec![0u8; stride];
    for y in 0..h {
        for (o, c) in row.chunks_exact_mut(bpp).zip(rgba[y * w * 4..].chunks_exact(4)) {
            o.copy_from_slice(&c[..bpp]);
        }
        // The filter with the smallest differences usually compresses best.
        let mut least = (u64::MAX, 0);
        for kind in [0u8, 1, 2, 4] {
            for i in 0..stride {
                let left = if i >= bpp { row[i - bpp] } else { 0 };
                let corner = if i >= bpp { prev[i - bpp] } else { 0 };
                tried[i] = row[i].wrapping_sub(match kind {
                    0 => 0,
                    1 => left,
                    2 => prev[i],
                    _ => paeth(left, prev[i], corner),
                });
            }
            let cost: u64 = tried.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if cost < least.0 {
                least = (cost, kind);
                std::mem::swap(&mut best, &mut tried);
            }
        }
        raw.push(least.1);
        raw.extend_from_slice(&best);
        std::mem::swap(&mut prev, &mut row);
    }
    let mut out = SIGNATURE.to_vec();
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
        out.extend(crc32_more(crc32(kind), body).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend(width.to_be_bytes());
    head.extend(height.to_be_bytes());
    head.extend([8, if opaque { 2 } else { 6 }, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &deflate_zlib(&raw));
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for (w, h, opaque) in [(1u32, 1u32, true), (13, 7, false), (64, 50, true)] {
            let data: Vec<u8> = (0..w * h)
                .flat_map(|i| [i as u8, (i * 7) as u8, (i / 5) as u8, if opaque { 255 } else { (i * 3) as u8 }])
                .collect();
            let p = decode(&encode_png(w, h, &data)).unwrap();
            assert_eq!((p.width, p.height), (w, h));
            let got: Vec<u8> = p.frames[0].pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
            assert_eq!(got, data);
        }
    }

    #[test]
    fn narrowing_rounds() {
        for v in 0..=65535u16 {
            assert_eq!(narrow(v), (v as f64 / 257.0).round() as u8);
        }
    }
}
