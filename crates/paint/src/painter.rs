//! Walks over the boxes of a page in the order in which they are painted.

use crate::border::native;
use crate::geometry::Geometry;
use crate::scene::{Builder, Draw, Group, Scene, Shape, Spot, State};
use crate::stack::{Stack, Which};
use crate::svg::Shapes;
use crate::text::Lines;
use std::collections::HashMap;
use std::rc::Rc;
use tb_css::color::{CssColor, SystemColor};
use tb_css::length::Length;
use tb_css::properties::Style;
use tb_css::selector::Pseudo;
use tb_css::styler::Styler;
use tb_css::types::paint::{self as css, ClipPath, CssGradient, FilterOp, ShapeRadius};
use tb_css::types::{
    BoxArea, EmptyCells, Interactivity, MaskComposite, ObjectFit, Overflow, PointerEvents, Resize, Visibility,
};
use tb_dom::{Atom, NodeId};
use tb_gfx::path::FillRule;
use tb_gfx::{BlendMode, Color, Filter, IRect, Image, Paint, Path, RRect, Rect, Sampling, Shadow, Size, Transform, pt};
use tb_layout::tree::Symbol;
use tb_layout::{BoxId, Fragment, Kind, Natural, Part, Place};
use tb_text::GlyphCache;

/// How a handle for scrolling looks at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Hidden,
    Idle,
    Hovered,
    Pressed,
}

/// What only the application or the document around knows.
pub trait Source {
    /// The natural size of an image.
    fn image_size(&self, url: &str) -> Option<Natural>;
    /// An image to be shown with this size in pixels.
    fn image(&self, url: &str, w: f32, h: f32) -> Option<Image>;
    /// Paints an element that is not made of boxes into an area in device pixels.
    fn replaced(&self, p: &mut Painter, id: BoxId, area: Rect);
    /// The part of a text that is selected.
    fn selected(&self, _node: NodeId) -> Option<(u32, u32)> {
        None
    }
    fn handle(&self, _node: NodeId, _vertical: bool) -> Handle {
        Handle::Idle
    }
    /// Device pixels for a CSS pixel.
    fn pixel_ratio(&self) -> f32 {
        1.0
    }
    /// Elements on top of all others, such as dialogs.
    fn top_layer(&self) -> &[NodeId] {
        &[]
    }
}

/// Things that take a while to compute and are needed again for the next picture.
#[derive(Default)]
pub struct Cache {
    pub glyphs: GlyphCache,
    pub(crate) shapes: Shapes,
    shadows: HashMap<[u32; 13], (Shadow, bool)>,
    /// Pictures of gradients that are repeated.
    pub(crate) tiles: Vec<(Tile, Image, bool)>,
}

#[derive(Clone)]
pub(crate) struct Tile {
    pub gradient: Rc<CssGradient>,
    pub size: (u32, u32),
    pub current: Color,
}

impl Cache {
    /// The blurred shape in device pixels.
    pub(crate) fn shadow(&mut self, shape: &RRect, sigma: f32) -> Shadow {
        // The same shape a number of pixels away has the same shadow.
        let (x, y) = (shape.rect.x.floor(), shape.rect.y.floor());
        let r = shape.translate(-x, -y);
        let [a, b, c, d] = r.radii;
        let key = [r.rect.x, r.rect.y, r.rect.w, r.rect.h, sigma, a.w, a.h, b.w, b.h, c.w, c.h, d.w, d.h];
        let entry = self.shadows.entry(key.map(f32::to_bits)).or_insert_with(|| (Shadow::new(&r, sigma), true));
        entry.1 = true;
        entry.0.moved(x as i32, y as i32)
    }

    /// Drops what has not been used since the last time.
    fn clean(&mut self) {
        self.shadows.retain(|_, s| std::mem::take(&mut s.1));
        self.tiles.retain_mut(|t| std::mem::take(&mut t.2));
        self.shapes.clean();
    }
}

pub struct Painter<'a> {
    pub geo: &'a Geometry<'a>,
    pub styler: &'a Styler,
    pub source: &'a dyn Source,
    pub out: Builder,
    pub cache: &'a mut Cache,
    stack: &'a Stack,
    /// The clips of boxes and of what is in them.
    clips: Vec<Option<(u32, u32)>>,
    /// Boxes with handles for scrolling that are not painted yet.
    bars: Vec<BoxId>,
    outlines: Vec<(State, RRect, Rc<Style>)>,
    /// Paints text in black, to use its shape only.
    pub(crate) stencil: bool,
}

/// Paints everything within `area` of the window. `base` is what is behind the page.
pub fn paint(
    geo: &Geometry,
    styler: &Styler,
    source: &dyn Source,
    cache: &mut Cache,
    area: IRect,
    base: Color,
) -> Scene {
    let stack = Stack::new(&geo.layout.tree, source.top_layer());
    let mut p = Painter {
        geo,
        styler,
        source,
        out: Builder::with_spill(area, (stack.spill * geo.scale).ceil() as i32),
        cache,
        stack: &stack,
        clips: Vec::new(),
        bars: Vec::new(),
        outlines: Vec::new(),
        stencil: false,
    };
    if !base.is_transparent() {
        p.out.rect(area.to_rect(), base.into());
    }
    p.canvas(area.to_rect());
    p.layer(0);
    let scene = p.out.scene;
    cache.clean();
    scene
}

/// Paints something that lies on top of the page.
pub fn paint_over(
    geo: &Geometry,
    styler: &Styler,
    source: &dyn Source,
    cache: &mut Cache,
    area: IRect,
    f: impl FnOnce(&mut Painter),
) -> Scene {
    let stack = Stack::default();
    let mut p = Painter {
        geo,
        styler,
        source,
        out: Builder::new(area),
        cache,
        stack: &stack,
        clips: Vec::new(),
        bars: Vec::new(),
        outlines: Vec::new(),
        stencil: false,
    };
    f(&mut p);
    p.out.scene
}

impl<'a> Painter<'a> {
    pub fn scale(&self) -> f32 {
        self.geo.scale
    }

    /// Whether an element is painted for a dark background.
    pub fn is_dark(&self, style: &Style) -> bool {
        style.ink.color_scheme.is_dark(self.styler.device().dark)
    }

    pub fn system_color(&self, style: &Style, c: SystemColor) -> Color {
        c.color(self.is_dark(style))
    }

    /// A sheet on top of everything else, with a thin border and a shadow, in device pixels.
    pub fn panel(&mut self, r: Rect, radius: f32, fill: Color, border: Color) {
        let k = self.scale();
        let shape = RRect::uniform(r, radius);
        let shadow = self.cache.shadow(&shape.translate(0.0, 2.0 * k), 5.0 * k);
        self.out.add_pixels(shadow.bounds(), Draw::Shadow(shadow, shape, Color::BLACK.with_alpha(0.28)));
        self.out.round(shape, border.into());
        let w = k.round().max(1.0);
        self.out.round(shape.inset(w, w, w, w), fill.into());
    }

    // ---- where things are ----------------------------------------------------------------

    /// The clip of a box and that of its content.
    fn clips(&mut self, id: BoxId) -> (u32, u32) {
        if let Some(Some(c)) = self.clips.get(id.index()) {
            return *c;
        }
        let own = match self.geo.layout.placed(id) {
            Some(p) if id != BoxId::VIEW => self.clips(p.parent).1,
            _ => 0,
        };
        let inner = if id != BoxId::VIEW && self.geo.clips(id) { self.overflow_clip(id, own) } else { own };
        if self.clips.len() <= id.index() {
            self.clips.resize(id.index() + 1, None);
        }
        self.clips[id.index()] = Some((own, inner));
        (own, inner)
    }

    fn overflow_clip(&mut self, id: BoxId, outer: u32) -> u32 {
        let Some(p) = self.geo.layout.placed(id) else { return outer };
        let style = &self.geo.layout.tree.get(id).style;
        let border = self.shape_of(id, style);
        let [t, r, b, l] = self.sides(p.fragment.border);
        let mut inner = border.inset(t, r, b, l);
        // Only one direction may be cut off.
        let far = 1e6;
        if style.boxes.overflow_x == Overflow::Visible {
            inner = RRect { rect: Rect::new(-far, inner.rect.y, far * 2.0, inner.rect.h), radii: Default::default() };
        }
        if style.boxes.overflow_y == Overflow::Visible {
            inner = RRect { rect: Rect::new(inner.rect.x, -far, inner.rect.w, far * 2.0), radii: Default::default() };
        }
        let m = self.geo.of(id).m;
        self.out.clip(outer, &m, if inner.is_rect() { Shape::Rect(inner.rect) } else { Shape::Round(inner) })
    }

    pub(crate) fn sides(&self, s: tb_layout::Sides) -> [f32; 4] {
        [s.top, s.right, s.bottom, s.left].map(|v| v.f() * self.scale())
    }

    /// Prepares for painting a box, or what is in it.
    fn enter(&mut self, id: BoxId, inside: bool) {
        let c = self.clips(id);
        self.out.set(State { transform: self.geo.of(id).m, clip: if inside { c.1 } else { c.0 } });
    }

    /// An area of a box on whole pixels.
    pub fn snapped(&self, id: BoxId, area: tb_layout::Area) -> Rect {
        let (at, k) = (self.geo.of(id).at, self.scale());
        snap(area.rect().scale(k).translate(at.x, at.y))
    }

    /// The border of a box with its round corners.
    pub fn shape_of(&self, id: BoxId, style: &Style) -> RRect {
        let Some(p) = self.geo.layout.placed(id) else { return RRect::uniform(Rect::default(), 0.0) };
        let area = p.fragment.table.as_ref().map_or(p.fragment.area(), |t| t.area);
        self.rounded(self.snapped(id, area), style)
    }

    pub(crate) fn rounded(&self, r: Rect, style: &Style) -> RRect {
        let (e, k) = (&style.edge, self.scale());
        let radius = |c: &css::Radius| Size::new(c.0.resolve(r.w / k) * k, c.1.resolve(r.h / k) * k);
        RRect::new(r, [&e.top_left, &e.top_right, &e.bottom_right, &e.bottom_left].map(radius))
    }

    /// Whether neither a box nor anything in the flow inside of it can be seen.
    fn is_far(&mut self, id: BoxId, f: &Fragment) -> bool {
        self.enter(id, false);
        let mut area = f.area().rect();
        let o = f.overflow.rect();
        let k = self.scale();
        let s = self.geo.scrolled(id);
        area = area.union(&o.translate(-s.x / k, -s.y / k));
        let at = self.geo.of(id).at;
        let reach = self.stack.reach + 1.0;
        self.out.is_hidden(&area.inflate(reach, reach).scale(k).translate(at.x, at.y))
    }

    // ---- layers --------------------------------------------------------------------------

    fn layer(&mut self, i: u32) {
        let stack = self.stack;
        let l = &stack.layers[i as usize];
        let (id, within) = match l.which {
            Which::Box(b) => (b, None),
            Which::Inline(b, i) => (b, Some(i)),
        };
        let tree = &self.geo.layout.tree;
        let n = tree.get(id);
        let Some(placed) = &n.placed else { return };
        let style = match (within, &n.inline) {
            (Some(i), Some(inline)) => &inline.boxes[i as usize].style,
            _ => &n.style,
        };
        self.enter(id, within.is_some());
        let state = self.out.state();
        let depth = self.outlines.len();
        if within.is_none() {
            self.backdrop(id, n.node);
            if l.below.is_empty() && l.above.is_empty() && id != BoxId::VIEW && self.is_far(id, &placed.fragment) {
                return;
            }
        }
        // The area that effects refer to.
        let border = match within {
            None => self.shape_of(id, style),
            Some(i) => self.rounded(self.inline_area(id, i), style),
        };
        self.out.set(state);
        let group = if id == BoxId::VIEW { Group::default() } else { self.group(style, &border, &placed.fragment) };
        if !style.effects.backdrop.0.is_empty() {
            let filters = self.filters(&style.effects.backdrop.0, style);
            self.out.add(&border.rect, Draw::Backdrop(filters, border));
        }
        let first = (!group.is_plain() || has_mask(style)).then(|| self.out.begin(group));
        let outer_bars = std::mem::take(&mut self.bars);
        if within.is_none() {
            self.decorate(id);
        }
        for c in &l.below {
            self.layer(*c);
        }
        match within {
            None => self.contents(id),
            Some(_) => self.lines_of(id, within),
        }
        self.finish_outlines(depth);
        let keeps = id == BoxId::VIEW || !l.above.is_empty() || first.is_some();
        for (n, c) in l.above.iter().enumerate() {
            self.finish_bars(&l.above[n..]);
            self.layer(*c);
        }
        if keeps {
            self.finish_bars(&[]);
        }
        self.bars.splice(0..0, outer_bars);
        if let Some(first) = first {
            self.out.set(state);
            if has_mask(style) {
                self.mask(style, &border, &placed.fragment);
            }
            self.out.set(state);
            self.out.end(first);
        }
    }

    /// Covers the window behind an element on top of all others.
    fn backdrop(&mut self, id: BoxId, node: NodeId) {
        let is_top = self.source.top_layer().contains(&node) && self.geo.layout.tree.place(node) == Place::Box(id);
        let Some(style) = self.styler.generated(node, Pseudo::Backdrop).filter(|_| is_top) else { return };
        let state = self.out.state();
        let area = self.out.area.to_rect();
        self.out.set(State { transform: Transform::IDENTITY, clip: 0 });
        if !style.effects.backdrop.0.is_empty() {
            let filters = self.filters(&style.effects.backdrop.0, style);
            self.out.add(&area, Draw::Backdrop(filters, RRect::uniform(area, 0.0)));
        }
        let first = (style.effects.opacity < 1.0)
            .then(|| self.out.begin(Group { alpha: style.effects.opacity, ..Group::default() }));
        self.background(style, &RRect::uniform(area, 0.0), [0.0; 4], [0.0; 4], false);
        if let Some(first) = first {
            self.out.end(first);
        }
        self.out.target(Shape::Rect(area), node, id, Spot::Box);
        self.out.set(state);
    }

    /// The smallest rectangle around all parts of an inline element.
    fn inline_area(&self, id: BoxId, index: u32) -> Rect {
        let n = self.geo.layout.tree.get(id);
        let lines = n.placed.iter().flat_map(|p| &p.fragment.lines);
        let areas = lines.flat_map(|l| &l.items).filter_map(|i| match i {
            tb_layout::LineItem::Box { index: i, area, .. } if *i == index => Some(*area),
            _ => None,
        });
        let r = areas.reduce(|a, b| a.with(&b)).unwrap_or_default();
        let s = self.geo.scrolled(id);
        self.snapped(id, r).translate(-s.x, -s.y)
    }

    fn group(&self, style: &Style, border: &RRect, f: &Fragment) -> Group {
        let e = &style.effects;
        let clip = match &e.clip_path {
            ClipPath::None => None,
            ClipPath::Url(url) => self.svg_clip(url, border.rect),
            ClipPath::Shape(shape, area) => {
                let r = self.reference(border, f, *area);
                Some(clip_shape(shape, &r, self.scale()))
            }
        };
        Group {
            alpha: e.opacity,
            blend: e.blend.to_gfx(),
            filters: self.filters(&e.filter.0, style),
            clip: clip.map(Into::into),
            ..Group::default()
        }
    }

    /// One of the areas of a box.
    fn reference(&self, border: &RRect, f: &Fragment, area: BoxArea) -> RRect {
        let [t, r, b, l] = self.sides(match area {
            BoxArea::Padding => f.border,
            BoxArea::Content | BoxArea::Fill => f.insets(),
            _ => return *border,
        });
        border.inset(t, r, b, l)
    }

    pub(crate) fn filters(&self, ops: &[FilterOp], style: &Style) -> Vec<Filter> {
        let k = self.scale();
        to_filters(ops, style, |l| l.px().unwrap_or(0.0) * k)
    }

    fn mask(&mut self, style: &Style, border: &RRect, f: &Fragment) {
        let whole = self.out.begin(Group { blend: BlendMode::DestinationIn, ..Group::default() });
        let (borders, paddings) = (self.sides(f.border), self.sides(f.padding));
        for i in (0..style.effects.mask_image.len()).rev() {
            let e = &style.effects;
            let blend = match e.mask_composite[i % e.mask_composite.len()] {
                _ if i + 1 == e.mask_image.len() => BlendMode::SourceOver,
                MaskComposite::Add => BlendMode::SourceOver,
                MaskComposite::Subtract => BlendMode::SourceOut,
                MaskComposite::Intersect => BlendMode::SourceIn,
                MaskComposite::Exclude => BlendMode::Xor,
            };
            let part = self.out.begin(Group { blend, ..Group::default() });
            self.mask_layer(style, i, border, borders, paddings);
            self.out.end(part);
        }
        self.out.end(whole);
    }

    // ---- boxes in the flow ---------------------------------------------------------------

    /// Everything in a box except its own background and border.
    fn contents(&mut self, id: BoxId) {
        self.backgrounds(id);
        self.foreground(id);
        if self.has_bars(id) {
            self.bars.push(id);
        }
    }

    /// A box with everything in it at once, such as a part of a line.
    pub(crate) fn atomic(&mut self, id: BoxId) {
        let Some(p) = &self.geo.layout.tree.get(id).placed else { return };
        if !self.is_far(id, &p.fragment) {
            self.decorate(id);
            self.contents(id);
        }
    }

    fn is_apart(&self, id: BoxId) -> bool {
        self.stack.is_layer(Which::Box(id)) || self.geo.layout.tree.get(id).is_out_of_flow()
    }

    /// The backgrounds of the blocks in a box.
    fn backgrounds(&mut self, id: BoxId) {
        let n = self.geo.layout.tree.get(id);
        let Some(p) = &n.placed else { return };
        if n.inline.is_some() || matches!(n.kind, Kind::Flex | Kind::Grid | Kind::Replaced) {
            return;
        }
        for c in &p.fragment.children {
            let child = c.fragment.id;
            if !self.is_apart(child) && Some(child) != n.marker && !self.is_far(child, &c.fragment) {
                self.decorate(child);
                self.backgrounds(child);
            }
        }
        if let Some(t) = &p.fragment.table
            && !t.borders.is_empty()
        {
            self.enter(id, true);
            self.shared_borders(id, t);
        }
    }

    pub(crate) fn foreground(&mut self, id: BoxId) {
        let n = self.geo.layout.tree.get(id);
        let Some(p) = &n.placed else { return };
        if n.kind == Kind::Replaced {
            return self.replaced(id);
        }
        if let Some(m) = n.marker.filter(|m| !self.is_apart(*m)) {
            self.foreground(m);
        }
        if n.inline.is_some() {
            self.lines_of(id, None);
        } else {
            let whole = matches!(n.kind, Kind::Flex | Kind::Grid);
            for c in &p.fragment.children {
                let child = c.fragment.id;
                if self.is_apart(child) || Some(child) == n.marker || self.is_far(child, &c.fragment) {
                    continue;
                }
                if whole {
                    self.atomic(child);
                } else {
                    self.foreground(child);
                    if self.has_bars(child) {
                        self.bars.push(child);
                    }
                }
            }
        }
    }

    /// The lines of a box, or the part of them that belongs to one inline element.
    fn lines_of(&mut self, id: BoxId, within: Option<u32>) {
        let tree = &self.geo.layout.tree;
        let n = tree.get(id);
        let (Some(inline), Some(p)) = (&n.inline, &n.placed) else { return };
        self.enter(id, true);
        let (at, s) = (self.geo.of(id).at, self.geo.scrolled(id));
        let stack = self.stack;
        let is_layer = move |i: u32| stack.is_layer(Which::Inline(id, i));
        let lines = Lines {
            node: n.node,
            id,
            inline,
            fragment: &p.fragment,
            style: &n.style,
            font: self.geo.layout.fonts.get(&n.style, n.language),
            at: pt(at.x - s.x, at.y - s.y),
            within,
            is_layer: &is_layer,
            selection: self.selection(inline),
            decorations: self.decorations(id),
            is_selectable: true,
        };
        self.lines(&lines);
    }

    /// Paints the box of an atomic part of a line.
    pub(crate) fn part_of_line(&mut self, id: BoxId) {
        if !self.is_apart(id) {
            let state = self.out.state();
            self.atomic(id);
            self.out.set(state);
        }
    }

    // ---- one box -------------------------------------------------------------------------

    /// Background, border and shadows of a box.
    fn decorate(&mut self, id: BoxId) {
        let tree = &self.geo.layout.tree;
        let n = tree.get(id);
        let Some(p) = &n.placed else { return };
        if id == BoxId::VIEW || self.stencil {
            return;
        }
        let style = &n.style;
        self.enter(id, false);
        let mut border = self.shape_of(id, style);
        if n.part != Part::Anonymous {
            self.hit(n.node, id, style, if border.is_rect() { Shape::Rect(border.rect) } else { Shape::Round(border) });
        }
        if n.part == Part::Anonymous || style.ink.visibility != Visibility::Visible {
            return;
        }
        if style.edge.outline_style != tb_css::types::OutlineStyle::None {
            self.outlines.push((self.out.state(), border, style.clone()));
        }
        let (borders, paddings) = (self.sides(p.fragment.border), self.sides(p.fragment.padding));
        if let Some(l) = p.fragment.legend {
            // The box begins in the middle of the heading.
            let above = ((l.size().h.f() * self.scale() - borders[0]) / 2.0).max(0.0).round();
            border.rect = border.rect.inset(above, 0.0, 0.0, 0.0);
        }
        match n.kind {
            // Painted together with the cells.
            Kind::Row | Kind::RowGroup | Kind::Column | Kind::ColumnGroup => return,
            Kind::Cell => {
                let separate = style.text.border_collapse == tb_css::types::BorderCollapse::Separate;
                let is_empty = p.fragment.children.is_empty() && p.fragment.lines.is_empty();
                if separate && is_empty && style.text.empty_cells == EmptyCells::Hide {
                    return;
                }
                self.row_backgrounds(id, &border);
            }
            _ => {}
        }
        self.shadows(style, &border, false);
        if let Some((shape, color)) = native(style, &border, self.scale()) {
            let width = self.scale().round().max(1.0);
            self.out.round(shape, style.paint(&style.background.color).into());
            return self.ring(&shape, &shape.inset(width, width, width, width), color);
        }
        if self.has_own_background(n.node, n.part) {
            let state = self.out.state();
            if let Some(r) = self.between_borders(id, &border) {
                let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(r));
                self.out.set(State { clip, ..state });
            }
            self.background(style, &border, borders, paddings, true);
            self.out.set(state);
            if style.background.clip.contains(&BoxArea::Text) {
                self.text_background(id, &border, borders, paddings);
            }
        }
        self.shadows(style, &border.inset(borders[0], borders[1], borders[2], borders[3]), true);
        let collapsed = matches!(n.kind, Kind::Cell | Kind::Table)
            && style.text.border_collapse == tb_css::types::BorderCollapse::Collapse;
        if collapsed {
            return;
        }
        match p.fragment.legend {
            // The border has a gap for the heading.
            Some(l) => {
                let l = self.snapped(id, l);
                let mut rest = Path::from_rect(border.rect.inflate(1.0, 1.0));
                rest.extend(&Path::from_rect(l), &Transform::IDENTITY);
                let state = self.out.state();
                let clip = self.out.clip(state.clip, &state.transform, Shape::Path(rest, FillRule::EvenOdd));
                self.out.set(State { clip, ..state });
                self.border(style, &border, borders);
                self.out.set(state);
            }
            None => self.border(style, &border, borders),
        }
    }

    /// Backgrounds of cells that are painted after the borders that they share with others, as they or
    /// their rows are positioned, must not cover these.
    fn between_borders(&self, id: BoxId, border: &RRect) -> Option<Rect> {
        let tree = &self.geo.layout.tree;
        let n = tree.get(id);
        if n.kind != Kind::Cell || n.style.text.border_collapse != tb_css::types::BorderCollapse::Collapse {
            return None;
        }
        let mut at = id;
        while matches!(tree.get(at).kind, Kind::Cell | Kind::Row | Kind::RowGroup) {
            if self.is_apart(at) {
                let b = self.sides(n.placed.as_ref()?.fragment.border);
                return Some(border.rect.inset(b[0], b[1], b[2], b[3]));
            }
            at = self.geo.layout.placed(at)?.parent;
        }
        None
    }

    /// Paints something of a box that may lie outside of its content.
    pub fn unclipped(&mut self, id: BoxId, f: impl FnOnce(&mut Self)) {
        let state = self.out.state();
        self.enter(id, false);
        f(self);
        self.out.set(state);
    }

    /// The padding of a box in pixels of the screen.
    pub fn paddings(&self, id: BoxId) -> [f32; 4] {
        self.geo.layout.placed(id).map_or([0.0; 4], |p| self.sides(p.fragment.padding))
    }

    /// Rows and their groups show through the cells.
    fn row_backgrounds(&mut self, cell: BoxId, shape: &RRect) {
        let tree = &self.geo.layout.tree;
        let mut above = Vec::new();
        let mut at = cell;
        while let Some(p) = self.geo.layout.placed(at)
            && matches!(tree.get(p.parent).kind, Kind::Row | Kind::RowGroup)
        {
            at = p.parent;
            above.push(at);
        }
        for id in above.into_iter().rev() {
            let n = tree.get(id);
            let b = &n.style.background;
            if n.part == Part::Anonymous
                || b.color == CssColor::TRANSPARENT && b.image.iter().all(|i| *i == css::Image::None)
            {
                continue;
            }
            // Only the part behind the cell.
            let state = self.out.state();
            let part = self.between_borders(cell, shape).unwrap_or(shape.rect);
            let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(part));
            self.out.set(State { clip, ..state });
            let whole = RRect::uniform(self.shape_of(id, &n.style).rect, 0.0);
            self.background(&n.style, &whole, [0.0; 4], [0.0; 4], true);
            self.out.set(state);
        }
    }

    /// Whether the background is not that of the whole window.
    fn has_own_background(&self, node: NodeId, part: Part) -> bool {
        part != Part::Element || self.canvas_element() != Some(node)
    }

    /// The element whose background covers the window.
    fn canvas_element(&self) -> Option<NodeId> {
        let doc = self.geo.doc;
        let root = doc.document_element()?;
        let is_plain = |n: NodeId| {
            self.styler.style(n).is_none_or(|s| {
                let b = &s.background;
                b.color == CssColor::TRANSPARENT && b.image.iter().all(|i| *i == css::Image::None)
            })
        };
        if is_plain(root) { doc.body().filter(|b| !is_plain(*b)).or(Some(root)) } else { Some(root) }
    }

    fn canvas(&mut self, area: Rect) {
        let Some(node) = self.canvas_element() else { return };
        let (Some(style), Some(root)) = (self.styler.style(node).cloned(), self.geo.doc.document_element()) else {
            return;
        };
        let Place::Box(b) = self.geo.layout.tree.place(root) else { return };
        // Images start at the root element, wherever that has been scrolled to.
        let r = self.shape_of(b, &style).rect;
        let whole = area.union(&r);
        self.out.set(State { transform: self.geo.of(b).m, clip: 0 });
        let from = |v: f32| v.max(0.0);
        let insets = [
            from(r.y - whole.y),
            from(whole.right() - r.right()),
            from(whole.bottom() - r.bottom()),
            from(r.x - whole.x),
        ];
        self.background(&style, &RRect::uniform(whole, 0.0), insets, [0.0; 4], false);
    }

    /// Remembers that an area belongs to an element.
    pub fn hit(&mut self, node: NodeId, id: BoxId, style: &Style, shape: Shape) {
        self.hit_at(node, id, style, shape, Spot::Box);
    }

    pub(crate) fn hit_at(&mut self, node: NodeId, id: BoxId, style: &Style, shape: Shape, spot: Spot) {
        let ink = &style.ink;
        if ink.pointer_events != PointerEvents::None
            && ink.visibility == Visibility::Visible
            && ink.interactivity != Interactivity::Inert
        {
            self.out.target(shape, node, id, spot);
        }
    }

    fn replaced(&mut self, id: BoxId) {
        let tree = &self.geo.layout.tree;
        let n = tree.get(id);
        let Some(p) = &n.placed else { return };
        if n.style.ink.visibility != Visibility::Visible || self.stencil {
            return;
        }
        let area = self.snapped(id, p.fragment.content_area());
        self.enter(id, false);
        if let Some(s) = &n.symbol {
            return self.symbol(s, &n.style, n.language, area);
        }
        if let Some(i) = &n.image {
            let paint = self.image_paint(i, &n.style, area.w, area.h);
            return self.fill_image(paint, area, &RRect::uniform(area, 0.0));
        }
        // Round corners cut off the content even if nothing else does.
        let border = self.shape_of(id, &n.style);
        let [t, r, b, l] = self.sides(p.fragment.insets());
        let inner = border.inset(t, r, b, l);
        let cuts = self.geo.clips(id);
        if cuts || !inner.is_rect() {
            let state = self.out.state();
            let shape = if inner.is_rect() { Shape::Rect(inner.rect) } else { Shape::Round(inner) };
            let clip = self.out.clip(state.clip, &state.transform, shape);
            self.out.set(State { clip, ..state });
        }
        self.source.replaced(self, id, area);
    }

    /// The mark in front of an item of a list.
    fn symbol(&mut self, s: &Symbol, style: &Rc<Style>, language: Atom, area: Rect) {
        let k = self.scale();
        let info = self.geo.layout.fonts.get(style, language);
        let color = style.color();
        // Lines can be higher than the characters.
        let (up, down) = (info.heights.ascent.f(), info.heights.descent.f());
        let above = ((area.h / k - up - down) / 2.0).floor() * k;
        let area = Rect::new(area.x, area.y + above, area.w, area.h - above);
        // Whole numbers of CSS pixels.
        let up = up.round();
        let part = (up * 2.0 / 3.0).floor();
        let size = ((part + 1.0) / 2.0).floor();
        let dot = Rect::new(1.0, (3.0 * (up - part) / 2.0).floor(), size, size).scale(k).translate(area.x, area.y);
        let ascent = info.heights.ascent.f() * k;
        match s {
            Symbol::Square => self.out.rect(snap(dot), color.into()),
            Symbol::Disc => self.out.round(RRect::uniform(dot, dot.w / 2.0), color.into()),
            Symbol::Circle => {
                let half = k / 2.0;
                let outer = RRect::uniform(dot.inflate(half, half), dot.w / 2.0 + half);
                let inner = outer.inset(k, k, k, k);
                self.out.add(&outer.rect, Draw::Ring(outer, inner, color.into()));
            }
            Symbol::Triangle(open) => {
                let size = area.w.min(style.font_size() * k * 0.66);
                let middle = area.y + ascent * 0.64;
                let mut p = Path::new();
                let rtl = style.is_rtl();
                let (x, half) = (area.x, size / 2.0);
                if *open {
                    p.move_to(pt(x, middle - half * 0.75));
                    p.line_to(pt(x + size, middle - half * 0.75));
                    p.line_to(pt(x + half, middle + half * 0.9));
                } else {
                    let (from, to) = if rtl { (x + size * 0.85, x) } else { (x, x + size * 0.85) };
                    p.move_to(pt(from, middle - half));
                    p.line_to(pt(to, middle));
                    p.line_to(pt(from, middle + half));
                }
                p.close();
                self.out.path(p, FillRule::NonZero, color.into());
            }
        }
    }

    pub(crate) fn add_outline(&mut self, shape: RRect, style: &Rc<Style>) {
        self.outlines.push((self.out.state(), shape, style.clone()));
    }

    fn finish_outlines(&mut self, from: usize) {
        for (state, shape, style) in self.outlines.split_off(from) {
            self.out.set(state);
            self.outline(&style, &shape);
        }
    }

    // ---- scrolling -----------------------------------------------------------------------

    /// Paints handles for scrolling unless something that follows is in the same box.
    fn finish_bars(&mut self, next: &[u32]) {
        let bars = std::mem::take(&mut self.bars);
        for id in bars {
            let later = next.iter().any(|l| {
                let (Which::Box(mut at) | Which::Inline(mut at, _)) = self.stack.layers[*l as usize].which;
                while at != id && at != BoxId::VIEW {
                    let Some(p) = self.geo.layout.placed(at) else { break };
                    at = p.parent;
                }
                at == id && (id != BoxId::VIEW || !self.is_on_top(*l))
            });
            if later { self.bars.push(id) } else { self.bar(id) }
        }
    }

    fn is_on_top(&self, layer: u32) -> bool {
        let (Which::Box(b) | Which::Inline(b, _)) = self.stack.layers[layer as usize].which;
        self.source.top_layer().contains(&self.geo.layout.tree.get(b).node)
    }

    /// Whether something is painted over the content of a box.
    fn has_bars(&self, id: BoxId) -> bool {
        let style = &self.geo.layout.tree.get(id).style;
        !self.stencil && (self.geo.scrolls(id) || style.behavior.resize != Resize::None && style.is_scroll_container())
    }

    /// The corner with which an element can be resized.
    pub fn corner(&mut self, id: BoxId) {
        let n = self.geo.layout.tree.get(id);
        let (Some(p), k) = (&n.placed, self.scale()) else { return };
        if n.style.behavior.resize == Resize::None || n.style.ink.visibility != Visibility::Visible {
            return;
        }
        let r = self.snapped(id, p.fragment.padding_area());
        let ltr = !n.style.is_rtl();
        let (x, y) = (if ltr { r.right() } else { r.x }, r.bottom());
        let mut dots = Path::default();
        for (long, short) in [(7, 2), (3, 2)] {
            for i in 0..long {
                let (dx, dy) = (short + long - i, short + 1 + i);
                let dx = if ltr { -dx as f32 } else { dx as f32 - 1.0 };
                dots.rect(Rect::new(x + dx * k, y - dy as f32 * k, k, k));
            }
        }
        let color = Color::hex(if self.is_dark(&n.style) { 0xffffff } else { 0 }).with_alpha(0.6);
        self.out.path(dots, FillRule::NonZero, color.into());
        let size = 15.0 * k;
        let area = Rect::new(if ltr { x - size } else { x }, y - size, size, size);
        self.out.target(Shape::Rect(area), n.node, id, Spot::Corner);
    }

    fn bar(&mut self, id: BoxId) {
        if id != BoxId::VIEW {
            self.enter(id, false);
            self.corner(id);
        }
        let n = self.geo.layout.tree.get(id);
        let node = if id == BoxId::VIEW { tb_dom::Document::ROOT } else { n.node };
        let style = &n.style;
        for vertical in [true, false] {
            let handle = self.source.handle(node, vertical);
            let Some(bar) = self.geo.bar(id, vertical).filter(|_| handle != Handle::Hidden) else { continue };
            self.enter(id, false);
            let (at, k) = (self.geo.of(id).at, self.scale());
            let place = |r: Rect| r.scale(k).translate(at.x, at.y);
            let wide = handle != Handle::Idle;
            let side = if wide { 2.0 } else { 3.0 };
            let edge = if wide { 1.5 } else { 2.0 };
            let thumb = if vertical {
                bar.thumb.inset(2.0, edge, 2.0, bar.thumb.w - edge - side * 3.0)
            } else {
                bar.thumb.inset(bar.thumb.h - edge - side * 3.0, 2.0, edge, 2.0)
            };
            let dark = self.is_dark(style);
            let alpha = match handle {
                Handle::Pressed => 0.65,
                Handle::Hovered => 0.5,
                _ => 0.32,
            };
            let mut color = Color::hex(if dark { 0xffffff } else { 0x000000 }).with_alpha(alpha);
            if let Some((c, _)) = &style.ink.scrollbar_color.0 {
                color = style.paint(c);
            }
            let r = snap(place(thumb));
            self.out.round(RRect::uniform(r, r.w.min(r.h) / 2.0), color.into());
            let spot = if vertical { Spot::ScrollbarY } else { Spot::ScrollbarX };
            self.out.target(Shape::Rect(place(bar.track)), node, id, spot);
        }
    }

    /// Fills an area with an image, a gradient or a colour, cut off at `clip`.
    pub(crate) fn fill_image(&mut self, paint: Option<Paint>, area: Rect, clip: &RRect) {
        if let Some(p) = paint {
            if clip.rect == area || clip.is_rect() {
                let r = clip.rect.intersect(&area);
                let shape = if clip.is_rect() { RRect::uniform(r, 0.0) } else { *clip };
                return self.out.round(shape, p);
            }
            let state = self.out.state();
            let clip = self.out.clip(state.clip, &state.transform, Shape::Round(*clip));
            self.out.set(State { clip, ..state });
            self.out.rect(area, p);
            self.out.set(state);
        }
    }

    /// Draws an image that is the content of an element, as `object-fit` wants it.
    pub fn fitted(
        &mut self,
        natural: &Natural,
        area: Rect,
        style: &Style,
        image: impl FnOnce(f32, f32) -> Option<Image>,
    ) {
        let k = self.scale();
        let (w, h) = match (natural.width, natural.height, natural.ratio) {
            (Some(w), Some(h), _) => (w * k, h * k),
            (_, _, Some(r)) if area.w / area.h > r => (area.h * r, area.h),
            (_, _, Some(r)) => (area.w, area.w / r),
            _ => (area.w, area.h),
        };
        if area.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let (small, large) = ((area.w / w).min(area.h / h), (area.w / w).max(area.h / h));
        let (w, h) = match style.effects.object_fit {
            ObjectFit::Fill => (area.w, area.h),
            ObjectFit::Contain => (w * small, h * small),
            ObjectFit::Cover => (w * large, h * large),
            ObjectFit::None => (w, h),
            ObjectFit::ScaleDown => (w * small.min(1.0), h * small.min(1.0)),
        };
        let at = &style.effects.object_position;
        let (x, y) = (at.0.resolve((area.w - w) / k) * k, at.1.resolve((area.h - h) / k) * k);
        let to = snap(Rect::new(area.x + x, area.y + y, w, h));
        let Some(image) = image(w, h) else { return };
        let state = self.out.state();
        if to.x < area.x || to.y < area.y || to.right() > area.right() || to.bottom() > area.bottom() {
            let clip = self.out.clip(state.clip, &state.transform, Shape::Rect(area));
            self.out.set(State { clip, ..state });
        }
        self.image(&image, to, style);
        self.out.set(state);
    }

    /// Draws a whole image into an area.
    pub fn image(&mut self, image: &Image, area: Rect, style: &Style) {
        let from = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
        self.out.add(&area, Draw::Image(image.clone(), from, area, sampling(style)));
    }
}

pub fn sampling(style: &Style) -> Sampling {
    match style.ink.image_rendering {
        tb_css::types::ImageRendering::Pixelated => Sampling::Pixelated,
        _ => Sampling::Smooth,
    }
}

/// Turns filters of a style into those for drawing.
pub fn to_filters(ops: &[FilterOp], style: &Style, px: impl Fn(&Length) -> f32) -> Vec<Filter> {
    ops.iter()
        .map(|op| match op {
            FilterOp::Blur(l) => Filter::Blur(px(l)),
            FilterOp::Brightness(v) => Filter::brightness(*v),
            FilterOp::Contrast(v) => Filter::contrast(*v),
            FilterOp::Grayscale(v) => Filter::grayscale(*v),
            FilterOp::HueRotate(v) => Filter::hue_rotate(v.to_radians()),
            FilterOp::Invert(v) => Filter::invert(*v),
            FilterOp::Opacity(v) => Filter::opacity(*v),
            FilterOp::Saturate(v) => Filter::saturate(*v),
            FilterOp::Sepia(v) => Filter::sepia(*v),
            FilterOp::DropShadow(s) => {
                Filter::DropShadow { offset: pt(px(&s.x), px(&s.y)), sigma: px(&s.blur), color: style.paint(&s.color) }
            }
        })
        .collect()
}

fn has_mask(style: &Style) -> bool {
    style.effects.mask_image.iter().any(|i| *i != css::Image::None)
}

/// Moves the edges to whole pixels.
pub fn snap(r: Rect) -> Rect {
    r.snap().to_rect()
}

/// A shape of CSS within an area in device pixels.
pub(crate) fn clip_shape(shape: &css::Shape, area: &RRect, k: f32) -> Shape {
    let r = area.rect;
    let (w, h) = (r.w / k, r.h / k);
    let at = |p: &css::Place| pt(p.0.resolve(w) * k, p.1.resolve(h) * k);
    let radius = |s: &ShapeRadius, base: f32, near: f32, far: f32| match s {
        ShapeRadius::Length(l) => l.resolve(base) * k,
        ShapeRadius::Side(css::Extent::FarthestSide) => far,
        ShapeRadius::Side(_) => near,
    };
    match shape {
        css::Shape::Inset([t, ri, b, l], radii) => {
            let inner = r.inset(t.resolve(h) * k, ri.resolve(w) * k, b.resolve(h) * k, l.resolve(w) * k);
            let size = |c: &css::Radius| Size::new(c.0.resolve(w) * k, c.1.resolve(h) * k);
            Shape::Round(RRect::new(inner, [size(&radii[0]), size(&radii[1]), size(&radii[2]), size(&radii[3])]))
        }
        css::Shape::Circle(s, center) => {
            let c = at(center);
            let sides = [c.x, r.w - c.x, c.y, r.h - c.y];
            let (near, far) =
                (sides.iter().copied().fold(f32::MAX, f32::min), sides.iter().copied().fold(0.0, f32::max));
            let v = radius(s, w.hypot(h) / std::f32::consts::SQRT_2, near, far).max(0.0);
            Shape::Round(RRect::uniform(Rect::new(r.x + c.x - v, r.y + c.y - v, v * 2.0, v * 2.0), v))
        }
        css::Shape::Ellipse(x, y, center) => {
            let c = at(center);
            let rx = radius(x, w, c.x.min(r.w - c.x), c.x.max(r.w - c.x)).max(0.0);
            let ry = radius(y, h, c.y.min(r.h - c.y), c.y.max(r.h - c.y)).max(0.0);
            let rect = Rect::new(r.x + c.x - rx, r.y + c.y - ry, rx * 2.0, ry * 2.0);
            Shape::Round(RRect::new(rect, [Size::new(rx, ry); 4]))
        }
        css::Shape::Polygon(rule, points) => {
            let mut p = Path::new();
            for (i, (x, y)) in points.iter().enumerate() {
                let q = pt(r.x + x.resolve(w) * k, r.y + y.resolve(h) * k);
                if i == 0 { p.move_to(q) } else { p.line_to(q) }
            }
            p.close();
            Shape::Path(p, fill_rule(*rule))
        }
        css::Shape::Path(rule, d) => {
            let m = Transform::translate(r.x, r.y).then_inner(&Transform::scale(k, k));
            Shape::Path(Path::parse_svg(d).transform(&m), fill_rule(*rule))
        }
    }
}

pub(crate) fn fill_rule(r: tb_css::types::FillRule) -> FillRule {
    match r {
        tb_css::types::FillRule::NonZero => FillRule::NonZero,
        tb_css::types::FillRule::EvenOdd => FillRule::EvenOdd,
    }
}
