//! Backgrounds, masks and shadows of boxes.

use crate::gradient::gradient;
use crate::painter::{Painter, Tile, sampling, snap};
use crate::scene::{Draw, Group, Shape, State};
use tb_css::color::CssColor;
use tb_css::properties::Style;
use tb_css::types::paint::{Along, BackgroundSize, Image as CssImage, RepeatStyle};
use tb_css::types::{Attachment, AutoLength, BoxArea, Repeat};
use tb_gfx::{BlendMode, Canvas, Color, Extend, Filter, Paint, Pattern, RRect, Rect, Sampling, Transform};

/// Everything about one layer of a background or a mask.
struct Layer<'a> {
    image: &'a CssImage,
    x: &'a Along,
    y: &'a Along,
    size: &'a BackgroundSize,
    repeat: RepeatStyle,
    /// The area that the position refers to.
    origin: Rect,
    clip: RRect,
}

fn nth<T>(l: &[T], i: usize) -> &T {
    &l[i % l.len()]
}

impl Painter<'_> {
    /// The colour and the images behind a box. `text` tells whether they can be cut out by
    /// its text.
    pub(crate) fn background(
        &mut self,
        style: &Style,
        border: &RRect,
        borders: [f32; 4],
        paddings: [f32; 4],
        text: bool,
    ) {
        let b = &style.background;
        let n = b.image.len();
        let color = style.paint(&b.color);
        if color.is_transparent() && b.image.iter().all(|i| *i == CssImage::None) {
            return;
        }
        // That is done together with the text.
        if text && b.clip.contains(&BoxArea::Text) {
            return;
        }
        let area = |a: BoxArea| inner(border, borders, paddings, a);
        let blends = b.blend.iter().any(|m| *m != tb_css::types::BlendMode::Normal);
        let whole = blends.then(|| self.out.begin(Group::default()));
        if !color.is_transparent() {
            let mut shape = area(*nth(&b.clip, n - 1));
            // Below an opaque border of the same shape no edge may show.
            if *nth(&b.clip, n - 1) == BoxArea::Border && !shape.is_rect() && hides_edge(style, borders) {
                shape = shape.inset(0.5, 0.5, 0.5, 0.5);
            }
            self.out.round(shape, color.into());
        }
        for i in (0..n).rev().filter(|i| b.image[*i] != CssImage::None) {
            let mut origin = area(*nth(&b.origin, i)).rect;
            if *nth(&b.attachment, i) == Attachment::Fixed {
                let back = self.out.state().transform.invert().unwrap_or(Transform::IDENTITY);
                origin = back.apply_rect(&self.out.area.to_rect());
            }
            let layer = Layer {
                image: &b.image[i],
                x: nth(&b.x, i),
                y: nth(&b.y, i),
                size: nth(&b.size, i),
                repeat: *nth(&b.repeat, i),
                origin,
                clip: area(*nth(&b.clip, i)),
            };
            let blend = nth(&b.blend, i).to_gfx();
            let group = (blend != BlendMode::SourceOver).then(|| self.out.begin(Group { blend, ..Group::default() }));
            self.layer_image(&layer, style);
            if let Some(g) = group {
                self.out.end(g);
            }
        }
        if let Some(g) = whole {
            self.out.end(g);
        }
    }

    /// One layer of the mask of a box.
    pub(crate) fn mask_layer(
        &mut self,
        style: &Style,
        i: usize,
        border: &RRect,
        borders: [f32; 4],
        paddings: [f32; 4],
    ) {
        let e = &style.effects;
        let area = |a: BoxArea| inner(border, borders, paddings, a);
        let clip = match nth(&e.mask_clip, i) {
            BoxArea::NoClip => RRect::uniform(self.out.area.to_rect(), 0.0),
            a => area(*a),
        };
        let layer = Layer {
            image: &e.mask_image[i],
            x: nth(&e.mask_x, i),
            y: nth(&e.mask_y, i),
            size: nth(&e.mask_size, i),
            repeat: *nth(&e.mask_repeat, i),
            origin: area(*nth(&e.mask_origin, i)).rect,
            clip,
        };
        if *layer.image == CssImage::None {
            return self.out.round(layer.clip, Color::BLACK.into());
        }
        self.layer_image(&layer, style);
    }

    fn layer_image(&mut self, l: &Layer, style: &Style) {
        if l.origin.is_empty() || l.clip.rect.is_empty() {
            return;
        }
        let k = self.scale();
        let natural = match l.image {
            CssImage::Url(u) => match self.source.image_size(u) {
                Some(n) => n,
                None => return,
            },
            _ => Default::default(),
        };
        let (aw, ah) = (l.origin.w / k, l.origin.h / k);
        let known = natural.width.zip(natural.height);
        let ratio = natural.ratio.or(known.map(|(w, h)| w / h));
        let (mut w, mut h) = match l.size {
            BackgroundSize::Cover | BackgroundSize::Contain => match ratio {
                Some(r) => {
                    let wide = aw / ah > r;
                    let by_width = wide == (*l.size == BackgroundSize::Cover);
                    if by_width { (aw, aw / r) } else { (ah * r, ah) }
                }
                None => (aw, ah),
            },
            BackgroundSize::Size(x, y) => {
                let get = |l: &AutoLength, base: f32| l.resolve(base);
                match (get(x, aw), get(y, ah)) {
                    (Some(w), Some(h)) => (w, h),
                    (Some(w), None) => (w, ratio.map_or(natural.height.unwrap_or(ah), |r| w / r)),
                    (None, Some(h)) => (ratio.map_or(natural.width.unwrap_or(aw), |r| h * r), h),
                    (None, None) => match (natural.width, natural.height, ratio) {
                        (Some(w), Some(h), _) => (w, h),
                        (Some(w), None, Some(r)) => (w, w / r),
                        (None, Some(h), Some(r)) => (h * r, h),
                        // Only proportions: as large as possible.
                        (None, None, Some(r)) => {
                            if aw / ah > r {
                                (ah * r, ah)
                            } else {
                                (aw, aw / r)
                            }
                        }
                        (w, h, _) => (w.unwrap_or(aw), h.unwrap_or(ah)),
                    },
                }
            }
        };
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let RepeatStyle(rx, ry) = l.repeat;
        let auto = |second: bool| match l.size {
            BackgroundSize::Size(x, y) => if second { y } else { x }.is_auto(),
            _ => false,
        };
        // A whole number of images fits in.
        if rx == Repeat::Round {
            let new = aw / (aw / w).round().max(1.0);
            if auto(true) && ry != Repeat::Round {
                h *= new / w;
            }
            w = new;
        }
        if ry == Repeat::Round {
            let new = ah / (ah / h).round().max(1.0);
            if auto(false) && rx != Repeat::Round {
                w *= new / h;
            }
            h = new;
        }
        let (mut x, mut y) = (l.x.0.resolve(aw - w), l.y.0.resolve(ah - h));
        // The space between images, or nothing if only one fits in.
        let mut gap = (0.0, 0.0);
        let (mut once_x, mut once_y) = (rx == Repeat::NoRepeat, ry == Repeat::NoRepeat);
        if rx == Repeat::Space {
            let n = (aw / w).floor();
            (x, once_x) = if n >= 2.0 { (0.0, once_x) } else { (x, true) };
            gap.0 = if n >= 2.0 { (aw - n * w) / (n - 1.0) } else { 0.0 };
        }
        if ry == Repeat::Space {
            let n = (ah / h).floor();
            (y, once_y) = if n >= 2.0 { (0.0, once_y) } else { (y, true) };
            gap.1 = if n >= 2.0 { (ah - n * h) / (n - 1.0) } else { 0.0 };
        }
        let exact = Rect::new(l.origin.x + x * k, l.origin.y + y * k, w * k, h * k);
        let tile = snap(exact);
        let tile = Rect::new(tile.x, tile.y, tile.w.max(1.0), tile.h.max(1.0));
        // Images that are repeated keep their size, so that errors do not add up.
        let (sx, sy) = (if once_x { tile.w } else { exact.w }, if once_y { tile.h } else { exact.h });
        let covers = |r: &Rect| {
            (once_x || r.x <= l.clip.rect.x && r.right() >= l.clip.rect.right())
                && (once_y || r.y <= l.clip.rect.y && r.bottom() >= l.clip.rect.bottom())
        };
        if covers(&tile) {
            let area = tile.intersect(&l.clip.rect);
            if area.is_empty() {
                return;
            }
            let paint = self.image_paint(l.image, style, tile.w, tile.h).map(|p| moved(p, tile.x, tile.y));
            return self.fill_image(paint, area, &l.clip);
        }
        let (tw, th) = ((sx.round().max(1.0)) as u32, (sy.round().max(1.0)) as u32);
        let Some(mut image) = self.tile(l.image, style, tw, th) else { return };
        if gap != (0.0, 0.0) {
            let (gw, gh) = ((gap.0 * k).round() as u32, (gap.1 * k).round() as u32);
            image = image.resize(tw, th).crop(0, 0, tw + gw, th + gh);
        }
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let step = (sx + gap.0 * k, sy + gap.1 * k);
        let transform = Transform::translate(tile.x, tile.y).then_inner(&Transform::scale(step.0 / iw, step.1 / ih));
        let extend = |once: bool| if once { Extend::None } else { Extend::Repeat };
        let sampling = if (step.0 - iw).abs() < 0.01 && (step.1 - ih).abs() < 0.01 {
            Sampling::Pixelated
        } else {
            sampling(style)
        };
        let paint = Paint::Pattern(Pattern { image, transform, x: extend(once_x), y: extend(once_y), sampling });
        let mut area = l.clip.rect;
        if once_x {
            area = area.intersect(&Rect::new(tile.x, area.y, tile.w, area.h));
        }
        if once_y {
            area = area.intersect(&Rect::new(area.x, tile.y, area.w, tile.h));
        }
        self.fill_image(Some(paint), area, &l.clip);
    }

    /// What to fill an area at the origin with to see an image of this size in it.
    pub(crate) fn image_paint(&mut self, image: &CssImage, style: &Style, w: f32, h: f32) -> Option<Paint> {
        let k = self.scale();
        match image {
            CssImage::None => None,
            CssImage::Gradient(g) => {
                let mut g = gradient(g, w / k, h / k, &|c: &CssColor| style.paint(c));
                g.transform = Transform::scale(k, k).then_inner(&g.transform);
                // Between equal colours there is nothing to compute.
                match g.stops.first() {
                    Some(first) if g.stops.iter().all(|s| s.color == first.color) => Some(first.color.into()),
                    _ => Some(Paint::Gradient(g.into())),
                }
            }
            CssImage::Url(u) => {
                let image = self.source.image(u, w, h)?;
                let m = Transform::scale(w / image.width() as f32, h / image.height() as f32);
                let sampling = sampling(style);
                Some(Paint::Pattern(Pattern { image, transform: m, x: Extend::Pad, y: Extend::Pad, sampling }))
            }
        }
    }

    /// An image to be repeated.
    fn tile(&mut self, image: &CssImage, style: &Style, w: u32, h: u32) -> Option<tb_gfx::Image> {
        let g = match image {
            CssImage::Url(u) => return self.source.image(u, w as f32, h as f32),
            CssImage::Gradient(g) => g,
            CssImage::None => return None,
        };
        if w > 4096 || h > 4096 {
            return None;
        }
        let current = style.color();
        let same = |t: &Tile| std::rc::Rc::ptr_eq(&t.gradient, g) && t.size == (w, h) && t.current == current;
        if let Some(t) = self.cache.tiles.iter_mut().find(|t| same(&t.0)) {
            t.2 = true;
            return Some(t.1.clone());
        }
        let paint = self.image_paint(image, style, w as f32, h as f32)?;
        let mut c = Canvas::new(w, h);
        c.fill_rect(Rect::new(0.0, 0.0, w as f32, h as f32), &paint);
        let image = c.snapshot();
        self.cache.tiles.push((Tile { gradient: g.clone(), size: (w, h), current }, image.clone(), true));
        Some(image)
    }

    /// The shadows around a box or inside of it. `shape` is what casts them.
    pub(crate) fn shadows(&mut self, style: &Style, shape: &RRect, inset: bool) {
        let k = self.scale();
        let px = |l: &tb_css::length::Length| l.px().unwrap_or(0.0) * k;
        for s in style.effects.shadow.iter().rev().filter(|s| s.inset == inset) {
            let color = style.paint(&s.color);
            if color.is_transparent() {
                continue;
            }
            let (dx, dy, sigma, spread) = (px(&s.x), px(&s.y), px(&s.blur) / 2.0, px(&s.spread));
            let cast = shape.outset(if inset { -spread } else { spread }).translate(dx, dy);
            if inset {
                self.inset_shadow(shape, &cast, sigma, color);
                continue;
            }
            if cast.rect.is_empty() {
                continue;
            }
            let m = self.out.state().transform;
            let reach = sigma * 3.0 + 1.0;
            let bounds = cast.rect.inflate(reach, reach);
            if self.out.is_hidden(&bounds) {
                continue;
            }
            // Only what is outside of the box can be seen.
            if sigma < 0.05 || !m.is_scale_translate() || m.a != m.d || m.a <= 0.0 {
                let mut path = cast.to_path();
                if sigma < 0.05 {
                    path.extend(&shape.to_path(), &Transform::IDENTITY);
                }
                let state = self.out.state();
                let mut around = tb_gfx::Path::from_rect(bounds.union(&shape.rect).inflate(2.0, 2.0));
                around.extend(&shape.to_path(), &Transform::IDENTITY);
                let clip = Shape::Path(around, tb_gfx::FillRule::EvenOdd);
                let clip = self.out.clip(state.clip, &m, clip);
                self.out.set(State { clip, ..state });
                let group = (sigma >= 0.05)
                    .then(|| self.out.begin(Group { filters: vec![Filter::Blur(sigma)], ..Group::default() }));
                self.out.round(cast, color.into());
                if let Some(g) = group {
                    self.out.end(g);
                }
                self.out.set(state);
                continue;
            }
            let on_screen = transformed(&cast, &m);
            let shadow = self.cache.shadow(&on_screen, sigma * m.a);
            let pixels = shadow.bounds();
            self.out.add_pixels(pixels, Draw::Shadow(shadow, *shape, color));
        }
    }

    fn inset_shadow(&mut self, shape: &RRect, hole: &RRect, sigma: f32, color: Color) {
        let m = self.out.state().transform;
        if hole.rect.is_empty() {
            return self.out.round(*shape, color.into());
        }
        if sigma < 0.05 || !m.is_scale_translate() || m.a != m.d || m.a <= 0.0 {
            let state = self.out.state();
            let clip = self.out.clip(state.clip, &m, Shape::Round(*shape));
            self.out.set(State { clip, ..state });
            let mut around =
                tb_gfx::Path::from_rect(shape.rect.union(&hole.rect).inflate(sigma * 3.0 + 2.0, sigma * 3.0 + 2.0));
            around.extend(&hole.to_path(), &Transform::IDENTITY);
            let group = (sigma >= 0.05)
                .then(|| self.out.begin(Group { filters: vec![Filter::Blur(sigma)], ..Group::default() }));
            self.out.path(around, tb_gfx::FillRule::EvenOdd, color.into());
            if let Some(g) = group {
                self.out.end(g);
            }
            self.out.set(state);
            return;
        }
        let on_screen = transformed(hole, &m);
        let shadow = self.cache.shadow(&on_screen, sigma * m.a);
        self.out.add(&shape.rect, Draw::Inset(shadow, *shape, color));
    }
}

/// A shape in the coordinates of the window, for transforms that keep its proportions.
fn transformed(r: &RRect, m: &Transform) -> RRect {
    let k = m.a;
    RRect { rect: m.apply_rect(&r.rect), radii: r.radii.map(|s| tb_gfx::Size::new(s.w * k, s.h * k)) }
}

fn inner(border: &RRect, borders: [f32; 4], paddings: [f32; 4], a: BoxArea) -> RRect {
    let [t, r, b, l] = borders;
    let padding = |s: &RRect| s.inset(t, r, b, l);
    match a {
        BoxArea::Padding => padding(border),
        BoxArea::Content | BoxArea::Fill => {
            let [t, r, b, l] = paddings;
            padding(border).inset(t, r, b, l)
        }
        _ => *border,
    }
}

/// Whether a border covers the edge of the background all around.
fn hides_edge(style: &Style, widths: [f32; 4]) -> bool {
    let (e, b) = (&style.edge, &style.border);
    let solid = [b.top_style, b.right_style, b.bottom_style, b.left_style]
        .iter()
        .all(|s| *s == tb_css::types::BorderStyle::Solid);
    let colors = [&e.top_color, &e.right_color, &e.bottom_color, &e.left_color];
    solid && widths.iter().all(|w| *w >= 1.0) && colors.iter().all(|c| style.paint(c).is_opaque())
}

/// Moves what an area is filled with.
fn moved(p: Paint, x: f32, y: f32) -> Paint {
    let by = Transform::translate(x, y);
    match p {
        Paint::Color(c) => Paint::Color(c),
        Paint::Gradient(g) => {
            let mut g = (*g).clone();
            g.transform = by.then_inner(&g.transform);
            Paint::Gradient(g.into())
        }
        Paint::Pattern(p) => Paint::Pattern(Pattern { transform: by.then_inner(&p.transform), ..p }),
    }
}
