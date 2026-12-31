//! Borders and outlines.

use crate::painter::{Painter, snap};
use crate::scene::{Draw, Shape, State};
use tb_css::properties::Style;
use tb_css::types::{Appearance, Auto, BorderStyle, OutlineStyle};
use tb_gfx::{Cap, Color, FillRule, Path, Point, RRect, Rect, Stroke, pt};
use tb_layout::BoxId;
use tb_layout::fragment::TableInfo;

/// One side of a border: 0 is the top, then clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Side {
    width: f32,
    style: BorderStyle,
    color: Color,
}

impl Side {
    fn is_visible(&self) -> bool {
        self.width > 0.0
            && !self.color.is_transparent()
            && !matches!(self.style, BorderStyle::None | BorderStyle::Hidden)
    }
}

/// How a button or a text field looks as long as a page does not change it: the outer
/// shape, and the colour of its border, which is thinner than the space that it takes.
pub(crate) fn native(style: &Style, outer: &RRect, k: f32) -> Option<(RRect, Color)> {
    let (b, e) = (&style.border, &style.edge);
    let is_own = |s| matches!(s, BorderStyle::Inset | BorderStyle::Outset);
    let all = [b.top_style, b.right_style, b.bottom_style, b.left_style];
    let applies = style.boxes.appearance != Appearance::None
        && outer.is_rect()
        && all.into_iter().all(is_own)
        && e.top_color == e.left_color;
    applies.then(|| (RRect::uniform(outer.rect, 2.0 * k), style.paint(&e.top_color)))
}

impl Painter<'_> {
    pub(crate) fn border(&mut self, style: &Style, outer: &RRect, widths: [f32; 4]) {
        let (b, e) = (&style.border, &style.edge);
        let side = |i: usize, style_: BorderStyle, c| Side { width: widths[i], style: style_, color: style.paint(c) };
        self.four_sides(
            outer,
            [
                side(0, b.top_style, &e.top_color),
                side(1, b.right_style, &e.right_color),
                side(2, b.bottom_style, &e.bottom_color),
                side(3, b.left_style, &e.left_color),
            ],
        );
    }

    fn four_sides(&mut self, outer: &RRect, sides: [Side; 4]) {
        let Some(first) = sides.iter().find(|s| s.is_visible()).copied() else { return };
        let widths = sides.map(|s| s.width);
        let same = sides.iter().all(|s| s.width == 0.0 || s.style == first.style && s.color == first.color);
        let inner = outer.inset(widths[0], widths[1], widths[2], widths[3]);
        if same {
            match first.style {
                BorderStyle::Solid => return self.ring(outer, &inner, first.color),
                BorderStyle::Double if widths.iter().all(|w| *w == 0.0 || *w >= 3.0) => {
                    let third = |w: f32, n: f32| (w * n / 3.0).round();
                    let [t, r, b, l] = widths;
                    let one = outer.inset(third(t, 1.0), third(r, 1.0), third(b, 1.0), third(l, 1.0));
                    let two = outer.inset(third(t, 2.0), third(r, 2.0), third(b, 2.0), third(l, 2.0));
                    self.ring(outer, &one, first.color);
                    return self.ring(&two, &inner, first.color);
                }
                BorderStyle::Double => return self.ring(outer, &inner, first.color),
                BorderStyle::Dashed | BorderStyle::Dotted
                    if !outer.is_rect() && widths.iter().all(|w| *w == widths[0]) =>
                {
                    let w = widths[0];
                    let middle = outer.inset(w / 2.0, w / 2.0, w / 2.0, w / 2.0).to_path();
                    return self.dashes(&middle, w, w, first.style, true, first.color);
                }
                _ => {}
            }
        }
        for i in 0..4 {
            if sides[i].is_visible() {
                self.one_side(outer, &inner, &sides, i);
            }
        }
    }

    pub fn ring(&mut self, outer: &RRect, inner: &RRect, color: Color) {
        self.out.add(&outer.rect, Draw::Ring(*outer, *inner, color.into()));
    }

    fn one_side(&mut self, outer: &RRect, inner: &RRect, sides: &[Side; 4], i: usize) {
        let s = sides[i];
        let r = outer.rect;
        let (before, after) = (&sides[(i + 3) % 4], &sides[(i + 1) % 4]);
        // The strip along this side.
        let strip = match i {
            0 => Rect::new(r.x, r.y, r.w, s.width),
            1 => Rect::new(r.right() - s.width, r.y, s.width, r.h),
            2 => Rect::new(r.x, r.bottom() - s.width, r.w, s.width),
            _ => Rect::new(r.x, r.y, s.width, r.h),
        };
        let is_plain = outer.is_rect();
        if is_plain && matches!(s.style, BorderStyle::Dotted | BorderStyle::Dashed) {
            let c = strip.center();
            let mut p = Path::new();
            let inset = if s.style == BorderStyle::Dotted && s.width > 3.0 { s.width / 2.0 } else { 0.0 };
            if i % 2 == 0 {
                p.move_to(pt(strip.x + inset, c.y));
                p.line_to(pt(strip.right() - inset, c.y));
            } else {
                p.move_to(pt(c.x, strip.y + inset));
                p.line_to(pt(c.x, strip.bottom() - inset));
            }
            return self.dashes(&p, s.width, s.width, s.style, false, s.color);
        }
        let joins = |o: &Side| o.width > 0.0 && (o.color != s.color || o.style != s.style || !s.color.is_opaque());
        let shaded = matches!(
            s.style,
            BorderStyle::Double | BorderStyle::Groove | BorderStyle::Ridge | BorderStyle::Inset | BorderStyle::Outset
        );
        let cut = joins(before) || joins(after) || shaded && (before.width > 0.0 || after.width > 0.0);
        if is_plain && !cut && s.style == BorderStyle::Solid {
            return self.out.rect(strip, s.color.into());
        }
        let area = quad(outer, inner, sides.map(|s| s.width), i);
        if is_plain && matches!(s.style, BorderStyle::Solid | BorderStyle::Inset | BorderStyle::Outset) {
            let color = shade(s.color, s.style, i);
            let mut p = Path::new();
            let (o, n) = (corners(&outer.rect), corners(&inner.rect));
            polygon(&mut p, &[o[i], o[(i + 1) % 4], n[(i + 1) % 4], n[i]]);
            return self.out.path(p, FillRule::NonZero, color.into());
        }
        let state = self.out.state();
        let clip = self.out.clip(state.clip, &state.transform, Shape::Path(area, FillRule::NonZero));
        self.out.set(State { clip, ..state });
        let widths = sides.map(|s| s.width);
        let within = |n: f32| {
            let [t, r, b, l] = widths.map(|w| (w * n).round());
            outer.inset(t, r, b, l)
        };
        match s.style {
            BorderStyle::Double if s.width >= 3.0 => {
                self.ring(outer, &within(1.0 / 3.0), s.color);
                self.ring(&within(2.0 / 3.0), inner, s.color);
            }
            BorderStyle::Groove | BorderStyle::Ridge => {
                let (a, b) = if s.style == BorderStyle::Groove {
                    (BorderStyle::Inset, BorderStyle::Outset)
                } else {
                    (BorderStyle::Outset, BorderStyle::Inset)
                };
                let middle = within(0.5);
                self.ring(outer, &middle, shade(s.color, a, i));
                self.ring(&middle, inner, shade(s.color, b, i));
            }
            BorderStyle::Dotted | BorderStyle::Dashed => {
                let [t, r, b, l] = widths.map(|w| w / 2.0);
                let path = outer.inset(t, r, b, l).to_path();
                self.dashes(&path, s.width, s.width, s.style, true, s.color);
            }
            _ => self.ring(outer, inner, shade(s.color, s.style, i)),
        }
        self.out.set(state);
    }

    /// A line of dashes or dots that fits its length. These are as long as if the line was
    /// `width` wide.
    pub(crate) fn dashes(
        &mut self,
        path: &Path,
        thickness: f32,
        width: f32,
        style: BorderStyle,
        closed: bool,
        color: Color,
    ) {
        let length = path.length();
        let mut stroke = Stroke::new(thickness);
        let dots = style == BorderStyle::Dotted && width > 3.0;
        let (dash, gap) = match style {
            BorderStyle::Dashed if width >= 3.0 => (width * 2.0, width),
            BorderStyle::Dashed => (width * 3.0, width * 2.0),
            _ => (width, width),
        };
        if dots {
            if length >= width * 2.0 {
                let gap = best_gap(length + if closed { 0.0 } else { width }, dash, gap, closed);
                stroke.cap = Cap::Round;
                stroke.dash = vec![0.0, dash + gap - 1e-3];
            } else {
                stroke.cap = Cap::Round;
                stroke.dash = vec![0.0, length + width];
            }
        } else if style == BorderStyle::Dotted {
            stroke.dash = vec![width, width];
        } else if length > dash * 2.0 {
            let whole = 2.0 * dash + gap;
            stroke.dash = if length <= whole {
                // Exactly two of them.
                vec![dash * length / whole, gap * length / whole]
            } else {
                vec![dash, best_gap(length, dash, gap, closed)]
            };
        }
        // Straight lines along the pixels have sharp ends.
        let area = path.bounds();
        if !closed && !dots && thickness == width && self.out.state().transform.is_translation() {
            let is_flat = area.w >= area.h;
            let (from, to) = if is_flat { (area.x, area.right()) } else { (area.y, area.bottom()) };
            let all = area.inflate(if is_flat { 0.0 } else { width / 2.0 }, if is_flat { width / 2.0 } else { 0.0 });
            let (dash, gap) = match &stroke.dash[..] {
                [d, g, ..] => (*d, g.max(0.1)),
                _ => (to - from, 1.0),
            };
            let mut parts = Path::new();
            let (mut at, sharp) = (from, |v: f32| (v - 0.5).ceil());
            while at < to {
                let (a, b) = (sharp(at), sharp((at + dash).min(to)));
                if b > a {
                    parts.rect(if is_flat {
                        Rect::new(a, all.y, b - a, all.h)
                    } else {
                        Rect::new(all.x, a, all.w, b - a)
                    });
                }
                at += dash + gap;
            }
            return self.out.path(parts, FillRule::NonZero, color.into());
        }
        self.out.stroke(path, &stroke, color.into());
    }

    // ---- outlines ------------------------------------------------------------------------

    pub(crate) fn outline(&mut self, style: &Style, border: &RRect) {
        let (e, k) = (&style.edge, self.scale());
        let offset = e.outline_offset.px().unwrap_or(0.0) * k;
        let mut width = (e.outline_width.px().unwrap_or(0.0) * k).round();
        let mut color = match &e.outline_color {
            Auto::Set(c) => style.paint(c),
            Auto::Auto => style.color(),
        };
        let line = match e.outline_style {
            OutlineStyle::None => return,
            OutlineStyle::Auto => {
                width = (2.0 * k).round().max(width);
                if e.outline_color.is_auto() {
                    color = Color::hex(if self.is_dark(style) { 0x99c8ff } else { 0x005fcc });
                }
                BorderStyle::Solid
            }
            s => BorderStyle::from_name(s.name()).unwrap_or(BorderStyle::Solid),
        };
        if width <= 0.0 {
            return;
        }
        let mut inner = border.outset(offset);
        if e.outline_style == OutlineStyle::Auto && border.is_rect() {
            inner = RRect::uniform(inner.rect, 2.0 * k);
        }
        let outer = inner.outset(width);
        self.four_sides(&outer, [Side { width, style: line, color }; 4]);
    }

    // ---- tables --------------------------------------------------------------------------

    /// Borders that cells next to each other have in common.
    pub(crate) fn shared_borders(&mut self, id: BoxId, t: &TableInfo) {
        let k = self.scale();
        let at = self.geo.of(id).at;
        for b in &t.borders {
            let s = &self.geo.layout.tree.get(b.id).style;
            let (r, e) = (&s.border, &s.edge);
            let (style, color) = match b.side {
                0 => (r.top_style, &e.top_color),
                1 => (r.right_style, &e.right_color),
                2 => (r.bottom_style, &e.bottom_color),
                _ => (r.left_style, &e.left_color),
            };
            // Those in the middle look the other way round.
            let style = match style {
                BorderStyle::Inset => BorderStyle::Ridge,
                BorderStyle::Outset => BorderStyle::Groove,
                s => s,
            };
            let width = b.width.f() * k;
            let color = s.paint(color);
            let (from, to) = (at.x + b.from.x.f() * k, at.y + b.from.y.f() * k);
            let (x1, y1) = (at.x + b.to.x.f() * k, at.y + b.to.y.f() * k);
            let half = width / 2.0;
            let is_flat = y1 - to < x1 - from;
            let line = if is_flat {
                snap(Rect::from_edges(from, to - half, x1, to - half + width))
            } else {
                snap(Rect::from_edges(from - half, to, from - half + width, y1))
            };
            let side = Side { width, style, color };
            if !side.is_visible() {
                continue;
            }
            let none = Side { width: 0.0, ..side };
            let sides = if is_flat { [side, none, none, none] } else { [none, none, none, side] };
            self.four_sides(&RRect::uniform(line, 0.0), sides);
        }
    }
}

fn corners(r: &Rect) -> [Point; 4] {
    [pt(r.x, r.y), pt(r.right(), r.y), pt(r.right(), r.bottom()), pt(r.x, r.bottom())]
}

fn polygon(p: &mut Path, points: &[Point]) {
    for (i, q) in points.iter().enumerate() {
        if i == 0 { p.move_to(*q) } else { p.line_to(*q) }
    }
    p.close();
}

/// The part of the box in which a side is painted: up to the lines from the outer corners
/// through the inner ones.
fn quad(outer: &RRect, inner: &RRect, widths: [f32; 4], i: usize) -> Path {
    let (o, r) = (corners(&outer.rect), outer.rect);
    let middle = r.center();
    let toward = |c: usize| {
        // The direction of the line at this corner.
        let (h, v) = (widths[if c == 0 || c == 3 { 3 } else { 1 }], widths[if c < 2 { 0 } else { 2 }]);
        let n = corners(&inner.rect)[c];
        let (dx, dy) = (n.x - o[c].x, n.y - o[c].y);
        if h <= 0.0 && v <= 0.0 {
            return middle;
        }
        // As far as the middle in the direction that is reached first.
        let (tx, ty) = (r.w / 2.0 / dx.abs().max(1e-6), r.h / 2.0 / dy.abs().max(1e-6));
        let t = tx.min(ty);
        pt(o[c].x + dx * t, o[c].y + dy * t)
    };
    let mut p = Path::new();
    let (a, b) = (i, (i + 1) % 4);
    polygon(&mut p, &[o[a], o[b], toward(b), toward(a)]);
    p
}

/// The space between dashes that comes closest to the one that is wanted.
fn best_gap(length: f32, dash: f32, gap: f32, closed: bool) -> f32 {
    let available = if closed { length } else { length + gap };
    let min = (available / (dash + gap)).floor();
    let max = min + 1.0;
    let gaps = |n: f32| if closed { n } else { n - 1.0 };
    let (a, b) = ((length - min * dash) / gaps(min), (length - max * dash) / gaps(max));
    if b <= 0.0 || (a - gap).abs() < (b - gap).abs() { a } else { b }
}

/// The colour of a side that looks raised or sunken.
fn shade(c: Color, style: BorderStyle, side: usize) -> Color {
    let is_first = side == 0 || side == 3;
    let darken = match style {
        BorderStyle::Inset => is_first,
        BorderStyle::Outset => !is_first,
        _ => return c,
    };
    let far = |v: f32| (c.r - v).powi(2) + (c.g - v).powi(2) + (c.b - v).powi(2);
    let change = |c: Color, k: f32| Color::new(c.r * k, c.g * k, c.b * k, c.a);
    let brightest = c.r.max(c.g).max(c.b);
    if darken {
        // Very dark colours stay as they are.
        if far(0.0) > 3.0 * (32.0f32 / 255.0).powi(2) {
            change(c, ((brightest - 0.33) / brightest.max(1e-3)).max(0.0))
        } else {
            c
        }
    } else if far(1.0) > 3.0 * (20.0f32 / 255.0).powi(2) {
        if brightest == 0.0 {
            return Color::new(0.33, 0.33, 0.33, c.a);
        }
        change(c, (brightest + 0.33).min(1.0) / brightest)
    } else {
        c
    }
}
