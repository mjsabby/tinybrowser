//! Lines of text with their decorations and selection.

use crate::painter::{Cache, Painter};
use crate::scene::{Builder, Draw, Group, Placed, Shape, Spot};
use std::rc::Rc;
use std::sync::Arc;
use tb_css::color::SystemColor;
use tb_css::properties::Style;
use tb_css::selector::Pseudo;
use tb_css::types::text::{DecorationLine, Thickness};
use tb_css::types::{BorderStyle, BoxArea, DecorationStyle, SkipInk, UnderlinePosition, Visibility};
use tb_dom::NodeId;
use tb_gfx::{Canvas, Color, FillRule, IRect, Paint, Path, Point, RRect, Rect, Stroke, Transform, pt};
use tb_layout::content::{Inline, ROOT};
use tb_layout::fonts::FontInfo;
use tb_layout::{BoxId, Fragment, LineItem, Place};
use tb_text::{GlyphCache, GlyphImage, Run, TextStyle, shape_directed};

/// Lines to be painted and what they belong to.
pub struct Lines<'a> {
    pub node: NodeId,
    pub id: BoxId,
    pub inline: &'a Inline,
    pub fragment: &'a Fragment,
    pub style: &'a Rc<Style>,
    pub font: Rc<FontInfo>,
    /// Where the fragment starts, in device pixels.
    pub at: Point,
    /// Only what is directly in this inline box.
    pub within: Option<u32>,
    /// Inline boxes that are painted on their own.
    pub is_layer: &'a dyn Fn(u32) -> bool,
    /// Parts of the text that are selected.
    pub selection: Vec<(u32, u32)>,
    pub decorations: Rc<[Decoration]>,
    pub is_selectable: bool,
}

/// Lines along the text for an element with everything in it.
#[derive(Clone, Debug)]
pub struct Decoration {
    lines: u8,
    style: DecorationStyle,
    color: Color,
    /// In device pixels, as all others.
    thickness: f32,
    offset: Option<f32>,
    under: bool,
    from_font: bool,
    ascent: f32,
    descent: f32,
    /// Where the font wants the line, below the baseline.
    font_line: f32,
    skip: bool,
}

/// Beyond this size glyphs are painted as shapes.
const LARGE: f32 = 220.0;

impl<'a> Painter<'a> {
    pub(crate) fn decoration(&self, s: &Style, font: &FontInfo) -> Option<Decoration> {
        let e = &s.effects;
        if e.decoration_line.0 == 0 {
            return None;
        }
        let k = self.scale();
        let size = font.text.size;
        let face = font.text.fonts.primary();
        let m = &face.metrics;
        let thickness = match &e.decoration_thickness {
            Thickness::Auto => size * k / 10.0,
            Thickness::FromFont if m.underline_thickness > 0.0 => m.underline_thickness * size * k,
            Thickness::FromFont => size * k / 10.0,
            Thickness::Length(l) => (l.resolve(size) * k).round(),
        };
        Some(Decoration {
            lines: e.decoration_line.0,
            style: e.decoration_style,
            color: s.paint(&e.decoration_color),
            thickness: thickness.max(1.0),
            offset: s.ink.underline_offset.get().map(|l| l.resolve(size) * k),
            under: s.ink.underline_position == UnderlinePosition::Under,
            from_font: s.ink.underline_position == UnderlinePosition::FromFont,
            ascent: (m.ascent * size * k).round(),
            descent: (m.descent * size * k).round(),
            font_line: -m.underline_position * size * k,
            skip: s.ink.skip_ink != SkipInk::None,
        })
    }

    /// The decorations of a block and of those around it.
    pub(crate) fn decorations(&self, id: BoxId) -> Rc<[Decoration]> {
        let tree = &self.geo.layout.tree;
        let mut all = Vec::new();
        let mut at = Some(id);
        while let Some(b) = at {
            let n = tree.get(b);
            if n.part != tb_layout::Part::Anonymous && n.style.effects.decoration_line.0 != 0 {
                all.extend(self.decoration(&n.style, &self.geo.layout.fonts.get(&n.style, n.language)));
            }
            // They do not go into parts of a line, nor into what is out of the flow.
            if n.is_out_of_flow() || n.style.boxes.display.is_inline_level() {
                break;
            }
            at = n.parent;
            // Inline elements around a block.
            let around = at.map(|p| tree.get(p).node);
            if n.part == tb_layout::Part::Element {
                let mut e = self.geo.doc.parent(n.node);
                while let Some(p) = e.filter(|p| Some(*p) != around) {
                    if let (Place::Inline(..) | Place::Around, Some(s)) = (tree.place(p), self.styler.style(p)) {
                        all.extend(self.decoration(s, &self.geo.layout.fonts.get(s, n.language)));
                    }
                    e = self.geo.doc.parent(p);
                }
            }
        }
        all.reverse();
        all.into()
    }

    /// Finds the parts of the content that are selected.
    pub(crate) fn selection(&self, inline: &Inline) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (i, n) in inline.nodes.iter().enumerate() {
            let Some((from, to)) = self.source.selected(*n) else { continue };
            for p in inline.pieces.iter().filter(|p| p.node as usize == i) {
                let (a, b) = (from.max(p.start), to.min(p.start + p.len));
                if a >= b {
                    continue;
                }
                let part = if p.len == p.len_in_text {
                    (p.start_in_text + a - p.start, p.start_in_text + b - p.start)
                } else {
                    (p.start_in_text, p.start_in_text + p.len_in_text)
                };
                match out.last_mut() {
                    Some(l) if l.1 == part.0 => l.1 = part.1,
                    _ => out.push(part),
                }
            }
        }
        out
    }

    pub fn lines(&mut self, l: &Lines) {
        let k = self.scale();
        // Which layer a part of the lines belongs to.
        let layer_of = |mut p: u32| {
            while p != ROOT {
                if (l.is_layer)(p) {
                    return Some(p);
                }
                p = l.inline.boxes[p as usize].parent;
            }
            None
        };
        let window = self.out.clip_rect();
        let back = self.out.state().transform.invert();
        let seen = back.map(|b| b.apply_rect(&window)).unwrap_or(window);
        for line in &l.fragment.lines {
            let area = line.area.rect().scale(k).translate(l.at.x, l.at.y);
            let reach = 200.0 * k;
            if area.bottom() + reach < seen.y || area.y - reach > seen.bottom() {
                continue;
            }
            let mut i = 0;
            while i < line.items.len() {
                match &line.items[i] {
                    LineItem::Box { index, area, first, last } => {
                        i += 1;
                        if layer_of(*index) == l.within && !self.stencil {
                            self.inline_box(l, &line.items, *index, area.rect(), *first, *last);
                        }
                    }
                    LineItem::Child(c) => {
                        i += 1;
                        let id = l.fragment.children[*c as usize].fragment.id;
                        let parent = l.inline.items.iter().find_map(|i| match i.kind {
                            tb_layout::content::ItemKind::Atomic(b) if b == id => Some(i.parent),
                            _ => None,
                        });
                        if layer_of(parent.unwrap_or(ROOT)) == l.within {
                            self.part_of_line(id);
                        }
                    }
                    LineItem::Text { parent, .. } => {
                        // Neighbours with the same decorations are painted together, so that
                        // these have no gaps.
                        let end = line.items[i + 1..]
                            .iter()
                            .position(|t| !matches!(t, LineItem::Text { parent: p, .. } if p == parent));
                        let end = end.map_or(line.items.len(), |n| i + 1 + n);
                        if layer_of(*parent) == l.within {
                            self.texts(l, &line.items[i..end], *parent, line.area.rect());
                        }
                        i = end;
                    }
                }
            }
        }
    }

    fn inline_box(&mut self, l: &Lines, line: &[LineItem], index: u32, area: Rect, first: bool, last: bool) {
        let b = &l.inline.boxes[index as usize];
        let style = b.style.clone();
        let k = self.scale();
        let r = crate::painter::snap(area.scale(k).translate(l.at.x, l.at.y));
        if b.part == tb_layout::Part::Element && l.is_selectable {
            self.hit(b.node, l.id, &style, Shape::Rect(r));
        }
        if style.ink.visibility != Visibility::Visible {
            return;
        }
        let mut widths = style.border_widths().map(|w| w * k);
        let base = l.fragment.content_area().size().w.f();
        let x = &style.boxes;
        let mut paddings =
            [&x.padding_top, &x.padding_right, &x.padding_bottom, &x.padding_left].map(|p| p.resolve(base) * k);
        let mut shape = self.rounded(r, &style);
        // Where a box is cut off between lines it has no edge.
        let (left, right) = if style.is_rtl() { (last, first) } else { (first, last) };
        if !left {
            (widths[3], paddings[3]) = (0.0, 0.0);
            (shape.radii[0], shape.radii[3]) = Default::default();
        }
        if !right {
            (widths[1], paddings[1]) = (0.0, 0.0);
            (shape.radii[1], shape.radii[2]) = Default::default();
        }
        if style.edge.outline_style != tb_css::types::OutlineStyle::None {
            self.add_outline(shape, &style);
        }
        self.shadows(&style, &shape, false);
        self.background(&style, &shape, widths, paddings, true);
        if style.background.clip.contains(&BoxArea::Text) {
            let is_inside = |mut p: u32| {
                while p != ROOT && p != index {
                    p = l.inline.boxes[p as usize].parent;
                }
                p == index
            };
            self.cut_out(&style, &shape, widths, paddings, |p| {
                for i in line {
                    if let LineItem::Text { parent, .. } = i
                        && is_inside(*parent)
                    {
                        p.texts(l, std::slice::from_ref(i), *parent, area);
                    }
                }
            });
        }
        let [t, ri, bo, le] = widths;
        self.shadows(&style, &shape.inset(t, ri, bo, le), true);
        self.border(&style, &shape, widths);
    }

    /// Pieces of text with the same style that follow each other in a line.
    fn texts(&mut self, l: &Lines, items: &[LineItem], parent: u32, line: Rect) {
        let k = self.scale();
        let style = l.inline.style(parent, l.style).clone();
        let runs: Vec<(Point, &Rc<Run>)> = items
            .iter()
            .filter_map(|i| match i {
                LineItem::Text { at, run, .. } => Some((pt(l.at.x + at.x.f() * k, l.at.y + at.y.f() * k), run)),
                _ => None,
            })
            .collect();
        let Some((from, _)) = runs.first().copied() else { return };
        let right = runs.iter().map(|(at, r)| at.x + r.width * k).fold(from.x, f32::max);
        let font = l.inline.font(parent, &l.font).clone();
        if !self.stencil && l.is_selectable {
            // The element with the text, over its whole height.
            let (node, id) = if parent == ROOT { (l.node, l.id) } else { (l.inline.boxes[parent as usize].node, l.id) };
            let (up, down) = (font.heights.ascent.f() * k, font.heights.descent.f() * k);
            self.hit_at(
                node,
                id,
                &style,
                Shape::Rect(Rect::from_edges(from.x, from.y - up, right, from.y + down)),
                Spot::Text,
            );
        }
        if style.ink.visibility != Visibility::Visible {
            return;
        }
        // Decorations of this element and those around it, the outermost first.
        let mut decorations: Vec<Decoration> = Vec::new();
        let mut at = parent;
        while at != ROOT {
            let b = &l.inline.boxes[at as usize];
            decorations.extend(self.decoration(&b.style, &b.font));
            at = b.parent;
        }
        decorations.extend(l.decorations.iter().rev().cloned());
        decorations.reverse();
        let ink = if self.stencil { Color::BLACK } else { style.paint(&style.ink.text_fill) };
        // Shadows are below everything else, the first one on top.
        if !self.stencil {
            for s in style.ink.text_shadow.iter().rev() {
                let s = &s.0;
                let px = |l: &tb_css::length::Length| l.px().unwrap_or(0.0) * k;
                let color = style.paint(&s.color);
                if color.is_transparent() {
                    continue;
                }
                let sigma = px(&s.blur) / 2.0;
                let state = self.out.state();
                let group = (sigma > 0.0)
                    .then(|| self.out.begin(Group { filters: vec![tb_gfx::Filter::Blur(sigma)], ..Group::default() }));
                let by = pt(px(&s.x), px(&s.y));
                let moved: Vec<(Point, &Rc<Run>)> =
                    runs.iter().map(|(p, r)| (pt(p.x + by.x, p.y + by.y), *r)).collect();
                let lines: Vec<Decoration> = decorations.iter().map(|d| Decoration { color, ..d.clone() }).collect();
                self.decorated(&moved, right + by.x, &lines, &color.into(), &style);
                if let Some(g) = group {
                    self.out.end(g);
                }
                self.out.set(state);
            }
        }
        let paint: Paint = ink.into();
        let selected = self.selected_parts(l, &runs);
        if selected.is_empty() {
            return self.decorated(&runs, right, &decorations, &paint, &style);
        }
        // Selected text has colours of its own.
        let (behind, front) = self.selection_colors(l, parent, &style);
        let (top, height) = (l.at.y + line.y * k, line.h * k);
        for &(a, b) in &selected {
            let r = Rect::from_edges(a, top.round(), b, (top + height).round());
            self.out.rect(r, behind.into());
        }
        match front {
            None => self.decorated(&runs, right, &decorations, &paint, &style),
            Some(c) => {
                self.decorated(&runs, right, &decorations, &paint, &style);
                let state = self.out.state();
                for (a, b) in selected {
                    let r = Rect::from_edges(a, top.round(), b, (top + height).round());
                    self.out.rect(r, behind.into());
                    let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(r));
                    self.out.set(crate::scene::State { clip, ..state });
                    self.decorated(&runs, right, &decorations, &c.into(), &style);
                    self.out.set(state);
                }
            }
        }
    }

    /// The stretches of a line that are selected, from left to right.
    fn selected_parts(&self, l: &Lines, runs: &[(Point, &Rc<Run>)]) -> Vec<(f32, f32)> {
        let k = self.scale();
        let mut out: Vec<(f32, f32)> = Vec::new();
        for &(a, b) in &l.selection {
            for (at, run) in runs {
                let (from, to) = ((a as usize).max(run.start), (b as usize).min(run.end));
                if from >= to || self.stencil {
                    continue;
                }
                let (x, y) = (run.position(&l.inline.text, from) * k, run.position(&l.inline.text, to) * k);
                let part = (at.x + x.min(y), at.x + x.max(y));
                match out.last_mut() {
                    Some(o) if (o.1 - part.0).abs() < 0.5 => o.1 = part.1,
                    _ => out.push(part),
                }
            }
        }
        out
    }

    fn selection_colors(&self, l: &Lines, parent: u32, style: &Style) -> (Color, Option<Color>) {
        let node = if parent == ROOT { l.node } else { l.inline.boxes[parent as usize].node };
        let mut at = Some(node);
        while let Some(n) = at {
            if let Some(s) = self.styler.generated(n, Pseudo::Selection) {
                let behind = s.paint(&s.background.color);
                let front = s.color();
                return (behind, (front != style.color()).then_some(front));
            }
            at = self.geo.doc.parent_element(n);
        }
        (self.system_color(style, SystemColor::Highlight), None)
    }

    /// Text with its lines above, below and through it.
    fn decorated(
        &mut self,
        runs: &[(Point, &Rc<Run>)],
        right: f32,
        lines: &[Decoration],
        paint: &Paint,
        style: &Style,
    ) {
        let Some((from, _)) = runs.first().copied() else { return };
        for d in lines {
            if d.lines & DecorationLine::UNDERLINE != 0 {
                // Between the baseline and the line there is some space.
                let y = match d.offset {
                    _ if d.under => from.y + d.descent + d.offset.unwrap_or(0.0).round(),
                    Some(o) => from.y + o.round(),
                    None if d.from_font => from.y + d.font_line - d.thickness / 2.0,
                    None => from.y + (d.thickness / 2.0).ceil().max(1.0),
                };
                let gaps = if d.skip { self.crossings(runs, y - from.y, d.thickness) } else { Vec::new() };
                self.decoration_line(d, from.x, right, y, 1.0, &gaps);
            }
            if d.lines & DecorationLine::OVERLINE != 0 {
                let y = from.y - d.ascent - d.thickness.floor();
                let gaps = if d.skip { self.crossings(runs, y - from.y, d.thickness) } else { Vec::new() };
                self.decoration_line(d, from.x, right, y, -1.0, &gaps);
            }
        }
        for (at, run) in runs {
            self.glyphs(run, *at, paint, style);
        }
        for d in lines.iter().filter(|d| d.lines & DecorationLine::LINE_THROUGH != 0) {
            let y = from.y - d.ascent / 3.0 - d.thickness / 2.0;
            self.decoration_line(d, from.x, right, y, 0.0, &[]);
        }
    }

    /// One line. `away` is the direction in which a second one goes.
    fn decoration_line(&mut self, d: &Decoration, x0: f32, x1: f32, y: f32, away: f32, gaps: &[(f32, f32)]) {
        let color = if self.stencil { Color::BLACK } else { d.color };
        if color.is_transparent() || x1 <= x0 {
            return;
        }
        let t = d.thickness.floor().max(1.0);
        let y = (y + 0.5).floor();
        // What is left between the gaps.
        let mut parts = Vec::new();
        let mut from = x0;
        for &(a, b) in gaps {
            if a > from {
                parts.push((from, a.min(x1)));
            }
            from = from.max(b);
        }
        if from < x1 {
            parts.push((from, x1));
        }
        for (a, b) in parts {
            match d.style {
                DecorationStyle::Solid => self.out.rect(Rect::new(a, y, b - a, t), color.into()),
                DecorationStyle::Double => {
                    self.out.rect(Rect::new(a, y, b - a, t), color.into());
                    let y = y + (d.thickness + 1.0).round() * if away == 0.0 { 1.0 } else { away };
                    self.out.rect(Rect::new(a, y, b - a, t), color.into());
                }
                DecorationStyle::Dotted | DecorationStyle::Dashed => {
                    let width = d.thickness.round();
                    let middle = y + width / 2.0;
                    let is_dotted = d.style == DecorationStyle::Dotted;
                    let inset = if is_dotted && width > 3.0 { width / 2.0 } else { 0.0 };
                    let mut path = Path::new();
                    path.move_to(pt(a + inset, middle));
                    path.line_to(pt(b - inset, middle));
                    let style = if is_dotted { BorderStyle::Dotted } else { BorderStyle::Dashed };
                    self.dashes(&path, d.thickness, width, style, false, color);
                }
                DecorationStyle::Wavy => {
                    // Waves that go on from one part to the next.
                    let t = d.thickness;
                    let (step, high) = (0.5 + (2.0 * t + 0.5).round(), 0.5 + (3.0 * t + 0.5).round());
                    let middle = y + 0.5 + away * (t + 1.0);
                    let state = self.out.state();
                    let area = Rect::from_edges(a, middle - high - t, b, middle + high + t);
                    let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(area));
                    self.out.set(crate::scene::State { clip, ..state });
                    let mut path = Path::new();
                    let mut x = x0;
                    path.move_to(pt(x, middle));
                    while x < b {
                        let (c, to) = (x + step, x + step * 2.0);
                        path.cubic_to(pt(c, middle + high), pt(c, middle - high), pt(to, middle));
                        x = to;
                    }
                    self.out.stroke(&path, &Stroke::new(t), color.into());
                    self.out.set(state);
                }
            }
        }
    }

    /// Where glyphs cross a line `y` below the baseline, with some space around.
    fn crossings(&self, runs: &[(Point, &Rc<Run>)], y: f32, thickness: f32) -> Vec<(f32, f32)> {
        let k = self.scale();
        let mut out: Vec<(f32, f32)> = Vec::new();
        for (at, run) in runs {
            let units = run.face.font.units;
            let s = run.size * k / units;
            // Glyphs that only touch the line do not count.
            let (top, bottom) = ((y + 0.5) / s, (y + thickness - 0.5) / s);
            let mut x = at.x;
            for g in &run.glyphs {
                let face = &run.face;
                if g.id != tb_text::NOTHING
                    && let Some((a, b)) = crossing(&face.outline(g.id), top, bottom, face.slant)
                {
                    let space = thickness.min(13.0);
                    out.push((x + g.dx * k + a * s - space, x + g.dx * k + b * s + space));
                }
                x += g.advance * k;
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Paints the glyphs of a run with its origin at `at`.
    pub fn glyphs(&mut self, run: &Run, at: Point, paint: &Paint, style: &Style) {
        let k = self.scale();
        let stroke = style.ink.text_stroke_width.px().unwrap_or(0.0) * k;
        let has_ink = !matches!(paint, Paint::Color(c) if c.is_transparent());
        if stroke > 0.0 && !self.stencil && style.ink.paint_order.stroke_first {
            self.glyph_strokes(run, at, stroke, style);
        }
        if has_ink {
            draw_glyphs(&mut self.out, &mut self.cache.glyphs, run, at, k, paint);
        }
        if stroke > 0.0 && !self.stencil && !style.ink.paint_order.stroke_first {
            self.glyph_strokes(run, at, stroke, style);
        }
    }

    fn glyph_strokes(&mut self, run: &Run, at: Point, width: f32, style: &Style) {
        let color = style.paint(&style.ink.text_stroke);
        if !color.is_transparent() {
            let path = self.glyph_shapes(run, at);
            self.out.stroke(&path, &Stroke::new(width), color.into());
        }
    }

    /// The outlines of all glyphs of a run.
    pub(crate) fn glyph_shapes(&self, run: &Run, at: Point) -> Path {
        let k = self.scale();
        run_shapes(run, at, k)
    }

    /// Text without a box around it, such as a label. Returns its width.
    pub fn label(&mut self, text: &str, at: Point, color: Color, style: &Style, font: &FontInfo) -> f32 {
        let k = self.scale();
        let mut x = at.x;
        for run in shape_directed(text, &font.text, false) {
            self.glyphs(&run, pt(x, at.y), &color.into(), style);
            x += run.width * k;
        }
        x - at.x
    }

    /// Paints a background only where there is text of the box in front of it.
    pub(crate) fn text_background(&mut self, id: BoxId, shape: &RRect, borders: [f32; 4], paddings: [f32; 4]) {
        let style = self.geo.layout.tree.get(id).style.clone();
        self.cut_out(&style, shape, borders, paddings, |p| p.foreground(id));
    }

    fn cut_out(
        &mut self,
        style: &Style,
        shape: &RRect,
        borders: [f32; 4],
        paddings: [f32; 4],
        text: impl FnOnce(&mut Self),
    ) {
        let state = self.out.state();
        let whole = self.out.begin(Group::default());
        self.background(style, shape, borders, paddings, false);
        let cut = self.out.begin(Group { blend: tb_gfx::BlendMode::DestinationIn, ..Group::default() });
        self.stencil = true;
        text(self);
        self.stencil = false;
        self.out.set(state);
        self.out.end(cut);
        self.out.end(whole);
        self.out.set(state);
    }
}

/// Draws the glyphs of a run `k` times as large with its origin at `at`.
pub(crate) fn draw_glyphs(out: &mut Builder, cache: &mut GlyphCache, run: &Run, at: Point, k: f32, paint: &Paint) {
    let m = out.state().transform;
    let ink = match paint {
        Paint::Color(c) => *c,
        _ => Color::BLACK,
    };
    let size = run.size * k;
    let even = m.is_scale_translate() && (m.a - m.d).abs() < 1e-4 && m.a > 0.0;
    if (!even || size * m.a > LARGE) && !run.face.has_color() {
        return out.path(run_shapes(run, at, k), FillRule::NonZero, paint.clone());
    }
    // At the size that they have in the end.
    let scale = if even { m.a } else { m.max_scale() };
    let origin = m.apply(at);
    let mut x = origin.x;
    let mut placed: Vec<Placed> = Vec::with_capacity(run.glyphs.len());
    let mut bounds = IRect::default();
    for g in &run.glyphs {
        if g.id != tb_text::NOTHING {
            let left = x + g.dx * k * scale + 0.125;
            let shift = ((left - left.floor()) * 4.0) as u8;
            let (px, py) = (left.floor() as i32, (origin.y + g.dy * k * scale).round() as i32);
            let image = cache.get(&run.face, g.id, size * scale, shift.min(3), ink);
            let b = match &*image {
                GlyphImage::Empty => IRect::default(),
                GlyphImage::Mask(m) => m.bounds,
                GlyphImage::Color(c) => {
                    IRect::new(c.x, c.y, c.x + c.image.width() as i32, c.y + c.image.height() as i32)
                }
            };
            if !b.is_empty() {
                let b = IRect::new(b.x0 + px, b.y0 + py, b.x1 + px, b.y1 + py);
                bounds = if bounds.is_empty() { b } else { bounds.union(&b) };
                placed.push((image, px, py));
            }
        }
        x += g.advance * k * scale;
    }
    if !placed.is_empty() {
        out.add_pixels(bounds, Draw::Glyphs(Arc::new(placed), paint.clone()));
    }
}

/// Shapes a line of text on its own and brings the runs into the order in which they are
/// seen.
pub fn shape_line(text: &str, style: &TextStyle, rtl: bool) -> Vec<Run> {
    let mut runs: Vec<Option<Run>> = shape_directed(text, style, rtl).into_iter().map(Some).collect();
    if runs.iter().flatten().all(|r| r.level == 0) {
        return runs.into_iter().flatten().collect();
    }
    let levels: Vec<u8> = runs.iter().flatten().map(|r| r.level).collect();
    tb_unicode::visual_order(&levels).into_iter().filter_map(|i| runs[i].take()).collect()
}

/// Draws runs of text one after the other, starting at a point on the baseline.
pub fn draw_text(c: &mut Canvas, cache: &mut Cache, runs: &[Run], at: Point, paint: &Paint) {
    let mut out = Builder::new(c.clip_bounds());
    out.set_transform(c.transform());
    let mut x = at.x;
    for r in runs {
        draw_glyphs(&mut out, &mut cache.glyphs, r, pt(x, at.y), 1.0, paint);
        x += r.width;
    }
    c.save();
    c.set_transform(Transform::IDENTITY);
    out.scene.draw(c);
    c.restore();
}

/// The outlines of runs of text.
pub fn text_shapes(runs: &[Run], at: Point) -> Path {
    let (mut path, mut x) = (Path::new(), at.x);
    for r in runs {
        path.extend(&run_shapes(r, pt(x, at.y), 1.0), &Transform::IDENTITY);
        x += r.width;
    }
    path
}

/// The outlines of the glyphs of a run, `k` times as large.
pub(crate) fn run_shapes(run: &Run, at: Point, k: f32) -> Path {
    let mut path = Path::new();
    let face = &run.face;
    let s = run.size * k / face.font.units;
    let mut x = at.x;
    for g in &run.glyphs {
        if g.id != tb_text::NOTHING {
            // Imitated italics lean to the right.
            let m = Transform::new(s, 0.0, -face.slant * s, s, x + g.dx * k, at.y + g.dy * k);
            path.extend(&face.shape_of(g.id), &m);
        }
        x += g.advance * k;
    }
    path
}

/// The stretch in which a shape reaches into the space between two heights.
fn crossing(path: &Path, top: f32, bottom: f32, slant: f32) -> Option<(f32, f32)> {
    let mut found: Option<(f32, f32)> = None;
    let mut add = |x: f32, y: f32| {
        let x = x - y * slant;
        found = Some(found.map_or((x, x), |f| (f.0.min(x), f.1.max(x))));
    };
    let mut line = |a: Point, b: Point| {
        let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
        if b.y < top || a.y > bottom {
            return;
        }
        let at = |y: f32| if b.y - a.y < 1e-3 { a.x } else { a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y) };
        let (y0, y1) = (a.y.max(top), b.y.min(bottom));
        add(at(y0), y0);
        add(at(y1), y1);
        if b.y - a.y < 1e-3 {
            add(b.x, b.y);
        }
    };
    let bounds = path.bounds();
    if bounds.y > bottom || bounds.bottom() < top {
        return None;
    }
    for (a, b) in path.flatten(2.0).iter().flat_map(|l| l.edges()) {
        line(a, b);
    }
    found
}
