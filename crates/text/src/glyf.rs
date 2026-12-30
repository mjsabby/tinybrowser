//! TrueType outlines.

use crate::data::*;
use crate::font::{Font, Table};
use crate::var;
use tb_gfx::{Path, Point, pt};

/// A point of a contour. The last four of a glyph are not part of the outline but
/// hold its metrics: the left and right origin and the same for vertical text.
#[derive(Clone, Copy, Debug, Default)]
struct Dot {
    p: Point,
    on: bool,
    end: bool,
}

const MAX_DEPTH: usize = 8;
const MAX_POINTS: usize = 1 << 17;

fn glyph_data(font: &Font, glyph: u16) -> &[u8] {
    let loca = font.table(Table::Loca);
    let g = glyph as usize;
    let (a, b) = if font.long_loca {
        (u32(loca, g * 4) as usize, u32(loca, g * 4 + 4) as usize)
    } else {
        (u16(loca, g * 2) as usize * 2, u16(loca, g * 2 + 2) as usize * 2)
    };
    font.table(Table::Glyf).get(a..b).unwrap_or(&[])
}

/// The outline in font units with the y axis pointing up, and the width after
/// variations.
pub(crate) fn outline(font: &Font, glyph: u16, coords: &[f32]) -> (Path, f32) {
    let mut dots = Vec::new();
    load(font, glyph, coords, 0, &mut dots);
    let n = dots.len().saturating_sub(4);
    let (left, right) = dots.get(n..).filter(|d| d.len() == 4).map_or((0.0, 0.0), |d| (d[0].p.x, d[1].p.x));
    // The left side bearing decides where the outline is, not its own coordinates.
    if left != 0.0 {
        dots[..n].iter_mut().for_each(|d| d.p.x -= left);
    }
    (to_path(&dots[..n]), right - left)
}

/// Adds the points of a glyph and its four metric points.
fn load(font: &Font, glyph: u16, coords: &[f32], depth: usize, out: &mut Vec<Dot>) {
    let data = glyph_data(font, glyph);
    let contours = i16(data, 0);
    let (width, bearing) = font.h_metrics(glyph);
    let origin = if data.is_empty() { 0.0 } else { i16(data, 2) as f32 - bearing as f32 };
    let metrics = [pt(origin, 0.0), pt(origin + width as f32, 0.0), pt(0.0, 0.0), pt(0.0, 0.0)].map(|p| Dot {
        p,
        on: true,
        end: false,
    });
    let from = out.len();
    if data.is_empty() || depth > MAX_DEPTH || out.len() > MAX_POINTS {
        out.extend(metrics);
        vary(font, glyph, coords, &mut out[from..]);
        return;
    }
    if contours >= 0 {
        simple(data, contours as usize, out);
        out.extend(metrics);
        vary(font, glyph, coords, &mut out[from..]);
        return;
    }

    // Other glyphs, moved and scaled.
    let mut parts = Vec::new();
    let mut at = 10;
    loop {
        let (flags, id) = (u16(data, at), u16(data, at + 2));
        at += 4;
        let args = if flags & 1 != 0 {
            at += 4;
            (i16(data, at - 4), i16(data, at - 2))
        } else {
            at += 2;
            if flags & 2 != 0 {
                (u8(data, at - 2) as i8 as i16, u8(data, at - 1) as i8 as i16)
            } else {
                (u8(data, at - 2) as i16, u8(data, at - 1) as i16)
            }
        };
        let mut m = [1.0, 0.0, 0.0, 1.0];
        if flags & 8 != 0 {
            let s = f2dot14(data, at);
            m = [s, 0.0, 0.0, s];
            at += 2;
        } else if flags & 0x40 != 0 {
            m = [f2dot14(data, at), 0.0, 0.0, f2dot14(data, at + 2)];
            at += 4;
        } else if flags & 0x80 != 0 {
            m = [f2dot14(data, at), f2dot14(data, at + 2), f2dot14(data, at + 4), f2dot14(data, at + 6)];
            at += 8;
        }
        parts.push((flags, id, args, m));
        if flags & 0x20 == 0 || at >= data.len() || parts.len() > 256 {
            break;
        }
    }
    // Variations move the parts as if each were a point.
    let mut offsets: Vec<Dot> = parts
        .iter()
        .map(|&(flags, _, (x, y), _)| {
            let p = if flags & 2 != 0 { pt(x as f32, y as f32) } else { pt(0.0, 0.0) };
            Dot { p, on: true, end: true }
        })
        .collect();
    offsets.extend(metrics);
    vary(font, glyph, coords, &mut offsets);
    let mut own: [Dot; 4] = offsets[parts.len()..].try_into().unwrap();
    for (&(flags, id, (x, y), m), offset) in parts.iter().zip(&offsets) {
        let start = out.len();
        load(font, id, coords, depth + 1, out);
        let n = out.len() - 4;
        if flags & 0x200 != 0 {
            own = out[n..].try_into().unwrap();
        }
        out.truncate(n);
        let apply = |p: Point| pt(p.x * m[0] + p.y * m[2], p.x * m[1] + p.y * m[3]);
        for d in &mut out[start..] {
            d.p = apply(d.p);
        }
        let mut shift = offset.p;
        if flags & 2 == 0 {
            // Two points that have to meet.
            let (a, b) = (from + x as u16 as usize, start + y as u16 as usize);
            shift = match (out.get(a), out.get(b)) {
                (Some(a), Some(b)) => a.p - b.p,
                _ => pt(0.0, 0.0),
            };
        } else if flags & 0x800 != 0 {
            let length = |a: f32, b: f32| (a * a + b * b).sqrt();
            shift = pt(shift.x * length(m[0], m[1]), shift.y * length(m[2], m[3]));
        }
        for d in &mut out[start..] {
            d.p = d.p + shift;
        }
    }
    out.extend(own);
}

fn simple(data: &[u8], contours: usize, out: &mut Vec<Dot>) {
    let from = out.len();
    let ends = |i: usize| u16(data, 10 + i * 2) as usize;
    let count = if contours == 0 { 0 } else { ends(contours - 1) + 1 };
    let mut at = 10 + contours * 2;
    at += 2 + u16(data, at) as usize;
    let mut flags = Vec::with_capacity(count);
    while flags.len() < count {
        if at >= data.len() {
            return;
        }
        let f = u8(data, at);
        at += 1;
        flags.push(f);
        if f & 8 != 0 {
            let repeat = (u8(data, at) as usize).min(count - flags.len());
            at += 1;
            flags.resize(flags.len() + repeat, f);
        }
    }
    out.extend(flags.iter().map(|f| Dot { on: f & 1 != 0, ..Default::default() }));
    let dots = &mut out[from..];
    for (short, same) in [(2, 16), (4, 32)] {
        let mut v = 0i32;
        for (d, &f) in dots.iter_mut().zip(&flags) {
            if f & short != 0 {
                let step = u8(data, at) as i32;
                at += 1;
                v += if f & same != 0 { step } else { -step };
            } else if f & same == 0 {
                v += i16(data, at) as i32;
                at += 2;
            }
            *if short == 2 { &mut d.p.x } else { &mut d.p.y } = v as f32;
        }
    }
    for i in 0..contours {
        if let Some(d) = dots.get_mut(ends(i)) {
            d.end = true;
        }
    }
}

/// Adds the deltas of a variable font to the points of a glyph.
fn vary(font: &Font, glyph: u16, coords: &[f32], dots: &mut [Dot]) {
    let gvar = font.table(Table::Gvar);
    if coords.iter().all(|&c| c == 0.0) || gvar.is_empty() || glyph >= u16(gvar, 12) {
        return;
    }
    let shared = from(gvar, u32(gvar, 8) as usize);
    let g = glyph as usize;
    let (a, b) = if u16(gvar, 14) & 1 != 0 {
        (u32(gvar, 20 + g * 4) as usize, u32(gvar, 24 + g * 4) as usize)
    } else {
        (u16(gvar, 20 + g * 2) as usize * 2, u16(gvar, 22 + g * 2) as usize * 2)
    };
    let data = from(gvar, u32(gvar, 16) as usize).get(a..b).unwrap_or(&[]);
    if data.is_empty() {
        return;
    }
    let (tuples, common) = var::tuples(data, shared, coords);
    let original: Vec<Point> = dots.iter().map(|d| d.p).collect();
    let mut moves: Vec<Option<Point>> = Vec::new();
    for t in tuples {
        let mut at = 0;
        let own = if t.own_points { var::packed_points(t.data, &mut at) } else { None };
        let points = if t.own_points { own.as_ref() } else { common.as_ref() };
        let count = points.map_or(dots.len(), Vec::len);
        let xs = var::packed_deltas(t.data, &mut at, count);
        let ys = var::packed_deltas(t.data, &mut at, count);
        let deltas = xs.into_iter().zip(ys).map(|(x, y)| pt(x * t.scalar, y * t.scalar));
        match points {
            None => {
                for (d, delta) in dots.iter_mut().zip(deltas) {
                    d.p = d.p + delta;
                }
            }
            Some(points) => {
                moves.clear();
                moves.resize(dots.len(), None);
                for (&i, delta) in points.iter().zip(deltas) {
                    if let Some(m) = moves.get_mut(i as usize) {
                        *m = Some(delta);
                    }
                }
                interpolate(dots, &original, &mut moves);
                for (d, m) in dots.iter_mut().zip(&moves) {
                    d.p = d.p + m.unwrap_or_default();
                }
            }
        }
    }
}

/// Points without a delta follow their neighbours on the contour.
fn interpolate(dots: &[Dot], original: &[Point], moves: &mut [Option<Point>]) {
    let mut start = 0;
    for end in 0..dots.len() {
        if !dots[end].end {
            continue;
        }
        let range = start..end + 1;
        start = end + 1;
        let known: Vec<usize> = range.clone().filter(|&i| moves[i].is_some()).collect();
        if known.is_empty() || known.len() == range.len() {
            continue;
        }
        for (k, &a) in known.iter().enumerate() {
            let b = known[(k + 1) % known.len()];
            let (da, db) = (moves[a].unwrap(), moves[b].unwrap());
            let mut i = a;
            loop {
                i = if i + 1 == range.end { range.start } else { i + 1 };
                if i == b {
                    break;
                }
                let along = |v: f32, a: f32, b: f32, da: f32, db: f32| {
                    let ((lo, dlo), (hi, dhi)) = if a <= b { ((a, da), (b, db)) } else { ((b, db), (a, da)) };
                    if lo == hi {
                        if dlo == dhi { dlo } else { 0.0 }
                    } else if v <= lo {
                        dlo
                    } else if v >= hi {
                        dhi
                    } else {
                        dlo + (dhi - dlo) * (v - lo) / (hi - lo)
                    }
                };
                let (p, a, b) = (original[i], original[a], original[b]);
                moves[i] = Some(pt(along(p.x, a.x, b.x, da.x, db.x), along(p.y, a.y, b.y, da.y, db.y)));
            }
        }
    }
}

fn to_path(dots: &[Dot]) -> Path {
    let mut path = Path::new();
    let mut from = 0;
    for end in 0..dots.len() {
        if !dots[end].end {
            continue;
        }
        let contour = &dots[from..=end];
        from = end + 1;
        if contour.len() < 2 {
            continue;
        }
        let n = contour.len();
        // Starts on the curve; between two control points there is one in the middle.
        let first = contour.iter().position(|d| d.on);
        let (start, skip) = match first {
            Some(i) => (contour[i].p, i + 1),
            None => (contour[n - 1].p.lerp(contour[0].p, 0.5), 0),
        };
        path.move_to(start);
        let mut control: Option<Point> = None;
        for k in 0..n - usize::from(first.is_some()) {
            let d = contour[(skip + k) % n];
            match (control, d.on) {
                (None, true) => path.line_to(d.p),
                (None, false) => control = Some(d.p),
                (Some(c), true) => {
                    path.quad_to(c, d.p);
                    control = None;
                }
                (Some(c), false) => {
                    path.quad_to(c, c.lerp(d.p, 0.5));
                    control = Some(d.p);
                }
            }
        }
        if let Some(c) = control {
            path.quad_to(c, start);
        }
        path.close();
    }
    path
}
