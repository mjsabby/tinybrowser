//! Drawings: SVG elements in a page or in an image of their own.

use crate::painter::{Cache, Painter, Source, fill_rule, sampling};
use crate::scene::{Builder, Draw, Group, Shape, Spot, State};
use crate::text::{draw_glyphs, run_shapes};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use tb_css::color::CssColor;
use tb_css::length::{Length, Unit};
use tb_css::properties::Style;
use tb_css::styler::Styler;
use tb_css::types::paint::{ClipPath, SvgPaint};
use tb_css::types::{
    Baseline, Display, LineCap, LineJoin, PointerEvents, ShapeRendering, TextAnchor, TransformBox, VectorEffect,
    Visibility,
};
use tb_dom::{Atom, Data, Document, NodeId, names};
use tb_gfx::path::FillRule;
use tb_gfx::{
    BlendMode, Canvas, Cap, Extend, Filter, Gradient, IRect, Image, Join, Paint, Path, Pattern, Point, RRect, Rect,
    Segment, Size, Stop, Stroke, Transform, pt,
};
use tb_layout::fonts::FontInfo;
use tb_layout::{BoxId, Fonts};
use tb_text::{Run, shape_simple};

/// A document with drawings, to ask where things in it are.
#[derive(Clone, Copy)]
pub struct Svg<'a> {
    pub doc: &'a Document,
    pub styler: &'a Styler,
    pub fonts: &'a Fonts,
}

/// The outline of an element.
#[derive(Clone, Debug)]
pub enum Outline {
    Rect(Rect),
    Round(RRect),
    Path(Arc<Path>),
}

impl Outline {
    pub fn to_path(&self) -> Arc<Path> {
        match self {
            Outline::Rect(r) => Arc::new(Path::from_rect(*r)),
            Outline::Round(r) => Arc::new(r.to_path()),
            Outline::Path(p) => p.clone(),
        }
    }
    pub fn bounds(&self) -> Rect {
        match self {
            Outline::Rect(r) => *r,
            Outline::Round(r) => r.rect,
            Outline::Path(p) => p.tight_bounds(),
        }
    }
}

/// Paths and outlines that were computed before.
#[derive(Default)]
pub struct Shapes {
    paths: HashMap<usize, (Rc<str>, Arc<Path>, bool)>,
    strokes: HashMap<(usize, Vec<u32>), (Arc<Path>, Arc<Path>, bool)>,
    tiles: HashMap<(NodeId, u32, u32), (u64, Image, bool)>,
}

impl Shapes {
    pub fn clean(&mut self) {
        self.paths.retain(|_, p| std::mem::take(&mut p.2));
        self.strokes.retain(|_, p| std::mem::take(&mut p.2));
        self.tiles.retain(|_, p| std::mem::take(&mut p.2));
    }

    fn path(&mut self, d: &Rc<str>, parse: impl FnOnce(&str) -> Path) -> Arc<Path> {
        // The text is kept, so that its address stands for it.
        let e = self.paths.entry(d.as_ptr() as usize).or_insert_with(|| (d.clone(), Arc::new(parse(d)), true));
        e.2 = true;
        e.1.clone()
    }

    fn stroke(&mut self, path: &Arc<Path>, s: &Stroke, scale: f32) -> Arc<Path> {
        let mut key = vec![s.width.to_bits(), s.miter_limit.to_bits(), s.dash_offset.to_bits(), scale.to_bits()];
        key.push(s.cap as u32 * 4 + s.join as u32);
        key.extend(s.dash.iter().map(|d| d.to_bits()));
        let outline = || (path.clone(), Arc::new(s.outline(path, scale)), true);
        let e = self.strokes.entry((Arc::as_ptr(path) as usize, key)).or_insert_with(outline);
        e.2 = true;
        e.1.clone()
    }
}

/// Text that is placed together: up to the next one with a position of its own.
struct Chunk {
    at: Point,
    parts: Vec<Part>,
}

struct Part {
    node: NodeId,
    style: Rc<Style>,
    font: Rc<FontInfo>,
    runs: Vec<Run>,
    /// Movement before this part.
    dx: f32,
    dy: f32,
    width: f32,
}

/// Text at its final place.
pub struct PlacedText {
    pub node: NodeId,
    pub style: Rc<Style>,
    pub at: Point,
    pub runs: Vec<Run>,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

const MAX_DEPTH: u32 = 64;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | ',')
}

/// Numbers separated by spaces and commas.
fn numbers(s: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let mut dot = false;
        let mut digits = false;
        while i < b.len() {
            match b[i] {
                b'+' | b'-' if i == start || matches!(b[i - 1], b'e' | b'E') => {}
                b'0'..=b'9' => digits = true,
                b'.' if !dot => dot = true,
                b'e' | b'E' if digits && b.get(i + 1).is_some_and(|c| matches!(c, b'0'..=b'9' | b'-' | b'+')) => {}
                _ => break,
            }
            i += 1;
        }
        match s[start..i].parse() {
            Ok(v) if digits => out.push(v),
            _ => i = i.max(start + 1),
        }
        while i < b.len() && !s.is_char_boundary(i) {
            i += 1;
        }
    }
    out
}

/// The value of a `transform` attribute.
pub fn parse_transform(s: &str) -> Transform {
    let mut m = Transform::IDENTITY;
    let mut rest = s;
    while let Some((name, tail)) = rest.split_once('(') {
        let Some((args, tail)) = tail.split_once(')') else { break };
        rest = tail;
        let v = numbers(args);
        let get = |i: usize| v.get(i).copied();
        let a = get(0).unwrap_or(0.0);
        let one = match name.trim_matches(is_space) {
            "translate" => Transform::translate(a, get(1).unwrap_or(0.0)),
            "scale" => Transform::scale(a, get(1).unwrap_or(a)),
            "rotate" => {
                let (x, y) = (get(1).unwrap_or(0.0), get(2).unwrap_or(0.0));
                let r = Transform::rotate(a.to_radians());
                Transform::translate(x, y).then_inner(&r).then_inner(&Transform::translate(-x, -y))
            }
            "skewX" => Transform::skew(a.to_radians(), 0.0),
            "skewY" => Transform::skew(0.0, a.to_radians()),
            "matrix" if v.len() == 6 => Transform::new(v[0], v[1], v[2], v[3], v[4], v[5]),
            _ => break,
        };
        m = m.then_inner(&one);
    }
    m
}

/// How a drawing with a `viewBox` fits into an area.
pub fn fit(view: Rect, area: Rect, align: &str) -> Transform {
    if view.is_empty() {
        return Transform::translate(area.x, area.y);
    }
    let (mut sx, mut sy) = (area.w / view.w, area.h / view.h);
    let mut words = align.split_ascii_whitespace();
    let place = words.next().unwrap_or("xMidYMid");
    let (mut x, mut y) = (area.x, area.y);
    if place != "none" {
        let slice = words.next() == Some("slice");
        let s = if slice { sx.max(sy) } else { sx.min(sy) };
        (sx, sy) = (s, s);
        let part = |min: &str, max: &str| {
            if place.contains(min) {
                0.0
            } else if place.contains(max) {
                1.0
            } else {
                0.5
            }
        };
        x += (area.w - view.w * s) * part("xMin", "xMax");
        y += (area.h - view.h * s) * part("YMin", "YMax");
    }
    Transform::new(sx, 0.0, 0.0, sy, x - view.x * sx, y - view.y * sy)
}

impl<'a> Svg<'a> {
    fn attribute(&self, node: NodeId, name: &str) -> Option<&'a str> {
        self.doc.attribute(node, Atom::find(name)?).map(|v| &**v)
    }

    fn is(&self, node: NodeId, name: &str) -> bool {
        self.doc.element(node).is_some_and(|e| e.namespace == tb_dom::Namespace::Svg && e.name.as_str() == name)
    }

    /// The value of a length attribute. Percentages refer to `base`.
    pub fn length(&self, node: NodeId, name: &str, base: f32) -> Option<f32> {
        self.parse_length(node, self.attribute(node, name)?.trim(), base)
    }

    fn parse_length(&self, node: NodeId, s: &str, base: f32) -> Option<f32> {
        let end = s.bytes().position(|b| b.is_ascii_alphabetic() && !matches!(b, b'e' | b'E') || b == b'%');
        let (number, unit) = s.split_at(end.unwrap_or(s.len()));
        // An `e` can also be the start of a unit.
        let (number, unit) = match s.find("em").or(s.find("ex")) {
            Some(i) => s.split_at(i),
            None => (number, unit),
        };
        let v: f32 = number.trim().parse().ok()?;
        let font = |u: Unit| self.styler.style(node).map_or(16.0, |s| self.fonts.measure(s, u));
        Some(match unit.trim() {
            "" | "px" => v,
            "%" => v * base / 100.0,
            "em" => v * self.styler.style(node).map_or(16.0, |s| s.font_size()),
            "ex" => v * font(Unit::Ex),
            "ch" => v * font(Unit::Ch),
            "rem" => v * self.doc.document_element().and_then(|r| self.styler.style(r)).map_or(16.0, |s| s.font_size()),
            "in" => v * 96.0,
            "cm" => v * 96.0 / 2.54,
            "mm" => v * 96.0 / 25.4,
            "pt" => v * 96.0 / 72.0,
            "pc" => v * 16.0,
            _ => return None,
        })
    }

    pub fn view_box(&self, node: NodeId) -> Option<Rect> {
        let v = numbers(self.attribute(node, "viewBox")?);
        (v.len() == 4 && v[2] >= 0.0 && v[3] >= 0.0).then(|| Rect::new(v[0], v[1], v[2], v[3]))
    }

    /// From the coordinates inside of an `svg` element to an area for it.
    pub fn fit(&self, node: NodeId, area: Rect) -> Transform {
        match self.view_box(node) {
            Some(v) => fit(v, area, self.attribute(node, "preserveAspectRatio").unwrap_or("")),
            None => Transform::translate(area.x, area.y),
        }
    }

    /// The size that percentages inside of an `svg` element refer to.
    pub fn view_size(&self, node: NodeId, area: Rect) -> Size {
        self.view_box(node).map_or(area.size(), |v| v.size())
    }

    /// The element that an attribute refers to within the document.
    fn target(&self, node: NodeId) -> Option<NodeId> {
        let href = self.attribute(node, "href").or_else(|| self.attribute(node, "xlink:href"))?;
        self.doc.by_id(href.trim().strip_prefix('#')?)
    }

    /// Finds what `url(#name)` refers to.
    fn by_url(&self, url: &str) -> Option<NodeId> {
        self.doc.by_id(url.split_once('#')?.1)
    }

    /// The outline of a simple shape.
    pub fn outline(&self, node: NodeId, view: Size, shapes: Option<&mut Shapes>) -> Option<Outline> {
        let name = self.doc.element(node)?.name;
        let x = |n: &str| self.length(node, n, view.w).unwrap_or(0.0);
        let y = |n: &str| self.length(node, n, view.h).unwrap_or(0.0);
        // Percentages in no direction refer to the diagonal.
        let diagonal = view.w.hypot(view.h) / std::f32::consts::SQRT_2;
        let parsed = |attribute: &str, parse: fn(&str) -> Path| {
            let text = self.doc.element(node)?.attributes.iter().find(|a| a.name.as_str() == attribute)?;
            Some(Outline::Path(match shapes {
                Some(s) => s.path(&text.value, parse),
                None => Arc::new(parse(&text.value)),
            }))
        };
        fn points(s: &str, close: bool) -> Path {
            let mut p = Path::new();
            for (i, v) in numbers(s).chunks_exact(2).enumerate() {
                if i == 0 { p.move_to(pt(v[0], v[1])) } else { p.line_to(pt(v[0], v[1])) }
            }
            if close {
                p.close();
            }
            p
        }
        match name.as_str() {
            "path" => parsed("d", Path::parse_svg),
            "polyline" => parsed("points", |s| points(s, false)),
            "polygon" => parsed("points", |s| points(s, true)),
            "rect" => {
                let r = Rect::new(x("x"), y("y"), x("width"), y("height"));
                if r.w <= 0.0 || r.h <= 0.0 {
                    return None;
                }
                let (rx, ry) = (self.length(node, "rx", view.w), self.length(node, "ry", view.h));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                Some(if rx > 0.0 && ry > 0.0 {
                    let size = Size::new(rx.min(r.w / 2.0), ry.min(r.h / 2.0));
                    Outline::Round(RRect::new(r, [size; 4]))
                } else {
                    Outline::Rect(r)
                })
            }
            "circle" => {
                let r = self.length(node, "r", diagonal)?;
                let area = Rect::new(x("cx") - r, y("cy") - r, r * 2.0, r * 2.0);
                (r > 0.0).then(|| Outline::Round(RRect::uniform(area, r)))
            }
            "ellipse" => {
                let (rx, ry) = (self.length(node, "rx", view.w), self.length(node, "ry", view.h));
                let (rx, ry) = (rx.or(ry)?, ry.or(rx)?);
                let area = Rect::new(x("cx") - rx, y("cy") - ry, rx * 2.0, ry * 2.0);
                (rx > 0.0 && ry > 0.0).then(|| Outline::Round(RRect::new(area, [Size::new(rx, ry); 4])))
            }
            "line" => {
                let mut p = Path::new();
                p.move_to(pt(x("x1"), y("y1")));
                p.line_to(pt(x("x2"), y("y2")));
                Some(Outline::Path(Arc::new(p)))
            }
            _ => None,
        }
    }

    /// The transform of an element from its attribute or its style.
    pub fn transform(&self, node: NodeId, style: &Style, view: Size) -> Transform {
        let e = &style.effects;
        let from_css =
            !e.transform.0.is_empty() || e.translate.0.is_some() || e.rotate.0.is_some() || e.scale.0.is_some();
        if !from_css {
            return self.attribute(node, "transform").map_or(Transform::IDENTITY, parse_transform);
        }
        let area = match e.transform_box {
            TransformBox::View => Rect::new(0.0, 0.0, view.w, view.h),
            _ => self.bounds(node, view, 0),
        };
        // Without a value of its own the origin is that of the coordinates.
        let half = Length::Percent(50.0);
        let is_initial = e.transform_origin.0 == half && e.transform_origin.1 == half;
        let mut s = style.clone();
        if is_initial && e.transform_box == TransformBox::View {
            let effects = Rc::make_mut(&mut s.effects);
            effects.transform_origin = tb_css::types::paint::Place(Length::ZERO, Length::ZERO);
        }
        let m = tb_layout::transform_of(&s, area.w, area.h).unwrap_or_default();
        Transform::translate(area.x, area.y).then_inner(&m).then_inner(&Transform::translate(-area.x, -area.y))
    }

    /// The smallest rectangle around an element without its strokes, in the coordinates
    /// of the element.
    pub fn bounds(&self, node: NodeId, view: Size, depth: u32) -> Rect {
        let Some(e) = self.doc.element(node).filter(|_| depth < MAX_DEPTH) else { return Rect::default() };
        if let Some(o) = self.outline(node, view, None) {
            return o.bounds();
        }
        let union = |all: Vec<Rect>| all.into_iter().reduce(|a, b| a.union(&b)).unwrap_or_default();
        match e.name.as_str() {
            "text" | "tspan" | "textPath" => {
                let texts = self.texts(node, view);
                let area = |t: &PlacedText| Rect::new(t.at.x, t.at.y - t.ascent, t.width, t.ascent + t.descent);
                union(texts.iter().map(area).collect())
            }
            "image" | "foreignObject" => {
                let v = |n: &str, base: f32| self.length(node, n, base).unwrap_or(0.0);
                Rect::new(v("x", view.w), v("y", view.h), v("width", view.w), v("height", view.h))
            }
            "use" => {
                let Some(t) = self.target(node).filter(|t| !self.doc.contains(*t, node)) else {
                    return Rect::default();
                };
                let v = |n: &str, base: f32| self.length(node, n, base).unwrap_or(0.0);
                let m = self.styler.style(t).map_or(Transform::IDENTITY, |s| self.transform(t, s, view));
                m.apply_rect(&self.bounds(t, view, depth + 1)).translate(v("x", view.w), v("y", view.h))
            }
            "defs" | "symbol" | "clipPath" | "mask" | "marker" | "pattern" | "linearGradient" | "radialGradient"
                if depth > 0 =>
            {
                Rect::default()
            }
            _ => {
                let children: Vec<NodeId> = self.doc.element_children(node).collect();
                let area = |c: NodeId| {
                    let r = self.bounds(c, view, depth + 1);
                    let s = self.styler.style(c)?;
                    (r != Rect::default() && s.boxes.display != Display::None)
                        .then(|| self.transform(c, s, view).apply_rect(&r))
                };
                union(children.into_iter().filter_map(area).collect())
            }
        }
    }

    // ---- text ----------------------------------------------------------------------------

    /// All text in an element with its places.
    pub fn texts(&self, node: NodeId, view: Size) -> Vec<PlacedText> {
        // Positions begin at the element with all of the text.
        let mut root = node;
        while self.doc.element(root).is_some_and(|e| e.name.as_str() != "text") {
            match self.doc.parent_element(root) {
                Some(p) => root = p,
                None => return Vec::new(),
            }
        }
        let mut chunks: Vec<Chunk> = Vec::new();
        let mut space = true;
        self.collect(root, view, &mut chunks, &mut space, 0);
        let mut out = Vec::new();
        let mut end = Point::default();
        for c in chunks {
            let (mut x, mut y) =
                (if c.at.x.is_nan() { end.x } else { c.at.x }, if c.at.y.is_nan() { end.y } else { c.at.y });
            let width: f32 = c.parts.iter().map(|p| p.width + p.dx).sum();
            if let Some(first) = c.parts.first() {
                let rtl = first.style.is_rtl();
                x -= match first.style.svg.text_anchor {
                    TextAnchor::Middle => width / 2.0,
                    TextAnchor::End if !rtl => width,
                    TextAnchor::Start if rtl => width,
                    _ => 0.0,
                };
            }
            for p in c.parts {
                x += p.dx;
                y += p.dy;
                let m = &p.font.text.fonts.primary().metrics;
                let size = p.font.text.size;
                let (ascent, descent) = (m.ascent * size, m.descent * size);
                let up = match p.style.svg.dominant_baseline {
                    Baseline::Auto | Baseline::Alphabetic | Baseline::Ideographic => 0.0,
                    Baseline::Middle => m.x_height * size / 2.0,
                    Baseline::Central => (ascent - descent) / 2.0,
                    Baseline::Mathematical => ascent / 2.0,
                    Baseline::Hanging => ascent * 0.8,
                    Baseline::TextTop => ascent,
                    Baseline::TextBottom => -descent,
                };
                // Of the element around, as far as it is an inline box.
                let shift = match &p.style.boxes.vertical_align {
                    tb_css::types::VerticalAlign::Length(l) => l.resolve(size),
                    tb_css::types::VerticalAlign::Super => size / 3.0,
                    tb_css::types::VerticalAlign::Sub => -size / 5.0,
                    _ => 0.0,
                };
                let is_inside = root == node || self.doc.contains(node, p.node);
                if is_inside {
                    out.push(PlacedText {
                        node: p.node,
                        style: p.style,
                        at: pt(x, y + up - shift),
                        runs: p.runs,
                        width: p.width,
                        ascent,
                        descent,
                    });
                }
                x += p.width;
            }
            end = pt(x, y);
        }
        out
    }

    fn collect(&self, node: NodeId, view: Size, out: &mut Vec<Chunk>, space: &mut bool, depth: u32) {
        let Some(style) = self.styler.style(node).filter(|s| s.boxes.display != Display::None && depth < MAX_DEPTH)
        else {
            return;
        };
        let list = |name: &str, base: f32| -> Vec<f32> {
            let Some(v) = self.attribute(node, name) else { return Vec::new() };
            v.split(is_space).filter(|v| !v.is_empty()).filter_map(|v| self.parse_length(node, v, base)).collect()
        };
        let (mut xs, mut ys) = (list("x", view.w), list("y", view.h));
        let (mut dxs, mut dys) = (list("dx", view.w), list("dy", view.h));
        if out.is_empty() {
            let zero = |v: &mut Vec<f32>| {
                if v.is_empty() {
                    v.push(0.0);
                }
            };
            zero(&mut xs);
            zero(&mut ys);
        }
        xs.reverse();
        ys.reverse();
        dxs.reverse();
        dys.reverse();
        let font = self.fonts.get(style, names::EMPTY);
        let keep = style.text.collapse != tb_css::types::WhiteSpaceCollapse::Collapse;
        for c in self.doc.children(node) {
            match &self.doc.node(c).data {
                Data::Text(t) => {
                    let mut text = String::new();
                    for ch in t.chars() {
                        let blank = matches!(ch, ' ' | '\t' | '\n' | '\r');
                        if !(blank && *space && !keep) {
                            text.push(if blank { ' ' } else { ch });
                        }
                        *space = blank;
                    }
                    let mut rest = &text[..];
                    while !rest.is_empty() {
                        // Lists have positions for single characters.
                        let single = xs.len() > 1 || ys.len() > 1 || dxs.len() > 1 || dys.len() > 1;
                        let cut = if single { tb_unicode::next_grapheme(rest, 0) } else { rest.len() };
                        let (one, tail) = rest.split_at(cut);
                        rest = tail;
                        let (x, y) = (xs.pop(), ys.pop());
                        if x.is_some() || y.is_some() || out.is_empty() {
                            out.push(Chunk { at: pt(x.unwrap_or(f32::NAN), y.unwrap_or(f32::NAN)), parts: Vec::new() });
                        }
                        let runs = shape_simple(one, &font.text);
                        let width = runs.iter().map(|r| r.width).sum();
                        let part = Part {
                            node,
                            style: style.clone(),
                            font: font.clone(),
                            runs,
                            dx: dxs.pop().unwrap_or(0.0),
                            dy: dys.pop().unwrap_or(0.0),
                            width,
                        };
                        if let Some(c) = out.last_mut() {
                            c.parts.push(part);
                        }
                    }
                }
                Data::Element(e) if matches!(e.name.as_str(), "tspan" | "a" | "textPath") => {
                    // Positions of this element that have not been used go on inside.
                    if let (Some(x), Some(y)) = (xs.last().copied(), ys.last().copied())
                        && out.is_empty()
                    {
                        out.push(Chunk { at: pt(x, y), parts: Vec::new() });
                        xs.pop();
                        ys.pop();
                    }
                    self.collect(c, view, out, space, depth + 1);
                }
                _ => {}
            }
        }
        // Spaces at the end do not count.
        if depth == 0
            && !keep
            && let Some(p) = out.iter_mut().rev().find_map(|c| c.parts.last_mut())
            && let Some(r) = p.runs.last()
            && let Some(g) = r.glyphs.last().filter(|_| *space && !r.is_rtl())
        {
            p.width -= g.advance;
        }
    }

    /// From the coordinates of an element to those of the area of the drawing around it,
    /// which is `area` large. With `own` that includes its own transform.
    pub fn matrix(&self, node: NodeId, own: bool, area: Rect) -> Transform {
        let mut above: Vec<NodeId> = vec![node];
        let is_svg = |n: NodeId| self.doc.element(n).is_some_and(|e| e.namespace == tb_dom::Namespace::Svg);
        while let Some(p) = above.last().and_then(|n| self.doc.parent_element(*n)).filter(|p| is_svg(*p)) {
            above.push(p);
        }
        let mut m = Transform::IDENTITY;
        let mut view = area.size();
        for (i, n) in above.iter().rev().enumerate() {
            let is_last = i + 1 == above.len();
            let is_view = self.is(*n, "svg");
            if is_last && !own {
                break;
            }
            if let Some(s) = self.styler.style(*n).filter(|_| i > 0) {
                m = m.then_inner(&self.transform(*n, s, view));
            }
            if is_view {
                let inner = if i == 0 {
                    Rect::new(0.0, 0.0, area.w, area.h)
                } else {
                    let v = |a: &str, base: f32, or: f32| self.length(*n, a, base).unwrap_or(or);
                    Rect::new(
                        v("x", view.w, 0.0),
                        v("y", view.h, 0.0),
                        v("width", view.w, view.w),
                        v("height", view.h, view.h),
                    )
                };
                m = m.then_inner(&self.fit(*n, inner));
                view = self.view_size(*n, inner);
            }
        }
        m
    }

    /// The size that lengths of an element refer to.
    pub fn view_of(&self, node: NodeId, area: Rect) -> Size {
        let mut at = self.doc.parent_element(node);
        while let Some(n) = at {
            if self.is(n, "svg") {
                return self.view_size(n, area);
            }
            at = self.doc.parent_element(n);
        }
        area.size()
    }
}

/// Draws elements into a scene.
pub struct Artist<'p, 'a> {
    pub svg: Svg<'a>,
    pub out: &'p mut Builder,
    pub cache: &'p mut Cache,
    pub source: &'p dyn Source,
    /// The box that a drawing in a page is in; without one nothing can be hit.
    pub id: Option<BoxId>,
}

/// What changes from element to element.
#[derive(Clone)]
struct Scope {
    view: Size,
    depth: u32,
    /// The styles of the element that is shown in another place, and of what is around it
    /// there and here.
    reused: Option<(Rc<Style>, Rc<Style>)>,
    /// Paints for `context-fill` and `context-stroke`.
    context: Option<(Rc<Style>, Rect)>,
}

impl Artist<'_, '_> {
    /// Draws what is in an `svg` element. The transform goes from its coordinates with
    /// CSS pixels to the window; `size` is that of its area.
    pub fn draw(&mut self, node: NodeId, size: Size) {
        let area = Rect::new(0.0, 0.0, size.w, size.h);
        let outer = self.out.state();
        self.out.set_transform(outer.transform.then_inner(&self.svg.fit(node, area)));
        let scope = Scope { view: self.svg.view_size(node, area), depth: 0, reused: None, context: None };
        self.children(node, &scope);
        self.out.set(outer);
    }

    fn children(&mut self, node: NodeId, scope: &Scope) {
        let doc = self.svg.doc;
        for c in doc.element_children(node) {
            self.element(c, scope);
        }
    }

    /// The style of an element, which can depend on where it is shown.
    fn style(&self, node: NodeId, scope: &Scope) -> Option<Rc<Style>> {
        let own = self.svg.styler.style(node)?;
        let Some((there, here)) = &scope.reused else { return Some(own.clone()) };
        let mut s = Style::clone(own);
        // What it has in common with the element around it was most likely inherited.
        let differ = |a: &Style, b: &Style| {
            Rc::ptr_eq(&a.svg, &b.svg) && Rc::ptr_eq(&a.ink, &b.ink) && Rc::ptr_eq(&a.font, &b.font)
        };
        if differ(there, here) {
            return Some(own.clone());
        }
        there.differences(here, |p| {
            if p.is_inherited() && own.same(p, there) {
                s.copy(p, here);
            }
        });
        Some(Rc::new(s))
    }

    fn element(&mut self, node: NodeId, scope: &Scope) {
        let Some(e) = self.svg.doc.element(node).filter(|_| scope.depth < MAX_DEPTH) else { return };
        let name = e.name.as_str();
        if matches!(
            name,
            "defs"
                | "symbol"
                | "clipPath"
                | "mask"
                | "marker"
                | "pattern"
                | "linearGradient"
                | "radialGradient"
                | "title"
                | "desc"
                | "metadata"
                | "style"
                | "script"
                | "filter"
                | "foreignObject"
        ) {
            return;
        }
        let Some(style) = self.style(node, scope) else { return };
        if style.boxes.display == Display::None {
            return;
        }
        let outer = self.out.state();
        let own = self.svg.transform(node, &style, scope.view);
        let m = outer.transform.then_inner(&own);
        if m.determinant() == 0.0 {
            return;
        }
        self.out.set_transform(m);
        let mut inner = Scope { depth: scope.depth + 1, ..scope.clone() };
        if let (Some((there, here)), Some(now)) = (&mut inner.reused, self.svg.styler.style(node)) {
            (*there, *here) = (now.clone(), style.clone());
        }
        let group = self.begin(node, &style, scope);
        match name {
            "g" | "a" | "switch" => self.children(node, &inner),
            "svg" => {
                let v = |n: &str, base: f32, or: f32| self.svg.length(node, n, base).unwrap_or(or);
                let (w, h) = (scope.view.w, scope.view.h);
                let area = Rect::new(v("x", w, 0.0), v("y", h, 0.0), v("width", w, w), v("height", h, h));
                self.nested(node, area, &inner);
            }
            "use" => self.reuse(node, &style, &inner),
            "text" => self.text(node, &style, scope),
            "image" => self.image(node, &style, scope),
            _ => self.shape(node, &style, scope),
        }
        if let Some(g) = group {
            self.finish(node, &style, scope, g, m);
        }
        self.out.set(outer);
    }

    fn nested(&mut self, node: NodeId, area: Rect, scope: &Scope) {
        if area.is_empty() {
            return;
        }
        let state = self.out.state();
        let clips = self.svg.styler.style(node).is_none_or(|s| s.boxes.overflow_x != tb_css::types::Overflow::Visible);
        let clip = if clips { self.out.clip(state.clip, &state.transform, Shape::Rect(area)) } else { state.clip };
        self.out.set(State { transform: state.transform.then_inner(&self.svg.fit(node, area)), clip });
        let inner = Scope { view: self.svg.view_size(node, area), ..scope.clone() };
        self.children(node, &inner);
        self.out.set(state);
    }

    /// Shows an element of the document in another place.
    fn reuse(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope) {
        let doc = self.svg.doc;
        let Some(target) = self.svg.target(node).filter(|t| !doc.contains(*t, node)) else { return };
        let parent = doc.parent_element(target).and_then(|p| self.svg.styler.style(p)).cloned();
        let there = parent.unwrap_or_else(|| Rc::new(Style::initial()));
        let v = |n: &str, base: f32| self.svg.length(node, n, base);
        let (x, y) = (v("x", scope.view.w).unwrap_or(0.0), v("y", scope.view.h).unwrap_or(0.0));
        let m = self.out.state().transform.then_inner(&Transform::translate(x, y));
        self.out.set_transform(m);
        let mut inner = Scope { reused: Some((there, style.clone())), ..scope.clone() };
        let name = doc.element(target).map_or("", |e| e.name.as_str());
        if !matches!(name, "symbol" | "svg") {
            return self.element(target, &inner);
        }
        let size = |n: &str, base: f32| v(n, base).or_else(|| self.svg.length(target, n, base)).unwrap_or(base);
        let area = Rect::new(0.0, 0.0, size("width", scope.view.w), size("height", scope.view.h));
        if let Some(own) = self.style(target, &inner)
            && let Some(now) = self.svg.styler.style(target)
        {
            inner.reused = Some((now.clone(), own));
        }
        self.nested(target, area, &inner);
    }

    // ---- effects -------------------------------------------------------------------------

    /// Starts a group for effects on an element as a whole.
    fn begin(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope) -> Option<usize> {
        let e = &style.effects;
        let mask = self.svg.attribute(node, "mask").is_some();
        if e.opacity == 1.0
            && e.filter.0.is_empty()
            && e.clip_path == ClipPath::None
            && e.blend == tb_css::types::BlendMode::Normal
            && !mask
        {
            return None;
        }
        let px = |l: &Length| l.px().unwrap_or(0.0);
        let filters = crate::painter::to_filters(&e.filter.0, style, px);
        let clip = match &e.clip_path {
            ClipPath::Url(u) => {
                let area = self.svg.bounds(node, scope.view, 0);
                self.svg.clip_path(u, area, scope.view).map(Arc::new)
            }
            ClipPath::Shape(s, _) => {
                let area = self.svg.bounds(node, scope.view, 0);
                Some(Arc::new(crate::painter::clip_shape(s, &RRect::uniform(area, 0.0), 1.0)))
            }
            ClipPath::None => None,
        };
        Some(self.out.begin(Group { alpha: e.opacity, blend: e.blend.to_gfx(), filters, clip, ..Group::default() }))
    }

    fn finish(&mut self, node: NodeId, _: &Style, scope: &Scope, group: usize, m: Transform) {
        let mask = self.svg.attribute(node, "mask").and_then(|u| {
            let u = u.trim().strip_prefix("url(")?.strip_suffix(')')?;
            self.svg.by_url(u.trim_matches(['"', '\'']))
        });
        let state = self.out.state();
        self.out.set_transform(m);
        if let Some(mask) = mask.filter(|n| !self.svg.doc.contains(*n, node)) {
            // Brightness becomes opacity.
            let mut by_light = [[0.0; 5]; 4];
            by_light[3] = [0.2126, 0.7152, 0.0722, 0.0, 0.0];
            let blend = BlendMode::DestinationIn;
            let g = self.out.begin(Group { blend, filters: vec![Filter::Matrix(by_light)], ..Group::default() });
            let mut inner = Scope { depth: scope.depth + 1, reused: None, ..scope.clone() };
            if self.svg.attribute(mask, "maskContentUnits") == Some("objectBoundingBox") {
                let b = self.svg.bounds(node, scope.view, 0);
                self.out.set_transform(m.then_inner(&Transform::new(b.w, 0.0, 0.0, b.h, b.x, b.y)));
                inner.view = Size::new(1.0, 1.0);
            }
            self.children(mask, &inner);
            self.out.set_transform(m);
            self.out.end(g);
        }
        self.out.end(group);
        self.out.set(state);
    }

    // ---- shapes --------------------------------------------------------------------------

    fn shape(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope) {
        let Some(outline) = self.svg.outline(node, scope.view, Some(&mut self.cache.shapes)) else { return };
        let bounds = outline.bounds();
        self.paint(node, style, scope, &outline, bounds);
        if matches!(outline, Outline::Path(_)) {
            self.markers(node, style, scope, &outline, bounds);
        }
    }

    /// Fills and strokes an outline.
    fn paint(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope, outline: &Outline, bounds: Rect) {
        let svg = &style.svg;
        let visible = style.ink.visibility == Visibility::Visible;
        let fill = |a: &mut Self| {
            let paint = a.resolve(&svg.fill, svg.fill_opacity, style, scope, bounds);
            if let Some(p) = paint.filter(|_| visible) {
                match outline {
                    Outline::Rect(r) if svg.shape_rendering == ShapeRendering::CrispEdges => a.crisp(*r, p),
                    Outline::Rect(r) => a.out.rect(*r, p),
                    Outline::Round(r) => a.out.round(*r, p),
                    Outline::Path(path) => {
                        let rule = fill_rule(svg.fill_rule);
                        a.out.add(&path.bounds(), Draw::Path(path.clone(), rule, p));
                    }
                }
            }
        };
        let stroke_first = style.ink.paint_order.stroke_first;
        if !stroke_first {
            fill(self);
        }
        self.stroke(style, scope, outline, bounds, visible);
        if stroke_first {
            fill(self);
        }
        self.hits(node, style, scope, outline, visible);
    }

    /// A rectangle without soft edges.
    fn crisp(&mut self, r: Rect, p: Paint) {
        let m = self.out.state().transform;
        match m.invert().filter(|_| m.is_scale_translate()) {
            Some(back) => {
                let d = m.apply_rect(&r).snap();
                let d = IRect::new(d.x0, d.y0, d.x1.max(d.x0 + 1), d.y1.max(d.y0 + 1));
                self.out.rect(back.apply_rect(&d.to_rect()), p);
            }
            None => self.out.rect(r, p),
        }
    }

    fn stroke_of(&self, style: &Style, view: Size) -> Stroke {
        let svg = &style.svg;
        let diagonal = view.w.hypot(view.h) / std::f32::consts::SQRT_2;
        let mut dash: Vec<f32> = svg.stroke_dasharray.0.iter().map(|l| l.resolve(diagonal).max(0.0)).collect();
        if dash.iter().sum::<f32>() <= 0.0 {
            dash.clear();
        }
        Stroke {
            width: svg.stroke_width.resolve(diagonal),
            cap: match svg.stroke_linecap {
                LineCap::Butt => Cap::Butt,
                LineCap::Round => Cap::Round,
                LineCap::Square => Cap::Square,
            },
            join: match svg.stroke_linejoin {
                LineJoin::Miter => Join::Miter,
                LineJoin::Round => Join::Round,
                LineJoin::Bevel => Join::Bevel,
            },
            miter_limit: svg.stroke_miterlimit,
            dash,
            dash_offset: svg.stroke_dashoffset.resolve(diagonal),
        }
    }

    fn stroke(&mut self, style: &Rc<Style>, scope: &Scope, outline: &Outline, bounds: Rect, visible: bool) {
        let svg = &style.svg;
        if svg.stroke == SvgPaint::None || !visible {
            return;
        }
        let mut stroke = self.stroke_of(style, scope.view);
        if stroke.width <= 0.0 {
            return;
        }
        let Some(p) = self.resolve(&svg.stroke, svg.stroke_opacity, style, scope, bounds) else { return };
        let state = self.out.state();
        // Circles and rectangles with a plain edge are rings.
        if stroke.dash.is_empty() && style.effects.vector_effect == VectorEffect::None {
            let half = stroke.width / 2.0;
            let edge = match outline {
                Outline::Rect(r) if stroke.join == Join::Miter && stroke.miter_limit >= 1.5 => {
                    Some(RRect::uniform(*r, 0.0))
                }
                Outline::Round(r) if r.radii.iter().all(|s| s.w == s.h && *s == r.radii[0]) => Some(*r),
                _ => None,
            };
            if let Some(e) = edge.filter(|e| e.rect.w > stroke.width && e.rect.h > stroke.width) {
                let radii = e.radii.map(|s| if s.w > 0.0 { Size::new(s.w + half, s.h + half) } else { s });
                let outer = RRect { rect: e.rect.inflate(half, half), radii };
                let radii = e.radii.map(|s| Size::new((s.w - half).max(0.0), (s.h - half).max(0.0)));
                let inner = RRect { rect: e.rect.inflate(-half, -half), radii };
                self.out.add(&outer.rect, Draw::Ring(outer, inner, p));
                return;
            }
        }
        let path = outline.to_path();
        if style.effects.vector_effect == VectorEffect::NonScalingStroke {
            // The line has the same width whatever the scale is.
            let k = self.source.pixel_ratio();
            stroke.width *= k;
            stroke.dash.iter_mut().for_each(|d| *d *= k);
            stroke.dash_offset *= k;
            let on_screen = path.transform(&state.transform);
            self.out.set_transform(Transform::IDENTITY);
            self.out.stroke(&on_screen, &stroke, p);
            self.out.set(state);
            return;
        }
        let scale = state.transform.max_scale();
        let crisp = svg.shape_rendering == ShapeRendering::CrispEdges && state.transform.is_scale_translate();
        let area = path.bounds();
        if crisp && stroke.dash.is_empty() && (area.w == 0.0 || area.h == 0.0) {
            // A line along the pixels.
            let half = stroke.width / 2.0;
            let r = if area.w == 0.0 { area.inflate(half, 0.0) } else { area.inflate(0.0, half) };
            return self.crisp(r, p);
        }
        let shape = match outline {
            Outline::Path(_) => self.cache.shapes.stroke(&path, &stroke, scale),
            _ => Arc::new(stroke.outline(&path, scale)),
        };
        self.out.add(&shape.bounds(), Draw::Path(shape, FillRule::NonZero, p));
    }

    fn hits(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope, outline: &Outline, visible: bool) {
        let Some(id) = self.id else { return };
        let (filled, stroked) = (style.svg.fill != SvgPaint::None, style.svg.stroke != SvgPaint::None);
        use PointerEvents as P;
        let (fill, stroke) = match style.ink.pointer_events {
            P::None => return,
            P::Auto | P::VisiblePainted => (visible && filled, visible && stroked),
            P::Painted => (filled, stroked),
            P::VisibleFill => (visible, false),
            P::VisibleStroke => (false, visible),
            P::Visible => (visible, visible),
            P::Fill => (true, false),
            P::Stroke => (false, true),
            P::All | P::BoundingBox => (true, true),
        };
        if style.ink.interactivity == tb_css::types::Interactivity::Inert {
            return;
        }
        if stroke {
            let s = self.stroke_of(style, scope.view);
            if s.width > 0.0 {
                let path = outline.to_path();
                let scale = self.out.state().transform.max_scale();
                let bounds = path.bounds().inflate(s.width, s.width);
                if !self.out.is_hidden(&bounds) {
                    let shape = self.cache.shapes.stroke(&path, &Stroke { dash: Vec::new(), ..s }, scale);
                    self.out.target(Shape::Path(Path::clone(&shape), FillRule::NonZero), node, id, Spot::Box);
                }
            }
        }
        if fill {
            let shape = match outline {
                Outline::Rect(r) => Shape::Rect(*r),
                Outline::Round(r) => Shape::Round(*r),
                Outline::Path(p) if self.out.is_hidden(&p.bounds()) => return,
                Outline::Path(p) => Shape::Path(Path::clone(p), fill_rule(style.svg.fill_rule)),
            };
            self.out.target(shape, node, id, Spot::Box);
        }
    }

    // ---- markers -------------------------------------------------------------------------

    fn markers(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope, outline: &Outline, bounds: Rect) {
        let svg = &style.svg;
        let find = |r: &tb_css::types::paint::Reference| r.0.as_deref().and_then(|u| self.svg.by_url(u));
        let (start, mid, end) = (find(&svg.marker_start), find(&svg.marker_mid), find(&svg.marker_end));
        if start.is_none() && mid.is_none() && end.is_none() || style.ink.visibility != Visibility::Visible {
            return;
        }
        let points = corners(&outline.to_path());
        let last = points.len().saturating_sub(1);
        for (i, (at, before, after)) in points.iter().enumerate() {
            let kinds = [(start, i == 0, true), (mid, i > 0 && i < last, false), (end, i == last, false)];
            for (marker, applies, is_start) in kinds {
                let Some(m) = marker.filter(|m| applies && !self.svg.doc.contains(*m, node)) else { continue };
                let angle = |d: &Point| d.y.atan2(d.x);
                let along = match (before, after) {
                    (Some(b), Some(a)) => {
                        let (b, a) = (*b * (1.0 / b.length().max(1e-6)), *a * (1.0 / a.length().max(1e-6)));
                        angle(&pt(a.x + b.x, a.y + b.y))
                    }
                    (Some(d), None) | (None, Some(d)) => angle(d),
                    _ => 0.0,
                };
                self.marker(m, *at, along, is_start, style, scope, bounds);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn marker(
        &mut self,
        marker: NodeId,
        at: Point,
        along: f32,
        is_start: bool,
        style: &Rc<Style>,
        scope: &Scope,
        bounds: Rect,
    ) {
        let v = |n: &str, or: f32| self.svg.length(marker, n, 3.0).unwrap_or(or);
        let (w, h) = (v("markerWidth", 3.0), v("markerHeight", 3.0));
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let angle = match self.svg.attribute(marker, "orient").unwrap_or("0") {
            "auto" => along,
            "auto-start-reverse" if is_start => along + std::f32::consts::PI,
            "auto-start-reverse" => along,
            a => a.trim_end_matches("deg").parse::<f32>().unwrap_or(0.0).to_radians(),
        };
        let scale = match self.svg.attribute(marker, "markerUnits") {
            Some("userSpaceOnUse") => 1.0,
            _ => self.stroke_of(style, scope.view).width,
        };
        let area = Rect::new(0.0, 0.0, w, h);
        let fit = self.svg.fit(marker, area);
        let anchor = fit.apply(pt(v("refX", 0.0), v("refY", 0.0)));
        let state = self.out.state();
        let m = state
            .transform
            .then_inner(&Transform::translate(at.x, at.y))
            .then_inner(&Transform::rotate(angle))
            .then_inner(&Transform::scale(scale, scale))
            .then_inner(&Transform::translate(-anchor.x, -anchor.y));
        let hidden =
            self.svg.styler.style(marker).is_none_or(|s| s.boxes.overflow_x != tb_css::types::Overflow::Visible);
        // Without a rule of the page what is outside is cut off, as in the standard.
        let clip = if hidden || self.svg.attribute(marker, "overflow") != Some("visible") {
            self.out.clip(state.clip, &m, Shape::Rect(area))
        } else {
            state.clip
        };
        self.out.set(State { transform: m.then_inner(&fit), clip });
        let inner = Scope {
            view: self.svg.view_size(marker, area),
            depth: scope.depth + 1,
            reused: None,
            context: Some((style.clone(), bounds)),
        };
        let id = self.id.take();
        self.children(marker, &inner);
        self.id = id;
        self.out.set(state);
    }

    // ---- text and images -----------------------------------------------------------------

    fn text(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope) {
        let texts = self.svg.texts(node, scope.view);
        let area = |t: &PlacedText| Rect::new(t.at.x, t.at.y - t.ascent, t.width, t.ascent + t.descent);
        let bounds = texts.iter().map(area).reduce(|a, b| a.union(&b)).unwrap_or_default();
        if self.out.is_hidden(&bounds.inflate(bounds.h, bounds.h)) {
            return;
        }
        for t in &texts {
            let s = match (&scope.reused, t.node == node) {
                (Some(_), true) => style.clone(),
                _ => t.style.clone(),
            };
            let visible = s.ink.visibility == Visibility::Visible;
            if let Some(id) = self.id.filter(|_| visible && s.ink.pointer_events != PointerEvents::None) {
                self.out.target(Shape::Rect(area(t)), t.node, id, Spot::Box);
            }
            if !visible {
                continue;
            }
            let fill = self.resolve(&s.svg.fill, s.svg.fill_opacity, &s, scope, bounds);
            let stroke = self.stroke_of(&s, scope.view);
            let line = self.resolve(&s.svg.stroke, s.svg.stroke_opacity, &s, scope, bounds);
            let line = line.filter(|_| stroke.width > 0.0);
            let mut x = t.at.x;
            for r in &t.runs {
                let at = pt(x, t.at.y);
                x += r.width;
                let edge = |a: &mut Self| {
                    if let Some(p) = &line {
                        a.out.stroke(&run_shapes(r, at, 1.0), &stroke, p.clone());
                    }
                };
                if s.ink.paint_order.stroke_first {
                    edge(self);
                }
                if let Some(p) = &fill {
                    draw_glyphs(self.out, &mut self.cache.glyphs, r, at, 1.0, p);
                }
                if !s.ink.paint_order.stroke_first {
                    edge(self);
                }
            }
        }
    }

    fn image(&mut self, node: NodeId, style: &Rc<Style>, scope: &Scope) {
        let Some(url) = self.svg.attribute(node, "href").or_else(|| self.svg.attribute(node, "xlink:href")) else {
            return;
        };
        let natural = self.source.image_size(url).unwrap_or_default();
        let known = natural.width.zip(natural.height);
        let v = |n: &str, base: f32| self.svg.length(node, n, base);
        let (x, y) = (v("x", scope.view.w).unwrap_or(0.0), v("y", scope.view.h).unwrap_or(0.0));
        let (w, h) = match (v("width", scope.view.w), v("height", scope.view.h), known) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some((nw, nh))) => (w, w * nh / nw),
            (None, Some(h), Some((nw, nh))) => (h * nw / nh, h),
            (None, None, Some(n)) => n,
            _ => return,
        };
        let area = Rect::new(x, y, w, h);
        if let Some(id) = self.id.filter(|_| style.ink.pointer_events != PointerEvents::None) {
            self.out.target(Shape::Rect(area), node, id, Spot::Box);
        }
        if area.is_empty() || style.ink.visibility != Visibility::Visible {
            return;
        }
        let state = self.out.state();
        let scale = state.transform.max_scale();
        let (nw, nh) = known.unwrap_or((w, h));
        let m = fit(Rect::new(0.0, 0.0, nw, nh), area, self.svg.attribute(node, "preserveAspectRatio").unwrap_or(""));
        let to = m.apply_rect(&Rect::new(0.0, 0.0, nw, nh));
        let Some(image) = self.source.image(url, to.w * scale, to.h * scale) else { return };
        let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(area));
        self.out.set(State { clip, ..state });
        let from = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
        self.out.add(&to, Draw::Image(image, from, to, sampling(style)));
        self.out.set(state);
    }

    // ---- paints --------------------------------------------------------------------------

    fn resolve(&mut self, p: &SvgPaint, alpha: f32, style: &Rc<Style>, scope: &Scope, area: Rect) -> Option<Paint> {
        let color = |c: &CssColor| Some(style.paint(c).fade(alpha)).filter(|c| !c.is_transparent()).map(Paint::Color);
        match p {
            SvgPaint::None => None,
            SvgPaint::Color(c) => color(c),
            SvgPaint::ContextFill | SvgPaint::ContextStroke => {
                let (style, area) = scope.context.clone()?;
                let paint = if *p == SvgPaint::ContextFill { style.svg.fill.clone() } else { style.svg.stroke.clone() };
                let inner = Scope { context: None, ..scope.clone() };
                self.resolve(&paint, alpha, &style, &inner, area)
            }
            SvgPaint::Url(url, fallback) => {
                let server = self.svg.by_url(url).and_then(|n| self.server(n, alpha, scope, area));
                server.unwrap_or_else(|| fallback.as_ref().and_then(color))
            }
        }
    }

    /// A gradient or pattern. `None` if the element is something else.
    fn server(&mut self, node: NodeId, alpha: f32, scope: &Scope, area: Rect) -> Option<Option<Paint>> {
        let svg = self.svg;
        // Elements can take over attributes and content from others.
        let mut chain = vec![node];
        while let Some(n) = chain.last().and_then(|n| svg.target(*n)).filter(|n| !chain.contains(n)) {
            chain.push(n);
        }
        let get = |name: &str| chain.iter().find_map(|n| svg.attribute(*n, name));
        let number = |name: &str, or: f32, base: f32| {
            get(name).and_then(|v| svg.parse_length(node, v.trim(), base)).unwrap_or(or)
        };
        let name = svg.doc.element(node)?.name.as_str();
        if name == "pattern" {
            return Some(self.pattern(node, &chain, alpha, scope, area));
        }
        if !matches!(name, "linearGradient" | "radialGradient") {
            return None;
        }
        let mut stops: Vec<Stop> = Vec::new();
        let owner = chain.iter().find(|n| svg.doc.element_children(**n).next().is_some())?;
        for c in svg.doc.element_children(*owner) {
            let Some(s) = svg.styler.style(c).filter(|_| svg.is(c, "stop")) else { continue };
            let at = svg.length(c, "offset", 1.0).unwrap_or(0.0).clamp(0.0, 1.0);
            let at = stops.last().map_or(at, |l| l.at.max(at));
            let color = s.paint(&s.effects.stop_color).fade(s.effects.stop_opacity * alpha);
            stops.push(Stop { at, color });
        }
        let last = stops.last()?.color;
        let by_box = get("gradientUnits") != Some("userSpaceOnUse");
        let size = if by_box { Size::new(1.0, 1.0) } else { scope.view };
        if by_box && (area.w <= 0.0 || area.h <= 0.0) {
            return Some(None);
        }
        let diagonal = size.w.hypot(size.h) / std::f32::consts::SQRT_2;
        let shape = if name == "linearGradient" {
            let from = pt(number("x1", 0.0, size.w), number("y1", 0.0, size.h));
            let to = pt(number("x2", size.w, size.w), number("y2", 0.0, size.h));
            if from == to {
                return Some(Some(last.into()));
            }
            tb_gfx::Shape::Linear { from, to }
        } else {
            let to = pt(number("cx", size.w / 2.0, size.w), number("cy", size.h / 2.0, size.h));
            let r1 = number("r", diagonal / 2.0, diagonal);
            if r1 <= 0.0 {
                return Some(Some(last.into()));
            }
            let from = pt(number("fx", to.x, size.w), number("fy", to.y, size.h));
            tb_gfx::Shape::Radial { from, r0: number("fr", 0.0, diagonal), to, r1 }
        };
        let mut transform = get("gradientTransform").map_or(Transform::IDENTITY, parse_transform);
        if by_box {
            transform = Transform::new(area.w, 0.0, 0.0, area.h, area.x, area.y).then_inner(&transform);
        }
        let mut g = Gradient::new(shape, stops);
        match get("spreadMethod") {
            Some("repeat") => g.repeat = true,
            Some("reflect") => reflect(&mut g),
            _ => {}
        }
        (g.premultiplied, g.transform) = (false, transform);
        Some(Some(Paint::Gradient(g.into())))
    }

    fn pattern(&mut self, node: NodeId, chain: &[NodeId], alpha: f32, scope: &Scope, area: Rect) -> Option<Paint> {
        let svg = self.svg;
        let get = |name: &str| chain.iter().find_map(|n| svg.attribute(*n, name));
        let by_box = get("patternUnits") != Some("userSpaceOnUse");
        let size = if by_box { Size::new(1.0, 1.0) } else { scope.view };
        let number =
            |name: &str, base: f32| get(name).and_then(|v| svg.parse_length(node, v.trim(), base)).unwrap_or(0.0);
        let mut tile =
            Rect::new(number("x", size.w), number("y", size.h), number("width", size.w), number("height", size.h));
        if by_box {
            tile = Rect::new(area.x + tile.x * area.w, area.y + tile.y * area.h, tile.w * area.w, tile.h * area.h);
        }
        let own = get("patternTransform").map_or(Transform::IDENTITY, parse_transform);
        let m = self.out.state().transform.then_inner(&own);
        let owner = *chain.iter().find(|n| svg.doc.element_children(**n).next().is_some())?;
        if tile.is_empty() || scope.depth > 8 {
            return None;
        }
        // Pixels for one tile, whole ones so that they fit together.
        let scale = m.max_scale();
        let (w, h) = ((tile.w * scale).round().clamp(1.0, 2048.0), (tile.h * scale).round().clamp(1.0, 2048.0));
        let key = (node, w as u32, h as u32);
        let version = svg.doc.version;
        let known = self.cache.shapes.tiles.get_mut(&key).filter(|t| t.0 == version);
        let image = match known {
            Some(t) => {
                t.2 = true;
                t.1.clone()
            }
            None => {
                let area = IRect::new(0, 0, w as i32, h as i32);
                let mut out = Builder::new(area);
                let fit = Transform::scale(w / tile.w, h / tile.h);
                let mut view = scope.view;
                let inner = match chain.iter().find_map(|n| svg.view_box(*n)) {
                    Some(v) => {
                        view = v.size();
                        fit_view(svg, chain, v, tile)
                    }
                    None if get("patternContentUnits") == Some("objectBoundingBox") => {
                        Transform::scale(self.svg.bounds(node, view, 0).w.max(1.0), 1.0)
                    }
                    None => Transform::translate(-tile.x, -tile.y),
                };
                out.set_transform(fit.then_inner(&inner));
                let mut a = Artist { svg, out: &mut out, cache: &mut *self.cache, source: self.source, id: None };
                a.children(owner, &Scope { view, depth: scope.depth + 1, reused: None, context: None });
                let mut c = Canvas::new(w as u32, h as u32);
                out.scene.draw(&mut c);
                let image = c.snapshot();
                self.cache.shapes.tiles.insert(key, (version, image.clone(), true));
                image
            }
        };
        let image = if alpha < 1.0 { faded(&image, alpha) } else { image };
        let transform =
            own.then_inner(&Transform::translate(tile.x, tile.y)).then_inner(&Transform::scale(tile.w / w, tile.h / h));
        Some(Paint::Pattern(Pattern {
            image,
            transform,
            x: Extend::Repeat,
            y: Extend::Repeat,
            sampling: Default::default(),
        }))
    }
}

fn fit_view(svg: Svg, chain: &[NodeId], view: Rect, tile: Rect) -> Transform {
    let align = chain.iter().find_map(|n| svg.attribute(*n, "preserveAspectRatio")).unwrap_or("");
    fit(view, Rect::new(0.0, 0.0, tile.w, tile.h), align)
}

fn faded(image: &Image, alpha: f32) -> Image {
    let mut c = Canvas::new(image.width(), image.height());
    c.set_alpha(alpha);
    let r = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
    c.draw_image(image, r, r, tb_gfx::Sampling::Pixelated);
    c.snapshot()
}

/// Goes there and back again within twice the length.
fn reflect(g: &mut Gradient) {
    let back: Vec<Stop> = g.stops.iter().rev().map(|s| Stop { at: 2.0 - s.at, color: s.color }).collect();
    let edge = |at: f32, s: &Stop| Stop { at, color: s.color };
    if let (Some(first), Some(last)) = (g.stops.first().copied(), g.stops.last().copied()) {
        let mut all = vec![edge(0.0, &first)];
        all.append(&mut g.stops);
        all.extend([edge(1.0, &last)]);
        all.extend(back);
        all.push(edge(2.0, &first));
        all.iter_mut().for_each(|s| s.at /= 2.0);
        g.stops = all;
    }
    match &mut g.shape {
        tb_gfx::Shape::Linear { from, to } => *to = pt(2.0 * to.x - from.x, 2.0 * to.y - from.y),
        tb_gfx::Shape::Radial { from, r0, to, r1 } => {
            (*to, *r1) = (pt(2.0 * to.x - from.x, 2.0 * to.y - from.y), 2.0 * *r1 - *r0);
        }
        _ => {}
    }
    g.repeat = true;
}

/// The points between the parts of a path, with the directions before and after them.
fn corners(p: &Path) -> Vec<(Point, Option<Point>, Option<Point>)> {
    let mut out: Vec<(Point, Option<Point>, Option<Point>)> = Vec::new();
    let mut start = Point::default();
    let mut first = 0;
    let far = |a: Point, b: Point| (b.x - a.x).abs() + (b.y - a.y).abs() > 1e-6;
    for s in p.segments() {
        let at = out.last().map_or(Point::default(), |o| o.0);
        let (leaves, arrives, to) = match s {
            Segment::Move(q) => {
                start = q;
                first = out.len();
                out.push((q, None, None));
                continue;
            }
            Segment::Line(q) => (q - at, q - at, q),
            Segment::Quad(c, q) => {
                (if far(at, c) { c - at } else { q - at }, if far(c, q) { q - c } else { q - at }, q)
            }
            Segment::Cubic(c, d, q) => {
                let leaves = if far(at, c) {
                    c - at
                } else if far(at, d) {
                    d - at
                } else {
                    q - at
                };
                let arrives = if far(d, q) {
                    q - d
                } else if far(c, q) {
                    q - c
                } else {
                    q - at
                };
                (leaves, arrives, q)
            }
            Segment::Close => (start - at, start - at, start),
        };
        if let Some(o) = out.last_mut() {
            o.2 = Some(leaves);
        }
        out.push((to, Some(arrives), None));
        if s == Segment::Close {
            let after = out.get(first).and_then(|o| o.2);
            if let Some(o) = out.last_mut() {
                o.2 = after;
            }
            if let Some(o) = out.get_mut(first) {
                o.1 = Some(arrives);
            }
        }
    }
    out
}

impl Svg<'_> {
    /// The shape of a `clipPath` element for something with these bounds.
    pub(crate) fn clip_path(&self, url: &str, area: Rect, view: Size) -> Option<Shape> {
        let node = self.by_url(url).filter(|n| self.is(*n, "clipPath"))?;
        let mut all = Path::new();
        let mut rule = FillRule::NonZero;
        self.add_shapes(node, view, &Transform::IDENTITY, &mut all, &mut rule, 0);
        if self.attribute(node, "clipPathUnits") == Some("objectBoundingBox") {
            all = all.transform(&Transform::new(area.w, 0.0, 0.0, area.h, area.x, area.y));
        }
        if let Some(t) = self.attribute(node, "transform") {
            all = all.transform(&parse_transform(t));
        }
        Some(Shape::Path(all, rule))
    }

    fn add_shapes(&self, node: NodeId, view: Size, m: &Transform, out: &mut Path, rule: &mut FillRule, depth: u32) {
        for c in self.doc.element_children(node).filter(|_| depth < MAX_DEPTH) {
            let Some(s) = self.styler.style(c).filter(|s| s.boxes.display != Display::None) else { continue };
            let m = m.then_inner(&self.transform(c, s, view));
            if let Some(o) = self.outline(c, view, None) {
                out.extend(&o.to_path(), &m);
                if s.svg.clip_rule == tb_css::types::FillRule::EvenOdd {
                    *rule = FillRule::EvenOdd;
                }
                continue;
            }
            match self.doc.element(c).map_or("", |e| e.name.as_str()) {
                "text" => {
                    for t in self.texts(c, view) {
                        let mut x = t.at.x;
                        for r in &t.runs {
                            out.extend(&run_shapes(r, pt(x, t.at.y), 1.0), &m);
                            x += r.width;
                        }
                    }
                }
                "use" => {
                    if let Some(t) = self.target(c).filter(|t| !self.doc.contains(*t, node))
                        && let Some(o) = self.outline(t, view, None)
                    {
                        let v = |n: &str, base: f32| self.length(c, n, base).unwrap_or(0.0);
                        let m = m.then_inner(&Transform::translate(v("x", view.w), v("y", view.h)));
                        out.extend(&o.to_path(), &m);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Painter<'_> {
    pub fn svg(&self) -> Svg<'_> {
        Svg { doc: self.geo.doc, styler: self.styler, fonts: &self.geo.layout.fonts }
    }

    /// The shape of a `clipPath` element for a box, in device pixels.
    pub(crate) fn svg_clip(&self, url: &str, area: Rect) -> Option<Shape> {
        let k = self.scale();
        let size = Size::new(area.w / k, area.h / k);
        let shape = self.svg().clip_path(url, Rect::new(0.0, 0.0, size.w, size.h), size)?;
        let Shape::Path(p, rule) = shape else { return None };
        let m = Transform::translate(area.x, area.y).then_inner(&Transform::scale(k, k));
        Some(Shape::Path(p.transform(&m), rule))
    }

    /// Draws an `svg` element of the page into an area in device pixels.
    pub fn drawing(&mut self, node: NodeId, id: BoxId, area: Rect) {
        let k = self.scale();
        let state = self.out.state();
        let m = state.transform.then_inner(&Transform::new(k, 0.0, 0.0, k, area.x, area.y));
        self.out.set_transform(m);
        let svg = Svg { doc: self.geo.doc, styler: self.styler, fonts: &self.geo.layout.fonts };
        let mut a = Artist { svg, out: &mut self.out, cache: &mut *self.cache, source: self.source, id: Some(id) };
        a.draw(node, Size::new(area.w / k, area.h / k));
        self.out.set(state);
    }
}

/// Draws a document that is an image into pixels.
pub fn draw_image(svg: Svg, cache: &mut Cache, source: &dyn Source, w: u32, h: u32, size: Size) -> Option<Image> {
    let root = svg.doc.document_element()?;
    let mut out = Builder::new(IRect::new(0, 0, w as i32, h as i32));
    let transform = Transform::scale(w as f32 / size.w, h as f32 / size.h);
    out.set_transform(transform);
    Artist { svg, out: &mut out, cache, source, id: None }.draw(root, size);
    let mut c = Canvas::new(w, h);
    out.scene.draw(&mut c);
    Some(c.snapshot())
}
