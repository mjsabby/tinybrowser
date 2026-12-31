//! Lengths with a fixed precision, so that sums are exact and the same everywhere.

use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

/// A length in 64ths of a pixel.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Px(i32);

const ONE: f32 = 64.0;

impl Px {
    pub const ZERO: Px = Px(0);
    pub const MAX: Px = Px(i32::MAX);
    /// The smallest difference.
    pub const MIN: Px = Px(i32::MIN / 2);
    pub const STEP: Px = Px(1);

    /// Cuts off what is too small.
    pub fn new(v: f32) -> Px {
        Px((v * ONE) as i32)
    }
    pub fn up(v: f32) -> Px {
        Px((v * ONE).ceil() as i32)
    }
    pub fn near(v: f32) -> Px {
        Px((v * ONE).round() as i32)
    }
    pub const fn int(v: i32) -> Px {
        Px(v.saturating_mul(64))
    }
    pub fn f(self) -> f32 {
        self.0 as f32 / ONE
    }
    pub fn raw(self) -> i32 {
        self.0
    }
    /// Whole pixels.
    pub fn floor(self) -> Px {
        Px(self.0 & !63)
    }
    pub fn round(self) -> Px {
        Px(self.0.saturating_add(32) & !63)
    }
    pub fn half(self) -> Px {
        Px(self.0 / 2)
    }
    /// The share `part / whole` of the length.
    pub fn share(self, part: Px, whole: Px) -> Px {
        if whole.0 == 0 {
            return Px::ZERO;
        }
        Px((i64::from(self.0) * i64::from(part.0) / i64::from(whole.0)).clamp(-MAX64, MAX64) as i32)
    }
    pub fn times(self, k: f32) -> Px {
        Px((f64::from(self.0) * f64::from(k)) as i32)
    }
    pub fn not_negative(self) -> Px {
        self.max(Px::ZERO)
    }
    /// Limits the length; the lower limit wins.
    pub fn within(self, min: Px, max: Px) -> Px {
        self.min(max).max(min)
    }
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

const MAX64: i64 = i32::MAX as i64;

impl std::fmt::Debug for Px {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", self.f())
    }
}
impl Add for Px {
    type Output = Px;
    fn add(self, o: Px) -> Px {
        Px(self.0.saturating_add(o.0))
    }
}
impl Sub for Px {
    type Output = Px;
    fn sub(self, o: Px) -> Px {
        Px(self.0.saturating_sub(o.0))
    }
}
impl Neg for Px {
    type Output = Px;
    fn neg(self) -> Px {
        Px(self.0.saturating_neg())
    }
}
impl AddAssign for Px {
    fn add_assign(&mut self, o: Px) {
        *self = *self + o;
    }
}
impl SubAssign for Px {
    fn sub_assign(&mut self, o: Px) {
        *self = *self - o;
    }
}
impl Sum for Px {
    fn sum<I: Iterator<Item = Px>>(iter: I) -> Px {
        iter.fold(Px::ZERO, |a, b| a + b)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pos {
    pub x: Px,
    pub y: Px,
}

pub fn pos(x: Px, y: Px) -> Pos {
    Pos { x, y }
}

impl Neg for Pos {
    type Output = Pos;
    fn neg(self) -> Pos {
        pos(-self.x, -self.y)
    }
}
impl Add for Pos {
    type Output = Pos;
    fn add(self, o: Pos) -> Pos {
        pos(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Pos {
    type Output = Pos;
    fn sub(self, o: Pos) -> Pos {
        pos(self.x - o.x, self.y - o.y)
    }
}

/// Width and height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub w: Px,
    pub h: Px,
}

/// Lengths at the four sides, such as those of a border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub top: Px,
    pub right: Px,
    pub bottom: Px,
    pub left: Px,
}

impl Sides {
    pub fn across(&self) -> Px {
        self.left + self.right
    }
    pub fn down(&self) -> Px {
        self.top + self.bottom
    }
    pub fn start(&self) -> Pos {
        pos(self.left, self.top)
    }
}
impl Sub for Sides {
    type Output = Sides;
    fn sub(self, o: Sides) -> Sides {
        Sides {
            top: self.top - o.top,
            right: self.right - o.right,
            bottom: self.bottom - o.bottom,
            left: self.left - o.left,
        }
    }
}
impl Add for Sides {
    type Output = Sides;
    fn add(self, o: Sides) -> Sides {
        Sides {
            top: self.top + o.top,
            right: self.right + o.right,
            bottom: self.bottom + o.bottom,
            left: self.left + o.left,
        }
    }
}

/// A rectangle by its corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub x0: Px,
    pub y0: Px,
    pub x1: Px,
    pub y1: Px,
}

impl Area {
    pub fn new(at: Pos, size: Extent) -> Area {
        Area { x0: at.x, y0: at.y, x1: at.x + size.w, y1: at.y + size.h }
    }
    pub fn at(&self) -> Pos {
        pos(self.x0, self.y0)
    }
    pub fn size(&self) -> Extent {
        Extent { w: self.x1 - self.x0, h: self.y1 - self.y0 }
    }
    pub fn moved(&self, by: Pos) -> Area {
        Area { x0: self.x0 + by.x, y0: self.y0 + by.y, x1: self.x1 + by.x, y1: self.y1 + by.y }
    }
    /// The smallest area with both inside.
    pub fn with(&self, o: &Area) -> Area {
        Area { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    pub fn common(&self, o: &Area) -> Area {
        let (x0, y0) = (self.x0.max(o.x0), self.y0.max(o.y0));
        Area { x0, y0, x1: self.x1.min(o.x1).max(x0), y1: self.y1.min(o.y1).max(y0) }
    }
    /// Without the space at the sides.
    pub fn inside(&self, s: &Sides) -> Area {
        Area { x0: self.x0 + s.left, y0: self.y0 + s.top, x1: self.x1 - s.right, y1: self.y1 - s.bottom }
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn contains(&self, p: Pos) -> bool {
        p.x >= self.x0 && p.x < self.x1 && p.y >= self.y0 && p.y < self.y1
    }
    pub fn rect(&self) -> tb_gfx::Rect {
        tb_gfx::Rect::from_edges(self.x0.f(), self.y0.f(), self.x1.f(), self.y1.f())
    }
    pub fn from_rect(r: &tb_gfx::Rect) -> Area {
        Area { x0: Px::new(r.x), y0: Px::new(r.y), x1: Px::up(r.right()), y1: Px::up(r.bottom()) }
    }
}
