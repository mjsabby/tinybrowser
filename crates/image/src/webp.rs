//! The container of WebP images: transparency and animation around VP8 frames.

use crate::*;

const BAD: Error = Error("damaged WebP image");
const SHORT: Error = Error("WebP image ends too early");

type Chunk<'a> = ([u8; 4], &'a [u8]);

fn chunks(data: &[u8]) -> Vec<Chunk<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(h) = data.get(at..at + 8) {
        let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        let end = (at + 8).saturating_add(n).min(data.len());
        out.push(([h[0], h[1], h[2], h[3]], &data[at + 8..end]));
        at = end + n % 2;
    }
    out
}

/// A number of three bytes.
fn wide(b: &[u8], i: usize) -> u32 {
    b[i] as u32 | (b[i + 1] as u32) << 8 | (b[i + 2] as u32) << 16
}

pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let (kind, body) = *chunks(data.get(12..)?).first()?;
    match &kind {
        b"VP8X" if body.len() >= 10 => Some((wide(body, 4) + 1, wide(body, 7) + 1)),
        b"VP8L" => vp8l::size(body),
        b"VP8 " => vp8::size(body),
        _ => None,
    }
}

pub(crate) fn decode(data: &[u8]) -> Result<Picture, Error> {
    let all = chunks(data.get(12..).ok_or(SHORT)?);
    if !all.iter().any(|c| &c.0 == b"ANMF") {
        let (w, h, pixels) = frame(&all)?;
        return Ok(Picture::still(w, h, pixels));
    }
    let (width, height) = size(data).ok_or(BAD)?;
    check_size(width, height)?;
    let (w, h) = (width as usize, height as usize);
    let mut canvas = vec![0u32; w * h];
    let mut frames = Vec::new();
    let mut loops = None;
    for (kind, body) in &all {
        if kind == b"ANIM" && body.len() >= 6 {
            let n = u16::from_le_bytes([body[4], body[5]]) as u32;
            loops = (n > 0).then_some(n);
        }
        if kind != b"ANMF" {
            continue;
        }
        if body.len() < 16 {
            return Err(SHORT);
        }
        let (x, y) = (wide(body, 0) as usize * 2, wide(body, 3) as usize * 2);
        let (fw, fh, pixels) = frame(&chunks(&body[16..]))?;
        let (fw, fh) = (fw as usize, fh as usize);
        if (fw as u32, fh as u32) != (wide(body, 6) + 1, wide(body, 9) + 1) || x + fw > w || y + fh > h {
            return Err(BAD);
        }
        let (replace, clear) = (body[15] & 2 != 0, body[15] & 1 != 0);
        for (i, row) in pixels.chunks(fw).enumerate() {
            let to = &mut canvas[(y + i) * w + x..][..fw];
            if replace {
                to.copy_from_slice(row);
            } else {
                to.iter_mut().zip(row).for_each(|(d, s)| *d = over(*d, *s));
            }
        }
        if (frames.len() + 1) * w * h > MAX_PIXELS {
            return Err(Error("animation is too large"));
        }
        frames.push(Frame { pixels: canvas.clone(), delay: wide(body, 12).max(10) });
        if clear {
            for row in canvas[y * w..].chunks_mut(w).take(fh) {
                row[x..x + fw].fill(0);
            }
        }
    }
    Ok(Picture { width, height, frames, loops })
}

/// Puts a pixel in front of another; neither is premultiplied.
fn over(d: u32, s: u32) -> u32 {
    let (sa, da) = (s >> 24, d >> 24);
    if sa == 255 || da == 0 {
        return s;
    }
    if sa == 0 {
        return d;
    }
    let rest = da * (255 - sa) / 255;
    let a = sa + rest;
    let mix = |i: u32| ((s >> i & 255) * sa + (d >> i & 255) * rest) / a << i;
    mix(0) | mix(8) | mix(16) | a << 24
}

fn frame(chunks: &[Chunk]) -> Result<(u32, u32, Vec<u32>), Error> {
    let find = |name: &[u8; 4]| chunks.iter().find(|c| &c.0 == name).map(|c| c.1);
    if let Some(body) = find(b"VP8L") {
        return vp8l::decode(body);
    }
    let planes = vp8::decode(find(b"VP8 ").ok_or(BAD)?)?;
    let mut pixels = planes.to_pixels();
    if let Some(body) = find(b"ALPH") {
        for (p, a) in pixels.iter_mut().zip(alpha(body, planes.width, planes.height)?) {
            *p = (*p & 0x00ff_ffff) | (a as u32) << 24;
        }
    }
    Ok((planes.width as u32, planes.height as u32, pixels))
}

fn alpha(body: &[u8], w: usize, h: usize) -> Result<Vec<u8>, Error> {
    let (head, data) = body.split_first().ok_or(SHORT)?;
    let mut a: Vec<u8> = match head & 3 {
        0 => data.get(..w * h).ok_or(SHORT)?.to_vec(),
        1 => vp8l::stream(data, w, h)?.iter().map(|p| (p >> 8) as u8).collect(),
        _ => return Err(BAD),
    };
    let filter = head >> 2 & 3;
    if filter > 0 {
        for i in 1..a.len() {
            let (x, y) = (i % w, i / w);
            let guess = match filter {
                _ if y == 0 => a[i - 1],
                _ if x == 0 => a[i - w],
                1 => a[i - 1],
                2 => a[i - w],
                _ => (a[i - 1] as i32 + a[i - w] as i32 - a[i - w - 1] as i32).clamp(0, 255) as u8,
            };
            a[i] = a[i].wrapping_add(guess);
        }
    }
    Ok(a)
}
