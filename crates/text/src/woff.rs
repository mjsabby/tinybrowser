//! Compressed web fonts.

use crate::data::*;

/// Turns a WOFF or WOFF2 file into a plain font.
pub(crate) fn unpack(d: &[u8]) -> Option<Vec<u8>> {
    match u32(d, 0) {
        0x774f4646 => woff1(d),
        0x774f4632 => woff2(d),
        _ => None,
    }
}

/// Puts tables together to a font file.
pub(crate) fn assemble(flavor: u32, mut tables: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let n = tables.len();
    let mut out = Vec::with_capacity(12 + n * 16 + tables.iter().map(|t| t.1.len() + 3).sum::<usize>());
    out.extend(flavor.to_be_bytes());
    out.extend((n as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut at = 12 + n * 16;
    for (tag, data) in &tables {
        out.extend(tag.to_be_bytes());
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

const MAX_SIZE: usize = 100 << 20;

fn woff1(d: &[u8]) -> Option<Vec<u8>> {
    let mut tables = Vec::new();
    let mut total = 0;
    for i in 0..u16(d, 12) as usize {
        let at = 44 + i * 20;
        let (offset, packed, size) = (u32(d, at + 4) as usize, u32(d, at + 8) as usize, u32(d, at + 12) as usize);
        let data = d.get(offset..offset.checked_add(packed)?)?;
        total += size;
        if total > MAX_SIZE {
            return None;
        }
        let data = if packed < size { tb_image::inflate::inflate_zlib(data, size).ok()? } else { data.to_vec() };
        tables.push((u32(d, at), data));
    }
    Some(assemble(u32(d, 4), tables))
}

/// Tags that WOFF2 shortens to a number.
const KNOWN: &[u8; 252] = b"cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLCgasphdmxkernLTSHPCLT\
VDMXvheavmtxBASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacntavarbdatblocbslncvarfdscfeatfmtx\
fvargvarhstyjustlcarmortmorxopbdproptrakZapfSilfGlatGlocFeatSill";

const GLYF: u32 = u32::from_be_bytes(*b"glyf");
const LOCA: u32 = u32::from_be_bytes(*b"loca");
const HEAD: u32 = u32::from_be_bytes(*b"head");
const HHEA: u32 = u32::from_be_bytes(*b"hhea");
const HMTX: u32 = u32::from_be_bytes(*b"hmtx");

/// Reads values one after the other; `None` past the end.
struct Stream<'a>(&'a [u8]);

impl<'a> Stream<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16(self.take(2)?, 0))
    }
    /// 7 bits per byte, the highest first.
    fn base128(&mut self) -> Option<usize> {
        let mut v = 0u32;
        for i in 0..5 {
            let b = self.u8()?;
            if i == 0 && b == 0x80 || v >> 25 != 0 {
                return None;
            }
            v = v << 7 | (b & 127) as u32;
            if b < 128 {
                return Some(v as usize);
            }
        }
        None
    }
    /// 1 to 3 bytes, for numbers that are mostly small.
    fn short(&mut self) -> Option<usize> {
        Some(match self.u8()? {
            253 => self.u16()? as usize,
            254 => self.u8()? as usize + 506,
            255 => self.u8()? as usize + 253,
            n => n as usize,
        })
    }
}

fn woff2(d: &[u8]) -> Option<Vec<u8>> {
    let flavor = u32(d, 4);
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return None;
    }
    let mut dir = Stream(from(d, 48));
    let mut entries = Vec::new();
    let mut total = 0;
    for _ in 0..u16(d, 12) {
        let flags = dir.u8()?;
        let tag = match (flags & 63) as usize {
            63 => u32(dir.take(4)?, 0),
            i => u32(KNOWN, i * 4),
        };
        let version = flags >> 6;
        let size = dir.base128()?;
        let changed = if tag == GLYF || tag == LOCA { version != 3 } else { version != 0 };
        let stored = if changed { dir.base128()? } else { size };
        total += stored;
        if total > MAX_SIZE {
            return None;
        }
        entries.push((tag, changed, stored));
    }
    let data = tb_image::unbrotli(dir.take(u32(d, 20) as usize)?, total).ok()?;
    let mut data = Stream(&data);
    let mut tables = Vec::with_capacity(entries.len());
    let mut changed = Vec::new();
    for (tag, is_changed, size) in entries {
        let t = data.take(size)?;
        if is_changed {
            changed.push((tag, t));
        } else {
            tables.push((tag, t.to_vec()));
        }
    }
    let mut left = Vec::new();
    if let Some((_, t)) = changed.iter().find(|t| t.0 == GLYF) {
        let glyphs = glyphs(t)?;
        left = glyphs.left;
        tables.push((GLYF, glyphs.glyf));
        tables.push((LOCA, glyphs.loca));
        let head = &mut tables.iter_mut().find(|t| t.0 == HEAD)?.1;
        head.get_mut(50..52)?.copy_from_slice(&[0, 1]);
    }
    if let Some((_, t)) = changed.iter().find(|t| t.0 == HMTX) {
        let count = u16(&tables.iter().find(|t| t.0 == HHEA)?.1, 34) as usize;
        let mut s = Stream(t);
        let flags = s.u8()?;
        let widths = s.take(count * 2)?;
        let mut stored = |absent: bool, from: usize, to: usize| -> Option<Vec<u8>> {
            let n = to.checked_sub(from)?;
            if absent {
                Some(left.get(from..to)?.iter().flat_map(|v| v.to_be_bytes()).collect())
            } else {
                s.take(n * 2).map(<[u8]>::to_vec)
            }
        };
        let first = stored(flags & 1 != 0, 0, count)?;
        let rest = stored(flags & 2 != 0, count, left.len())?;
        let mut out = Vec::with_capacity(count * 4 + rest.len());
        for (w, l) in widths.chunks_exact(2).zip(first.chunks_exact(2)) {
            out.extend(w);
            out.extend(l);
        }
        out.extend(rest);
        tables.push((HMTX, out));
    }
    Some(assemble(flavor, tables))
}

struct Glyphs {
    glyf: Vec<u8>,
    loca: Vec<u8>,
    /// Left edge of every glyph.
    left: Vec<i16>,
}

/// Brings outlines, which WOFF2 stores as separate streams of similar values, back to
/// their usual form. Leaves out instructions as nothing here runs them.
fn glyphs(t: &[u8]) -> Option<Glyphs> {
    let mut s = Stream(t);
    let head = s.take(36)?;
    let count = u16(head, 4) as usize;
    let mut stream = |i: usize| s.take(u32(head, 8 + i * 4) as usize).map(Stream);
    let (mut contours, mut points, mut flags) = (stream(0)?, stream(1)?, stream(2)?);
    let (mut data, mut parts, mut bounds) = (stream(3)?, stream(4)?, stream(5)?);
    let has_bounds = bounds.take(count.div_ceil(32) * 4)?;
    let mut out = Glyphs { glyf: Vec::with_capacity(t.len() * 2), loca: Vec::new(), left: Vec::with_capacity(count) };
    let mut ends = Vec::new();
    let (mut kinds, mut xs, mut ys) = (Vec::new(), Vec::new(), Vec::new());
    for glyph in 0..count {
        out.loca.extend((out.glyf.len() as u32).to_be_bytes());
        let stored = if has_bounds[glyph / 8] & 0x80 >> (glyph % 8) != 0 { Some(bounds.take(8)?) } else { None };
        let n = contours.u16()?;
        if n == 0 {
            out.left.push(0);
            continue;
        }
        out.glyf.extend(n.to_be_bytes());
        if n == 0xffff {
            let stored = stored?;
            out.glyf.extend(stored);
            out.left.push(i16(stored, 0));
            let mut instructions = false;
            loop {
                let f = u16(parts.0, 0);
                let args = if f & 1 != 0 { 4 } else { 2 };
                let matrix = match f {
                    _ if f & 8 != 0 => 2,
                    _ if f & 0x40 != 0 => 4,
                    _ if f & 0x80 != 0 => 8,
                    _ => 0,
                };
                out.glyf.extend(parts.take(4 + args + matrix)?);
                instructions |= f & 0x100 != 0;
                if f & 0x20 == 0 {
                    break;
                }
            }
            if instructions {
                data.short()?;
                out.glyf.extend([0, 0]);
            }
        } else {
            ends.clear();
            let mut total = 0;
            for _ in 0..n {
                total += points.short()?;
                ends.extend((total.checked_sub(1)? as u16).to_be_bytes());
            }
            if total > 0xffff {
                return None;
            }
            for list in [&mut kinds, &mut xs, &mut ys] {
                list.clear();
            }
            let (mut x, mut y) = (0i32, 0i32);
            let mut area = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
            for &flag in flags.take(total)? {
                let (dx, dy) = triplet(flag & 127, &mut data)?;
                (x, y) = (x + dx, y + dy);
                area = [area[0].min(x), area[1].min(y), area[2].max(x), area[3].max(y)];
                let mut kind = (flag < 128) as u8;
                let mut put = |d: i32, short: u8, same: u8, to: &mut Vec<u8>| match d {
                    0 => kind |= same,
                    -255..=255 => {
                        kind |= short | if d > 0 { same } else { 0 };
                        to.push(d.unsigned_abs() as u8);
                    }
                    _ => to.extend((d as i16).to_be_bytes()),
                };
                put(dx, 2, 16, &mut xs);
                put(dy, 4, 32, &mut ys);
                kinds.push(kind);
            }
            data.short()?;
            match stored {
                Some(b) => {
                    out.glyf.extend(b);
                    out.left.push(i16(b, 0));
                }
                None => {
                    area.iter().for_each(|v| out.glyf.extend((*v as i16).to_be_bytes()));
                    out.left.push(area[0] as i16);
                }
            }
            out.glyf.extend(&ends);
            out.glyf.extend([0, 0]);
            for part in [&kinds, &xs, &ys] {
                out.glyf.extend(part);
            }
        }
        out.glyf.resize(out.glyf.len().next_multiple_of(4), 0);
        if out.glyf.len() > MAX_SIZE {
            return None;
        }
    }
    out.loca.extend((out.glyf.len() as u32).to_be_bytes());
    Some(out)
}

/// The step from one point to the next. How many bytes it takes depends on the flag.
fn triplet(flag: u8, data: &mut Stream) -> Option<(i32, i32)> {
    let f = flag as i32;
    let sign = |negative_if_even: i32, v: i32| if negative_if_even & 1 != 0 { v } else { -v };
    let b = |v: &[u8], i: usize| v[i] as i32;
    Some(match f {
        0..10 => (0, sign(f, ((f & 14) << 7) + b(data.take(1)?, 0))),
        10..20 => (sign(f, (((f - 10) & 14) << 7) + b(data.take(1)?, 0)), 0),
        20..84 => {
            let (k, v) = (f - 20, b(data.take(1)?, 0));
            (sign(f, 1 + (k & 0x30) + (v >> 4)), sign(f >> 1, 1 + ((k & 0x0c) << 2) + (v & 15)))
        }
        84..120 => {
            let (k, v) = (f - 84, data.take(2)?);
            (sign(f, 1 + ((k / 12) << 8) + b(v, 0)), sign(f >> 1, 1 + (((k % 12) >> 2) << 8) + b(v, 1)))
        }
        120..124 => {
            let v = data.take(3)?;
            (sign(f, (b(v, 0) << 4) + (b(v, 1) >> 4)), sign(f >> 1, ((b(v, 1) & 15) << 8) + b(v, 2)))
        }
        _ => {
            let v = data.take(4)?;
            (sign(f, (b(v, 0) << 8) + b(v, 1)), sign(f >> 1, (b(v, 2) << 8) + b(v, 3)))
        }
    })
}
