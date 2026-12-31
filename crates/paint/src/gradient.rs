//! Gradients of CSS for areas of a certain size.

use tb_css::color::CssColor;
use tb_css::types::paint::{CssGradient, Extent, GradientShape, GradientStop};
use tb_gfx::paint::Shape;
use tb_gfx::{Color, Gradient, Point, Stop, Transform, pt};

/// A gradient for an area of `w` by `h` CSS pixels, with its origin at 0. `color` finds
/// out what a colour stands for.
pub fn gradient(g: &CssGradient, w: f32, h: f32, color: &dyn Fn(&CssColor) -> Color) -> Gradient {
    let center = pt(g.center.0.resolve(w), g.center.1.resolve(h));
    let mut transform = Transform::IDENTITY;
    // The shape, and the length that positions of stops refer to.
    let (shape, length) = match &g.shape {
        GradientShape::Angle(_) | GradientShape::To(..) => {
            let (dx, dy) = match g.shape {
                GradientShape::Angle(a) => (a.to_radians().sin(), -a.to_radians().cos()),
                GradientShape::To(x, 0) => (x as f32, 0.0),
                GradientShape::To(0, y) => (0.0, y as f32),
                // The middle colour connects the two other corners.
                GradientShape::To(x, y) => {
                    let (x, y) = (x as f32 * h, y as f32 * w);
                    let l = x.hypot(y).max(1e-6);
                    (x / l, y / l)
                }
                _ => (0.0, 1.0),
            };
            let half = ((w * dx).abs() + (h * dy).abs()) / 2.0;
            let (x, y) = (w / 2.0, h / 2.0);
            let (from, to) = (pt(x - dx * half, y - dy * half), pt(x + dx * half, y + dy * half));
            (Shape::Linear { from, to }, half * 2.0)
        }
        GradientShape::Conic(a) => (Shape::Conic { center, angle: (a - 90.0).to_radians() }, 0.0),
        shape => {
            let (rx, ry) = radii(shape, center, w, h);
            let (rx, ry) = (rx.max(1e-5), ry.max(1e-5));
            if rx != ry {
                transform = Transform::translate(center.x, center.y)
                    .then_inner(&Transform::scale(1.0, ry / rx))
                    .then_inner(&Transform::translate(-center.x, -center.y));
            }
            (Shape::Radial { from: center, r0: 0.0, to: center, r1: rx }, rx)
        }
    };
    let (space, hue) = g.mixing();
    let stops = stops(&g.stops, length, color, |a, b, t| a.mix(*b, t, space, hue));
    Gradient { shape, stops, repeat: g.repeat, space, hue, premultiplied: true, transform }
}

/// How far a circle or ellipse reaches from its centre.
fn radii(shape: &GradientShape, c: Point, w: f32, h: f32) -> (f32, f32) {
    let (left, right, top, bottom) = (c.x.abs(), (w - c.x).abs(), c.y.abs(), (h - c.y).abs());
    let (near, far) = ((left.min(right), top.min(bottom)), (left.max(right), top.max(bottom)));
    // An ellipse through a corner has the proportions of the one up to the sides.
    let corner = |(x, y): (f32, f32)| (x * std::f32::consts::SQRT_2, y * std::f32::consts::SQRT_2);
    let round = |r: f32| (r, r);
    match shape {
        GradientShape::Circle(e) => round(match e {
            Extent::ClosestSide => near.0.min(near.1),
            Extent::FarthestSide => far.0.max(far.1),
            Extent::ClosestCorner => near.0.hypot(near.1),
            Extent::FarthestCorner => far.0.hypot(far.1),
        }),
        GradientShape::Ellipse(e) => match e {
            Extent::ClosestSide => near,
            Extent::FarthestSide => far,
            Extent::ClosestCorner => corner(near),
            Extent::FarthestCorner => corner(far),
        },
        GradientShape::CircleOf(r) => round(r.resolve(w)),
        GradientShape::EllipseOf(x, y) => (x.resolve(w), y.resolve(h)),
        _ => (0.0, 0.0),
    }
}

fn stops(
    all: &[GradientStop],
    length: f32,
    color: &dyn Fn(&CssColor) -> Color,
    mix: impl Fn(&Color, &Color, f32) -> Color,
) -> Vec<Stop> {
    let place = |l: &tb_css::length::Length| if length > 0.0 { l.resolve(length) / length } else { l.resolve(1.0) };
    // Positions as far as they are given, never before an earlier one.
    let mut out: Vec<(Option<f32>, Option<Color>)> = Vec::with_capacity(all.len());
    let mut latest = f32::MIN;
    for s in all {
        let (at, c) = match s {
            GradientStop::Color(c, at) => (at.as_ref().map(place), Some(color(c))),
            GradientStop::Hint(at) => (Some(place(at)), None),
        };
        let at = at.map(|a| a.max(latest));
        latest = at.unwrap_or(latest);
        out.push((at, c));
    }
    if let Some(first) = out.first_mut() {
        first.0 = first.0.or(Some(0.0));
    }
    if let Some(last) = out.last_mut() {
        last.0 = last.0.or(Some(latest.max(1.0)));
    }
    // The others are spread evenly.
    let mut i = 0;
    while i < out.len() {
        if out[i].0.is_none() {
            let end = (i..out.len()).find(|j| out[*j].0.is_some()).unwrap_or(i);
            let (a, b) = (out[i - 1].0.unwrap_or(0.0), out[end].0.unwrap_or(1.0));
            let n = (end - i + 1) as f32;
            for (k, o) in out[i..end].iter_mut().enumerate() {
                o.0 = Some(a + (b - a) * (k + 1) as f32 / n);
            }
            i = end;
        }
        i += 1;
    }
    let mut stops: Vec<Stop> = Vec::with_capacity(out.len());
    for (i, (at, c)) in out.iter().enumerate() {
        let at = at.unwrap_or(0.0);
        if let Some(color) = c {
            stops.push(Stop { at, color: *color });
            continue;
        }
        // A hint: colours follow a curve, for which some steps in between are enough.
        let (Some(a), Some((Some(end), Some(b)))) = (stops.last().copied(), out.get(i + 1)) else { continue };
        let whole = end - a.at;
        if whole <= 0.0 {
            continue;
        }
        let h = ((at - a.at) / whole).clamp(0.0, 1.0);
        if h <= 0.0 || h >= 1.0 {
            let color = if h <= 0.0 { *b } else { a.color };
            stops.push(Stop { at, color });
            continue;
        }
        let power = 0.5f32.ln() / h.ln();
        stops.extend((1..12).map(|k| {
            let t = k as f32 / 12.0;
            Stop { at: a.at + whole * t, color: mix(&a.color, b, t.powf(power)) }
        }));
    }
    stops
}
