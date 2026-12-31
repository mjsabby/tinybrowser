//! Making the next picture of a page.

use crate::forms::look::Look as FormLook;
use crate::js::{self, animation, checkpoint, observers, window};
use crate::load;
use crate::page::{Page, PageEnv, page};
use crate::view::Wait;
use std::time::Duration;
use tb_dom::{Namespace, NodeId, names};
use tb_gfx::{IRect, Image, Rect};
use tb_js::Vm;
use tb_layout::{BoxId, Natural};
use tb_paint::{Handle, Painter, Source};

/// Shows a page what the painter needs to know.
pub(crate) struct PageSource<'a>(pub &'a Page);

impl PageSource<'_> {
    pub fn look(&self) -> FormLook<'_> {
        let p = self.0;
        FormLook { focus: p.input.focus, caret: p.input.caret_is_on(p.now), language: &p.shared.config.language }
    }
}

impl Source for PageSource<'_> {
    fn image_size(&self, url: &str) -> Option<Natural> {
        self.0.res.image(url)?.natural()
    }
    fn image(&self, url: &str, w: f32, h: f32) -> Option<Image> {
        self.0.res.image(url)?.image(w, h)
    }
    fn replaced(&self, p: &mut Painter, id: BoxId, area: Rect) {
        let geo = p.geo;
        let n = geo.layout.tree.get(id);
        let node = n.node;
        let Some(e) = geo.doc.element(node) else { return };
        if e.namespace == Namespace::Svg {
            return p.drawing(node, id, area);
        }
        match e.name {
            names::IMG => {
                let res = &self.0.res;
                let Some(i) = res.shown.get(&node).and_then(|u| res.images.get(u)) else { return };
                let Some(mut natural) = i.natural() else { return };
                if let Some(d) = res.density.get(&node) {
                    natural.width = natural.width.map(|w| w / d);
                    natural.height = natural.height.map(|h| h / d);
                }
                p.fitted(&natural, area, &n.style, |w, h| i.image(w, h));
            }
            names::CANVAS => {
                if let Some(i) = js::canvas::image(&self.0.js, node) {
                    let (w, h) = (i.width() as f32, i.height() as f32);
                    let natural = Natural { width: Some(w), height: Some(h), ratio: Some(w / h), baseline: None };
                    p.fitted(&natural, area, &n.style, |_, _| Some(i));
                }
            }
            _ => self.0.forms.paint(&self.look(), p, id, area),
        }
    }
    fn selected(&self, node: NodeId) -> Option<(u32, u32)> {
        self.0.js.selection.part_of(&self.0.doc, node).filter(|_| self.0.is_selectable(node))
    }
    fn handle(&self, node: NodeId, vertical: bool) -> Handle {
        self.0.input.handle(self.0, node, vertical)
    }
    fn pixel_ratio(&self) -> f32 {
        self.0.scale()
    }
    fn top_layer(&self) -> &[NodeId] {
        &self.0.top
    }
}

/// More areas than this are drawn as one.
const MAX_AREAS: usize = 24;

impl Page {
    /// Makes a new scene and returns the areas in which it differs from the one before.
    fn make_scene(&mut self) -> Vec<IRect> {
        self.prepare_selection();
        let window = self.window();
        let mut cache = std::mem::take(&mut self.cache);
        let base = self.shared.config.background;
        let source = PageSource(self);
        let (scene, over) = self.geometry(|g| {
            let scene = tb_paint::paint(g, &self.styler, &source, &mut cache, window, base);
            let over = tb_paint::paint_over(g, &self.styler, &source, &mut cache, window, |p| {
                crate::popup::paint(self, p);
            });
            (scene, over)
        });
        self.cache = cache;
        let mut areas = scene.differences(&self.scene);
        areas.extend(over.differences(&self.over));
        areas.append(&mut self.stale);
        (self.scene, self.over) = (scene, over);
        self.needs_paint = false;
        self.load_wanted();
        let mut out: Vec<IRect> = Vec::new();
        for a in areas {
            let a = a.intersect(&window);
            if a.is_empty() || out.iter().any(|o| o.intersect(&a) == a) {
                continue;
            }
            out.retain(|o| o.intersect(&a) != *o);
            out.push(a);
        }
        if out.len() > MAX_AREAS {
            let all = out
                .iter()
                .fold(out[0], |a, b| IRect::new(a.x0.min(b.x0), a.y0.min(b.y0), a.x1.max(b.x1), a.y1.max(b.y1)));
            out = vec![all];
        }
        out
    }

    /// Finds the styles of what is selected.
    fn prepare_selection(&mut self) {
        let mut nodes: Vec<NodeId> = self.input.focus.into_iter().collect();
        if let Some((start, end)) = self.js.selection.range() {
            let top = js::range::common(&self.doc, start.node, end.node);
            let texts =
                self.doc.subtree(top).into_iter().filter(|n| self.js.selection.part_of(&self.doc, *n).is_some());
            nodes.extend(texts.filter_map(|n| self.doc.parent(n)));
        }
        let mut done = std::collections::HashSet::new();
        let env = PageEnv { fonts: &self.fonts, base: &self.base };
        for n in nodes {
            for n in [n].into_iter().chain(self.doc.ancestors(n)) {
                if !done.insert(n) {
                    break;
                }
                self.styler.prepare_selection(&self.doc, &env, n);
            }
        }
    }

    /// Brings the list of what is where in the window up to date, for finding out what is at
    /// a point.
    pub fn refresh_scene(&mut self) {
        self.update_layout();
        if self.needs_paint {
            // The parts that have changed are still to be drawn.
            self.stale = self.make_scene();
        }
    }

    /// Whether something waits for the next picture.
    fn has_news(&self) -> bool {
        self.needs_paint
            || self.needs_layout
            || self.is_resized
            || self.sheets.changed
            || !self.stale.is_empty()
            || !self.pending.is_empty()
            || !self.damaged.is_empty()
            || !self.doc.changes().is_empty()
            || !self.scrolled.is_empty()
            || !self.glides.is_empty()
            || !self.js.frames.is_empty()
            || !self.styler.animations.events.is_empty()
            || self.js.observers.is_waiting()
            || self.styler.is_dirty()
    }

    /// Draws the page into a buffer with a row after every `stride` pixels.
    pub fn draw(&self, pixels: &mut [u32], stride: usize, area: IRect) {
        let area = area.intersect(&self.window());
        if area.is_empty() {
            return;
        }
        let threads = self.shared.config.threads;
        if self.shared.config.background.a < 1.0 || self.scene.ops.is_empty() {
            let base = self.shared.config.background.to_pixel();
            for row in pixels.chunks_mut(stride).take(area.y1 as usize).skip(area.y0 as usize) {
                row[area.x0 as usize..area.x1 as usize].fill(base);
            }
        }
        self.scene.render(pixels, stride, area, threads);
        if !self.over.ops.is_empty() {
            self.over.render(pixels, stride, area, threads);
        }
    }
}

/// Exchanges the red and the blue parts of pixels in an area, for systems that want them the
/// other way round than [`crate::View::paint`] writes them.
pub fn swap_red_and_blue(pixels: &mut [u32], stride: usize, area: IRect) {
    let (x, y) = (area.x0.max(0) as usize..area.x1.max(0) as usize, area.y0.max(0) as usize..area.y1.max(0) as usize);
    for row in pixels.chunks_mut(stride).take(y.end).skip(y.start) {
        for p in row.get_mut(x.clone()).unwrap_or_default() {
            *p = *p & 0xff00_ff00 | (*p & 0xff) << 16 | *p >> 16 & 0xff;
        }
    }
}

/// Brings everything up to date and returns the parts of the window that look different
/// now.
pub(crate) fn frame(vm: &mut Vm) -> Vec<IRect> {
    let p = page(vm);
    p.now = p.time();
    if !load::can_show(p) {
        return Vec::new();
    }
    p.move_glides();
    if std::mem::take(&mut p.is_resized) {
        window::resized(vm);
        checkpoint(vm);
        crate::input::stay_at_field(page(vm));
    }
    window::send_scroll_events(vm);
    window::run_frames(vm);
    let p = page(vm);
    p.update_layout();
    animation::send_events(vm);
    observers::deliver_sizes(vm);
    observers::deliver_intersections(vm);
    js::flush_image_events(vm);
    let p = page(vm);
    p.update_layout();
    let (_, moved) = p.res.advance(p.now);
    crate::input::after_layout(vm);
    let p = page(vm);
    if moved || p.needs_paint { p.make_scene() } else { std::mem::take(&mut p.stale) }
}

/// What the page waits for.
pub(crate) fn wait(vm: &mut Vm) -> Wait {
    let p = page(vm);
    let now = p.time();
    let shows = load::can_show(p);
    if shows && p.has_news() {
        return Wait::Frame;
    }
    let mut next = p.timers.next();
    let mut at = |t: Option<f64>| {
        if let Some(t) = t {
            next = Some(next.map_or(t, |n| n.min(t)));
        }
    };
    if shows {
        at(p.styler.animations.next_change(p.now / 1000.0).map(|t| t * 1000.0));
        at(p.input.next_change(p, now));
        let (t, moved) = p.res.advance(now);
        p.needs_paint |= moved;
        at(t);
        if moved || next.is_some_and(|n| n <= now) && p.timers.next().is_none_or(|t| t > now) {
            return Wait::Frame;
        }
    }
    match next {
        Some(t) => Wait::Until(Duration::from_secs_f64((t - now).max(0.0) / 1000.0)),
        None => Wait::Idle,
    }
}
