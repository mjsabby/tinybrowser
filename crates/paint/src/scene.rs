//! A list of everything that is drawn for a page, in device pixels. It can be drawn in
//! strips by several threads, compared with an earlier one to find out which part of the
//! window is different, and asked what is at a point.

use std::sync::Arc;
use tb_dom::NodeId;
use tb_gfx::path::FillRule;
use tb_gfx::{
    BlendMode, Canvas, Color, Filter, IRect, Image, Layer, Paint, Path, Point, RRect, Rect, Sampling, Shadow, Stroke,
    Transform, render_parallel,
};
use tb_layout::BoxId;
use tb_text::GlyphImage;

/// Which part of the window is visible, and the transform of what is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub transform: Transform,
    pub clip: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect(Rect),
    Round(RRect),
    Path(Path, FillRule),
}

impl Shape {
    fn apply(&self, c: &mut Canvas) {
        match self {
            Shape::Rect(r) => c.clip_rect(*r),
            Shape::Round(r) => c.clip_rrect(r),
            Shape::Path(p, rule) => c.clip_path(p, *rule),
        }
    }
    pub fn bounds(&self) -> Rect {
        match self {
            Shape::Rect(r) => *r,
            Shape::Round(r) => r.rect,
            Shape::Path(p, _) => p.bounds(),
        }
    }
    pub fn contains(&self, p: Point) -> bool {
        match self {
            Shape::Rect(r) => r.contains(p),
            Shape::Round(r) => r.contains(p),
            Shape::Path(path, rule) => path.contains(p, *rule),
        }
    }
}

/// The intersection of a rectangle and shapes, each with a transform of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub rect: Rect,
    pub shapes: Vec<(Transform, Arc<Shape>)>,
}

/// Several operations that are combined before they are put on what is below.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub alpha: f32,
    pub blend: BlendMode,
    pub filters: Vec<Filter>,
    pub clip: Option<Arc<Shape>>,
    /// The index of the operation that ends it.
    pub end: u32,
    /// The pixels of everything in it, also of what is cut off by the clip.
    pub extent: IRect,
}

impl Default for Group {
    fn default() -> Group {
        Group {
            alpha: 1.0,
            blend: BlendMode::SourceOver,
            filters: Vec::new(),
            clip: None,
            end: 0,
            extent: IRect::default(),
        }
    }
}

impl Group {
    /// Whether it makes no difference.
    pub fn is_plain(&self) -> bool {
        self.alpha == 1.0 && self.blend == BlendMode::SourceOver && self.filters.is_empty() && self.clip.is_none()
    }
}

/// The picture of a glyph and the pixel it belongs at.
pub type Placed = (Arc<GlyphImage>, i32, i32);

#[derive(Clone, Debug)]
pub enum Draw {
    Rect(Rect, Paint),
    Round(RRect, Paint),
    /// Between two rounded rectangles.
    Ring(RRect, RRect, Paint),
    Path(Arc<Path>, FillRule, Paint),
    Image(Image, Rect, Rect, Sampling),
    /// The blurred shape outside of another one.
    Shadow(Shadow, RRect, Color),
    /// The same inside of it, with everything around the shape in the shadow.
    Inset(Shadow, RRect, Color),
    Glyphs(Arc<Vec<Placed>>, Paint),
    Push(Group),
    Pop,
    Backdrop(Vec<Filter>, RRect),
}

impl PartialEq for Draw {
    fn eq(&self, other: &Draw) -> bool {
        match (self, other) {
            (Draw::Rect(a, p), Draw::Rect(b, q)) => a == b && p == q,
            (Draw::Round(a, p), Draw::Round(b, q)) => a == b && p == q,
            (Draw::Ring(a, c, p), Draw::Ring(b, d, q)) => a == b && c == d && p == q,
            (Draw::Path(a, r, p), Draw::Path(b, s, q)) => r == s && p == q && (Arc::ptr_eq(a, b) || a == b),
            (Draw::Image(a, c, d, s), Draw::Image(b, e, f, t)) => a == b && c == e && d == f && s == t,
            (Draw::Shadow(a, c, p), Draw::Shadow(b, d, q)) => a == b && c == d && p == q,
            (Draw::Inset(a, c, p), Draw::Inset(b, d, q)) => a == b && c == d && p == q,
            (Draw::Glyphs(a, p), Draw::Glyphs(b, q)) => {
                let same = |(a, b): (&Placed, &Placed)| a.1 == b.1 && a.2 == b.2 && Arc::ptr_eq(&a.0, &b.0);
                p == q && a.len() == b.len() && a.iter().zip(b.iter()).all(same)
            }
            // The end of a group moves if there is something new in it.
            (Draw::Push(a), Draw::Push(b)) => {
                a.alpha == b.alpha && a.blend == b.blend && a.filters == b.filters && a.clip == b.clip
            }
            (Draw::Pop, Draw::Pop) => true,
            (Draw::Backdrop(a, c), Draw::Backdrop(b, d)) => a == b && c == d,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Op {
    pub state: u32,
    /// The pixels that it can change.
    pub bounds: IRect,
    pub draw: Draw,
}

impl Op {
    /// The pixels that can be different without it.
    fn reach(&self) -> IRect {
        match &self.draw {
            Draw::Push(g) if !g.extent.is_empty() => self.bounds.union(&g.extent),
            _ => self.bounds,
        }
    }
}

/// Where a hit takes place within an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// Anywhere in a box.
    Box,
    /// In a line of text of a box.
    Text,
    ScrollbarX,
    ScrollbarY,
    /// The corner with which a box can be resized.
    Corner,
}

/// An area that belongs to an element.
#[derive(Clone, Debug)]
pub struct Target {
    pub state: u32,
    pub shape: Shape,
    pub node: NodeId,
    pub id: BoxId,
    pub spot: Spot,
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub ops: Vec<Op>,
    pub states: Vec<State>,
    pub clips: Vec<Clip>,
    /// What can be hit, from the back to the front.
    pub targets: Vec<Target>,
    /// Shapes that keep the pointer from getting to what is inside of a group.
    pub(crate) hidden: Vec<(std::ops::Range<u32>, Transform, Arc<Shape>)>,
}

const NONE: u32 = u32::MAX;

impl Scene {
    /// Draws the part within `area` over what is there.
    pub fn render(&self, pixels: &mut [u32], stride: usize, area: IRect, threads: usize) {
        let see_through = |o: &Op| matches!(o.draw, Draw::Backdrop(..)) && o.bounds.intersects(&area);
        // These need pixels from beyond the strip that they are in.
        let threads = if self.ops.iter().any(see_through) { 1 } else { threads };
        render_parallel(pixels, stride, area, threads, |c| self.draw(c));
    }

    /// Draws everything within the bounds of a canvas.
    pub fn draw(&self, c: &mut Canvas) {
        // The pixels that count, which are more within filters.
        let mut area = c.clip_bounds();
        let mut outer = Vec::new();
        let base = c.transform();
        let mut current = NONE;
        let mut i = 0;
        c.save();
        while let Some(op) = self.ops.get(i) {
            i += 1;
            let is_hidden = !op.bounds.intersects(&area);
            match &op.draw {
                Draw::Push(g) if is_hidden => i = g.end as usize + 1,
                Draw::Push(g) => {
                    c.restore();
                    c.save();
                    c.set_transform(base.then_inner(&self.states[op.state as usize].transform));
                    if let Some(s) = &g.clip {
                        s.apply(c);
                    }
                    c.push_layer(Layer { bounds: None, alpha: g.alpha, blend: g.blend, filters: g.filters.clone() });
                    outer.push(std::mem::replace(&mut area, c.clip_bounds()));
                    c.save();
                    current = NONE;
                }
                Draw::Pop => {
                    c.restore();
                    c.pop_layer();
                    area = outer.pop().unwrap_or(area);
                    c.restore();
                    c.save();
                    current = NONE;
                }
                _ if is_hidden => {}
                draw => {
                    if op.state != current {
                        c.restore();
                        c.save();
                        self.enter(c, &base, op.state);
                        current = op.state;
                    }
                    draw_one(c, draw);
                }
            }
        }
        c.restore();
    }

    fn enter(&self, c: &mut Canvas, base: &Transform, state: u32) {
        let s = &self.states[state as usize];
        let clip = &self.clips[s.clip as usize];
        c.set_transform(*base);
        c.clip_rect(clip.rect);
        for (m, shape) in &clip.shapes {
            c.set_transform(base.then_inner(m));
            shape.apply(c);
        }
        c.set_transform(base.then_inner(&s.transform));
    }

    /// The areas in which this scene looks different from another one. Few of them, which
    /// may be larger than necessary.
    pub fn differences(&self, old: &Scene) -> Vec<IRect> {
        let same = |a: &Op, b: &Op| {
            a.bounds == b.bounds
                && a.draw == b.draw
                && self.states[a.state as usize].transform == old.states[b.state as usize].transform
                && self.clip_of(a) == old.clip_of(b)
        };
        let mut dirty: Vec<IRect> = Vec::new();
        let (a, b) = (&self.ops[..], &old.ops[..]);
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if same(&a[i], &b[j]) {
                (i, j) = (i + 1, j + 1);
                continue;
            }
            // Looks for the next pair that is the same again.
            const FAR: usize = 48;
            let found = (1..=FAR).find_map(|d| {
                (0..=d).map(|k| (k, d - k)).find(|&(k, l)| {
                    let (x, y) = (a.get(i + k), b.get(j + l));
                    x.zip(y).is_some_and(|(x, y)| same(x, y))
                })
            });
            let (k, l) = found.unwrap_or((a.len() - i, b.len() - j));
            // From the end instead, as the rest is often the same.
            let (k, l) = match found {
                Some(d) => d,
                None => {
                    let n = a[i..].iter().rev().zip(b[j..].iter().rev()).take_while(|(x, y)| same(x, y)).count();
                    (k - n, l - n)
                }
            };
            dirty.extend(a[i..i + k].iter().chain(&b[j..j + l]).map(Op::reach));
            (i, j) = (i + k, j + l);
        }
        dirty.extend(a[i..].iter().chain(&b[j..]).map(Op::reach));
        dirty.retain(|r| !r.is_empty());
        // Effects reach further than what is drawn in them.
        for o in self.ops.iter().chain(&old.ops) {
            let reach = match &o.draw {
                Draw::Push(g) if !g.filters.is_empty() => 0,
                Draw::Backdrop(f, _) => margin(f, 1.0) * 2,
                _ => continue,
            };
            if dirty.iter().any(|d| d.intersects(&o.bounds.inflate(reach))) {
                dirty.push(o.bounds.inflate(reach));
            }
        }
        merge(dirty)
    }

    fn clip_of(&self, op: &Op) -> &Clip {
        &self.clips[self.states[op.state as usize].clip as usize]
    }

    /// What is at a point, from the front to the back.
    pub fn hits(&self, p: Point) -> impl Iterator<Item = &Target> + '_ {
        let all = self.targets.iter().enumerate().rev();
        all.filter(move |(i, t)| {
            let inside = |m: &Transform, s: &Shape| m.invert().is_some_and(|back| s.contains(back.apply(p)));
            let s = &self.states[t.state as usize];
            let clip = &self.clips[s.clip as usize];
            clip.rect.contains(p)
                && inside(&s.transform, &t.shape)
                && clip.shapes.iter().all(|(m, s)| inside(m, s))
                && !self.hidden.iter().any(|(r, m, s)| r.contains(&(*i as u32)) && !inside(m, s))
        })
        .map(|(_, t)| t)
    }
}

/// How far filters reach beyond what they are applied to.
pub fn margin(filters: &[Filter], scale: f32) -> i32 {
    filters.iter().map(|f| f.margin(scale)).sum()
}

/// Joins areas that touch or are too many.
fn merge(mut all: Vec<IRect>) -> Vec<IRect> {
    all.sort_unstable_by_key(|r| (r.y0, r.x0));
    let mut out: Vec<IRect> = Vec::new();
    for r in all {
        let cost = |o: &IRect| o.union(&r).area() as i64 - o.area() as i64 - r.area() as i64;
        match out.iter_mut().min_by_key(|o| cost(o)) {
            Some(o) if cost(o) <= 10_000 => *o = o.union(&r),
            _ => out.push(r),
        }
        if out.len() > 6 {
            let last = out.pop().unwrap_or_default();
            if let Some(o) = out.iter_mut().min_by_key(|o| o.union(&last).area()) {
                *o = o.union(&last);
            }
        }
    }
    // Areas that overlap now would be drawn twice.
    let mut i = 0;
    while i < out.len() {
        match (i + 1..out.len()).find(|j| out[i].intersects(&out[*j])) {
            Some(j) => {
                let other = out.swap_remove(j);
                out[i] = out[i].union(&other);
                i = 0;
            }
            None => i += 1,
        }
    }
    out
}

fn draw_one(c: &mut Canvas, draw: &Draw) {
    match draw {
        Draw::Rect(r, p) => c.fill_rect(*r, p),
        Draw::Round(r, p) => c.fill_rrect(r, p),
        Draw::Ring(a, b, p) => c.fill_ring(a, b, p),
        Draw::Path(path, rule, p) => c.fill_path(path, *rule, p),
        Draw::Image(image, from, to, s) => c.draw_image(image, *from, *to, *s),
        Draw::Shadow(s, around, color) => {
            c.save();
            c.clip_out(around);
            c.draw_shadow(s, false, &Paint::Color(*color));
            c.restore();
        }
        Draw::Inset(s, within, color) => {
            c.save();
            c.clip_rrect(within);
            c.draw_shadow(s, true, &Paint::Color(*color));
            c.restore();
        }
        Draw::Glyphs(all, p) => {
            let masks = all.iter().filter_map(|(g, x, y)| match &**g {
                GlyphImage::Mask(m) => Some((m, *x, *y)),
                _ => None,
            });
            c.draw_masks(masks, p);
            for (g, x, y) in all.iter() {
                let GlyphImage::Color(g) = &**g else { continue };
                // They come in pixels already.
                let m = c.transform();
                let (w, h) = (g.image.width() as f32, g.image.height() as f32);
                c.set_transform(Transform::IDENTITY);
                let to = Rect::new((x + g.x) as f32, (y + g.y) as f32, w, h);
                let alpha = c.alpha();
                if let Paint::Color(p) = p {
                    c.set_alpha(alpha * p.a);
                }
                c.draw_image(&g.image, Rect::new(0.0, 0.0, w, h), to, Sampling::Pixelated);
                c.set_alpha(alpha);
                c.set_transform(m);
            }
        }
        Draw::Backdrop(filters, shape) => {
            c.save();
            c.clip_rrect(shape);
            c.filter_backdrop(filters);
            c.restore();
        }
        Draw::Push(_) | Draw::Pop => {}
    }
}

// ---- building ----------------------------------------------------------------------------

/// Adds operations to a scene.
pub struct Builder {
    pub scene: Scene,
    /// Groups that are open.
    open: Vec<usize>,
    /// The part of the window that is of interest.
    pub area: IRect,
    /// The same with what filters can move into it.
    limit: IRect,
    state: State,
    /// The index of the state in the scene if it is there already.
    known: Option<u32>,
}

impl Builder {
    pub fn new(area: IRect) -> Builder {
        Builder::with_spill(area, 0)
    }

    /// Keeps what is drawn up to `spill` pixels outside.
    pub fn with_spill(area: IRect, spill: i32) -> Builder {
        let limit = area.inflate(spill);
        let clip = Clip { rect: limit.to_rect(), shapes: Vec::new() };
        let scene = Scene { clips: vec![clip], ..Scene::default() };
        let state = State { transform: Transform::IDENTITY, clip: 0 };
        Builder { scene, open: Vec::new(), area, limit, state, known: None }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn set(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.known = None;
        }
    }

    pub fn set_transform(&mut self, transform: Transform) {
        self.set(State { transform, ..self.state });
    }

    fn state_index(&mut self) -> u32 {
        *self.known.get_or_insert_with(|| {
            self.scene.states.push(self.state);
            self.scene.states.len() as u32 - 1
        })
    }

    /// Adds a clip within another one and returns its index.
    pub fn clip(&mut self, outer: u32, m: &Transform, shape: Shape) -> u32 {
        let from = &self.scene.clips[outer as usize];
        let bounds = m.apply_rect(&shape.bounds());
        let mut clip = Clip { rect: from.rect.intersect(&bounds), shapes: from.shapes.clone() };
        if !(matches!(shape, Shape::Rect(_)) && m.is_scale_translate()) {
            clip.shapes.push((*m, Arc::new(shape)));
        }
        if clip == *from {
            return outer;
        }
        self.scene.clips.push(clip);
        self.scene.clips.len() as u32 - 1
    }

    pub fn clip_rect(&self) -> Rect {
        self.scene.clips[self.state.clip as usize].rect
    }

    /// Whether nothing in there can be seen.
    pub fn is_hidden(&self, r: &Rect) -> bool {
        self.pixels(r).is_empty()
    }

    fn pixels(&self, r: &Rect) -> IRect {
        let r = self.state.transform.apply_rect(r).intersect(&self.clip_rect());
        if r.is_empty() { IRect::default() } else { r.round_out().intersect(&self.limit) }
    }

    /// Adds an operation that draws within `bounds`.
    pub fn add(&mut self, bounds: &Rect, draw: Draw) {
        // Edges are blended with what is around.
        let bounds = self.pixels(&bounds.inflate(1e-3, 1e-3));
        self.push(bounds, draw);
    }

    /// The same for bounds in pixels.
    pub fn add_pixels(&mut self, bounds: IRect, draw: Draw) {
        self.push(bounds.intersect(&self.clip_rect().round_out()).intersect(&self.limit), draw);
    }

    fn push(&mut self, bounds: IRect, draw: Draw) {
        if !bounds.is_empty() {
            let state = self.state_index();
            self.scene.ops.push(Op { state, bounds, draw });
        }
    }

    pub fn rect(&mut self, r: Rect, p: Paint) {
        self.add(&r, Draw::Rect(r, p));
    }

    pub fn round(&mut self, r: RRect, p: Paint) {
        let draw = if r.is_rect() { Draw::Rect(r.rect, p) } else { Draw::Round(r, p) };
        self.add(&r.rect, draw);
    }

    pub fn path(&mut self, path: Path, rule: FillRule, p: Paint) {
        self.add(&path.bounds(), Draw::Path(Arc::new(path), rule, p));
    }

    pub fn stroke(&mut self, path: &Path, stroke: &Stroke, p: Paint) {
        let outline = stroke.outline(path, self.state.transform.max_scale());
        self.path(outline, FillRule::NonZero, p);
    }

    /// Starts a group. Returns what `end` needs.
    pub fn begin(&mut self, group: Group) -> usize {
        let state = self.state_index();
        self.scene.ops.push(Op { state, bounds: IRect::default(), draw: Draw::Push(group) });
        self.open.push(self.scene.ops.len() - 1);
        self.scene.targets.len()
    }

    /// Ends the group that was started last.
    pub fn end(&mut self, first_target: usize) {
        let Some(start) = self.open.pop() else { return };
        let end = self.scene.ops.len();
        let mut bounds = IRect::default();
        let mut i = start + 1;
        while i < end {
            let o = &self.scene.ops[i];
            i += 1;
            if let Draw::Push(g) = &o.draw {
                i = g.end as usize + 1;
                if g.blend.affects_everything() {
                    continue;
                }
            }
            bounds = if bounds.is_empty() { o.bounds } else { bounds.union(&o.bounds) };
        }
        let state = self.scene.ops[start].state;
        let m = self.scene.states[state as usize].transform;
        let op = &mut self.scene.ops[start];
        let Draw::Push(g) = &mut op.draw else { return };
        g.end = end as u32;
        g.extent = bounds.intersect(&self.area);
        bounds = bounds.inflate(margin(&g.filters, m.max_scale()));
        if let Some(s) = &g.clip {
            bounds = bounds.intersect(&m.apply_rect(&s.bounds()).round_out());
            let range = first_target as u32..self.scene.targets.len() as u32;
            if !range.is_empty() {
                self.scene.hidden.push((range, m, s.clone()));
            }
        }
        // What it does not draw on is erased by a mask.
        bounds = if g.blend.affects_everything() { self.limit } else { bounds.intersect(&self.limit) };
        op.bounds = bounds;
        if bounds.is_empty() {
            // Nothing in there is visible.
            self.scene.ops.truncate(start);
            return;
        }
        self.scene.ops.push(Op { state, bounds, draw: Draw::Pop });
    }

    pub fn target(&mut self, shape: Shape, node: NodeId, id: BoxId, spot: Spot) {
        if !self.is_hidden(&shape.bounds()) {
            let state = self.state_index();
            self.scene.targets.push(Target { state, shape, node, id, spot });
        }
    }
}
