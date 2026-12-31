//! Glyphs with colours of their own: layers and painting instructions (COLR), and
//! pictures (CBDT, sbix).

use crate::data::*;
use crate::font::{Face, Table};
use crate::var::{self, Scalars};
use std::sync::Arc;
use tb_gfx::canvas::Layer;
use tb_gfx::paint::{Gradient, Paint, Shape, Stop};
use tb_gfx::path::FillRule;
use tb_gfx::{BlendMode, Canvas, Color, Image, Path, Point, Rect, Transform, pt};

/// A glyph drawn at some size.
#[derive(Clone, Debug)]
pub struct ColorGlyph {
    pub image: Image,
    /// Position of the image relative to the origin of the glyph.
    pub x: i32,
    pub y: i32,
}

/// Paint operations of one glyph at most; fonts can reuse parts, so a small one could
/// ask for billions.
const MAX_STEPS: u32 = 100_000;
const MAX_DEPTH: u32 = 64;
/// Edge of the largest image.
const MAX_SIZE: i32 = 4096;

impl Face {
    /// Whether some glyphs have colours.
    pub fn has_color(&self) -> bool {
        [Table::Colr, Table::Cblc, Table::Sbix].iter().any(|&t| !self.font.table(t).is_empty())
    }

    /// Draws a glyph with colours. `None` if it is a usual one. `size` is in pixels,
    /// `shift` moves it by a part of a pixel, and `ink` is the colour of the text, which
    /// parts of the glyph can use.
    pub fn color_glyph(&self, glyph: u16, size: f32, shift: f32, ink: Color) -> Option<ColorGlyph> {
        let colr = self.font.table(Table::Colr);
        if !colr.is_empty()
            && let Some(found) = self.painted(colr, glyph, size, shift, ink)
        {
            return found;
        }
        self.picture(glyph, size, shift)
    }

    fn painted(&self, colr: &[u8], glyph: u16, size: f32, shift: f32, ink: Color) -> Option<Option<ColorGlyph>> {
        let source = find_source(colr, glyph)?;
        let store = if u16(colr, 0) >= 1 { offset32(colr, 30).unwrap_or(&[]) } else { &[] };
        let varies = !store.is_empty() && !self.coords.is_empty();
        let mut p = Painter {
            face: self,
            colr,
            ink,
            store,
            scalars: if varies { Scalars::new(store, &self.coords) } else { Scalars::default() },
            colors: palette(self.font.table(Table::Cpal)),
            steps: 0,
            canvas: None,
            bounds: Rect::default(),
        };
        let scale = size / self.font.units;
        // Fonts have the y axis pointing up.
        let m = Transform::new(scale, 0.0, 0.0, -scale, shift, 0.0);
        let area = match p.clip_box(glyph) {
            Some(r) => m.apply_rect(&r),
            None => {
                p.draw(&source, &m, 0);
                p.bounds
            }
        };
        let area = area.round_out();
        if area.is_empty() || area.width() > MAX_SIZE || area.height() > MAX_SIZE {
            return Some(None);
        }
        let mut canvas = Canvas::new(area.width() as u32, area.height() as u32);
        canvas.translate(-area.x0 as f32, -area.y0 as f32);
        let m = canvas.transform().then_inner(&m);
        p.canvas = Some(canvas);
        p.steps = 0;
        p.draw(&source, &m, 0);
        let image = p.canvas?.snapshot();
        Some(Some(ColorGlyph { image, x: area.x0, y: area.y0 }))
    }

    fn picture(&self, glyph: u16, size: f32, shift: f32) -> Option<ColorGlyph> {
        let p = strike(self.font.table(Table::Cblc), self.font.table(Table::Cbdt), glyph, size)
            .or_else(|| sbix(self.font.table(Table::Sbix), self.font.glyph_count, glyph, size))?;
        let image = tb_image::decode(p.data).ok()?;
        let (w, h) = (image.width, image.height);
        let frame = image.frames.first()?;
        let source = Image::from_rgba8(w, h, &frame.pixels.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<u8>>());
        let scale = size / p.size;
        let y = if p.from_bottom { -p.y - h as f32 } else { -p.y };
        // Whole pixels keep the picture sharp.
        let (w, h) = ((w as f32 * scale).round().max(1.0), (h as f32 * scale).round().max(1.0));
        if w.max(h) > MAX_SIZE as f32 {
            return None;
        }
        let image = source.resize(w as u32, h as u32);
        Some(ColorGlyph { image, x: (p.x * scale + shift).round() as i32, y: (y * scale).round() as i32 })
    }
}

/// The first palette.
fn palette(cpal: &[u8]) -> Vec<Color> {
    let count = u16(cpal, 2) as usize;
    let first = u16(cpal, 12) as usize;
    let colors = offset32(cpal, 8).unwrap_or(&[]);
    let color = |i: usize| {
        let c = slice(colors, (first + i) * 4, 4);
        if c.len() < 4 { Color::new(0.0, 0.0, 0.0, 0.0) } else { Color::rgba8(c[2], c[1], c[0], c[3]) }
    };
    (0..count).map(color).collect()
}

#[derive(Clone, Copy)]
enum Source<'a> {
    /// Pairs of a glyph and a colour.
    Layers(&'a [u8]),
    Paint(&'a [u8]),
}

fn find_source(colr: &[u8], glyph: u16) -> Option<Source<'_>> {
    if u16(colr, 0) >= 1
        && let Some(list) = offset32(colr, 14)
        && let Some(i) = search(u32(list, 0) as usize, glyph as u32, |i| u16(list, 4 + i * 6) as u32)
    {
        return offset32(list, 4 + i * 6 + 2).map(Source::Paint);
    }
    let base = offset32(colr, 4)?;
    let i = search(u16(colr, 2) as usize, glyph as u32, |i| u16(base, i * 6) as u32)?;
    let (first, count) = (u16(base, i * 6 + 2) as usize, u16(base, i * 6 + 4) as usize);
    Some(Source::Layers(slice(offset32(colr, 8)?, first * 4, count * 4)))
}

fn offset24(d: &[u8], at: usize) -> &[u8] {
    match u24(d, at) {
        0 => &[],
        o => from(d, o as usize),
    }
}

struct Painter<'a> {
    face: &'a Face,
    colr: &'a [u8],
    ink: Color,
    store: &'a [u8],
    scalars: Scalars,
    colors: Vec<Color>,
    steps: u32,
    /// Absent while only finding out the size.
    canvas: Option<Canvas<'static>>,
    bounds: Rect,
}

/// The values of a paint: numbers in the table, which variations can change.
struct Values<'p, 'a> {
    painter: &'p Painter<'a>,
    d: &'a [u8],
    index: Option<u32>,
}

impl Values<'_, '_> {
    fn delta(&self, i: usize) -> f32 {
        match self.index {
            Some(base) if base != u32::MAX && !self.painter.scalars.is_empty() => {
                let (outer, inner) = var::map_index(offset32(self.painter.colr, 26), base.wrapping_add(i as u32));
                self.painter.scalars.delta(self.painter.store, outer, inner)
            }
            _ => 0.0,
        }
    }
    /// The `i`-th value, a number of font units.
    fn units(&self, at: usize, i: usize) -> f32 {
        i16(self.d, at) as f32 + self.delta(i)
    }
    fn part(&self, at: usize, i: usize) -> f32 {
        f2dot14(self.d, at) + self.delta(i) / 16384.0
    }
    fn fixed(&self, at: usize, i: usize) -> f32 {
        fixed(self.d, at) + self.delta(i) / 65536.0
    }
}

impl<'a> Painter<'a> {
    fn values(&self, d: &'a [u8], index_at: Option<usize>) -> Values<'_, 'a> {
        Values { painter: self, d, index: index_at.map(|at| u32(d, at)) }
    }

    fn color(&self, index: u16, alpha: f32) -> Color {
        let c = if index == 0xffff { Some(self.ink) } else { self.colors.get(index as usize).copied() };
        c.unwrap_or(Color::new(0.0, 0.0, 0.0, 0.0)).fade(alpha.clamp(0.0, 1.0))
    }

    /// The area the font promises to stay in.
    fn clip_box(&self, glyph: u16) -> Option<Rect> {
        if u16(self.colr, 0) < 1 {
            return None;
        }
        let list = offset32(self.colr, 22)?;
        let count = u32(list, 1) as usize;
        let i = search_range(count, glyph, |i| (u16(list, 5 + i * 7), u16(list, 7 + i * 7)))?;
        let b = offset24(list, 5 + i * 7 + 4);
        let v = self.values(b, (u8(b, 0) == 2).then_some(9));
        let (x0, y0, x1, y1) = (v.units(1, 0), v.units(3, 1), v.units(5, 2), v.units(7, 3));
        Some(Rect::from_edges(x0, y0, x1, y1))
    }

    fn outline(&self, glyph: u16) -> Path {
        // Faces have the y axis pointing down, instructions up.
        self.face.outline(glyph).transform(&Transform::scale(1.0, -1.0))
    }

    fn draw(&mut self, source: &Source<'a>, m: &Transform, depth: u32) {
        match source {
            Source::Layers(layers) => {
                for l in layers.chunks_exact(4) {
                    let path = self.outline(u16(l, 0));
                    self.fill(&path, m, &Paint::Color(self.color(u16(l, 2), 1.0)));
                }
            }
            Source::Paint(p) => self.paint(p, m, depth),
        }
    }

    fn fill(&mut self, path: &Path, m: &Transform, paint: &Paint) {
        match &mut self.canvas {
            None => self.bounds = self.bounds.union(&m.apply_rect(&path.bounds())),
            Some(c) => {
                c.save();
                c.set_transform(*m);
                c.fill_path(path, FillRule::NonZero, paint);
                c.restore();
            }
        }
    }

    /// A colour or gradient. `inner` leads from its space to that of the shape.
    fn simple(&self, d: &'a [u8], inner: &Transform) -> Option<Paint> {
        let format = u8(d, 0);
        match format {
            2 | 3 => {
                let v = self.values(d, (format == 3).then_some(5));
                Some(Paint::Color(self.color(u16(d, 1), v.part(3, 0))))
            }
            4..=9 => {
                let varies = format % 2 == 1;
                let line = offset24(d, 1);
                let (mut stops, repeat) = self.stops(line, varies)?;
                // Stops can go beyond 0 and 1; the shape has to follow.
                let (first, last) = (stops[0].at, stops[stops.len() - 1].at);
                let span = last - first;
                if span <= 0.0 {
                    if repeat != 0 || format >= 8 {
                        return Some(Paint::Color(stops[stops.len() - 1].color));
                    }
                } else {
                    stops.iter_mut().for_each(|s| s.at = (s.at - first) / span);
                }
                let (first, last) = if span <= 0.0 { (first, first + 1e-4) } else { (first, last) };
                let shape = match format {
                    4 | 5 => {
                        let v = self.values(d, varies.then_some(16));
                        let p = |i: usize| pt(v.units(4 + i * 4, i * 2), v.units(6 + i * 4, i * 2 + 1));
                        let (p0, p1, p2) = (p(0), p(1), p(2));
                        // Colours are constant along the direction to the third point.
                        let normal = (p2 - p0).perp();
                        let n2 = normal.dot(normal);
                        if n2 == 0.0 {
                            return None;
                        }
                        let end = p0 + normal * ((p1 - p0).dot(normal) / n2);
                        let length = end - p0;
                        if length.dot(length) == 0.0 {
                            return Some(Paint::Color(stops[stops.len() - 1].color));
                        }
                        Shape::Linear { from: p0 + length * first, to: p0 + length * last }
                    }
                    6 | 7 => {
                        let v = self.values(d, varies.then_some(16));
                        let (c0, r0) = (pt(v.units(4, 0), v.units(6, 1)), u16(d, 8) as f32 + v.delta(2));
                        let (c1, r1) = (pt(v.units(10, 3), v.units(12, 4)), u16(d, 14) as f32 + v.delta(5));
                        let at = |t: f32| (c0 + (c1 - c0) * t, r0 + (r1 - r0) * t);
                        let ((from, r0), (to, r1)) = (at(first), at(last));
                        Shape::Radial { from, r0, to, r1 }
                    }
                    _ => {
                        let v = self.values(d, varies.then_some(12));
                        let center = pt(v.units(4, 0), v.units(6, 1));
                        let (start, end) = ((v.part(8, 2) + 1.0) * 0.5, (v.part(10, 3) + 1.0) * 0.5);
                        return Some(sweep(
                            center,
                            start + (end - start) * first,
                            start + (end - start) * last,
                            stops,
                            repeat,
                            inner,
                        ));
                    }
                };
                let stops = if repeat == 2 { mirrored(stops) } else { stops };
                let shape = if repeat == 2 { doubled(shape) } else { shape };
                let mut g = Gradient::new(shape, stops);
                g.repeat = repeat != 0;
                g.transform = *inner;
                Some(Paint::Gradient(Arc::new(g)))
            }
            _ => None,
        }
    }

    /// Colours in order, and what comes beyond the ends: 0 the last colour, 1 the same
    /// again, 2 the same in reverse.
    fn stops(&self, d: &'a [u8], varies: bool) -> Option<(Vec<Stop>, u8)> {
        let size = if varies { 10 } else { 6 };
        let stop = |i: usize| {
            let at = 3 + i * size;
            let v = self.values(d, varies.then_some(at + 6));
            Stop { at: v.part(at, 0), color: self.color(u16(d, at + 2), v.part(at + 4, 1)) }
        };
        let mut stops: Vec<Stop> = (0..(u16(d, 1) as usize).min(d.len() / size)).map(stop).collect();
        stops.sort_by(|a, b| a.at.total_cmp(&b.at));
        (!stops.is_empty()).then_some((stops, u8(d, 0)))
    }

    /// The transform of a paint that has one, and what it applies to.
    fn transform(&self, d: &'a [u8]) -> Option<(Transform, &'a [u8])> {
        let format = u8(d, 0);
        if !(12..=31).contains(&format) {
            return None;
        }
        let inner = offset24(d, 1);
        let varies = format % 2 == 1;
        let about = |m: Transform, x: f32, y: f32| {
            Transform::translate(x, y).then_inner(&m).then_inner(&Transform::translate(-x, -y))
        };
        let v = |at: usize| self.values(d, varies.then_some(at));
        let half_turns = |v: f32| v * std::f32::consts::PI;
        let m = match format & !1 {
            12 => {
                let t = offset24(d, 4);
                let v = self.values(t, varies.then_some(24));
                let f = |i: usize| v.fixed(i * 4, i);
                Transform::new(f(0), f(1), f(2), f(3), f(4), f(5))
            }
            14 => {
                let v = v(8);
                Transform::translate(v.units(4, 0), v.units(6, 1))
            }
            16 => {
                let v = v(8);
                Transform::scale(v.part(4, 0), v.part(6, 1))
            }
            18 => {
                let v = v(12);
                about(Transform::scale(v.part(4, 0), v.part(6, 1)), v.units(8, 2), v.units(10, 3))
            }
            20 => {
                let s = v(6).part(4, 0);
                Transform::scale(s, s)
            }
            22 => {
                let v = v(10);
                let s = v.part(4, 0);
                about(Transform::scale(s, s), v.units(6, 1), v.units(8, 2))
            }
            24 => Transform::rotate(half_turns(v(6).part(4, 0))),
            26 => {
                let v = v(10);
                about(Transform::rotate(half_turns(v.part(4, 0))), v.units(6, 1), v.units(8, 2))
            }
            28 | 30 => {
                let v = v(if format < 30 { 8 } else { 12 });
                let (x, y) = (half_turns(v.part(4, 0)), half_turns(v.part(6, 1)));
                let m = Transform::new(1.0, y.tan(), -x.tan(), 1.0, 0.0, 0.0);
                if format < 30 { m } else { about(m, v.units(8, 2), v.units(10, 3)) }
            }
            _ => return None,
        };
        Some((m, inner))
    }

    fn paint(&mut self, d: &'a [u8], m: &Transform, depth: u32) {
        self.steps += 1;
        if self.steps > MAX_STEPS || depth > MAX_DEPTH || d.is_empty() {
            return;
        }
        if let Some((inner, next)) = self.transform(d) {
            return self.paint(next, &m.then_inner(&inner), depth + 1);
        }
        match u8(d, 0) {
            1 => {
                let Some(list) = offset32(self.colr, 18) else { return };
                let (count, first) = (u8(d, 1) as u32, u32(d, 2));
                for i in first..first.saturating_add(count).min(u32(list, 0)) {
                    if let Some(p) = offset32(list, 4 + i as usize * 4) {
                        self.paint(p, m, depth + 1);
                    }
                }
            }
            2..=9 => {
                if let Some(p) = self.simple(d, &Transform::IDENTITY)
                    && let Some(c) = &mut self.canvas
                {
                    c.save();
                    c.set_transform(*m);
                    c.fill_all(&p);
                    c.restore();
                }
            }
            10 => {
                let path = self.outline(u16(d, 4));
                // Mostly the glyph just gets a colour or gradient.
                let mut inner = Transform::IDENTITY;
                let mut next = offset24(d, 1);
                for _ in 0..8 {
                    match self.transform(next) {
                        Some((t, n)) => (inner, next) = (inner.then_inner(&t), n),
                        None => break,
                    }
                }
                if (2..=9).contains(&u8(next, 0)) {
                    if let Some(p) = self.simple(next, &inner) {
                        self.fill(&path, m, &p);
                    }
                    return;
                }
                if let Some(c) = &mut self.canvas {
                    c.save();
                    c.set_transform(*m);
                    c.clip_path(&path, FillRule::NonZero);
                    self.paint(offset24(d, 1), m, depth + 1);
                    if let Some(c) = &mut self.canvas {
                        c.restore();
                    }
                } else {
                    self.bounds = self.bounds.union(&m.apply_rect(&path.bounds()));
                }
            }
            11 => {
                if let Some(s) = find_source(self.colr, u16(d, 1)) {
                    self.draw(&s, m, depth + 1);
                }
            }
            32 => {
                let mode = match u8(d, 4) {
                    0 => return,
                    2 => return self.paint(offset24(d, 5), m, depth + 1),
                    mode => composite(mode),
                };
                let layer = |p: &mut Self, blend: BlendMode| {
                    if let Some(c) = &mut p.canvas {
                        c.push_layer(Layer { blend, ..Layer::default() });
                    }
                };
                layer(self, BlendMode::SourceOver);
                self.paint(offset24(d, 5), m, depth + 1);
                layer(self, mode);
                self.paint(offset24(d, 1), m, depth + 1);
                if let Some(c) = &mut self.canvas {
                    c.pop_layer();
                    c.pop_layer();
                }
            }
            _ => {}
        }
    }
}

fn composite(mode: u8) -> BlendMode {
    use BlendMode::*;
    match mode {
        1 => Copy,
        4 => DestinationOver,
        5 => SourceIn,
        6 => DestinationIn,
        7 => SourceOut,
        8 => DestinationOut,
        9 => SourceAtop,
        10 => DestinationAtop,
        11 => Xor,
        12 => Plus,
        13 => Screen,
        14 => Overlay,
        15 => Darken,
        16 => Lighten,
        17 => ColorDodge,
        18 => ColorBurn,
        19 => HardLight,
        20 => SoftLight,
        21 => Difference,
        22 => Exclusion,
        23 => Multiply,
        24 => Hue,
        25 => Saturation,
        26 => BlendMode::Color,
        27 => Luminosity,
        _ => SourceOver,
    }
}

/// Goes through the colours and back again.
fn mirrored(stops: Vec<Stop>) -> Vec<Stop> {
    let forward = stops.iter().map(|s| Stop { at: s.at * 0.5, ..*s });
    let back = stops.iter().rev().map(|s| Stop { at: 1.0 - s.at * 0.5, ..*s });
    forward.chain(back).collect()
}

fn doubled(s: Shape) -> Shape {
    match s {
        Shape::Linear { from, to } => Shape::Linear { from, to: from + (to - from) * 2.0 },
        Shape::Radial { from, r0, to, r1 } => {
            Shape::Radial { from, r0, to: from + (to - from) * 2.0, r1: r0 + (r1 - r0) * 2.0 }
        }
        s => s,
    }
}

/// Colours around a point, from one angle to another in turns, against the clock as
/// seen with the y axis up. Drawn as a gradient over the whole turn.
fn sweep(center: Point, start: f32, end: f32, stops: Vec<Stop>, repeat: u8, inner: &Transform) -> Paint {
    let span = end - start;
    let color_at = |t: f32| {
        let t = match repeat {
            1 => t - t.floor(),
            2 => {
                let u = (t * 0.5 - (t * 0.5).floor()) * 2.0;
                if u > 1.0 { 2.0 - u } else { u }
            }
            _ => t.clamp(0.0, 1.0),
        };
        let i = stops.partition_point(|s| s.at <= t);
        match (i.checked_sub(1).and_then(|i| stops.get(i)), stops.get(i)) {
            (Some(a), Some(b)) => {
                let f = (t - a.at) / (b.at - a.at);
                let mix = |x: f32, y: f32| x + (y - x) * f;
                let alpha = mix(a.color.a, b.color.a);
                let k = if alpha > 0.0 { 1.0 / alpha } else { 0.0 };
                let c = |x: f32, y: f32| mix(x * a.color.a, y * b.color.a) * k;
                Color::new(c(a.color.r, b.color.r), c(a.color.g, b.color.g), c(a.color.b, b.color.b), alpha)
            }
            (Some(s), None) | (None, Some(s)) => s.color,
            _ => Color::new(0.0, 0.0, 0.0, 0.0),
        }
    };
    let mut around = Vec::new();
    if span.abs() < 1e-6 {
        let (a, b) = (stops[0].color, stops[stops.len() - 1].color);
        around.extend([(0.0, a), (start, a), (start, b), (1.0, b)].map(|(at, color)| Stop { at, color }));
    } else {
        // Every place within the turn where a stop falls.
        let mut places = vec![0.0, 1.0];
        let (a, b) = ((0.0 - start) / span, (1.0 - start) / span);
        let (low, high) = (a.min(b).floor().max(-64.0), a.max(b).ceil().min(64.0));
        let mut k = if repeat == 0 { 0.0 } else { low };
        let last = if repeat == 0 { 0.0 } else { high };
        while k <= last {
            for s in &stops {
                let odd = repeat == 2 && k.rem_euclid(2.0) == 1.0;
                let t = k + if odd { 1.0 - s.at } else { s.at };
                let at = start + t * span;
                if (0.0..=1.0).contains(&at) {
                    places.push(at);
                }
            }
            k += 1.0;
        }
        places.sort_by(f32::total_cmp);
        places.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
        for (i, &at) in places.iter().enumerate() {
            // Both sides of a sudden change.
            let t = |at: f32| (at - start) / span;
            if i > 0 {
                around.push(Stop { at, color: color_at(t(at - 1e-5)) });
            }
            if i + 1 < places.len() {
                around.push(Stop { at, color: color_at(t(at + 1e-5)) });
            }
        }
    }
    let mut g = Gradient::new(Shape::Conic { center, angle: 0.0 }, around);
    g.transform = *inner;
    Paint::Gradient(Arc::new(g))
}

/// Index of the range with a glyph.
fn search_range(count: usize, glyph: u16, range: impl Fn(usize) -> (u16, u16)) -> Option<usize> {
    let (mut a, mut b) = (0, count);
    while a < b {
        let i = (a + b) / 2;
        match range(i) {
            (first, _) if glyph < first => b = i,
            (_, last) if glyph > last => a = i + 1,
            _ => return Some(i),
        }
    }
    None
}

/// An image file in a font.
struct Picture<'a> {
    data: &'a [u8],
    /// The size of text it is meant for.
    size: f32,
    /// Its left edge, and the top or bottom edge above the baseline.
    x: f32,
    y: f32,
    from_bottom: bool,
}

/// Pictures of the size that is best to scale: the next larger one, or the largest.
fn best_size(count: usize, size: f32, get: impl Fn(usize) -> f32) -> Option<usize> {
    (0..count).min_by(|&a, &b| {
        let badness = |i: usize| {
            let s = get(i);
            if s >= size { s - size } else { 1e6 - s }
        };
        badness(a).total_cmp(&badness(b))
    })
}

fn strike<'a>(cblc: &'a [u8], cbdt: &'a [u8], glyph: u16, size: f32) -> Option<Picture<'a>> {
    let record = |i: usize| 8 + i * 48;
    let count = (u32(cblc, 4) as usize).min(cblc.len() / 48);
    let i = best_size(count, size, |i| u8(cblc, record(i) + 45) as f32)?;
    let r = record(i);
    let list = offset32(cblc, r)?;
    let tables = (u32(cblc, r + 8) as usize).min(list.len() / 8);
    let t = search_range(tables, glyph, |i| (u16(list, i * 8), u16(list, i * 8 + 2)))?;
    let index = (glyph - u16(list, t * 8)) as usize;
    let sub = offset32(list, t * 8 + 4)?;
    let format = u16(sub, 2);
    let base = u32(sub, 4) as usize;
    let body = from(sub, 8);
    // Where the data is, and measures shared by all glyphs.
    let (at, len, shared) = match u16(sub, 0) {
        1 => {
            let a = u32(body, index * 4) as usize;
            (a, (u32(body, index * 4 + 4) as usize).checked_sub(a)?, None)
        }
        3 => {
            let a = u16(body, index * 2) as usize;
            (a, (u16(body, index * 2 + 2) as usize).checked_sub(a)?, None)
        }
        2 => {
            let n = u32(body, 0) as usize;
            (index.checked_mul(n)?, n, Some(from(body, 4)))
        }
        4 => {
            let i = search(u32(body, 0) as usize, glyph as u32, |i| u16(body, 4 + i * 4) as u32)?;
            let a = u16(body, 4 + i * 4 + 2) as usize;
            (a, (u16(body, 4 + i * 4 + 6) as usize).checked_sub(a)?, None)
        }
        5 => {
            let n = u32(body, 0) as usize;
            let i = search(u32(body, 12) as usize, glyph as u32, |i| u16(body, 16 + i * 2) as u32)?;
            (i.checked_mul(n)?, n, Some(from(body, 4)))
        }
        _ => return None,
    };
    let d = slice(cbdt, base.checked_add(at)?, len);
    let (measures, skip) = match format {
        17 => (d, 5),
        18 => (d, 8),
        19 => (shared?, 0),
        _ => return None,
    };
    let data = slice(d, skip + 4, u32(d, skip) as usize);
    if data.is_empty() {
        return None;
    }
    Some(Picture {
        data,
        size: u8(cblc, r + 45).max(1) as f32,
        x: u8(measures, 2) as i8 as f32,
        y: u8(measures, 3) as i8 as f32,
        from_bottom: false,
    })
}

fn sbix(d: &[u8], glyphs: u16, glyph: u16, size: f32) -> Option<Picture<'_>> {
    let count = (u32(d, 4) as usize).min(d.len() / 4);
    let i = best_size(count, size, |i| u16(from(d, u32(d, 8 + i * 4) as usize), 0) as f32)?;
    let s = offset32(d, 8 + i * 4)?;
    let mut glyph = glyph;
    for _ in 0..4 {
        if glyph >= glyphs {
            return None;
        }
        let at = 4 + glyph as usize * 4;
        let (a, b) = (u32(s, at) as usize, u32(s, at + 4) as usize);
        let g = slice(s, a, b.checked_sub(a)?);
        if g.len() < 9 {
            return None;
        }
        if &g[4..8] == b"dupe" {
            glyph = u16(g, 8);
            continue;
        }
        return Some(Picture {
            data: &g[8..],
            size: u16(s, 0).max(1) as f32,
            x: i16(g, 0) as f32,
            y: i16(g, 2) as f32,
            from_bottom: true,
        });
    }
    None
}
