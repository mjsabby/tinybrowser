//! The drawing interface: fills, strokes, images, clips and layers.

use crate::blend::{self, BlendMode};
use crate::filter::Filter;
use crate::geom::*;
use crate::image::Image;
use crate::mask::*;
use crate::paint::*;
use crate::path::*;
use crate::raster::*;
use crate::stroke::Stroke;
use std::rc::Rc;
use std::sync::Arc;

/// Draws into a bitmap. All coordinates go through the current transform; the
/// bitmap may be a part of a larger picture whose coordinates it keeps.
pub struct Canvas<'a> {
    targets: Vec<Target<'a>>,
    state: State,
    stack: Vec<State>,
    scratch: Scratch,
}

/// Buffers worth keeping between uses.
#[derive(Default)]
pub struct Scratch {
    raster: Rasterizer,
    row: Vec<u32>,
    cover: Vec<u8>,
    spare: Vec<Vec<u32>>,
}

enum Pixels<'a> {
    Borrowed(&'a mut [u32]),
    /// Shared with the images made from it until the next change.
    Shared(Arc<Vec<u32>>),
    Owned(Vec<u32>),
}

impl Pixels<'_> {
    fn get(&self) -> &[u32] {
        match self {
            Pixels::Borrowed(p) => p,
            Pixels::Shared(p) => p,
            Pixels::Owned(p) => p,
        }
    }
    fn get_mut(&mut self) -> &mut [u32] {
        match self {
            Pixels::Borrowed(p) => p,
            Pixels::Shared(p) => Arc::make_mut(p).as_mut_slice(),
            Pixels::Owned(p) => p,
        }
    }
}

struct Target<'a> {
    pixels: Pixels<'a>,
    stride: usize,
    bounds: IRect,
    layer: Option<Layer>,
}

/// A group drawn separately and then combined with what is below.
#[derive(Clone, Debug)]
pub struct Layer {
    /// Where the group draws, if known.
    pub bounds: Option<Rect>,
    pub alpha: f32,
    pub blend: BlendMode,
    pub filters: Vec<Filter>,
}

impl Default for Layer {
    fn default() -> Layer {
        Layer { bounds: None, alpha: 1.0, blend: BlendMode::SourceOver, filters: Vec::new() }
    }
}

#[derive(Clone)]
struct State {
    transform: Transform,
    clip: Clip,
    alpha: f32,
    blend: BlendMode,
}

#[derive(Clone)]
struct Clip {
    rect: IRect,
    /// Finer coverage within the rectangle.
    mask: Option<Rc<ClipMask>>,
}

struct ClipMask {
    mask: Mask,
    /// Fully covered stretch of every row, for which no lookup is needed.
    inner: Vec<(i32, i32)>,
}

impl ClipMask {
    fn new(mask: Mask) -> ClipMask {
        let b = mask.bounds;
        let inner = (b.y0..b.y1)
            .map(|y| {
                let row = mask.row(y);
                // From the middle outwards: right for all convex shapes.
                let mid = row.len() / 2;
                if row.get(mid) != Some(&255) {
                    return (0, 0);
                }
                let start = row[..mid].iter().rposition(|&c| c != 255).map_or(0, |i| i + 1);
                let end = row[mid..].iter().position(|&c| c != 255).map_or(row.len(), |i| mid + i);
                (b.x0 + start as i32, b.x0 + end as i32)
            })
            .collect();
        ClipMask { mask, inner }
    }

    /// Coverage of `x0..x1`, which must lie inside the bounds.
    fn cover(&self, y: i32, x0: i32, x1: i32) -> Cover<'_> {
        let b = self.mask.bounds;
        let (i0, i1) = self.inner[(y - b.y0) as usize];
        if x0 >= i0 && x1 <= i1 {
            return Cover::All;
        }
        let row = &self.mask.row(y)[(x0 - b.x0) as usize..(x1 - b.x0) as usize];
        if row.iter().all(|&c| c == 0) { Cover::Nothing } else { Cover::Some(row) }
    }
}

/// Everything needed to put pixels into the current target.
struct Blit<'s> {
    pixels: &'s mut [u32],
    stride: usize,
    origin: (i32, i32),
    clip: Option<&'s ClipMask>,
    blend: BlendMode,
    shader: &'s Shader,
    row: &'s mut Vec<u32>,
    cover: &'s mut Vec<u8>,
}

impl Blit<'_> {
    /// Paints pixels that are known to lie inside the rectangle of the clip.
    fn span(&mut self, y: i32, x: i32, span: Span) {
        let n = span.len();
        let Some(clip) = self.clip else { return self.paint(y, x, span) };
        match clip.cover(y, x, x + n as i32) {
            Cover::Nothing => {}
            Cover::All => self.paint(y, x, span),
            Cover::Some(c) => {
                let mut cover = std::mem::take(self.cover);
                cover.clear();
                match span {
                    Span::Run(_, 255) => cover.extend_from_slice(c),
                    Span::Run(_, k) => cover.extend(c.iter().map(|&c| blend::mul8(c as u32, k as u32) as u8)),
                    Span::Mask(m) => {
                        cover.extend(c.iter().zip(m).map(|(&c, &m)| blend::mul8(c as u32, m as u32) as u8))
                    }
                }
                self.paint(y, x, Span::Mask(&cover));
                *self.cover = cover;
            }
        }
    }

    fn paint(&mut self, y: i32, x: i32, span: Span) {
        let n = span.len();
        let at = (y - self.origin.1) as usize * self.stride + (x - self.origin.0) as usize;
        let dst = &mut self.pixels[at..at + n];
        if self.blend == BlendMode::SourceOver {
            if let Shader::Solid(c) = self.shader {
                return match span {
                    Span::Run(_, k) => blend::fill_row(dst, *c, k),
                    Span::Mask(m) => blend::mask_row(dst, *c, m),
                };
            }
        }
        if self.row.len() < n {
            self.row.resize(n, 0);
        }
        let src = &mut self.row[..n];
        self.shader.row(x, y, src);
        match (self.blend, span) {
            (BlendMode::SourceOver, Span::Run(_, k)) => blend::copy_row(dst, src, k),
            (BlendMode::SourceOver, Span::Mask(m)) => blend::mask_copy_row(dst, src, m),
            (mode, Span::Run(_, k)) => blend::blend_row(mode, dst, src, |_| k),
            (mode, Span::Mask(m)) => blend::blend_row(mode, dst, src, |i| m[i]),
        }
    }
}

impl Canvas<'static> {
    /// A canvas with its own, transparent bitmap.
    pub fn new(width: u32, height: u32) -> Canvas<'static> {
        let pixels = Pixels::Shared(Arc::new(vec![0; width as usize * height as usize]));
        Canvas::with(pixels, width as usize, IRect::sized(width, height), Scratch::default())
    }
}

impl<'a> Canvas<'a> {
    /// Draws into the part `bounds` of a picture; `pixels` starts at its top left
    /// corner and has `stride` pixels per row.
    pub fn borrowed(pixels: &'a mut [u32], stride: usize, bounds: IRect, scratch: Scratch) -> Canvas<'a> {
        Canvas::with(Pixels::Borrowed(pixels), stride, bounds, scratch)
    }

    fn with(pixels: Pixels<'a>, stride: usize, bounds: IRect, scratch: Scratch) -> Canvas<'a> {
        let state = State {
            transform: Transform::IDENTITY,
            clip: Clip { rect: bounds, mask: None },
            alpha: 1.0,
            blend: BlendMode::SourceOver,
        };
        let base = Target { pixels, stride, bounds, layer: None };
        Canvas { targets: vec![base], state, stack: Vec::new(), scratch }
    }

    /// Ends drawing and hands back the buffers.
    pub fn finish(mut self) -> Scratch {
        while self.targets.len() > 1 {
            self.pop_layer();
        }
        self.scratch
    }

    pub fn bounds(&self) -> IRect {
        self.targets[0].bounds
    }
    pub fn pixels(&self) -> &[u32] {
        self.targets[0].pixels.get()
    }
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.targets[0].pixels.get_mut()
    }
    /// The picture as it is now. Copies only if the canvas borrows its pixels or
    /// draws on while the image is still in use.
    pub fn snapshot(&self) -> Image {
        let t = &self.targets[0];
        let (w, h) = (t.bounds.width() as u32, t.bounds.height() as u32);
        match &t.pixels {
            Pixels::Shared(p) => Image::from_shared(w, h, p.clone()),
            p => {
                let rows = p.get().chunks(t.stride.max(1)).take(h as usize);
                Image::new(w, h, rows.flat_map(|r| &r[..w as usize]).copied().collect())
            }
        }
    }

    // ---- state ---------------------------------------------------------------

    pub fn save(&mut self) {
        self.stack.push(self.state.clone());
    }
    pub fn restore(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.state = s;
        }
    }
    pub fn transform(&self) -> Transform {
        self.state.transform
    }
    pub fn set_transform(&mut self, m: Transform) {
        self.state.transform = m;
    }
    /// Applies `m` before the current transform.
    pub fn concat(&mut self, m: &Transform) {
        self.state.transform = self.state.transform.then_inner(m);
    }
    pub fn translate(&mut self, x: f32, y: f32) {
        self.concat(&Transform::translate(x, y));
    }
    pub fn alpha(&self) -> f32 {
        self.state.alpha
    }
    pub fn set_alpha(&mut self, a: f32) {
        self.state.alpha = a;
    }
    pub fn blend(&self) -> BlendMode {
        self.state.blend
    }
    pub fn set_blend(&mut self, b: BlendMode) {
        self.state.blend = b;
    }

    /// The pixels that can still be drawn to.
    pub fn clip_bounds(&self) -> IRect {
        self.state.clip.rect
    }
    /// Whether nothing drawn in this rectangle could be seen.
    pub fn is_hidden(&self, r: &Rect) -> bool {
        let b = self.state.transform.apply_rect(r).round_out().inflate(1);
        !b.intersects(&self.state.clip.rect)
    }

    // ---- clips ---------------------------------------------------------------

    fn intersect_clip(&mut self, rect: IRect, mask: Option<Mask>) {
        let clip = &mut self.state.clip;
        clip.rect = clip.rect.intersect(&rect);
        let Some(mut mask) = mask else { return };
        clip.rect = clip.rect.intersect(&mask.bounds);
        if let Some(old) = &clip.mask {
            let r = clip.rect;
            let mut both = Mask::new(r);
            for y in r.y0..r.y1 {
                let cut = |m: &'_ Mask| (r.x0 - m.bounds.x0) as usize..(r.x1 - m.bounds.x0) as usize;
                let (a, b) = (&old.mask.row(y)[cut(&old.mask)], &mask.row(y)[cut(&mask)]);
                for ((o, a), b) in both.row_mut(y).iter_mut().zip(a).zip(b) {
                    *o = blend::mul8(*a as u32, *b as u32) as u8;
                }
            }
            mask = both;
        }
        clip.mask = Some(Rc::new(ClipMask::new(mask)));
    }

    pub fn clip_rect(&mut self, r: Rect) {
        if self.state.transform.is_scale_translate() {
            let d = self.state.transform.apply_rect(&r);
            let snapped = d.snap();
            let near = |a: f32, b: i32| (a - b as f32).abs() < 0.01;
            if near(d.x, snapped.x0)
                && near(d.y, snapped.y0)
                && near(d.right(), snapped.x1)
                && near(d.bottom(), snapped.y1)
            {
                return self.intersect_clip(snapped, None);
            }
        }
        self.clip_path(&Path::from_rect(r), FillRule::NonZero);
    }
    pub fn clip_rrect(&mut self, r: &RRect) {
        if r.is_rect() {
            return self.clip_rect(r.rect);
        }
        self.clip_path(&r.to_path(), FillRule::NonZero);
    }
    pub fn clip_path(&mut self, path: &Path, rule: FillRule) {
        let clip = self.state.clip.rect;
        let mask = Mask::from_path(path, &self.state.transform, rule, clip, &mut self.scratch.raster);
        self.intersect_clip(mask.bounds, Some(mask));
    }
    /// Keeps only what is outside of the shape.
    pub fn clip_out(&mut self, r: &RRect) {
        let clip = self.state.clip.rect;
        let b = self.state.transform.apply_rect(&r.rect);
        if !b.round_out().intersects(&clip) {
            return;
        }
        let mut path = r.to_path();
        if let Some(back) = self.state.transform.invert() {
            path.extend(&Path::from_rect(clip.inflate(1).to_rect()), &back);
        }
        self.clip_path(&path, FillRule::EvenOdd);
    }

    // ---- layers --------------------------------------------------------------

    pub fn push_layer(&mut self, layer: Layer) {
        let scale = self.state.transform.max_scale();
        let margin: i32 = layer.filters.iter().map(|f| f.margin(scale)).sum();
        // What lies outside of the clip can show up inside after filtering.
        let mut area = self.state.clip.rect.inflate(margin);
        if let Some(b) = &layer.bounds {
            area = area.intersect(&self.state.transform.apply_rect(b).round_out());
        }
        if self.state.clip.rect.is_empty() {
            area = IRect::default();
        }
        let bounds = if area.is_empty() { area } else { area.inflate(margin) };
        let mut pixels = self.scratch.spare.pop().unwrap_or_default();
        pixels.clear();
        pixels.resize(bounds.area(), 0);
        self.stack.push(self.state.clone());
        let layer = Layer { alpha: layer.alpha * self.state.alpha, ..layer };
        self.state = State {
            transform: self.state.transform,
            clip: Clip { rect: area, mask: None },
            alpha: 1.0,
            blend: BlendMode::SourceOver,
        };
        let stride = bounds.width() as usize;
        self.targets.push(Target { pixels: Pixels::Owned(pixels), stride, bounds, layer: Some(layer) });
        // Marks where the state of the layer begins on the stack.
        self.stack.push(self.state.clone());
    }

    /// Ends the innermost layer; the state is again what it was when it began.
    pub fn pop_layer(&mut self) {
        if self.targets.len() < 2 {
            return;
        }
        let Some(Target { pixels: Pixels::Owned(mut pixels), bounds, layer: Some(layer), .. }) = self.targets.pop()
        else {
            return;
        };
        self.stack.pop();
        self.restore();
        let clip = self.state.clip.rect;
        if !clip.is_empty() && !bounds.is_empty() {
            let w = bounds.width() as usize;
            for f in &layer.filters {
                f.apply(&mut pixels, w, &self.state.transform);
            }
            let area = if layer.blend.affects_everything() { clip } else { clip.intersect(&bounds) };
            let alpha = (layer.alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            self.composite(&pixels, bounds, area, alpha, layer.blend);
        }
        if self.scratch.spare.len() < 4 {
            self.scratch.spare.push(pixels);
        }
    }

    /// Puts a bitmap with the same coordinates on top of the target.
    fn composite(&mut self, src: &[u32], bounds: IRect, area: IRect, alpha: u32, mode: BlendMode) {
        if area.is_empty() || alpha == 0 {
            return;
        }
        let w = bounds.width() as usize;
        let Some(target) = self.targets.last_mut() else { return };
        let (tb, stride) = (target.bounds, target.stride);
        let dst = target.pixels.get_mut();
        let clip = self.state.clip.mask.clone();
        let mut faded = std::mem::take(&mut self.scratch.row);
        for y in area.y0..area.y1 {
            let n = area.width() as usize;
            let at = (y - tb.y0) as usize * stride + (area.x0 - tb.x0) as usize;
            let row = &mut dst[at..at + n];
            // Rows and columns outside of the bitmap are transparent.
            faded.clear();
            if y >= bounds.y0 && y < bounds.y1 {
                let (x0, x1) = (area.x0.max(bounds.x0), area.x1.min(bounds.x1));
                faded.resize((x0 - area.x0).max(0) as usize, 0);
                let from = (y - bounds.y0) as usize * w;
                if x0 < x1 {
                    let s = &src[from + (x0 - bounds.x0) as usize..from + (x1 - bounds.x0) as usize];
                    if alpha == 255 {
                        faded.extend_from_slice(s);
                    } else {
                        faded.extend(s.iter().map(|&p| blend::mul(p, alpha)));
                    }
                }
            }
            faded.resize(n, 0);
            let cover = clip.as_ref().map_or(Cover::All, |c| c.cover(y, area.x0, area.x1));
            match (mode, cover) {
                (_, Cover::Nothing) => {}
                (BlendMode::SourceOver, Cover::All) => blend::copy_row(row, &faded, 255),
                (BlendMode::SourceOver, Cover::Some(c)) => blend::mask_copy_row(row, &faded, c),
                (_, Cover::All) => blend::blend_row(mode, row, &faded, |_| 255),
                (_, Cover::Some(c)) => blend::blend_row(mode, row, &faded, |i| c[i]),
            }
        }
        self.scratch.row = faded;
    }

    /// Applies filters to what has been drawn so far, within the clip.
    pub fn filter_backdrop(&mut self, filters: &[Filter]) {
        let area = self.state.clip.rect;
        if area.is_empty() || filters.is_empty() {
            return;
        }
        let scale = self.state.transform.max_scale();
        let margin: i32 = filters.iter().map(|f| f.margin(scale)).sum();
        let bounds = area.inflate(margin);
        let Some(target) = self.targets.last() else { return };
        let (tb, stride, src) = (target.bounds, target.stride, target.pixels.get());
        // Beyond the edge the last pixels continue.
        let mut pixels = Vec::with_capacity(bounds.area());
        for y in bounds.y0..bounds.y1 {
            let row = &src[(y.clamp(tb.y0, tb.y1 - 1) - tb.y0) as usize * stride..][..tb.width() as usize];
            pixels.extend((bounds.x0..bounds.x1).map(|x| row[(x.clamp(tb.x0, tb.x1 - 1) - tb.x0) as usize]));
        }
        for f in filters {
            f.apply(&mut pixels, bounds.width() as usize, &self.state.transform);
        }
        self.composite(&pixels, bounds, area, 255, BlendMode::Copy);
    }

    // ---- drawing -------------------------------------------------------------

    /// Prepares the paint and runs `draw`, in a layer if the blend mode also
    /// changes pixels outside of the shape.
    fn shaded(&mut self, paint: &Paint, draw: impl FnOnce(&mut Canvas<'a>, &Shader)) {
        if self.state.clip.rect.is_empty() {
            return;
        }
        let mode = self.state.blend;
        if !mode.affects_everything() {
            if let Some(s) = Shader::new(paint, &self.state.transform, self.state.alpha) {
                draw(self, &s);
            }
            return;
        }
        self.push_layer(Layer { blend: mode, ..Layer::default() });
        if let Some(s) = Shader::new(paint, &self.state.transform, 1.0) {
            draw(self, &s);
        }
        self.pop_layer();
    }

    fn blit<'s>(&'s mut self, shader: &'s Shader) -> Option<(Blit<'s>, &'s mut Rasterizer, IRect)> {
        let target = self.targets.last_mut()?;
        let blit = Blit {
            pixels: target.pixels.get_mut(),
            stride: target.stride,
            origin: (target.bounds.x0, target.bounds.y0),
            clip: self.state.clip.mask.as_deref(),
            blend: self.state.blend,
            shader,
            row: &mut self.scratch.row,
            cover: &mut self.scratch.cover,
        };
        Some((blit, &mut self.scratch.raster, self.state.clip.rect))
    }

    /// Makes everything transparent, whatever the clip.
    pub fn clear(&mut self) {
        if let Some(t) = self.targets.last_mut() {
            if let Pixels::Shared(p) = &mut t.pixels {
                // Do not copy what is about to be overwritten.
                if Arc::get_mut(p).is_none() {
                    *p = Arc::new(vec![0; p.len()]);
                    return;
                }
            }
            t.pixels.get_mut().fill(0);
        }
    }

    pub fn fill_path(&mut self, path: &Path, rule: FillRule, paint: &Paint) {
        if self.is_hidden(&path.bounds()) && !self.state.blend.affects_everything() {
            return;
        }
        self.shaded(paint, |c, s| {
            c.scratch.raster.begin();
            c.scratch.raster.path(path, &c.state.transform);
            c.sweep(rule, s, i32::MIN, i32::MAX);
        });
    }

    /// Paints the shape in the rasteriser between two rows.
    fn sweep(&mut self, rule: FillRule, shader: &Shader, y0: i32, y1: i32) {
        if let Some((mut blit, raster, clip)) = self.blit(shader) {
            let clip = clip.intersect(&IRect::new(clip.x0, y0, clip.x1, y1));
            raster.sweep(rule, clip, |y, x, s| blit.span(y, x, s));
        }
    }

    pub fn stroke_path(&mut self, path: &Path, stroke: &Stroke, paint: &Paint) {
        let reach = stroke.width * stroke.miter_limit.max(1.5) / 2.0;
        if self.is_hidden(&path.bounds().inflate(reach, reach)) && !self.state.blend.affects_everything() {
            return;
        }
        let outline = stroke.outline(path, self.state.transform.max_scale());
        self.fill_path(&outline, FillRule::NonZero, paint);
    }

    pub fn fill_rect(&mut self, r: Rect, paint: &Paint) {
        if !self.state.transform.is_scale_translate() {
            return self.fill_path(&Path::from_rect(r), FillRule::NonZero, paint);
        }
        self.shaded(paint, |c, s| c.fill_device_rect(c.state.transform.apply_rect(&r), s));
    }

    /// An axis-aligned rectangle with smooth edges.
    fn fill_device_rect(&mut self, r: Rect, shader: &Shader) {
        let Some((mut blit, _, clip)) = self.blit(shader) else { return };
        let b = r.round_out().intersect(&clip);
        if b.is_empty() {
            return;
        }
        let part = |v: i32, lo: f32, hi: f32| {
            let c = ((v + 1) as f32).min(hi) - (v as f32).max(lo);
            if c > 0.996 { 1.0 } else { c.max(0.0) }
        };
        let n = b.width() as usize;
        let (left, right) = (part(b.x0, r.x, r.right()), part(b.x1 - 1, r.x, r.right()));
        for y in b.y0..b.y1 {
            let cy = part(y, r.y, r.bottom()) * 255.0;
            let c = |k: f32| (k * cy + 0.5) as u8;
            if left == 1.0 && right == 1.0 {
                blit.span(y, b.x0, Span::Run(n, c(1.0)));
            } else if n <= 2 {
                blit.span(y, b.x0, Span::Mask(&[c(left), c(right)][..n]));
            } else {
                blit.span(y, b.x0, Span::Mask(&[c(left)]));
                blit.span(y, b.x0 + 1, Span::Run(n - 2, c(1.0)));
                blit.span(y, b.x1 - 1, Span::Mask(&[c(right)]));
            }
        }
    }

    pub fn fill_rrect(&mut self, r: &RRect, paint: &Paint) {
        if r.is_rect() {
            return self.fill_rect(r.rect, paint);
        }
        let path = r.to_path();
        let m = self.state.transform;
        let d = m.apply_rect(&r.rect);
        let (left, right) = (d.x.round(), d.right().round());
        let aligned = (d.x - left).abs() < 0.004 && (d.right() - right).abs() < 0.004;
        if !m.is_scale_translate() || !aligned || self.is_hidden(&r.rect) {
            return self.fill_path(&path, FillRule::NonZero, paint);
        }
        // Between the corners it is a plain rectangle.
        let [a, b, c, e] = r.radii.map(|s| s.h * m.d.abs());
        let (above, below) = if m.d > 0.0 { (a.max(b), c.max(e)) } else { (c.max(e), a.max(b)) };
        let y0 = (d.y + above).ceil();
        let y1 = (d.bottom() - below).floor().max(y0);
        self.shaded(paint, |c, s| {
            c.scratch.raster.begin();
            c.scratch.raster.path(&path, &m);
            c.sweep(FillRule::NonZero, s, i32::MIN, y0 as i32);
            c.fill_device_rect(Rect::from_edges(left, y0, right, y1), s);
            c.sweep(FillRule::NonZero, s, y1 as i32, i32::MAX);
        });
    }

    /// Fills the space between two shapes, one inside the other.
    pub fn fill_ring(&mut self, outer: &RRect, inner: &RRect, paint: &Paint) {
        let mut p = outer.to_path();
        if !inner.rect.is_empty() {
            p.extend(&inner.to_path(), &Transform::IDENTITY);
        }
        self.fill_path(&p, FillRule::EvenOdd, paint);
    }

    /// Fills everything within the clip.
    pub fn fill_all(&mut self, paint: &Paint) {
        self.shaded(paint, |c, s| c.fill_device_rect(c.state.clip.rect.to_rect(), s));
    }

    /// Draws the part `src` of an image into the rectangle `dst`.
    pub fn draw_image(&mut self, image: &Image, src: Rect, dst: Rect, sampling: Sampling) {
        if src.is_empty() || dst.is_empty() || (self.is_hidden(&dst) && !self.state.blend.affects_everything()) {
            return;
        }
        let whole = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
        let mut image = image.clone();
        let mut src = src;
        if src != whole {
            // Keeps the neighbours of the part from shining through.
            let r = src.round_out();
            image = image.crop(r.x0, r.y0, r.width() as u32, r.height() as u32);
            src = src.translate(-r.x0 as f32, -r.y0 as f32);
        }
        let transform = Transform::translate(dst.x, dst.y)
            .then_inner(&Transform::scale(dst.w / src.w, dst.h / src.h))
            .then_inner(&Transform::translate(-src.x, -src.y));
        let pattern = Pattern { image, transform, x: Extend::Pad, y: Extend::Pad, sampling };
        self.fill_rect(dst, &Paint::Pattern(pattern));
    }

    /// Paints through masks placed at whole device pixels, whatever the
    /// transform: glyphs, in particular.
    pub fn draw_masks<'m>(&mut self, masks: impl IntoIterator<Item = (&'m Mask, i32, i32)>, paint: &Paint) {
        self.shaded(paint, |c, s| {
            let Some((mut blit, _, clip)) = c.blit(s) else { return };
            for (m, dx, dy) in masks {
                let b = m.bounds.translate(dx, dy).intersect(&clip);
                if b.is_empty() {
                    continue;
                }
                let cut = (b.x0 - dx - m.bounds.x0) as usize..(b.x1 - dx - m.bounds.x0) as usize;
                for y in b.y0..b.y1 {
                    blit.span(y, b.x0, Span::Mask(&m.row(y - dy)[cut.clone()]));
                }
            }
        });
    }

    /// Paints a shadow, or everything except it if `inverted`.
    pub fn draw_shadow(&mut self, shadow: &Shadow, inverted: bool, paint: &Paint) {
        self.shaded(paint, |c, s| {
            let Some((mut blit, _, clip)) = c.blit(s) else { return };
            let b = shadow.bounds().intersect(&clip);
            if !inverted {
                for y in b.y0..b.y1 {
                    shadow.row(y, b.x0, b.x1, |x, span| blit.span(y, x, span));
                }
                return;
            }
            let mut flipped = Vec::new();
            for y in clip.y0..clip.y1 {
                if y < b.y0 || y >= b.y1 {
                    blit.span(y, clip.x0, Span::Run(clip.width() as usize, 255));
                    continue;
                }
                blit.span(y, clip.x0, Span::Run((b.x0 - clip.x0) as usize, 255));
                shadow.row(y, b.x0, b.x1, |x, span| match span {
                    Span::Run(n, k) => blit.span(y, x, Span::Run(n, 255 - k)),
                    Span::Mask(m) => {
                        flipped.clear();
                        flipped.extend(m.iter().map(|k| 255 - k));
                        blit.span(y, x, Span::Mask(&flipped));
                    }
                });
                blit.span(y, b.x1, Span::Run((clip.x1 - b.x1) as usize, 255));
            }
        });
    }

    /// Reads back a rectangle; what is outside of the bitmap is transparent.
    pub fn read(&self, x: i32, y: i32, w: u32, h: u32) -> Vec<u32> {
        let t = &self.targets[0];
        let mut out = vec![0; w as usize * h as usize];
        let area = IRect::new(x, y, x.saturating_add(w as i32), y.saturating_add(h as i32)).intersect(&t.bounds);
        for sy in area.y0..area.y1 {
            let from = (sy - t.bounds.y0) as usize * t.stride + (area.x0 - t.bounds.x0) as usize;
            let to = (sy - y) as usize * w as usize + (area.x0 - x) as usize;
            let n = area.width() as usize;
            out[to..to + n].copy_from_slice(&t.pixels.get()[from..from + n]);
        }
        out
    }

    /// Replaces a rectangle, regardless of clip, transform and blend mode.
    /// `part` limits the change to some of the pixels given.
    pub fn write(&mut self, x: i32, y: i32, w: u32, pixels: &[u32], part: IRect) {
        if w == 0 {
            return;
        }
        let t = &mut self.targets[0];
        let h = pixels.len() as u32 / w;
        let area = part.intersect(&IRect::sized(w, h)).translate(x, y).intersect(&t.bounds);
        let (b, stride) = (t.bounds, t.stride);
        if area.is_empty() {
            return;
        }
        let dst = t.pixels.get_mut();
        for dy in area.y0..area.y1 {
            let to = (dy - b.y0) as usize * stride + (area.x0 - b.x0) as usize;
            let from = (dy - y) as usize * w as usize + (area.x0 - x) as usize;
            let n = area.width() as usize;
            dst[to..to + n].copy_from_slice(&pixels[from..from + n]);
        }
    }
}

/// Draws a picture in horizontal strips on several threads. `draw` is called once
/// per strip with a canvas that covers only this strip of `area`.
pub fn render_parallel(
    pixels: &mut [u32],
    stride: usize,
    area: IRect,
    threads: usize,
    draw: impl Fn(&mut Canvas) + Sync,
) {
    let (w, h) = (area.width() as usize, area.height() as usize);
    if area.is_empty() || area.x0 < 0 || area.y0 < 0 || area.x1 as usize > stride {
        return;
    }
    let Some(rows) = pixels.get_mut(area.y0 as usize * stride..) else { return };
    // Threads are not worth starting for little work.
    let threads = threads.min(w * h / 40_000).max(1);
    let strip = if threads == 1 { h } else { h.div_ceil(threads * 4).max(16) };
    let len = rows.len().min(h * stride);
    let strips = rows[..len].chunks_mut(strip * stride).enumerate();
    let paint = |scratch: Scratch, (i, rows): (usize, &mut [u32])| {
        let y0 = area.y0 + (i * strip) as i32;
        let bounds = IRect::new(area.x0, y0, area.x1, (y0 + strip as i32).min(area.y1));
        let mut canvas = Canvas::borrowed(&mut rows[area.x0 as usize..], stride, bounds, scratch);
        draw(&mut canvas);
        canvas.finish()
    };
    if threads == 1 {
        let _ = strips.fold(Scratch::default(), paint);
        return;
    }
    let queue = std::sync::Mutex::new(strips);
    let work = || {
        let mut scratch = Scratch::default();
        loop {
            let next = queue.lock().map_or(None, |mut q| q.next());
            let Some(next) = next else { return };
            scratch = paint(scratch, next);
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(work);
        }
        work();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    const RED: Color = Color::new(1.0, 0.0, 0.0, 1.0);
    const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);

    fn at(c: &Canvas, x: usize, y: usize) -> u32 {
        c.pixels()[y * c.bounds().width() as usize + x]
    }

    #[test]
    fn rectangles() {
        let mut c = Canvas::new(8, 4);
        c.fill_rect(Rect::new(1.5, 1.0, 4.0, 2.0), &RED.into());
        assert_eq!((0..8).map(|x| at(&c, x, 1) >> 24).collect::<Vec<_>>(), [0, 128, 255, 255, 255, 128, 0, 0]);
        assert_eq!((at(&c, 3, 0), at(&c, 3, 3)), (0, 0));
        // The same through the rasteriser.
        let mut d = Canvas::new(8, 4);
        d.fill_path(&Path::from_rect(Rect::new(1.5, 1.0, 4.0, 2.0)), FillRule::NonZero, &RED.into());
        assert_eq!(c.pixels(), d.pixels());
    }

    #[test]
    fn rounded_rectangles() {
        for (r, scale) in [(Rect::new(3.0, 2.25, 20.0, 15.5), 1.0), (Rect::new(1.0, 1.0, 9.0, 6.0), 2.0)] {
            let shape = RRect::new(r, [Size::new(2.0, 1.0), Size::default(), Size::new(4.0, 3.0), Size::new(1.0, 5.0)]);
            let (mut c, mut d) = (Canvas::new(30, 20), Canvas::new(30, 20));
            for flip in [1.0, -1.0] {
                for c in [&mut c, &mut d] {
                    c.set_transform(Transform::new(
                        scale,
                        0.0,
                        0.0,
                        scale * flip,
                        0.0,
                        if flip < 0.0 { 20.0 } else { 0.0 },
                    ));
                }
                c.fill_rrect(&shape, &RED.with_alpha(0.5).into());
                d.fill_path(&shape.to_path(), FillRule::NonZero, &RED.with_alpha(0.5).into());
            }
            assert_eq!(c.pixels(), d.pixels());
        }
    }

    #[test]
    fn clips() {
        let mut c = Canvas::new(20, 20);
        c.save();
        c.clip_rrect(&RRect::uniform(Rect::new(0.0, 0.0, 20.0, 20.0), 10.0));
        c.clip_rect(Rect::new(0.0, 0.0, 10.0, 20.0));
        c.fill_all(&RED.into());
        c.restore();
        assert_eq!((at(&c, 0, 0), at(&c, 5, 10) >> 24, at(&c, 12, 10)), (0, 255, 0));
        c.save();
        c.clip_out(&RRect::uniform(Rect::new(2.0, 2.0, 16.0, 16.0), 0.0));
        c.fill_all(&BLUE.into());
        c.restore();
        assert_eq!((at(&c, 1, 1), at(&c, 5, 10)), (0xffff_0000, 0xff00_00ff));
    }

    #[test]
    fn layers() {
        let mut c = Canvas::new(4, 1);
        c.fill_all(&Color::WHITE.into());
        c.push_layer(Layer { alpha: 0.5, ..Layer::default() });
        c.fill_rect(Rect::new(0.0, 0.0, 2.0, 1.0), &RED.into());
        c.fill_rect(Rect::new(1.0, 0.0, 2.0, 1.0), &BLUE.into());
        c.pop_layer();
        // Overlapping shapes fade as one.
        assert_eq!(c.pixels(), [0xff7f_7fff, 0xffff_7f7f, 0xffff_7f7f, 0xffff_ffff]);
    }

    #[test]
    fn state_after_layers() {
        let mut c = Canvas::new(4, 4);
        c.translate(1.0, 1.0);
        c.push_layer(Layer::default());
        c.save();
        c.translate(1.0, 1.0);
        c.restore();
        assert_eq!(c.transform(), Transform::translate(1.0, 1.0));
        c.pop_layer();
        assert_eq!(c.transform(), Transform::translate(1.0, 1.0));
        c.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), &RED.into());
        assert_eq!(at(&c, 1, 1), 0xff00_00ff);
    }

    #[test]
    fn composite_modes() {
        let mut c = Canvas::new(3, 1);
        c.fill_rect(Rect::new(0.0, 0.0, 2.0, 1.0), &RED.into());
        c.set_blend(BlendMode::SourceIn);
        c.fill_rect(Rect::new(1.0, 0.0, 2.0, 1.0), &BLUE.into());
        // Source-in also removes what the shape does not touch.
        assert_eq!(c.pixels(), [0, 0xffff_0000, 0]);
    }

    #[test]
    fn snapshots_do_not_change() {
        let mut c = Canvas::new(1, 1);
        c.fill_all(&RED.into());
        let s = c.snapshot();
        c.fill_all(&BLUE.into());
        assert_eq!((s.pixels()[0], c.pixels()[0]), (0xff00_00ff, 0xffff_0000));
    }

    #[test]
    fn images() {
        let image = Image::new(2, 2, vec![0xff00_0001, 0xff00_0002, 0xff00_0003, 0xff00_0004]);
        let mut c = Canvas::new(4, 4);
        c.draw_image(&image, Rect::new(0.0, 0.0, 2.0, 2.0), Rect::new(1.0, 1.0, 2.0, 2.0), Sampling::Smooth);
        assert_eq!(c.read(0, 1, 4, 2), [0, 0xff00_0001, 0xff00_0002, 0, 0, 0xff00_0003, 0xff00_0004, 0]);
        c.clear();
        // Only the lower right pixel, enlarged.
        c.draw_image(&image, Rect::new(1.0, 1.0, 1.0, 1.0), Rect::new(0.0, 0.0, 4.0, 4.0), Sampling::Smooth);
        assert!(c.pixels().iter().all(|&p| p == 0xff00_0004));
    }

    #[test]
    fn strips_equal_the_whole() {
        let draw = |c: &mut Canvas| {
            c.fill_all(&Color::WHITE.into());
            let mut p = Path::new();
            p.ellipse(Rect::new(20.0, 10.0, 450.0, 400.0));
            c.fill_path(&p, FillRule::NonZero, &RED.into());
            c.save();
            c.clip_path(&p, FillRule::NonZero);
            let shape = Shape::Linear { from: pt(0.0, 0.0), to: pt(300.0, 200.0) };
            let stops = vec![Stop { at: 0.0, color: BLUE }, Stop { at: 1.0, color: BLUE.fade(0.1) }];
            c.fill_rect(Rect::new(5.0, 100.0, 460.0, 100.0), &Paint::Gradient(Arc::new(Gradient::new(shape, stops))));
            c.restore();
            c.push_layer(Layer { filters: vec![Filter::Blur(6.0)], alpha: 0.7, ..Layer::default() });
            c.stroke_path(&p, &Stroke::new(20.0), &BLUE.into());
            c.pop_layer();
        };
        let (w, h) = (500, 420);
        let mut one = vec![0; w * h];
        render_parallel(&mut one, w, IRect::sized(w as u32, h as u32), 1, draw);
        let mut many = vec![0; w * h];
        render_parallel(&mut many, w, IRect::sized(w as u32, h as u32), 4, draw);
        assert!(one == many);
        // A part of the picture leaves the rest alone.
        let mut part = vec![7; w * h];
        render_parallel(&mut part, w, IRect::new(10, 20, 300, 330), 4, draw);
        for (i, (p, q)) in part.iter().zip(&one).enumerate() {
            let inside = (10..300).contains(&(i % w)) && (20..330).contains(&(i / w));
            assert_eq!(*p, if inside { *q } else { 7 }, "{} {}", i % w, i / w);
        }
    }
}
