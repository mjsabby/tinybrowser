//! The scan converter: turns outlines into pixel coverage.
//!
//! Every edge adds its signed area to the pixels it passes through, in such a way
//! that a running sum along a row gives the coverage of each pixel exactly. A bit
//! set remembers the touched pixels, so that the inside of large shapes costs
//! nothing until it is painted.

use crate::geom::*;
use crate::path::*;

/// How far curves may deviate from the lines that replace them, in pixels.
pub const TOLERANCE: f32 = 0.03;

/// Number of accumulators worked on at a time; larger areas take several passes.
const PASS: usize = 256 * 1024;

/// Constant runs at least this long are reported as such.
const LONG_RUN: usize = 12;

#[derive(Clone, Copy, Debug)]
struct Edge {
    top: Point,
    bottom: Point,
    /// 1 for edges that go down, -1 for those that go up.
    dir: f32,
}

/// Coverage of consecutive pixels of a row.
#[derive(Clone, Copy, Debug)]
pub enum Span<'a> {
    /// So many pixels, all covered alike.
    Run(usize, u8),
    Mask(&'a [u8]),
}

impl Span<'_> {
    pub fn len(&self) -> usize {
        match self {
            Span::Run(n, _) => *n,
            Span::Mask(m) => m.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Collects edges and converts them; keeps its buffers for the next shape.
#[derive(Default)]
pub struct Rasterizer {
    edges: Vec<Edge>,
    area: Vec<f32>,
    touched: Vec<u64>,
    row: Vec<u8>,
    min: Point,
    max: Point,
}

impl Rasterizer {
    pub fn new() -> Rasterizer {
        Rasterizer::default()
    }

    /// Forgets the edges of the previous shape.
    pub fn begin(&mut self) {
        self.edges.clear();
        self.min = pt(f32::INFINITY, f32::INFINITY);
        self.max = pt(f32::NEG_INFINITY, f32::NEG_INFINITY);
    }

    pub fn line(&mut self, a: Point, b: Point) {
        // Horizontal edges have no area to their side.
        if !(a.y != b.y && a.is_finite() && b.is_finite()) {
            return;
        }
        let (top, bottom, dir) = if a.y < b.y { (a, b, 1.0) } else { (b, a, -1.0) };
        let (left, right) = if a.x < b.x { (a.x, b.x) } else { (b.x, a.x) };
        let least = |a: f32, b: f32| if b < a { b } else { a };
        self.min = pt(least(self.min.x, left), least(self.min.y, top.y));
        self.max = pt(-least(-self.max.x, -right), -least(-self.max.y, -bottom.y));
        self.edges.push(Edge { top, bottom, dir });
    }

    /// Adds a path; open subpaths are closed by a straight line.
    pub fn path(&mut self, path: &Path, m: &Transform) {
        let (mut start, mut last) = (Point::ZERO, Point::ZERO);
        for s in path.segments() {
            match s {
                Segment::Move(p) => {
                    self.line(last, start);
                    last = m.apply(p);
                    start = last;
                }
                Segment::Line(p) => {
                    let p = m.apply(p);
                    self.line(last, p);
                    last = p;
                }
                Segment::Quad(c, p) => {
                    let (c, p) = (m.apply(c), m.apply(p));
                    flatten_quad(last, c, p, TOLERANCE, |q, _| {
                        self.line(last, q);
                        last = q;
                    });
                }
                Segment::Cubic(a, b, p) => {
                    let (a, b, p) = (m.apply(a), m.apply(b), m.apply(p));
                    flatten_cubic(last, a, b, p, TOLERANCE, |q, _| {
                        self.line(last, q);
                        last = q;
                    });
                }
                Segment::Close => {
                    self.line(last, start);
                    last = start;
                }
            }
        }
        self.line(last, start);
    }

    /// Bounds of the edges added so far.
    pub fn bounds(&self) -> IRect {
        if self.edges.is_empty() {
            return IRect::default();
        }
        Rect::from_edges(self.min.x, self.min.y, self.max.x, self.max.y).round_out()
    }

    /// Reports the covered pixels within `clip`, row by row from the left, as the
    /// row, the first pixel and the coverage.
    pub fn sweep(&mut self, rule: FillRule, clip: IRect, mut sink: impl FnMut(i32, i32, Span)) {
        let b = self.bounds().intersect(&clip);
        if b.is_empty() {
            return;
        }
        let w = b.width() as usize;
        // One spare column takes what the last pixel hands on to its neighbour.
        let stride = w + 2;
        let words = stride.div_ceil(64);
        let rows = (PASS / stride).clamp(1, b.height() as usize);
        if self.area.len() < stride * rows {
            self.area.resize(stride * rows, 0.0);
        }
        if self.touched.len() < words * rows {
            self.touched.resize(words * rows, 0);
        }
        if self.row.len() < stride {
            self.row.resize(stride, 0);
        }
        let mut y0 = b.y0;
        while y0 < b.y1 {
            let n = rows.min((b.y1 - y0) as usize);
            let mut pass = Pass {
                area: &mut self.area[..stride * n],
                touched: &mut self.touched[..words * n],
                stride,
                words,
                y0,
                left: b.x0 as f32,
                width: w as f32,
                top: y0 as f32,
                bottom: (y0 + n as i32) as f32,
            };
            for e in &self.edges {
                pass.edge(e);
            }
            for r in 0..n {
                let area = &mut self.area[r * stride..][..stride];
                let touched = &mut self.touched[r * words..][..words];
                let y = y0 + r as i32;
                sweep_row(area, touched, &mut self.row, w, rule, |x, s| sink(y, b.x0 + x as i32, s));
            }
            y0 += n as i32;
        }
    }
}

#[inline]
fn coverage(sum: f32, rule: FillRule) -> u8 {
    let c = match rule {
        FillRule::NonZero => sum.abs().min(1.0),
        FillRule::EvenOdd => {
            let t = sum.abs() % 2.0;
            if t > 1.0 { 2.0 - t } else { t }
        }
    };
    (c * 255.0 + 0.5) as u8
}

fn sweep_row(
    area: &mut [f32],
    touched: &mut [u64],
    row: &mut [u8],
    w: usize,
    rule: FillRule,
    mut sink: impl FnMut(usize, Span),
) {
    // `row[start..next]` holds coverage not yet reported.
    let (mut start, mut next, mut sum) = (0, 0, 0.0f32);
    let mut gap = |start: &mut usize, next: &mut usize, x: usize, sum: f32, row: &mut [u8]| {
        let c = coverage(sum, rule);
        let long = x - *next >= LONG_RUN;
        if long || (c == 0 && *start == *next) {
            if *next > *start {
                sink(*start, Span::Mask(&row[*start..*next]));
            }
            if c > 0 {
                sink(*next, Span::Run(x - *next, c));
            }
            *start = x;
        } else {
            row[*next..x].fill(c);
        }
        *next = x;
    };
    for (i, word) in touched.iter_mut().enumerate() {
        let mut bits = std::mem::take(word);
        while bits != 0 {
            let x = i * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let a = std::mem::take(&mut area[x]);
            if x >= w {
                continue;
            }
            if x > next {
                gap(&mut start, &mut next, x, sum, row);
            }
            sum += a;
            row[x] = coverage(sum, rule);
            next = x + 1;
        }
    }
    if next < w {
        gap(&mut start, &mut next, w, sum, row);
    }
    if next > start {
        sink(start, Span::Mask(&row[start..next]));
    }
}

/// Accumulators for some rows of the output.
///
/// Positions are always worked out from the ends of an edge, in the coordinates
/// of the whole picture. That way a pixel gets the same coverage no matter which
/// part of the picture is being drawn.
struct Pass<'a> {
    area: &'a mut [f32],
    touched: &'a mut [u64],
    stride: usize,
    words: usize,
    y0: i32,
    left: f32,
    width: f32,
    top: f32,
    bottom: f32,
}

impl Pass<'_> {
    fn edge(&mut self, e: &Edge) {
        let (a, b) = (e.top, e.bottom);
        let right = self.left + self.width;
        if b.y <= self.top || a.y >= self.bottom || (a.x >= right && b.x >= right) {
            return;
        }
        let slope = (b.x - a.x) / (b.y - a.y);
        let first = floor(a.y.max(self.top));
        let last = ceil(b.y.min(self.bottom));
        if slope == 0.0 || (a.x <= self.left && b.x <= self.left) {
            let x = (a.x - self.left).max(0.0);
            let i = x as i32 as usize;
            let f = x - i as f32;
            for y in first..last {
                let d = (b.y.min((y + 1) as f32) - a.y.max(y as f32)) * e.dir;
                self.pixel((y - self.y0) as usize, i, d, f);
            }
            return;
        }
        let (min, max) = (a.x.min(b.x), a.x.max(b.x));
        let mut y0 = a.y.max(first as f32);
        let mut x = a.x + (y0 - a.y) * slope - self.left;
        for y in first..last {
            let y1 = b.y.min((y + 1) as f32);
            // Rounding must not carry the line beyond its end.
            let next = (a.x + (y1 - a.y) * slope).clamp(min, max) - self.left;
            let (l, r) = if x < next { (x, next) } else { (next, x) };
            let (row, d) = ((y - self.y0) as usize, (y1 - y0) * e.dir);
            if l < 0.0 || r > self.width {
                self.clipped(row, l, r, d);
            } else {
                self.piece(row, l, r, d);
            }
            (x, y0) = (next, y1);
        }
    }

    /// Adds area to the right of position `f` within pixel `i`.
    #[inline(always)]
    fn pixel(&mut self, row: usize, i: usize, d: f32, f: f32) {
        let a = &mut self.area[row * self.stride + i..][..2];
        a[0] += d * (1.0 - f);
        a[1] += d * f;
        let at = row * self.words + i / 64;
        self.touched[at] |= 3 << (i % 64);
        if i % 64 == 63 {
            self.touched[at + 1] |= 1;
        }
    }

    /// A piece that leaves the area. What lies to the left still changes the
    /// winding of the row; what lies to the right has no effect.
    fn clipped(&mut self, row: usize, mut l: f32, mut r: f32, mut d: f32) {
        if l < 0.0 {
            if r <= 0.0 {
                return self.pixel(row, 0, d, 0.0);
            }
            let outside = d * (-l / (r - l));
            self.pixel(row, 0, outside, 0.0);
            d -= outside;
            l = 0.0;
        }
        if r > self.width {
            if l >= self.width {
                return;
            }
            d -= d * ((r - self.width) / (r - l));
            r = self.width;
        }
        self.piece(row, l, r, d);
    }

    /// The part of an edge within one row, from `l` to `r` in the horizontal and
    /// with the signed height `d`.
    #[inline(always)]
    fn piece(&mut self, row: usize, l: f32, r: f32, d: f32) {
        let i = l as i32 as usize;
        let (lf, rf) = (l - i as f32, r - i as f32);
        if rf <= 1.0 {
            self.pixel(row, i, d, 0.5 * (lf + rf));
        } else {
            self.flat(row, i, lf, rf, d);
        }
    }

    /// A piece that crosses several pixels, starting in pixel `i`.
    fn flat(&mut self, row: usize, i: usize, lf: f32, rf: f32, d: f32) {
        let n = ceil(rf) as usize;
        let a = &mut self.area[row * self.stride + i..][..n + 1];
        let s = 1.0 / (rf - lf);
        let end = rf - (n - 1) as f32;
        let first = 0.5 * s * (1.0 - lf) * (1.0 - lf);
        let last = 0.5 * s * end * end;
        a[0] += d * first;
        if n == 2 {
            a[1] += d * (1.0 - first - last);
        } else {
            let second = s * (1.5 - lf);
            a[1] += d * (second - first);
            for v in &mut a[2..n - 1] {
                *v += d * s;
            }
            let before = second + (n - 3) as f32 * s;
            a[n - 1] += d * (1.0 - before - last);
        }
        a[n] += d * last;
        self.touch(row, i, i + n);
    }

    #[inline]
    fn touch(&mut self, row: usize, x0: usize, x1: usize) {
        let t = &mut self.touched[row * self.words..][..self.words];
        let (i, j) = (x0 / 64, x1 / 64);
        let first = !0u64 << (x0 % 64);
        let last = !0u64 >> (63 - x1 % 64);
        if i == j {
            t[i] |= first & last;
        } else {
            t[i] |= first;
            t[i + 1..j].fill(!0);
            t[j] |= last;
        }
    }
}

/// Without a call to a library function, which the standard methods are on older
/// processors.
#[inline(always)]
pub(crate) fn floor(v: f32) -> i32 {
    let i = v as i32;
    i - ((i as f32) > v) as i32
}
#[inline(always)]
pub(crate) fn ceil(v: f32) -> i32 {
    let i = v as i32;
    i + ((i as f32) < v) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(path: &Path, rule: FillRule, w: i32, h: i32) -> Vec<Vec<u8>> {
        let mut out = vec![vec![0; w as usize]; h as usize];
        let mut r = Rasterizer::new();
        r.begin();
        r.path(path, &Transform::IDENTITY);
        r.sweep(rule, IRect::new(0, 0, w, h), |y, x, s| {
            let row = &mut out[y as usize][x as usize..];
            match s {
                Span::Run(n, c) => row[..n].fill(c),
                Span::Mask(m) => row[..m.len()].copy_from_slice(m),
            }
        });
        out
    }

    fn total(m: &[Vec<u8>]) -> f32 {
        m.iter().flatten().map(|&v| v as f32 / 255.0).sum()
    }

    #[test]
    fn fractional_rectangle() {
        let m = render(&Path::from_rect(Rect::new(1.5, 1.0, 3.0, 1.5)), FillRule::NonZero, 6, 4);
        assert_eq!(m[1], [0, 128, 255, 255, 128, 0]);
        assert_eq!(m[2], [0, 64, 128, 128, 64, 0]);
        assert_eq!(m[3], [0; 6]);
    }

    #[test]
    fn areas_are_exact() {
        let mut p = Path::new();
        p.ellipse(Rect::new(3.3, 2.7, 50.0, 40.0));
        let want = std::f32::consts::PI * 25.0 * 20.0;
        assert!((total(&render(&p, FillRule::NonZero, 60, 50)) - want).abs() < 4.0);
        // A thin, flat triangle that crosses many columns per row.
        let mut p = Path::new();
        p.move_to(pt(0.0, 1.2));
        p.line_to(pt(58.0, 3.1));
        p.line_to(pt(2.0, 2.4));
        p.close();
        let want = ((58.0f32 * (2.4 - 1.2)) - (2.0 * (3.1 - 1.2))).abs() / 2.0;
        let got = total(&render(&p, FillRule::NonZero, 60, 5));
        assert!((got - want).abs() < 0.3, "{got} instead of {want}");
    }

    #[test]
    fn clipping_matches_the_whole() {
        let mut p = Path::new();
        p.move_to(pt(-30.0, -10.0));
        p.line_to(pt(70.0, 20.0));
        p.line_to(pt(15.0, 90.0));
        p.line_to(pt(-20.0, 45.0));
        p.close();
        p.ellipse(Rect::new(-12.0, 3.0, 47.0, 30.0));
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let small = render(&p, rule, 32, 32);
            let large = render(&p.transform(&Transform::translate(64.0, 64.0)), rule, 200, 200);
            for y in 0..32 {
                for x in 0..32 {
                    assert!(small[y][x].abs_diff(large[y + 64][x + 64]) <= 1, "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn rules() {
        let mut p = Path::from_rect(Rect::new(0.0, 0.0, 30.0, 3.0));
        p.rect(Rect::new(1.0, 1.0, 28.0, 1.0));
        assert_eq!(render(&p, FillRule::NonZero, 30, 3)[1], [255; 30]);
        let hole = &render(&p, FillRule::EvenOdd, 30, 3)[1];
        assert_eq!((hole[0], hole[1], hole[28], hole[29]), (255, 0, 0, 255));
    }

    #[test]
    fn ignores_what_is_not_a_number() {
        let mut p = Path::from_rect(Rect::new(0.0, 0.0, f32::NAN, 3.0));
        p.rect(Rect::new(0.0, 0.0, f32::INFINITY, 3.0));
        p.rect(Rect::new(-1e30, -1e30, 2e30, 2e30));
        render(&p, FillRule::NonZero, 30, 3);
    }
}
