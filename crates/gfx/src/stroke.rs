//! Turns lines with a width into outlines that can be filled.

use crate::geom::*;
use crate::path::*;
use crate::raster::TOLERANCE;
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub width: f32,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f32,
    /// Alternating lengths of dashes and gaps; empty for a solid line.
    pub dash: Vec<f32>,
    pub dash_offset: f32,
}

impl Default for Stroke {
    fn default() -> Stroke {
        Stroke { width: 1.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: Vec::new(), dash_offset: 0.0 }
    }
}

impl Stroke {
    pub fn new(width: f32) -> Stroke {
        Stroke { width, ..Stroke::default() }
    }

    /// The outline of the stroked path, to be filled with the nonzero rule.
    /// `scale` is how much it will be magnified afterwards.
    ///
    /// The outline is the sum of a quadrilateral for every piece and a wedge for
    /// every join, all turning the same way round, so that it has no holes where
    /// it overlaps itself.
    pub fn outline(&self, path: &Path, scale: f32) -> Path {
        let mut out = Path::new();
        if !(self.width > 0.0 && self.width.is_finite()) {
            return out;
        }
        let tolerance = TOLERANCE / scale.clamp(1e-6, 1e6);
        let mut lines = path.flatten(tolerance);
        if let Some(pattern) = self.pattern() {
            lines = lines.iter().flat_map(|l| dash(l, &pattern, self.dash_offset)).collect();
        }
        let r = self.width / 2.0;
        // Angle between the vertices of round joins and caps.
        let step = 2.0 * (1.0 - (tolerance / r).min(0.5)).acos();
        for l in lines {
            Stroker { s: self, r, step, out: &mut out }.polyline(&l);
        }
        out
    }

    /// The dash pattern with an even number of entries, or `None` for a solid line.
    fn pattern(&self) -> Option<Vec<f32>> {
        let valid = self.dash.iter().all(|d| d.is_finite() && *d >= 0.0);
        if !valid || self.dash.iter().sum::<f32>() <= 0.0 || !self.dash_offset.is_finite() {
            return None;
        }
        let mut p = self.dash.clone();
        if p.len() % 2 == 1 {
            p.extend_from_within(..);
        }
        Some(p)
    }
}

/// Upper bound for the number of dashes of one line, against patterns that are
/// tiny compared with the path.
const MAX_DASHES: f32 = 100_000.0;

fn dash(l: &Polyline, pattern: &[f32], offset: f32) -> Vec<Polyline> {
    let total: f32 = pattern.iter().sum();
    let n = l.points.len();
    let count = if l.closed { n } else { n - 1 };
    let length: f32 = (0..count).map(|i| (l.points[(i + 1) % n] - l.points[i]).length()).sum();
    if length / total * pattern.len() as f32 > MAX_DASHES {
        return vec![l.clone()];
    }
    let mut left = offset.rem_euclid(total);
    let mut i = 0;
    // Dashes without a length are dots, also at the very start.
    while left >= pattern[i] && !(left == 0.0 && i.is_multiple_of(2)) {
        left -= pattern[i];
        i = (i + 1) % pattern.len();
        if left <= 0.0 && pattern[i] > 0.0 {
            break;
        }
    }
    left = pattern[i] - left;
    let start = |p: Point| Polyline { points: vec![p], smooth: vec![false], closed: false };
    let mut out: Vec<Polyline> = Vec::new();
    let mut cur = (i % 2 == 0).then(|| start(l.points[0]));
    let begins_on = cur.is_some();
    let mut dashes = 0;
    for k in 0..count {
        let (a, b) = (l.points[k], l.points[(k + 1) % n]);
        let len = (b - a).length();
        if len == 0.0 {
            continue;
        }
        let mut at = 0.0;
        while len - at > left {
            at += left;
            let p = a.lerp(b, at / len);
            match cur.take() {
                Some(mut c) => {
                    c.points.push(p);
                    c.smooth.push(false);
                    out.push(c);
                    dashes += 1;
                }
                None => cur = Some(start(p)),
            }
            i = (i + 1) % pattern.len();
            left = pattern[i];
            if pattern[i] == 0.0 && dashes > MAX_DASHES as usize {
                return out;
            }
        }
        left -= len - at;
        if let Some(c) = &mut cur {
            c.points.push(b);
            c.smooth.push(l.smooth[(k + 1) % n] && k + 1 < count);
        }
    }
    if let Some(mut c) = cur {
        match out.first_mut() {
            // The last dash of a closed line runs on into the first.
            Some(first) if l.closed && begins_on => {
                c.points.extend_from_slice(&first.points[1..]);
                c.smooth.extend_from_slice(&first.smooth[1..]);
                *first = c;
            }
            None if l.closed && begins_on => return vec![l.clone()],
            _ => out.push(c),
        }
    }
    out
}

struct Stroker<'a> {
    s: &'a Stroke,
    r: f32,
    step: f32,
    out: &'a mut Path,
}

impl Stroker<'_> {
    fn polyline(&mut self, l: &Polyline) {
        // Repeated points have no direction.
        let mut p: Vec<Point> = Vec::with_capacity(l.points.len());
        let mut smooth: Vec<bool> = Vec::with_capacity(l.points.len());
        for (q, s) in l.points.iter().zip(&l.smooth) {
            if p.last() == Some(q) {
                if let Some(last) = smooth.last_mut() {
                    *last &= *s;
                }
                continue;
            }
            p.push(*q);
            smooth.push(*s);
        }
        if l.closed && p.len() > 1 && p.first() == p.last() {
            p.pop();
            if let Some(s) = smooth.pop() {
                smooth[0] &= s;
            }
        }
        if !p.iter().all(|p| p.is_finite()) {
            return;
        }
        if p.len() < 2 {
            return if l.points.len() > 1 || l.closed {
                self.dot(p[0])
            };
        }
        let n = p.len();
        let closed = l.closed && n > 2;
        let count = if closed { n } else { n - 1 };
        let dirs: Vec<Point> = (0..count).map(|i| (p[(i + 1) % n] - p[i]).normalized()).collect();
        let lens: Vec<f32> = (0..count).map(|i| (p[(i + 1) % n] - p[i]).length()).collect();
        let back: Vec<Point> = dirs.iter().rev().map(|d| -*d).collect();
        if closed {
            // One contour on either side, in opposite directions.
            for side in [false, true] {
                let mut first = true;
                for k in 0..n {
                    let (at, d0, d1, l0, l1) = if side {
                        let i = n - 1 - k;
                        (i, back[(k + n - 1) % n], back[k], lens[(i + 1) % n], lens[i])
                    } else {
                        ((k + 1) % n, dirs[k], dirs[(k + 1) % n], lens[k], lens[(k + 1) % n])
                    };
                    let at = if side { (at + 1) % n } else { at };
                    self.join(p[at], (d0, l0), (d1, l1), smooth[at], !side, &mut first);
                }
                self.out.close();
            }
        } else {
            let mut first = true;
            self.cap(p[0], -dirs[0], &mut first);
            for i in 1..n - 1 {
                self.join(p[i], (dirs[i - 1], lens[i - 1]), (dirs[i], lens[i]), smooth[i], true, &mut first);
            }
            self.cap(p[n - 1], dirs[n - 2], &mut first);
            for i in (1..n - 1).rev() {
                self.join(p[i], (-dirs[i], lens[i]), (-dirs[i - 1], lens[i - 1]), smooth[i], false, &mut first);
            }
            self.out.close();
        }
    }

    fn dot(&mut self, p: Point) {
        let r = self.r;
        let square = Rect::new(p.x - r, p.y - r, 2.0 * r, 2.0 * r);
        match self.s.cap {
            Cap::Butt => {}
            Cap::Round => self.out.ellipse(square),
            Cap::Square => self.out.rect(square),
        }
    }

    fn emit(&mut self, p: Point, first: &mut bool) {
        if std::mem::take(first) {
            self.out.move_to(p);
        } else {
            self.out.line_to(p);
        }
    }

    /// The end of a line leaving in direction `d`, from its right to its left
    /// side as seen in that direction (screen coordinates: `perp` is the right).
    fn cap(&mut self, p: Point, d: Point, first: &mut bool) {
        let side = d.perp() * self.r;
        match self.s.cap {
            Cap::Butt => {
                self.emit(p - side, first);
                self.emit(p + side, first);
            }
            Cap::Square => {
                let e = p + d * self.r;
                self.emit(e - side, first);
                self.emit(e + side, first);
            }
            Cap::Round => self.arc(p, -side, PI, first),
        }
    }

    /// Points on a circle around `c`, starting at the offset `from`.
    fn arc(&mut self, c: Point, from: Point, sweep: f32, first: &mut bool) {
        let n = ((sweep.abs() / self.step).ceil() as usize).clamp(1, 1000);
        for i in 0..=n {
            let v = Transform::rotate(sweep * i as f32 / n as f32).apply_vector(from);
            self.emit(c + v, first);
        }
    }

    /// Follows the left side of the line (where `-perp` points) around a corner,
    /// given the directions and lengths of the pieces before and after it.
    /// `forward` tells the two sides of the line apart.
    fn join(
        &mut self,
        p: Point,
        before: (Point, f32),
        after: (Point, f32),
        smooth: bool,
        forward: bool,
        first: &mut bool,
    ) {
        let ((d0, l0), (d1, l1)) = (before, after);
        let (a, b) = (-d0.perp() * self.r, -d1.perp() * self.r);
        let (cross, dot) = (d0.cross(d1), d0.dot(d1));
        if cross.abs() < 1e-4 && dot > 0.0 {
            return self.emit(p + b, first);
        }
        // Where the two offset lines meet, relative to the corner.
        let k = (1.0 + dot).max(1e-6);
        let miter = (a + b) * (1.0 / k);
        if cross < 0.0 || (cross == 0.0 && !forward) {
            // Turning towards this side: the offset lines cross, unless the
            // pieces are too short for that.
            if k > 1e-6 && self.r * cross.abs() / k <= l0.min(l1) {
                self.emit(p + miter, first);
            } else {
                self.emit(p + a, first);
                self.emit(p, first);
                self.emit(p + b, first);
            }
            return;
        }
        let join = if smooth { Join::Round } else { self.s.join };
        match join {
            Join::Round => self.arc(p, a, cross.atan2(dot), first),
            Join::Miter if (2.0 / k).sqrt() <= self.s.miter_limit => {
                self.emit(p + miter, first);
            }
            _ => {
                self.emit(p + a, first);
                self.emit(p + b, first);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::*;

    fn area(path: &Path) -> f32 {
        let mut r = Rasterizer::new();
        r.begin();
        r.path(path, &Transform::translate(50.0, 50.0));
        let mut sum = 0.0;
        r.sweep(FillRule::NonZero, IRect::new(0, 0, 400, 400), |_, _, s| {
            sum += match s {
                Span::Run(n, c) => n as f32 * c as f32,
                Span::Mask(m) => m.iter().map(|&c| c as f32).sum(),
            } / 255.0;
        });
        sum
    }

    fn check(d: &str, s: &Stroke, want: f32) {
        let got = area(&s.outline(&Path::parse_svg(d), 1.0));
        assert!((got - want).abs() < 0.5 + want * 0.002, "{d}: {got} instead of {want}");
    }

    #[test]
    fn caps() {
        check("M0 0H100", &Stroke::new(10.0), 1000.0);
        check("M0 0L30 40", &Stroke::new(10.0), 500.0);
        check("M0 0H100", &Stroke { cap: Cap::Square, ..Stroke::new(10.0) }, 1100.0);
        check("M0 0H100", &Stroke { cap: Cap::Round, ..Stroke::new(10.0) }, 1000.0 + PI * 25.0);
        check("M9 9L9 9", &Stroke { cap: Cap::Round, ..Stroke::new(10.0) }, PI * 25.0);
        check("M9 9L9 9", &Stroke::new(10.0), 0.0);
    }

    #[test]
    fn joins() {
        for d in ["M0 0H100V100", "M0 100V0H100", "M100 100H0V0"] {
            check(d, &Stroke::new(10.0), 2000.0);
            check(d, &Stroke { join: Join::Bevel, ..Stroke::new(10.0) }, 2000.0 - 12.5);
            check(d, &Stroke { join: Join::Round, ..Stroke::new(10.0) }, 2000.0 - 25.0 + PI * 25.0 / 4.0);
        }
        check("M0 0H100V100H0Z", &Stroke::new(10.0), 110.0 * 110.0 - 90.0 * 90.0);
        check("M0 0V100H100V0Z", &Stroke::new(10.0), 110.0 * 110.0 - 90.0 * 90.0);
        // Turning back on itself.
        check("M0 0H100H20", &Stroke { join: Join::Round, ..Stroke::new(10.0) }, 1000.0 + PI * 12.5);
    }

    #[test]
    fn circles_have_no_seams() {
        let mut p = Path::new();
        p.ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        for w in [1.0, 7.0, 40.0] {
            let got = area(&Stroke::new(w).outline(&p, 1.0));
            assert!((got / (PI * 100.0 * w) - 1.0).abs() < 0.005, "{w}: {got}");
        }
        // Wider than the radius: the middle is filled, too.
        let got = area(&Stroke::new(120.0).outline(&p, 1.0));
        let want = PI * 110.0 * 110.0;
        assert!((got / want - 1.0).abs() < 0.2);
    }

    #[test]
    fn dashes() {
        let s = |dash: &[f32], offset| Stroke { dash: dash.to_vec(), dash_offset: offset, ..Stroke::new(10.0) };
        check("M0 0H100", &s(&[10.0], 0.0), 500.0);
        check("M0 0H100", &s(&[30.0, 10.0], 0.0), 800.0);
        check("M0 0H100", &s(&[30.0, 10.0], 5.0), 800.0);
        check("M0 0H100", &s(&[30.0, 10.0], -5.0), 750.0);
        check("M0 0H100", &s(&[0.0, 0.0], 0.0), 1000.0);
        // The dash around the start of a closed line has a proper corner.
        let p = Path::parse_svg("M0 0H50V50H0Z").flatten(0.1);
        assert_eq!(dash(&p[0], &[30.0, 20.0], 15.0).len(), 4);
        check("M0 0H50V50H0Z", &s(&[1000.0, 1.0], 0.0), 60.0 * 60.0 - 40.0 * 40.0);
    }
}
