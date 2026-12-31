//! Vector paths: building, transforming, measuring and flattening them.

use crate::geom::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Move,
    Line,
    Quad,
    Cubic,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub verbs: Vec<Verb>,
    pub points: Vec<Point>,
}

/// One step along a path, with the points it adds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
    Close,
}

/// Distance of the control points of a quarter circle.
const KAPPA: f32 = 0.552_284_8;

impl Path {
    pub fn new() -> Path {
        Path::default()
    }
    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }
    pub fn clear(&mut self) {
        self.verbs.clear();
        self.points.clear();
    }
    /// The end of the last segment.
    pub fn current(&self) -> Option<Point> {
        if self.verbs.last() == Some(&Verb::Close) {
            // Closing returns to where the subpath began.
            let mut i = self.points.len();
            for v in self.verbs.iter().rev() {
                match v {
                    Verb::Move => return self.points.get(i - 1).copied(),
                    Verb::Line => i -= 1,
                    Verb::Quad => i -= 2,
                    Verb::Cubic => i -= 3,
                    Verb::Close => {}
                }
            }
        }
        self.points.last().copied()
    }

    pub fn move_to(&mut self, p: Point) {
        if self.verbs.last() == Some(&Verb::Move) {
            // Consecutive moves leave only the last.
            if let Some(l) = self.points.last_mut() {
                *l = p;
            }
            return;
        }
        self.verbs.push(Verb::Move);
        self.points.push(p);
    }
    /// Starts a subpath if there is none, as canvas does.
    fn ensure(&mut self, p: Point) {
        match self.verbs.last() {
            None => self.move_to(p),
            Some(Verb::Close) => {
                let c = self.current().unwrap_or(p);
                self.move_to(c);
            }
            _ => {}
        }
    }
    pub fn line_to(&mut self, p: Point) {
        self.ensure(p);
        self.verbs.push(Verb::Line);
        self.points.push(p);
    }
    pub fn quad_to(&mut self, c: Point, p: Point) {
        self.ensure(c);
        self.verbs.push(Verb::Quad);
        self.points.extend([c, p]);
    }
    pub fn cubic_to(&mut self, c1: Point, c2: Point, p: Point) {
        self.ensure(c1);
        self.verbs.push(Verb::Cubic);
        self.points.extend([c1, c2, p]);
    }
    pub fn close(&mut self) {
        if !matches!(self.verbs.last(), None | Some(Verb::Close)) {
            self.verbs.push(Verb::Close);
        }
    }

    pub fn rect(&mut self, r: Rect) {
        self.move_to(pt(r.x, r.y));
        self.line_to(pt(r.right(), r.y));
        self.line_to(pt(r.right(), r.bottom()));
        self.line_to(pt(r.x, r.bottom()));
        self.close();
    }
    pub fn from_rect(r: Rect) -> Path {
        let mut p = Path::new();
        p.rect(r);
        p
    }

    pub fn rounded_rect(&mut self, r: &RRect) {
        if r.is_rect() {
            return self.rect(r.rect);
        }
        let [tl, tr, br, bl] = r.radii;
        let b = r.rect;
        let k = 1.0 - KAPPA;
        self.verbs.reserve(10);
        self.points.reserve(17);
        self.move_to(pt(b.x + tl.w, b.y));
        self.line_to(pt(b.right() - tr.w, b.y));
        self.cubic_to(pt(b.right() - tr.w * k, b.y), pt(b.right(), b.y + tr.h * k), pt(b.right(), b.y + tr.h));
        self.line_to(pt(b.right(), b.bottom() - br.h));
        self.cubic_to(
            pt(b.right(), b.bottom() - br.h * k),
            pt(b.right() - br.w * k, b.bottom()),
            pt(b.right() - br.w, b.bottom()),
        );
        self.line_to(pt(b.x + bl.w, b.bottom()));
        self.cubic_to(pt(b.x + bl.w * k, b.bottom()), pt(b.x, b.bottom() - bl.h * k), pt(b.x, b.bottom() - bl.h));
        self.line_to(pt(b.x, b.y + tl.h));
        self.cubic_to(pt(b.x, b.y + tl.h * k), pt(b.x + tl.w * k, b.y), pt(b.x + tl.w, b.y));
        self.close();
    }

    /// Part of an ellipse as cubic curves, connected to the path by a line.
    /// Angles are in radians, clockwise on screen.
    pub fn arc(&mut self, center: Point, rx: f32, ry: f32, rotation: f32, start: f32, sweep: f32) {
        let m = Transform::translate(center.x, center.y)
            .then_inner(&Transform::rotate(rotation))
            .then_inner(&Transform::scale(rx, ry));
        let at = |a: f32| pt(a.cos(), a.sin());
        let first = m.apply(at(start));
        self.line_or_move(first);
        let n = (sweep.abs() / std::f32::consts::FRAC_PI_2 - 1e-4).ceil().max(0.0) as usize;
        if n == 0 {
            return;
        }
        let step = sweep / n as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        for i in 0..n {
            let (a, b) = (start + step * i as f32, start + step * (i + 1) as f32);
            let (p, q) = (at(a), at(b));
            let c1 = p + p.perp() * k;
            let c2 = q - q.perp() * k;
            self.cubic_to(m.apply(c1), m.apply(c2), m.apply(q));
        }
    }
    fn line_or_move(&mut self, p: Point) {
        if self.verbs.is_empty() {
            self.move_to(p);
        } else if self.current() != Some(p) || self.verbs.last() == Some(&Verb::Close) {
            self.line_to(p);
        }
    }

    pub fn ellipse(&mut self, r: Rect) {
        let (c, k) = (r.center(), KAPPA);
        let (rx, ry) = (r.w / 2.0, r.h / 2.0);
        self.verbs.reserve(6);
        self.points.reserve(13);
        self.move_to(pt(c.x + rx, c.y));
        self.cubic_to(pt(c.x + rx, c.y + ry * k), pt(c.x + rx * k, c.y + ry), pt(c.x, c.y + ry));
        self.cubic_to(pt(c.x - rx * k, c.y + ry), pt(c.x - rx, c.y + ry * k), pt(c.x - rx, c.y));
        self.cubic_to(pt(c.x - rx, c.y - ry * k), pt(c.x - rx * k, c.y - ry), pt(c.x, c.y - ry));
        self.cubic_to(pt(c.x + rx * k, c.y - ry), pt(c.x + rx, c.y - ry * k), pt(c.x + rx, c.y));
        self.close();
    }

    /// The arc of an SVG path: from the current point to `end` along an ellipse.
    pub fn svg_arc(&mut self, rx: f32, ry: f32, rotation: f32, large: bool, clockwise: bool, end: Point) {
        let Some(from) = self.current() else { return };
        if from == end {
            return;
        }
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if rx == 0.0 || ry == 0.0 {
            return self.line_to(end);
        }
        let turn = Transform::rotate(-rotation);
        let half = turn.apply_vector((from - end) * 0.5);
        let grow = (half.x / rx).powi(2) + (half.y / ry).powi(2);
        if grow > 1.0 {
            rx *= grow.sqrt();
            ry *= grow.sqrt();
        }
        let (rx2, ry2) = (rx * rx, ry * ry);
        let den = rx2 * half.y * half.y + ry2 * half.x * half.x;
        let k = ((rx2 * ry2 - den) / den).max(0.0).sqrt() * if large == clockwise { -1.0 } else { 1.0 };
        let c = pt(k * rx * half.y / ry, -k * ry * half.x / rx);
        let center = Transform::rotate(rotation).apply_vector(c) + (from + end) * 0.5;
        let angle = |v: Point| (v.y / ry).atan2(v.x / rx);
        let (a, b) = (angle(half - c), angle(-half - c));
        let mut sweep = b - a;
        let full = std::f32::consts::TAU;
        if clockwise && sweep < 0.0 {
            sweep += full;
        } else if !clockwise && sweep > 0.0 {
            sweep -= full;
        }
        self.arc(center, rx, ry, rotation, a, sweep);
        // Ends exactly where asked in spite of rounding.
        if let Some(l) = self.points.last_mut() {
            *l = end;
        }
    }

    /// The canvas `arcTo`: a line and an arc touching both directions.
    pub fn arc_to(&mut self, p1: Point, p2: Point, radius: f32) {
        self.ensure(p1);
        let Some(p0) = self.current() else { return };
        let (u, v) = ((p0 - p1).normalized(), (p2 - p1).normalized());
        let cross = u.cross(v);
        if radius == 0.0 || cross.abs() < 1e-6 {
            return self.line_to(p1);
        }
        let half = (u.dot(v).clamp(-1.0, 1.0)).acos() / 2.0;
        let d = radius / half.tan();
        let (a, b) = (p1 + u * d, p1 + v * d);
        let center = p1 + (u + v).normalized() * (radius / half.sin());
        let (s, e) = ((a - center).y.atan2((a - center).x), (b - center).y.atan2((b - center).x));
        let mut sweep = e - s;
        if cross < 0.0 && sweep < 0.0 {
            sweep += std::f32::consts::TAU;
        } else if cross > 0.0 && sweep > 0.0 {
            sweep -= std::f32::consts::TAU;
        }
        self.arc(center, radius, radius, 0.0, s, sweep);
    }

    /// The same shape with every contour going the other way round.
    pub fn reversed(&self) -> Path {
        let mut out = Path::new();
        let mut contour: Vec<Segment> = Vec::new();
        let mut finish = |contour: &mut Vec<Segment>| {
            let end = |s: &Segment| match *s {
                Segment::Move(p) | Segment::Line(p) | Segment::Quad(_, p) | Segment::Cubic(_, _, p) => p,
                Segment::Close => Point::ZERO,
            };
            let closed = contour.pop_if(|s| *s == Segment::Close).is_some();
            if let Some(last) = contour.last() {
                out.move_to(end(last));
            }
            for i in (1..contour.len()).rev() {
                let to = end(&contour[i - 1]);
                match contour[i] {
                    Segment::Quad(a, _) => out.quad_to(a, to),
                    Segment::Cubic(a, b, _) => out.cubic_to(b, a, to),
                    _ => out.line_to(to),
                }
            }
            if closed {
                out.close();
            }
            contour.clear();
        };
        for s in self.segments() {
            if matches!(s, Segment::Move(_)) {
                finish(&mut contour);
            }
            contour.push(s);
        }
        finish(&mut contour);
        out
    }

    /// The area within, positive if the outline turns clockwise as seen with the y axis
    /// pointing down.
    pub fn signed_area(&self) -> f32 {
        let area = |l: &Polyline| {
            let p = &l.points;
            (0..p.len()).map(|i| p[i].cross(p[(i + 1) % p.len()])).sum::<f32>()
        };
        self.flatten(0.5).iter().map(area).sum::<f32>() * 0.5
    }

    pub fn extend(&mut self, other: &Path, m: &Transform) {
        self.verbs.extend(&other.verbs);
        self.points.extend(other.points.iter().map(|p| m.apply(*p)));
    }
    pub fn transform(&self, m: &Transform) -> Path {
        Path { verbs: self.verbs.clone(), points: self.points.iter().map(|p| m.apply(*p)).collect() }
    }

    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        let mut i = 0;
        let mut next = move || {
            i += 1;
            self.points[i - 1]
        };
        self.verbs.iter().map(move |v| match v {
            Verb::Move => Segment::Move(next()),
            Verb::Line => Segment::Line(next()),
            Verb::Quad => Segment::Quad(next(), next()),
            Verb::Cubic => Segment::Cubic(next(), next(), next()),
            Verb::Close => Segment::Close,
        })
    }

    /// Bounds of the control points, which is a little more than necessary.
    pub fn bounds(&self) -> Rect {
        bounds_of(self.points.iter().copied())
    }
    /// Bounds of the curve itself.
    pub fn tight_bounds(&self) -> Rect {
        if !self.verbs.iter().any(|v| matches!(v, Verb::Quad | Verb::Cubic)) {
            return self.bounds();
        }
        bounds_of(self.flatten(0.02).into_iter().flat_map(|p| p.points))
    }

    /// The path as polylines that deviate no more than `tolerance` from it.
    pub fn flatten(&self, tolerance: f32) -> Vec<Polyline> {
        let mut out: Vec<Polyline> = Vec::new();
        let mut start = Point::ZERO;
        let mut last = Point::ZERO;
        let mut open = false;
        for s in self.segments() {
            if let Segment::Move(p) = s {
                (start, last, open) = (p, p, true);
                out.push(Polyline { points: vec![p], smooth: vec![false], closed: false });
                continue;
            }
            if !open {
                out.push(Polyline { points: vec![start], smooth: vec![false], closed: false });
                (last, open) = (start, true);
            }
            let Some(line) = out.last_mut() else { continue };
            match s {
                Segment::Line(p) => {
                    line.push(p, false);
                    last = p;
                }
                Segment::Quad(c, p) => {
                    flatten_quad(last, c, p, tolerance, |q, end| line.push(q, !end));
                    last = p;
                }
                Segment::Cubic(a, b, p) => {
                    flatten_cubic(last, a, b, p, tolerance, |q, end| line.push(q, !end));
                    last = p;
                }
                _ => {
                    line.closed = true;
                    (last, open) = (start, false);
                }
            }
        }
        out
    }

    /// Whether a point is inside the filled path.
    pub fn contains(&self, p: Point, rule: FillRule) -> bool {
        let mut winding = 0;
        for line in self.flatten(0.05) {
            let n = line.points.len();
            for i in 0..n {
                let (a, b) = (line.points[i], line.points[(i + 1) % n]);
                if (a.y <= p.y) != (b.y <= p.y) {
                    let x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
                    if x > p.x {
                        winding += if b.y > a.y { 1 } else { -1 };
                    }
                }
            }
        }
        if rule == FillRule::NonZero { winding != 0 } else { winding & 1 != 0 }
    }

    pub fn length(&self) -> f32 {
        self.flatten(0.02).iter().flat_map(|l| l.edges()).map(|(a, b)| (b - a).length()).sum()
    }
    /// The point after walking `distance` along the path, and the direction there.
    pub fn point_at(&self, distance: f32) -> Option<(Point, Point)> {
        let mut left = distance.max(0.0);
        let mut end = None;
        for (a, b) in self.flatten(0.02).iter().flat_map(|l| l.edges()) {
            let l = (b - a).length();
            if l == 0.0 {
                continue;
            }
            let dir = (b - a) * (1.0 / l);
            if left <= l {
                return Some((a + dir * left, dir));
            }
            left -= l;
            end = Some((b, dir));
        }
        end.or_else(|| self.points.first().map(|p| (*p, pt(1.0, 0.0))))
    }

    /// Parses the `d` attribute of an SVG path. Everything before the first
    /// mistake is kept, as the specification asks.
    pub fn parse_svg(d: &str) -> Path {
        let mut path = Path::new();
        let mut s = Scanner { b: d.as_bytes(), i: 0 };
        let _ = path.parse_commands(&mut s);
        path
    }

    fn parse_commands(&mut self, s: &mut Scanner) -> Option<()> {
        let mut cmd = b' ';
        // Control point of the previous curve, for the smooth commands.
        let mut control: Option<(bool, Point)> = None;
        loop {
            s.separators();
            let c = s.peek()?;
            if c.is_ascii_alphabetic() {
                cmd = c;
                s.i += 1;
            } else if cmd == b'M' {
                cmd = b'L';
            } else if cmd == b'm' {
                cmd = b'l';
            } else if matches!(cmd, b' ' | b'z' | b'Z') {
                return None;
            }
            if self.is_empty() && !matches!(cmd, b'M' | b'm') {
                return None;
            }
            let cur = self.current().unwrap_or(Point::ZERO);
            let base = if cmd.is_ascii_lowercase() { cur } else { Point::ZERO };
            let point = |s: &mut Scanner| Some(pt(s.number()?, s.number()?) + base);
            let mirrored = |cubic: bool| match control {
                Some((c, p)) if c == cubic => cur + (cur - p),
                _ => cur,
            };
            let mut next = None;
            match cmd.to_ascii_uppercase() {
                b'M' => {
                    let p = point(s)?;
                    self.move_to(p);
                }
                b'L' => {
                    let p = point(s)?;
                    self.line_to(p);
                }
                b'H' => {
                    let x = s.number()? + base.x;
                    self.line_to(pt(x, cur.y));
                }
                b'V' => {
                    let y = s.number()? + base.y;
                    self.line_to(pt(cur.x, y));
                }
                b'C' => {
                    let (a, b, p) = (point(s)?, point(s)?, point(s)?);
                    self.cubic_to(a, b, p);
                    next = Some((true, b));
                }
                b'S' => {
                    let (b, p) = (point(s)?, point(s)?);
                    self.cubic_to(mirrored(true), b, p);
                    next = Some((true, b));
                }
                b'Q' => {
                    let (c, p) = (point(s)?, point(s)?);
                    self.quad_to(c, p);
                    next = Some((false, c));
                }
                b'T' => {
                    let (c, p) = (mirrored(false), point(s)?);
                    self.quad_to(c, p);
                    next = Some((false, c));
                }
                b'A' => {
                    let (rx, ry, turn) = (s.number()?, s.number()?, s.number()?);
                    let (large, sweep) = (s.flag()?, s.flag()?);
                    let p = point(s)?;
                    self.ensure(p);
                    self.svg_arc(rx, ry, turn.to_radians(), large, sweep, p);
                }
                b'Z' => self.close(),
                _ => return None,
            }
            control = next;
        }
    }
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn separators(&mut self) {
        while matches!(self.peek(), Some(b' ' | b',' | b'\t' | b'\n' | b'\r' | 12)) {
            self.i += 1;
        }
    }
    fn digits(&mut self) -> bool {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.i > start
    }
    fn number(&mut self) -> Option<f32> {
        self.separators();
        let start = self.i;
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.i += 1;
        }
        let whole = self.digits();
        let mut part = false;
        if self.peek() == Some(b'.') {
            self.i += 1;
            part = self.digits();
        }
        if !whole && !part {
            self.i = start;
            return None;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.digits() {
                self.i = save;
            }
        }
        std::str::from_utf8(&self.b[start..self.i]).ok()?.parse().ok()
    }
    fn flag(&mut self) -> Option<bool> {
        self.separators();
        let c = self.peek()?;
        self.i += 1;
        matches!(c, b'0' | b'1').then_some(c == b'1')
    }
}

fn bounds_of(points: impl Iterator<Item = Point>) -> Rect {
    let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let least = |a: f32, b: f32| if b < a { b } else { a };
    let most = |a: f32, b: f32| if b > a { b } else { a };
    for p in points {
        b = [least(b[0], p.x), least(b[1], p.y), most(b[2], p.x), most(b[3], p.y)];
    }
    if b[0] > b[2] { Rect::default() } else { Rect::from_edges(b[0], b[1], b[2], b[3]) }
}

/// A flattened subpath. `smooth` marks points in the middle of a curve, where
/// strokes have no visible join.
#[derive(Clone, Debug)]
pub struct Polyline {
    pub points: Vec<Point>,
    pub smooth: Vec<bool>,
    pub closed: bool,
}

impl Polyline {
    fn push(&mut self, p: Point, smooth: bool) {
        self.points.push(p);
        self.smooth.push(smooth);
    }
    pub fn edges(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        let n = self.points.len();
        let count = if self.closed { n } else { n.saturating_sub(1) };
        (0..count).map(move |i| (self.points[i], self.points[(i + 1) % n]))
    }
}

/// Number of pieces a curve needs; `d` is a bound for a quarter of its second
/// derivative.
fn pieces(d: f32, tolerance: f32) -> usize {
    ((d / tolerance).sqrt() as i32 as usize + 1).min(500)
}

/// Calls `f` with the end of every piece and whether it is the end of the curve.
pub(crate) fn flatten_quad(p0: Point, c: Point, p1: Point, tolerance: f32, mut f: impl FnMut(Point, bool)) {
    let n = pieces((p0 - c * 2.0 + p1).length() / 4.0, tolerance);
    for i in 1..n {
        let t = i as f32 / n as f32;
        let s = 1.0 - t;
        f(p0 * (s * s) + c * (2.0 * s * t) + p1 * (t * t), false);
    }
    f(p1, true);
}

pub(crate) fn flatten_cubic(p0: Point, a: Point, b: Point, p1: Point, tolerance: f32, mut f: impl FnMut(Point, bool)) {
    let d = (p0 - a * 2.0 + b).length().max((a - b * 2.0 + p1).length());
    let n = pieces(d * 0.75, tolerance);
    for i in 1..n {
        let t = i as f32 / n as f32;
        let s = 1.0 - t;
        f(p0 * (s * s * s) + a * (3.0 * s * s * t) + b * (3.0 * s * t * t) + p1 * (t * t * t), false);
    }
    f(p1, true);
}

/// A rectangle with elliptic corners: top left, top right, bottom right, bottom
/// left.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RRect {
    pub rect: Rect,
    pub radii: [Size; 4],
}

impl RRect {
    /// Shrinks radii that do not fit, all in the same proportion.
    pub fn new(rect: Rect, radii: [Size; 4]) -> RRect {
        let [tl, tr, br, bl] = radii;
        let fit = |space: f32, sum: f32| if sum > space && sum > 0.0 { space / sum } else { 1.0 };
        let k = fit(rect.w, tl.w + tr.w)
            .min(fit(rect.w, bl.w + br.w))
            .min(fit(rect.h, tl.h + bl.h))
            .min(fit(rect.h, tr.h + br.h));
        let clean = |s: Size| if s.w <= 0.0 || s.h <= 0.0 { Size::default() } else { Size::new(s.w * k, s.h * k) };
        RRect { rect, radii: radii.map(clean) }
    }
    pub fn uniform(rect: Rect, r: f32) -> RRect {
        RRect::new(rect, [Size::new(r, r); 4])
    }
    pub fn is_rect(&self) -> bool {
        self.radii.iter().all(|r| r.w == 0.0)
    }
    /// Moves the edges inwards; the corners keep their centres.
    pub fn inset(&self, top: f32, right: f32, bottom: f32, left: f32) -> RRect {
        let [tl, tr, br, bl] = self.radii;
        let f = |s: Size, x: f32, y: f32| Size::new((s.w - x).max(0.0), (s.h - y).max(0.0));
        RRect::new(
            self.rect.inset(top, right, bottom, left),
            [f(tl, left, top), f(tr, right, top), f(br, right, bottom), f(bl, left, bottom)],
        )
    }
    /// Moves the edges outwards by `d`. Square corners stay square, and small
    /// radii grow less, as CSS prescribes for shadows.
    pub fn outset(&self, d: f32) -> RRect {
        let grow = |r: f32| {
            if r <= 0.0 {
                0.0
            } else if d <= 0.0 || r >= d {
                (r + d).max(0.0)
            } else {
                r + d * (1.0 + (r / d - 1.0).powi(3))
            }
        };
        RRect::new(self.rect.inflate(d, d), self.radii.map(|s| Size::new(grow(s.w), grow(s.h))))
    }
    pub fn translate(&self, dx: f32, dy: f32) -> RRect {
        RRect { rect: self.rect.translate(dx, dy), radii: self.radii }
    }
    pub fn to_path(&self) -> Path {
        let mut p = Path::new();
        p.rounded_rect(self);
        p
    }
    pub fn contains(&self, p: Point) -> bool {
        if !self.rect.contains(p) {
            return false;
        }
        let r = &self.rect;
        let corners = [
            (r.x, r.y, 1.0, 1.0),
            (r.right(), r.y, -1.0, 1.0),
            (r.right(), r.bottom(), -1.0, -1.0),
            (r.x, r.bottom(), 1.0, -1.0),
        ];
        corners.iter().zip(&self.radii).all(|(&(x, y, sx, sy), s)| {
            let (dx, dy) = ((p.x - x) * sx, (p.y - y) * sy);
            dx >= s.w || dy >= s.h || ((s.w - dx) / s.w).powi(2) + ((s.h - dy) / s.h).powi(2) <= 1.0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_paths() {
        let p = Path::parse_svg("M10-20l5 5.5.5.5h10V0zm1,1c0 0 1 1 2 2S5 5 6 6q1 1 2 0t2 0a5 5 0 0110 0 junk");
        assert_eq!(p.points[..4], [pt(10.0, -20.0), pt(15.0, -14.5), pt(15.5, -14.0), pt(25.5, -14.0)][..]);
        assert!(p.verbs.contains(&Verb::Cubic) && p.verbs.contains(&Verb::Quad));
        assert!(Path::parse_svg("L1 1").is_empty());
        let half = Path::parse_svg("M0 0A5 5 0 0 1 10 0");
        let b = half.tight_bounds();
        assert!((b.y + 5.0).abs() < 0.03 && b.bottom().abs() < 1e-3, "{b:?}");
        assert!((half.length() - 15.708).abs() < 0.02);
    }

    #[test]
    fn hit_testing() {
        let mut p = Path::new();
        p.rect(Rect::new(0.0, 0.0, 10.0, 10.0));
        p.rect(Rect::new(3.0, 3.0, 4.0, 4.0));
        assert!(p.contains(pt(5.0, 5.0), FillRule::NonZero));
        assert!(!p.contains(pt(5.0, 5.0), FillRule::EvenOdd));
        assert!(!p.contains(pt(11.0, 5.0), FillRule::NonZero));
        let r = RRect::uniform(Rect::new(0.0, 0.0, 10.0, 10.0), 5.0);
        assert!(r.contains(pt(5.0, 5.0)) && !r.contains(pt(0.5, 0.5)));
    }

    #[test]
    fn oversized_radii_shrink() {
        let r = RRect::uniform(Rect::new(0.0, 0.0, 100.0, 20.0), 999.0);
        assert!(r.radii.iter().all(|s| (s.w - 10.0).abs() < 1e-3 && (s.h - 10.0).abs() < 1e-3));
    }

    #[test]
    fn arc_to_rounds_a_corner() {
        let mut p = Path::new();
        p.move_to(pt(0.0, 0.0));
        p.arc_to(pt(10.0, 0.0), pt(10.0, 10.0), 5.0);
        let end = p.current().unwrap();
        assert!((end - pt(10.0, 5.0)).length() < 1e-3, "{end:?}");
        assert!((p.length() - (5.0 + 7.854)).abs() < 0.02);
    }
}
