//! Points, rectangles and affine transforms.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

impl Point {
    pub const ZERO: Point = pt(0.0, 0.0);
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
    pub fn dot(self, o: Point) -> f32 {
        self.x * o.x + self.y * o.y
    }
    pub fn cross(self, o: Point) -> f32 {
        self.x * o.y - self.y * o.x
    }
    pub fn lerp(self, o: Point, t: f32) -> Point {
        self + (o - self) * t
    }
    /// Unit vector, or zero for a zero vector.
    pub fn normalized(self) -> Point {
        let l = self.length();
        if l > 1e-12 { self * (1.0 / l) } else { Point::ZERO }
    }
    /// Rotated by a quarter turn (clockwise on screen).
    pub fn perp(self) -> Point {
        pt(-self.y, self.x)
    }
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        pt(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        pt(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Point {
    type Output = Point;
    fn mul(self, k: f32) -> Point {
        pt(self.x * k, self.y * k)
    }
}
impl Neg for Point {
    type Output = Point;
    fn neg(self) -> Point {
        pt(-self.x, -self.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

impl Size {
    pub const fn new(w: f32, h: f32) -> Size {
        Size { w, h }
    }
}

/// A rectangle given by its top left corner and size.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn from_edges(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn origin(&self) -> Point {
        pt(self.x, self.y)
    }
    pub fn size(&self) -> Size {
        Size::new(self.w, self.h)
    }
    pub fn center(&self) -> Point {
        pt(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn is_empty(&self) -> bool {
        !(self.w > 0.0 && self.h > 0.0)
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }
    pub fn translate(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    /// Moves every edge outwards (inwards if negative); never below empty.
    pub fn inflate(&self, dx: f32, dy: f32) -> Rect {
        self.outset(dy, dx, dy, dx)
    }
    pub fn outset(&self, top: f32, right: f32, bottom: f32, left: f32) -> Rect {
        let (w, h) = (self.w + left + right, self.h + top + bottom);
        Rect::new(self.x - left, self.y - top, w.max(0.0), h.max(0.0))
    }
    pub fn inset(&self, top: f32, right: f32, bottom: f32, left: f32) -> Rect {
        self.outset(-top, -right, -bottom, -left)
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    /// Smallest rectangle around both; an empty one does not count.
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::from_edges(self.x.min(o.x), self.y.min(o.y), self.right().max(o.right()), self.bottom().max(o.bottom()))
    }
    pub fn scale(&self, k: f32) -> Rect {
        Rect::new(self.x * k, self.y * k, self.w * k, self.h * k)
    }
    /// Smallest rectangle of whole pixels around this one.
    pub fn round_out(&self) -> IRect {
        IRect::new(floor(self.x), floor(self.y), ceil(self.right()), ceil(self.bottom()))
    }
    /// Moves every edge to the nearest pixel boundary.
    pub fn snap(&self) -> IRect {
        IRect::new(round(self.x), round(self.y), round(self.right()), round(self.bottom()))
    }
}

/// Bounds beyond this are cut off, so that integer arithmetic cannot overflow.
const LIMIT: f32 = 1e8;
fn floor(v: f32) -> i32 {
    // Tolerates the rounding errors of transforms.
    crate::raster::floor((v + 1e-3).clamp(-LIMIT, LIMIT))
}
fn ceil(v: f32) -> i32 {
    crate::raster::ceil((v - 1e-3).clamp(-LIMIT, LIMIT))
}
fn round(v: f32) -> i32 {
    crate::raster::floor((v + 0.5).clamp(-LIMIT, LIMIT))
}

/// A rectangle of whole pixels; `x1` and `y1` are exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> IRect {
        IRect { x0, y0, x1, y1 }
    }
    pub const fn sized(w: u32, h: u32) -> IRect {
        IRect::new(0, 0, w as i32, h as i32)
    }
    pub fn width(&self) -> i32 {
        (self.x1 - self.x0).max(0)
    }
    pub fn height(&self) -> i32 {
        (self.y1 - self.y0).max(0)
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn intersect(&self, o: &IRect) -> IRect {
        let r = IRect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1));
        if r.is_empty() { IRect::default() } else { r }
    }
    pub fn intersects(&self, o: &IRect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
    pub fn contains_rect(&self, o: &IRect) -> bool {
        self.x0 <= o.x0 && self.y0 <= o.y0 && self.x1 >= o.x1 && self.y1 >= o.y1
    }
    pub fn union(&self, o: &IRect) -> IRect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        IRect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }
    pub fn inflate(&self, d: i32) -> IRect {
        IRect::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }
    pub fn translate(&self, dx: i32, dy: i32) -> IRect {
        IRect::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }
    pub fn to_rect(&self) -> Rect {
        Rect::from_edges(self.x0 as f32, self.y0 as f32, self.x1 as f32, self.y1 as f32)
    }
    pub fn area(&self) -> usize {
        self.width() as usize * self.height() as usize
    }
}

/// An affine transform, with the fields of a CSS `matrix()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Transform {
    fn default() -> Transform {
        Transform::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

    pub const fn new(a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> Transform {
        Transform { a, b, c, d, e, f }
    }
    pub const fn translate(x: f32, y: f32) -> Transform {
        Transform::new(1.0, 0.0, 0.0, 1.0, x, y)
    }
    pub const fn scale(x: f32, y: f32) -> Transform {
        Transform::new(x, 0.0, 0.0, y, 0.0, 0.0)
    }
    /// Clockwise on screen, in radians.
    pub fn rotate(angle: f32) -> Transform {
        let (s, c) = angle.sin_cos();
        Transform::new(c, s, -s, c, 0.0, 0.0)
    }
    pub fn skew(x: f32, y: f32) -> Transform {
        Transform::new(1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0)
    }

    /// The transform that applies `inner` first and `self` afterwards, like
    /// nesting elements or multiplying CSS transforms from left to right.
    pub fn then_inner(&self, inner: &Transform) -> Transform {
        let (m, n) = (self, inner);
        Transform::new(
            m.a * n.a + m.c * n.b,
            m.b * n.a + m.d * n.b,
            m.a * n.c + m.c * n.d,
            m.b * n.c + m.d * n.d,
            m.a * n.e + m.c * n.f + m.e,
            m.b * n.e + m.d * n.f + m.f,
        )
    }
    pub fn determinant(&self) -> f32 {
        self.a * self.d - self.b * self.c
    }
    pub fn invert(&self) -> Option<Transform> {
        let det = self.a as f64 * self.d as f64 - self.b as f64 * self.c as f64;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let [a, b, c, d, e, f] = [self.a, self.b, self.c, self.d, self.e, self.f].map(|v| v as f64);
        let k = 1.0 / det;
        let r = Transform::new(
            (d * k) as f32,
            (-b * k) as f32,
            (-c * k) as f32,
            (a * k) as f32,
            ((c * f - d * e) * k) as f32,
            ((b * e - a * f) * k) as f32,
        );
        Some(r).filter(|r| r.is_finite())
    }
    pub fn is_finite(&self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f].iter().all(|v| v.is_finite())
    }
    pub fn apply(&self, p: Point) -> Point {
        pt(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }
    /// Transforms a direction, ignoring the translation.
    pub fn apply_vector(&self, p: Point) -> Point {
        pt(self.a * p.x + self.c * p.y, self.b * p.x + self.d * p.y)
    }
    /// Bounds of a transformed rectangle.
    pub fn apply_rect(&self, r: &Rect) -> Rect {
        let corners = [pt(r.x, r.y), pt(r.right(), r.y), pt(r.right(), r.bottom()), pt(r.x, r.bottom())];
        let p = corners.map(|p| self.apply(p));
        let min = |f: fn(&Point) -> f32| p.iter().map(f).fold(f32::INFINITY, f32::min);
        let max = |f: fn(&Point) -> f32| p.iter().map(f).fold(f32::NEG_INFINITY, f32::max);
        Rect::from_edges(min(|p| p.x), min(|p| p.y), max(|p| p.x), max(|p| p.y))
    }
    pub fn is_identity(&self) -> bool {
        *self == Transform::IDENTITY
    }
    pub fn is_translation(&self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
    }
    /// Whether rectangles stay rectangles without turning over the axes.
    pub fn is_scale_translate(&self) -> bool {
        self.b == 0.0 && self.c == 0.0
    }
    /// How much lengths grow on average.
    pub fn mean_scale(&self) -> f32 {
        self.determinant().abs().sqrt()
    }
    /// How much lengths grow in the direction that grows most.
    pub fn max_scale(&self) -> f32 {
        pt(self.a, self.b).length().max(pt(self.c, self.d).length())
    }
}
