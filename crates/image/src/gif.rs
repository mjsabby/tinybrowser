//! GIF images and animations.

use crate::*;

const BAD: Error = Error("damaged GIF image");

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let r = self.data.get(self.at..self.at + n).ok_or(Error("GIF image ends too early"))?;
        self.at += n;
        Ok(r)
    }
    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn number(&mut self) -> Result<u32, Error> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]) as u32)
    }
    fn palette(&mut self, flags: u8) -> Result<Option<Vec<u32>>, Error> {
        if flags & 0x80 == 0 {
            return Ok(None);
        }
        let colors = self.take(3 << (flags & 7) << 1)?;
        Ok(Some(colors.chunks_exact(3).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 255])).collect()))
    }
    /// Data in blocks of up to 255 bytes, put together.
    fn blocks(&mut self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        loop {
            let n = self.byte()? as usize;
            if n == 0 {
                return Ok(out);
            }
            match self.take(n) {
                Ok(b) => out.extend_from_slice(b),
                // Shows what there is of an incomplete image.
                Err(_) if !out.is_empty() => return Ok(out),
                Err(e) => return Err(e),
            }
        }
    }
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let mut r = Reader { data, at: 6 };
    Some((r.number().ok()?, r.number().ok()?))
}

pub(crate) fn decode(data: &[u8]) -> Result<Picture, Error> {
    let mut r = Reader { data, at: 6 };
    let (width, height) = (r.number()?, r.number()?);
    check_size(width, height)?;
    let flags = r.byte()?;
    r.take(2)?;
    let global = r.palette(flags)?;
    let (w, h) = (width as usize, height as usize);
    let mut canvas = vec![0u32; w * h];
    let mut frames: Vec<Frame> = Vec::new();
    let mut loops = Some(1);
    // Delay in ms, what happens to the frame afterwards, transparent colour.
    let mut control = (0, 0, None);
    let mut total = 0usize;
    loop {
        let kind = match r.byte() {
            Ok(k) => k,
            Err(_) if !frames.is_empty() => break,
            Err(e) => return Err(e),
        };
        match kind {
            0x21 => match r.byte()? {
                0xf9 => {
                    let b = r.blocks()?;
                    if b.len() >= 4 {
                        let delay = u16::from_le_bytes([b[1], b[2]]) as u32 * 10;
                        control = (delay, b[0] >> 2 & 7, (b[0] & 1 != 0).then_some(b[3]));
                    }
                }
                0xff => {
                    let b = r.blocks()?;
                    if (b.starts_with(b"NETSCAPE2.0") || b.starts_with(b"ANIMEXTS1.0")) && b.get(11) == Some(&1) {
                        let n = u16::from_le_bytes([*b.get(12).unwrap_or(&0), *b.get(13).unwrap_or(&0)]) as u32;
                        loops = if n == 0 { None } else { Some(n + 1) };
                    }
                }
                _ => drop(r.blocks()?),
            },
            0x2c => {
                let (x, y) = (r.number()? as usize, r.number()? as usize);
                let (fw, fh) = (r.number()? as usize, r.number()? as usize);
                let flags = r.byte()?;
                let local = r.palette(flags)?;
                let palette = local.as_ref().or(global.as_ref()).ok_or(BAD)?;
                let min = r.byte()?;
                let packed = r.blocks()?;
                let (delay, disposal, clear) = std::mem::take(&mut control);
                let before = (disposal == 3).then(|| canvas.clone());
                let indices = unpack(&packed, min, fw * fh)?;
                for (i, row) in indices.chunks(fw.max(1)).enumerate() {
                    let sy = y + if flags & 0x40 != 0 { interlaced(i, fh) } else { i };
                    if sy >= h || x >= w {
                        continue;
                    }
                    for (o, &c) in canvas[sy * w + x..(sy + 1) * w].iter_mut().zip(row) {
                        if Some(c) != clear {
                            *o = palette.get(c as usize).copied().unwrap_or(0xff00_0000);
                        }
                    }
                }
                total += w * h;
                if total > MAX_PIXELS {
                    return Err(Error("animation is too large"));
                }
                // Browsers slow down what asks for impossible speeds.
                let delay = if delay <= 10 { 100 } else { delay };
                frames.push(Frame { pixels: canvas.clone(), delay });
                match (disposal, before) {
                    (3, Some(b)) => canvas = b,
                    (2, _) => {
                        for sy in y..(y + fh).min(h) {
                            canvas[sy * w + x.min(w)..sy * w + (x + fw).min(w)].fill(0);
                        }
                    }
                    _ => {}
                }
            }
            0x3b => break,
            _ if !frames.is_empty() => break,
            _ => return Err(BAD),
        }
    }
    if frames.is_empty() {
        return Err(BAD);
    }
    Ok(Picture { width, height, frames, loops })
}

/// The row that the `i`th row of an interlaced image belongs to.
fn interlaced(mut i: usize, h: usize) -> usize {
    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
        let n = h.saturating_sub(start).div_ceil(step);
        if i < n {
            return start + i * step;
        }
        i -= n;
    }
    h
}

/// Decompresses the variable-length codes of LZW.
fn unpack(data: &[u8], min: u8, total: usize) -> Result<Vec<u8>, Error> {
    if !(1..=8).contains(&min) {
        return Err(BAD);
    }
    let clear = 1usize << min;
    // Every code stands for the string of an earlier one plus a byte.
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut length = [0u16; 4096];
    for i in 0..clear {
        suffix[i] = i as u8;
        length[i] = 1;
    }
    let mut out = Vec::with_capacity(total.min(data.len().saturating_mul(16)));
    let (mut bits, mut count, mut size) = (0u32, 0, min as u32 + 1);
    let mut next = clear + 2;
    let mut last: Option<usize> = None;
    for &b in data {
        bits |= (b as u32) << count;
        count += 8;
        while count >= size {
            let code = (bits & ((1 << size) - 1)) as usize;
            bits >>= size;
            count -= size;
            if code == clear {
                size = min as u32 + 1;
                next = clear + 2;
                last = None;
                continue;
            }
            if code == clear + 1 || out.len() >= total {
                out.resize(total, 0);
                return Ok(out);
            }
            let known = code < clear || (code >= clear + 2 && code < next);
            let Some(l) = last else {
                if code >= clear {
                    return Err(BAD);
                }
                out.push(code as u8);
                last = Some(code);
                continue;
            };
            if !known && (code != next || next >= 4096) {
                return Err(BAD);
            }
            // A code may be used right when it is being defined: it then repeats
            // the last string and its first byte.
            let source = if known { code } else { l };
            let n = length[source] as usize;
            let start = out.len();
            out.resize(start + n, 0);
            let mut c = source;
            for i in (start..start + n).rev() {
                out[i] = suffix[c];
                c = prefix[c] as usize;
            }
            let first = out[start];
            if !known {
                out.push(first);
            }
            if next < 4096 {
                prefix[next] = l as u16;
                suffix[next] = first;
                length[next] = length[l] + 1;
                next += 1;
                if next == 1 << size && size < 12 {
                    size += 1;
                }
            }
            last = Some(code);
        }
    }
    out.resize(total, 0);
    Ok(out)
}
