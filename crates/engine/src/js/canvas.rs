//! The canvas: a bitmap that scripts draw on.

use super::images::{self, source_of};
use super::{
    Js, R, Thing, dom_error, interface, name_value, new_thing, num_arg, option, page, plain_object, properties, proto,
    text_arg, this_node, this_thing, wrap,
};
use crate::page::Page;
use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;
use tb_css::color::CssColor;
use tb_css::properties::Style;
use tb_css::tokens::Parser;
use tb_css::types::Css;
use tb_dom::{Document, NodeId, names};
use tb_gfx::{
    BlendMode, Canvas, Cap, Color, Extend, FillRule, Filter, Gradient, Image, Join, Layer, Paint, Path, Pattern, Point,
    RRect, Rect, Sampling, Shape, Size, Stop, Stroke, Transform, pt,
};
use tb_js::{Args, JsResult, Marker, NativeFn, ObjId, Value, Vm};
use tb_layout::fonts::FontInfo;
use tb_text::Run;

/// The contexts of the elements.
#[derive(Default)]
pub(crate) struct Canvases {
    nodes: HashMap<NodeId, (u32, Value)>,
    colors: HashMap<String, Color>,
}

impl Canvases {
    pub fn remove(&mut self, node: NodeId) {
        self.nodes.remove(&node);
    }
    pub fn trace(&self, node: NodeId, m: &mut Marker) {
        if let Some(c) = self.nodes.get(&node) {
            m.mark(c.1);
        }
    }
}

/// The picture on a canvas.
pub(crate) fn image(js: &Js, node: NodeId) -> Option<Image> {
    let id = js.canvases.nodes.get(&node)?.0;
    js.look_at::<Context>(id).map(|c| c.surface.snapshot()).filter(|i| !i.is_empty())
}

fn size_of(doc: &Document, node: NodeId) -> (u32, u32) {
    let get = |name, default| {
        doc.attribute(node, name)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| *v >= 0.0)
            .map_or(default, |v| v as u32)
    };
    (get(names::WIDTH, 300), get(names::HEIGHT, 150))
}

/// The attributes for the size have changed.
pub(crate) fn resized(js: &mut Js, doc: &Document, node: NodeId) {
    let Some(id) = js.canvases.nodes.get(&node).map(|c| c.0) else { return };
    let size = size_of(doc, node);
    if let Some(c) = js.thing::<Context>(id)
        && c.size != size
    {
        c.reset(size);
    }
}

// ---- the state --------------------------------------------------------------------------------------

/// A gradient while a script makes it.
struct Ramp {
    shape: Shape,
    stops: Vec<Stop>,
    made: Option<Arc<Gradient>>,
}

struct RampObject(Rc<RefCell<Ramp>>);
impl Thing for RampObject {}

struct PatternObject(Rc<RefCell<Pattern>>);
impl Thing for PatternObject {}

struct PathObject(Path);
impl Thing for PathObject {}

#[derive(Clone)]
enum Ink {
    Color(Color),
    Gradient(Value, Rc<RefCell<Ramp>>),
    Pattern(Value, Rc<RefCell<Pattern>>),
}

impl Ink {
    fn paint(&self) -> Paint {
        match self {
            Ink::Color(c) => Paint::Color(*c),
            Ink::Gradient(_, r) => {
                let mut r = r.borrow_mut();
                if r.stops.is_empty() {
                    return Paint::Color(Color::TRANSPARENT);
                }
                if r.made.is_none() {
                    let mut g = Gradient::new(r.shape, r.stops.clone());
                    g.premultiplied = false;
                    r.made = Some(Arc::new(g));
                }
                r.made.clone().map_or(Paint::Color(Color::TRANSPARENT), Paint::Gradient)
            }
            Ink::Pattern(_, p) => Paint::Pattern(p.borrow().clone()),
        }
    }
}

#[derive(Clone)]
struct Settings {
    fill: Ink,
    stroke: Ink,
    line: Stroke,
    alpha: f32,
    blend: BlendMode,
    shadow: Point,
    shadow_blur: f32,
    shadow_color: Color,
    filter: Rc<str>,
    filters: Rc<[Filter]>,
    smooth: bool,
    quality: &'static str,
    font: Rc<str>,
    style: Rc<Style>,
    align: &'static str,
    baseline: &'static str,
    direction: &'static str,
    rendering: &'static str,
}

impl Settings {
    fn new() -> Settings {
        let mut style = Style::initial();
        style.set(tb_css::properties::Value::FontSize(tb_css::length::Length::Px(10.0)));
        style.set(tb_css::properties::Value::FontFamily(Rc::new([tb_css::types::text::FontFamily::Generic(
            "sans-serif",
        )])));
        Settings {
            fill: Ink::Color(Color::BLACK),
            stroke: Ink::Color(Color::BLACK),
            line: Stroke::default(),
            alpha: 1.0,
            blend: BlendMode::SourceOver,
            shadow: Point::default(),
            shadow_blur: 0.0,
            shadow_color: Color::TRANSPARENT,
            filter: "none".into(),
            filters: Rc::new([]),
            smooth: true,
            quality: "low",
            font: "10px sans-serif".into(),
            style: Rc::new(style),
            align: "start",
            baseline: "alphabetic",
            direction: "inherit",
            rendering: "auto",
        }
    }

    fn sampling(&self) -> Sampling {
        if self.smooth { Sampling::Smooth } else { Sampling::Pixelated }
    }
}

/// What a context belongs to.
#[derive(Clone, Copy)]
pub(crate) enum Owner {
    Node(NodeId),
    /// An object without an element.
    Object(Value),
}

/// A `CanvasRenderingContext2D`.
pub(crate) struct Context {
    pub surface: Canvas<'static>,
    size: (u32, u32),
    now: Settings,
    stack: Vec<Settings>,
    path: Path,
    /// The transform with which the points of the path were given.
    space: Transform,
    owner: Owner,
    is_opaque: bool,
}

impl Thing for Context {
    fn trace(&self, m: &mut Marker) {
        for s in self.stack.iter().chain([&self.now]) {
            for ink in [&s.fill, &s.stroke] {
                if let Ink::Gradient(v, _) | Ink::Pattern(v, _) = ink {
                    m.mark(*v);
                }
            }
        }
        if let Owner::Object(v) = self.owner {
            m.mark(v);
        }
    }
    fn nodes(&self, out: &mut Vec<NodeId>) {
        if let Owner::Node(n) = self.owner {
            out.push(n);
        }
    }
}

/// The largest side and the most pixels of a canvas; larger ones stay empty.
const MAX_SIDE: u32 = 32767;
const MAX_PIXELS: u64 = 1 << 28;

impl Context {
    pub fn new(size: (u32, u32), owner: Owner, is_opaque: bool) -> Context {
        let mut c = Context {
            surface: Canvas::new(0, 0),
            size: (0, 0),
            now: Settings::new(),
            stack: Vec::new(),
            path: Path::new(),
            space: Transform::IDENTITY,
            owner,
            is_opaque,
        };
        c.reset(size);
        c
    }

    pub fn reset(&mut self, size: (u32, u32)) {
        self.size = size;
        let (w, h) = size;
        let fits = w <= MAX_SIDE && h <= MAX_SIDE && w as u64 * h as u64 <= MAX_PIXELS;
        self.surface = if fits { Canvas::new(w, h) } else { Canvas::new(0, 0) };
        if self.is_opaque {
            self.surface.fill_all(&Color::BLACK.into());
        }
        self.now = Settings::new();
        self.stack.clear();
        self.path.clear();
        self.space = Transform::IDENTITY;
    }

    /// The path with the points as the transform is now.
    fn path(&mut self) -> &mut Path {
        let m = self.surface.transform();
        if self.space != m {
            if !self.path.is_empty()
                && let Some(i) = m.invert()
            {
                self.path = self.path.transform(&i.then_inner(&self.space));
            }
            self.space = m;
        }
        &mut self.path
    }

    /// Draws with everything that the state asks for. `area` is where that is going to be.
    fn draw(&mut self, area: Rect, f: impl FnOnce(&mut Canvas, &Settings)) {
        let s = &self.now;
        let has_shadow = !s.shadow_color.is_transparent() && (s.shadow_blur > 0.0 || s.shadow != Point::default());
        let c = &mut self.surface;
        c.save();
        if !has_shadow && s.filters.is_empty() {
            c.set_alpha(s.alpha);
            c.set_blend(s.blend);
            f(c, s);
            return c.restore();
        }
        let mut filters = s.filters.to_vec();
        if has_shadow {
            filters.push(Filter::DropShadow { offset: s.shadow, sigma: s.shadow_blur / 2.0, color: s.shadow_color });
        }
        // Shadows do not follow the transform.
        let m = c.transform();
        c.set_transform(Transform::IDENTITY);
        let area = m.apply_rect(&area).inflate(1.0, 1.0);
        c.push_layer(Layer { bounds: Some(area), alpha: s.alpha, blend: s.blend, filters });
        c.set_transform(m);
        f(c, s);
        c.pop_layer();
        c.restore();
    }

    fn fill(&mut self, path: &Path, rule: FillRule) {
        self.draw(path.bounds(), |c, s| c.fill_path(path, rule, &s.fill.paint()));
    }

    fn stroke(&mut self, path: &Path) {
        let reach = self.now.line.width * self.now.line.miter_limit.max(1.5) / 2.0;
        self.draw(path.bounds().inflate(reach, reach), |c, s| c.stroke_path(path, &s.line, &s.stroke.paint()));
    }
}

/// A context for drawing on it, which will be seen.
fn drawing(vm: &mut Vm, args: Args) -> JsResult<&mut Context> {
    let this = args.this(vm);
    let Some(id) = super::thing_id(vm, this) else { return super::illegal(vm) };
    let p = page(vm);
    if !p.doc.changes().is_empty() {
        p.absorb();
    }
    p.needs_paint = true;
    if p.js.thing::<Context>(id).is_none() {
        return super::illegal(vm);
    }
    match page(vm).js.thing::<Context>(id) {
        Some(c) => Ok(c),
        None => unreachable!("was just found"),
    }
}

fn this_context(vm: &mut Vm, args: Args) -> JsResult<&mut Context> {
    this_thing::<Context>(vm, args)
}

/// Numbers, or `None` if one of them is not finite, for which nothing happens.
fn numbers<const N: usize>(vm: &mut Vm, args: Args) -> JsResult<Option<[f32; N]>> {
    let mut out = [0.0; N];
    if args.len() < N {
        let m = format!("{N} arguments required, but only {} present.", args.len());
        return vm.type_error(&m);
    }
    let mut finite = true;
    for (i, o) in out.iter_mut().enumerate() {
        let v = args.get(vm, i);
        let n = if v.is_number() { v.as_num() } else { vm.to_num(v)? };
        finite &= n.is_finite();
        *o = n as f32;
    }
    Ok(finite.then_some(out))
}

const DONE: R = Ok(Value::UNDEFINED);

// ---- paths -------------------------------------------------------------------------------------------

/// The path of a `Path2D` or the current one of a context.
fn this_path(vm: &mut Vm, args: Args) -> JsResult<&mut Path> {
    let this = args.this(vm);
    let Some(id) = super::thing_id(vm, this) else { return super::illegal(vm) };
    let js = &mut page(vm).js;
    if js.look_at::<PathObject>(id).is_some() {
        match page(vm).js.thing::<PathObject>(id) {
            Some(p) => return Ok(&mut p.0),
            None => unreachable!("was just found"),
        }
    }
    Ok(this_context(vm, args)?.path())
}

fn move_to(vm: &mut Vm, args: Args) -> R {
    if let Some([x, y]) = numbers(vm, args)? {
        this_path(vm, args)?.move_to(pt(x, y));
    }
    DONE
}

fn line_to(vm: &mut Vm, args: Args) -> R {
    if let Some([x, y]) = numbers(vm, args)? {
        let p = this_path(vm, args)?;
        if p.is_empty() { p.move_to(pt(x, y)) } else { p.line_to(pt(x, y)) }
    }
    DONE
}

fn quad_to(vm: &mut Vm, args: Args) -> R {
    if let Some([a, b, x, y]) = numbers(vm, args)? {
        this_path(vm, args)?.quad_to(pt(a, b), pt(x, y));
    }
    DONE
}

fn cubic_to(vm: &mut Vm, args: Args) -> R {
    if let Some([a, b, c, d, x, y]) = numbers(vm, args)? {
        this_path(vm, args)?.cubic_to(pt(a, b), pt(c, d), pt(x, y));
    }
    DONE
}

fn add_rect(vm: &mut Vm, args: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, args)? {
        add_box(this_path(vm, args)?, x, y, w, h);
    }
    DONE
}

/// A rectangle in the direction that its size says.
fn add_box(p: &mut Path, x: f32, y: f32, w: f32, h: f32) {
    p.move_to(pt(x, y));
    p.line_to(pt(x + w, y));
    p.line_to(pt(x + w, y + h));
    p.line_to(pt(x, y + h));
    p.close();
}

fn negative_radius(vm: &mut Vm, r: f32) -> R {
    Err(dom_error(vm, "IndexSizeError", &format!("The radius provided ({r}) is negative.")))
}

/// How far an arc goes, at most once around.
fn sweep(start: f64, end: f64, backward: bool) -> f64 {
    let d = end - start;
    if !backward {
        if d >= TAU { TAU } else { d.rem_euclid(TAU) }
    } else if -d >= TAU {
        -TAU
    } else {
        -(-d).rem_euclid(TAU)
    }
}

fn ellipse(vm: &mut Vm, args: Args, round: bool) -> R {
    let mut v = [0.0; 7];
    let n = if round { 5 } else { 7 };
    if args.len() < n {
        return vm.type_error(format!("{n} arguments required, but only {} present.", args.len()));
    }
    for (i, v) in v.iter_mut().take(n).enumerate() {
        *v = num_arg(vm, args, i)?;
        if !v.is_finite() {
            return DONE;
        }
    }
    let backward = super::bool_arg(vm, args, n);
    let [x, y, rx, ry, rotation, start, end] = if round { [v[0], v[1], v[2], v[2], 0.0, v[3], v[4]] } else { v };
    if rx < 0.0 || ry < 0.0 {
        return negative_radius(vm, rx.min(ry) as f32);
    }
    let around = sweep(start, end, backward);
    let start = start.rem_euclid(TAU);
    let center = pt(x as f32, y as f32);
    this_path(vm, args)?.arc(center, rx as f32, ry as f32, rotation as f32, start as f32, around as f32);
    DONE
}

fn arc_to(vm: &mut Vm, args: Args) -> R {
    if let Some([a, b, c, d, r]) = numbers(vm, args)? {
        if r < 0.0 {
            return negative_radius(vm, r);
        }
        this_path(vm, args)?.arc_to(pt(a, b), pt(c, d), r);
    }
    DONE
}

fn radius(vm: &mut Vm, v: Value) -> JsResult<Size> {
    if v.is_object() {
        let (x, y) = (super::num_option(vm, v, "x", 0.0)?, super::num_option(vm, v, "y", 0.0)?);
        return Ok(Size::new(x as f32, y as f32));
    }
    let r = vm.to_num(v)? as f32;
    Ok(Size::new(r, r))
}

fn round_rect(vm: &mut Vm, args: Args) -> R {
    let Some([mut x, mut y, mut w, mut h]) = numbers(vm, args)? else { return DONE };
    let v = args.get(vm, 4);
    let is_list = v.is_object() && !vm.get_str(v, "length")?.is_undefined();
    let mut all = Vec::new();
    if is_list {
        for v in vm.iterate_to_vec(v)? {
            all.push(radius(vm, v)?);
        }
    } else if !v.is_undefined() {
        all.push(radius(vm, v)?);
    } else {
        all.push(Size::default());
    }
    let r = match all[..] {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return vm.range_error(format!("{} radii provided. Between one and four radii are necessary.", all.len())),
    };
    if r.iter().any(|r| r.w < 0.0 || r.h < 0.0) {
        return vm.range_error("Radius value is negative.");
    }
    let mut r = r;
    if w < 0.0 {
        (x, w) = (x + w, -w);
        r = [r[1], r[0], r[3], r[2]];
    }
    if h < 0.0 {
        (y, h) = (y + h, -h);
        r = [r[3], r[2], r[1], r[0]];
    }
    let p = this_path(vm, args)?;
    p.rounded_rect(&RRect::new(Rect::new(x, y, w, h), r));
    p.move_to(pt(x, y));
    DONE
}

fn close_path(vm: &mut Vm, args: Args) -> R {
    this_path(vm, args)?.close();
    DONE
}

fn new_path(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let v = args.get(vm, 0);
    let path = if v.is_undefined() {
        Path::new()
    } else if let Some(p) = super::as_thing::<PathObject>(vm, v) {
        p.0.clone()
    } else {
        Path::parse_svg(&vm.to_text(v)?)
    };
    let proto = proto(vm, "Path2D");
    Ok(new_thing(vm, proto, PathObject(path)))
}

fn add_path(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let Some(path) = super::as_thing::<PathObject>(vm, v).map(|p| p.0.clone()) else {
        return vm.type_error("parameter 1 is not of type 'Path2D'.");
    };
    let m = args.get(vm, 1);
    let m = if m.is_undefined() { Transform::IDENTITY } else { matrix_of(vm, m)? };
    this_thing::<PathObject>(vm, args)?.0.extend(&path, &m);
    DONE
}

/// Arguments that are a path, a rule or both.
fn path_args(vm: &mut Vm, args: Args, from: usize) -> JsResult<(Option<Path>, usize)> {
    let v = args.get(vm, from);
    match super::as_thing::<PathObject>(vm, v) {
        Some(p) => Ok((Some(p.0.clone()), from + 1)),
        None => Ok((None, from)),
    }
}

fn rule_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<FillRule> {
    let v = args.get(vm, i);
    if v.is_undefined() {
        return Ok(FillRule::NonZero);
    }
    let t = vm.to_text(v)?;
    match &t[..] {
        "nonzero" => Ok(FillRule::NonZero),
        "evenodd" => Ok(FillRule::EvenOdd),
        _ => vm.type_error(format!("The provided value '{t}' is not a valid enum value of type CanvasFillRule.")),
    }
}

fn fill(vm: &mut Vm, args: Args) -> R {
    let (path, i) = path_args(vm, args, 0)?;
    let rule = rule_arg(vm, args, i)?;
    let c = drawing(vm, args)?;
    match path {
        Some(p) => c.fill(&p, rule),
        None => {
            c.path();
            // It is not needed while it is drawn.
            let p = std::mem::take(&mut c.path);
            c.fill(&p, rule);
            c.path = p;
        }
    }
    DONE
}

fn stroke(vm: &mut Vm, args: Args) -> R {
    let (path, _) = path_args(vm, args, 0)?;
    let c = drawing(vm, args)?;
    match path {
        Some(p) => c.stroke(&p),
        None => {
            c.path();
            let p = std::mem::take(&mut c.path);
            c.stroke(&p);
            c.path = p;
        }
    }
    DONE
}

fn clip(vm: &mut Vm, args: Args) -> R {
    let (path, i) = path_args(vm, args, 0)?;
    let rule = rule_arg(vm, args, i)?;
    let c = this_context(vm, args)?;
    let path = path.unwrap_or_else(|| c.path().clone());
    c.surface.clip_path(&path, rule);
    DONE
}

fn is_in(vm: &mut Vm, args: Args, stroke: bool) -> R {
    let (path, i) = path_args(vm, args, 0)?;
    let (x, y) = (num_arg(vm, args, i)? as f32, num_arg(vm, args, i + 1)? as f32);
    let rule = if stroke { FillRule::NonZero } else { rule_arg(vm, args, i + 2)? };
    let c = this_context(vm, args)?;
    let m = c.surface.transform();
    let mut path = path.unwrap_or_else(|| c.path().clone());
    if stroke {
        path = c.now.line.outline(&path, m.max_scale());
    }
    Ok(Value::bool(
        x.is_finite() && y.is_finite() && m.invert().is_some_and(|i| path.contains(i.apply(pt(x, y)), rule)),
    ))
}

fn clear_rect(vm: &mut Vm, args: Args) -> R {
    let Some([x, y, w, h]) = numbers(vm, args)? else { return DONE };
    let c = drawing(vm, args)?;
    let s = &mut c.surface;
    let r = positive(x, y, w, h);
    s.save();
    s.set_alpha(1.0);
    s.set_blend(if c.is_opaque { BlendMode::SourceOver } else { BlendMode::DestinationOut });
    s.fill_rect(r, &Color::BLACK.into());
    s.restore();
    DONE
}

fn positive(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x.min(x + w), y.min(y + h), w.abs(), h.abs())
}

fn fill_rect(vm: &mut Vm, args: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, args)? {
        let r = positive(x, y, w, h);
        let c = drawing(vm, args)?;
        if !r.is_empty() {
            c.draw(r, |c, s| c.fill_rect(r, &s.fill.paint()));
        }
    }
    DONE
}

fn stroke_rect(vm: &mut Vm, args: Args) -> R {
    if let Some([x, y, w, h]) = numbers(vm, args)? {
        let mut p = Path::new();
        if w == 0.0 && h == 0.0 {
            return DONE;
        } else if w == 0.0 || h == 0.0 {
            p.move_to(pt(x, y));
            p.line_to(pt(x + w, y + h));
        } else {
            add_box(&mut p, x, y, w, h);
        }
        drawing(vm, args)?.stroke(&p);
    }
    DONE
}

// ---- text -----------------------------------------------------------------------------------------------

fn font_info(p: &mut Page, id: u32) -> Option<(Rc<FontInfo>, bool)> {
    let c = p.js.look_at::<Context>(id)?;
    let (mut rtl, mut language) = (false, names::EMPTY);
    if let Owner::Node(n) = c.owner
        && c.now.direction == "inherit"
    {
        rtl = p.styler.style(n).is_some_and(|s| s.is_rtl());
        language = p.doc.language(n).map_or(names::EMPTY, |l| tb_dom::Atom::new(l));
    }
    rtl |= c.now.direction == "rtl";
    Some((p.fonts.get(&c.now.style, language), rtl))
}

/// A line of text ready to be drawn.
struct Written {
    runs: Vec<Run>,
    width: f32,
    /// Where it starts and where its baseline is relative to the given point.
    left: f32,
    up: f32,
    font: Rc<FontInfo>,
}

/// The heights of the square of a letter above and below the baseline.
fn em(font: &FontInfo) -> (f32, f32) {
    let (a, d) = font.text.fonts.primary().metrics.em;
    (a / (a + d) * font.text.size, d / (a + d) * font.text.size)
}

fn write(vm: &mut Vm, args: Args, text: &str) -> JsResult<Written> {
    let this = args.this(vm);
    this_context(vm, args)?;
    let id = super::thing_id(vm, this).unwrap_or(0);
    let p = page(vm);
    p.update_styles();
    let Some((font, rtl)) = font_info(p, id) else { return super::illegal(vm) };
    let text: String = text.chars().map(|c| if matches!(c, '\t' | '\n' | '\x0c' | '\r') { ' ' } else { c }).collect();
    let runs = tb_paint::shape_line(&text, &font.text, rtl);
    let width: f32 = runs.iter().map(|r| r.width).sum();
    let s = &this_context(vm, args)?.now;
    let left = match (s.align, rtl) {
        ("center", _) => -width / 2.0,
        ("right", _) | ("end", false) | ("start", true) => -width,
        _ => 0.0,
    };
    let (up, down) = em(&font);
    let up = match s.baseline {
        "top" => up,
        "hanging" => font.heights.ascent.f() * 0.8,
        "middle" => (up - down) / 2.0,
        "bottom" => -down,
        "ideographic" => -font.heights.descent.f(),
        _ => 0.0,
    };
    Ok(Written { runs, width, left, up, font })
}

fn draw_text(vm: &mut Vm, args: Args, stroke: bool) -> R {
    let text = text_arg(vm, args, 0)?;
    let (x, y) = (num_arg(vm, args, 1)? as f32, num_arg(vm, args, 2)? as f32);
    let limit = super::opt_num_arg(vm, args, 3, f64::INFINITY)? as f32;
    if !x.is_finite() || !y.is_finite() || limit.is_nan() || limit <= 0.0 || text.is_empty() {
        return DONE;
    }
    let w = write(vm, args, &text)?;
    drawing(vm, args)?;
    let this = args.this(vm);
    let id = super::thing_id(vm, this).unwrap_or(0);
    let Page { js, cache, .. } = page(vm);
    let Some(c) = js.thing::<Context>(id) else { return DONE };
    let m = c.surface.transform();
    // Text that is too long is squeezed.
    let k = if w.width > limit { limit / w.width } else { 1.0 };
    if k != 1.0 {
        c.surface.set_transform(
            m.then_inner(&Transform::translate(x, 0.0))
                .then_inner(&Transform::scale(k, 1.0))
                .then_inner(&Transform::translate(-x, 0.0)),
        );
    }
    let at = pt(x + w.left, y + w.up);
    if stroke {
        let path = tb_paint::text_shapes(&w.runs, at);
        c.stroke(&path);
    } else {
        // Letters can reach out of their line.
        let size = w.font.text.size;
        let area = Rect::new(at.x - size, at.y - size * 2.0, w.width + size * 2.0, size * 3.0);
        c.draw(area, |c, s| tb_paint::draw_text(c, cache, &w.runs, at, &s.fill.paint()));
    }
    c.surface.set_transform(m);
    DONE
}

struct Metrics {
    written: Written,
    bounds: Option<Rect>,
}
impl Thing for Metrics {}

fn measure_text(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let written = write(vm, args, &text)?;
    let proto = proto(vm, "TextMetrics");
    Ok(new_thing(vm, proto, Metrics { written, bounds: None }))
}

fn metric(vm: &mut Vm, args: Args, f: impl Fn(&mut Metrics) -> f32) -> R {
    let m = this_thing::<Metrics>(vm, args)?;
    let v = f(m) as f64;
    Ok(Value::num(if v == 0.0 { 0.0 } else { v }))
}

impl Metrics {
    /// The area of the ink around the given point.
    fn ink(&mut self) -> Rect {
        let w = &self.written;
        *self.bounds.get_or_insert_with(|| {
            let path = tb_paint::text_shapes(&w.runs, pt(w.left, w.up));
            if path.is_empty() { Rect::default() } else { path.tight_bounds() }
        })
    }
}

// ---- pictures ------------------------------------------------------------------------------------------------

fn draw_image(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let n = args.len();
    let mut r = [0.0f32; 8];
    let count = match n {
        0..=2 => return vm.type_error(format!("3 arguments required, but only {n} present.")),
        3 | 4 => 2,
        5..=8 => 4,
        _ => 8,
    };
    for (i, r) in r.iter_mut().take(count).enumerate() {
        *r = num_arg(vm, args, i + 1)? as f32;
        if !r.is_finite() {
            return DONE;
        }
    }
    let k = this_context(vm, args)?.surface.transform().max_scale();
    // Drawings are made in the size in which they are shown.
    let wanted = match count {
        4 => Some((r[2].abs() * k, r[3].abs() * k)),
        2 => None,
        _ => Some((0.0, 0.0)),
    };
    let Some((image, w, h)) = source_of(vm, v, wanted, k)? else { return DONE };
    let (src, dst) = match count {
        2 => (Rect::new(0.0, 0.0, w, h), Rect::new(r[0], r[1], w, h)),
        4 => (Rect::new(0.0, 0.0, w, h), Rect::new(r[0], r[1], r[2], r[3])),
        _ => (positive(r[0], r[1], r[2], r[3]), Rect::new(r[4], r[5], r[6], r[7])),
    };
    let c = drawing(vm, args)?;
    // Only what is within the picture is drawn, in its place.
    let whole = Rect::new(0.0, 0.0, w, h);
    let part = src.intersect(&whole);
    if part.is_empty() || dst.w == 0.0 || dst.h == 0.0 {
        return DONE;
    }
    let (sx, sy) = (dst.w / src.w, dst.h / src.h);
    let to = Rect::new(dst.x + (part.x - src.x) * sx, dst.y + (part.y - src.y) * sy, part.w * sx, part.h * sy);
    let (px, py) = (image.width() as f32 / w, image.height() as f32 / h);
    let from = Rect::new(part.x * px, part.y * py, part.w * px, part.h * py);
    let area = positive(to.x, to.y, to.w, to.h);
    c.draw(area, |c, s| {
        if to.w < 0.0 || to.h < 0.0 {
            // The other way round.
            let (fx, fy) = (if to.w < 0.0 { -1.0 } else { 1.0 }, if to.h < 0.0 { -1.0 } else { 1.0 });
            let m = c.transform();
            c.set_transform(m.then_inner(&Transform::translate(to.x, to.y)).then_inner(&Transform::scale(fx, fy)));
            c.draw_image(&image, from, Rect::new(0.0, 0.0, to.w.abs(), to.h.abs()), s.sampling());
        } else {
            c.draw_image(&image, from, to, s.sampling());
        }
    });
    DONE
}

fn create_gradient(vm: &mut Vm, shape: Shape) -> R {
    let proto = proto(vm, "CanvasGradient");
    Ok(new_thing(vm, proto, RampObject(Rc::new(RefCell::new(Ramp { shape, stops: Vec::new(), made: None })))))
}

fn all_numbers<const N: usize>(vm: &mut Vm, args: Args) -> JsResult<[f32; N]> {
    match numbers(vm, args)? {
        Some(v) => Ok(v),
        None => vm.type_error("The provided double value is non-finite."),
    }
}

fn linear_gradient(vm: &mut Vm, args: Args) -> R {
    let [a, b, c, d] = all_numbers(vm, args)?;
    create_gradient(vm, Shape::Linear { from: pt(a, b), to: pt(c, d) })
}

fn radial_gradient(vm: &mut Vm, args: Args) -> R {
    let [a, b, r0, c, d, r1] = all_numbers(vm, args)?;
    if r0 < 0.0 || r1 < 0.0 {
        return Err(dom_error(vm, "IndexSizeError", "A radius is negative."));
    }
    create_gradient(vm, Shape::Radial { from: pt(a, b), r0, to: pt(c, d), r1 })
}

fn conic_gradient(vm: &mut Vm, args: Args) -> R {
    let [angle, x, y] = all_numbers(vm, args)?;
    create_gradient(vm, Shape::Conic { center: pt(x, y), angle })
}

fn add_color_stop(vm: &mut Vm, args: Args) -> R {
    let at = num_arg(vm, args, 0)?;
    let text = text_arg(vm, args, 1)?;
    if !(0.0..=1.0).contains(&at) {
        return Err(dom_error(
            vm,
            "IndexSizeError",
            &format!("The provided value ({at}) is outside the range (0.0, 1.0)."),
        ));
    }
    let Some(color) = color_of(page(vm), None, &text) else {
        return Err(dom_error(
            vm,
            "SyntaxError",
            &format!("The value provided ('{text}') could not be parsed as a color."),
        ));
    };
    let r = this_thing::<RampObject>(vm, args)?.0.clone();
    let mut r = r.borrow_mut();
    let i = r.stops.partition_point(|s| s.at <= at as f32);
    r.stops.insert(i, Stop { at: at as f32, color });
    r.made = None;
    DONE
}

fn create_pattern(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let repeat = args.get(vm, 1);
    let repeat = if repeat.is_nullish() { String::new() } else { vm.to_text(repeat)? };
    let (x, y) = match &repeat[..] {
        "" | "repeat" => (Extend::Repeat, Extend::Repeat),
        "repeat-x" => (Extend::Repeat, Extend::None),
        "repeat-y" => (Extend::None, Extend::Repeat),
        "no-repeat" => (Extend::None, Extend::None),
        r => {
            let m =
                format!("The provided type ('{r}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'.");
            return Err(dom_error(vm, "SyntaxError", &m));
        }
    };
    let Some((image, w, _)) = source_of(vm, v, None, 1.0)? else { return Ok(Value::NULL) };
    let k = w / image.width() as f32;
    let sampling = this_context(vm, args)?.now.sampling();
    let p = Pattern { image, transform: Transform::scale(k, k), x, y, sampling };
    let proto = proto(vm, "CanvasPattern");
    Ok(new_thing(vm, proto, PatternObject(Rc::new(RefCell::new(p)))))
}

// ---- styles ------------------------------------------------------------------------------------------------------

fn parse<T: Css>(text: &str) -> Option<T> {
    let mut p = Parser::new(text);
    let v = T::parse(&mut p)?;
    p.done(v)
}

/// The colour of a text. `currentcolor` is that of an element.
fn color_of(p: &mut Page, node: Option<NodeId>, text: &str) -> Option<Color> {
    if let Some(c) = p.js.canvases.colors.get(text) {
        return Some(*c);
    }
    let css: CssColor = parse(text)?;
    let style = node.and_then(|n| p.styler.style(n).cloned());
    let color = match style {
        Some(s) => s.paint(&css),
        None => Style::initial().paint(&css),
    };
    if !text.to_ascii_lowercase().contains("current") {
        if p.js.canvases.colors.len() > 2000 {
            p.js.canvases.colors.clear();
        }
        p.js.canvases.colors.insert(text.to_string(), color);
    }
    Some(color)
}

fn color_text(c: Color) -> String {
    let [r, g, b, a] = c.to_rgba8();
    if a == 255 {
        return format!("#{r:02x}{g:02x}{b:02x}");
    }
    // As short as it can be without becoming another one.
    let short = (a as f64 / 255.0 * 100.0).round() / 100.0;
    let alpha = if (short * 255.0).round() == a as f64 { short } else { (a as f64 / 255.0 * 1000.0).round() / 1000.0 };
    format!("rgba({r}, {g}, {b}, {alpha})")
}

fn ink_value(vm: &mut Vm, ink: Ink) -> R {
    Ok(match ink {
        Ink::Color(c) => vm.str(&color_text(c)),
        Ink::Gradient(v, _) | Ink::Pattern(v, _) => v,
    })
}

fn read_ink(vm: &mut Vm, args: Args) -> JsResult<Option<Ink>> {
    let v = args.get(vm, 0);
    if let Some(r) = super::as_thing::<RampObject>(vm, v) {
        return Ok(Some(Ink::Gradient(v, r.0.clone())));
    }
    if let Some(r) = super::as_thing::<PatternObject>(vm, v) {
        return Ok(Some(Ink::Pattern(v, r.0.clone())));
    }
    let text = vm.to_text(v)?;
    let node = node_of(vm, args)?;
    Ok(color_of(page(vm), node, &text).map(Ink::Color))
}

fn node_of(vm: &mut Vm, args: Args) -> JsResult<Option<NodeId>> {
    Ok(match this_context(vm, args)?.owner {
        Owner::Node(n) => Some(n),
        Owner::Object(_) => None,
    })
}

/// A number that is set if it fits.
fn set_number(vm: &mut Vm, args: Args, fits: impl Fn(f32) -> bool, f: impl FnOnce(&mut Settings, f32)) -> R {
    let v = args.get(vm, 0);
    let v = vm.to_num(v)? as f32;
    let c = this_context(vm, args)?;
    if v.is_finite() && fits(v) {
        f(&mut c.now, v);
    }
    DONE
}

/// One of some words.
fn set_word(vm: &mut Vm, args: Args, words: &[&'static str], f: impl FnOnce(&mut Settings, &'static str)) -> R {
    let v = args.get(vm, 0);
    let text = vm.to_text(v)?;
    let c = this_context(vm, args)?;
    if let Some(w) = words.iter().find(|w| **w == text) {
        f(&mut c.now, w);
    }
    DONE
}

fn number(vm: &mut Vm, args: Args, f: impl Fn(&Settings) -> f32) -> R {
    let v = f(&this_context(vm, args)?.now);
    // What was given with few digits is given back like that.
    Ok(Value::num(format!("{v}").parse().unwrap_or(v as f64)))
}

fn word(vm: &mut Vm, args: Args, f: impl Fn(&Settings) -> &'static str) -> R {
    let v = f(&this_context(vm, args)?.now);
    Ok(name_value(vm, v))
}

const CAPS: [(&str, Cap); 3] = [("butt", Cap::Butt), ("round", Cap::Round), ("square", Cap::Square)];
const JOINS: [(&str, Join); 3] = [("miter", Join::Miter), ("round", Join::Round), ("bevel", Join::Bevel)];

fn set_font(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    if *this_context(vm, args)?.now.font == text {
        return DONE;
    }
    let node = node_of(vm, args)?;
    let p = page(vm);
    p.update_styles();
    let node = node.filter(|n| p.doc.node(*n).connected);
    let Some(style) = super::fonts::parse_font(p, node, &text) else { return DONE };
    let s = &mut this_context(vm, args)?.now;
    // What belongs to other attributes stays.
    let mut new = style;
    for p in [
        tb_css::properties::Property::LetterSpacing,
        tb_css::properties::Property::WordSpacing,
        tb_css::properties::Property::FontKerning,
    ] {
        new.set(s.style.get(p));
    }
    s.font = font_text(&new).into();
    s.style = Rc::new(new);
    DONE
}

/// The font as scripts read it.
fn font_text(s: &Style) -> String {
    use tb_css::properties::Property as P;
    let get = |p| {
        let mut out = String::new();
        s.write(p, &mut out);
        out
    };
    let mut parts = Vec::new();
    for (p, normal) in
        [(P::FontStyle, "normal"), (P::FontCaps, "normal"), (P::FontWeight, "400"), (P::FontStretch, "100%")]
    {
        let t = get(p);
        if t != normal {
            parts.push(if t == "700" { "bold".to_string() } else { t });
        }
    }
    parts.push(get(P::FontSize));
    parts.push(get(P::FontFamily));
    parts.join(" ")
}

/// Changes a property of the style behind the font.
fn set_style(vm: &mut Vm, args: Args, name: &str) -> R {
    let text = text_arg(vm, args, 0)?;
    let mut block = tb_css::declaration::Block::default();
    if !block.set_text(name, &text, false, &|u| u.to_string()) {
        return DONE;
    }
    let node = node_of(vm, args)?;
    let p = page(vm);
    let Some(target) = node.filter(|n| p.doc.node(*n).connected).or(p.doc.document_element()) else { return DONE };
    let env = crate::page::PageEnv { fonts: &p.fonts, base: &p.base };
    let target = tb_css::animate::Target { node: target, pseudo: None };
    let frames = [(0.0, tb_css::types::time::Easing::Linear, block)];
    let values = p.styler.keyframes(&p.doc, &env, target, &frames).remove(0).values;
    let s = &mut this_context(vm, args)?.now;
    let mut style = (*s.style).clone();
    for v in values {
        style.set(v);
    }
    s.style = Rc::new(style);
    DONE
}

fn style_text(vm: &mut Vm, args: Args, p: tb_css::properties::Property) -> R {
    let mut out = String::new();
    this_context(vm, args)?.now.style.write(p, &mut out);
    if out == "normal"
        && matches!(p, tb_css::properties::Property::LetterSpacing | tb_css::properties::Property::WordSpacing)
    {
        out = "0px".into();
    }
    Ok(vm.str(&out))
}

fn set_filter(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let node = node_of(vm, args)?;
    let filters: Vec<Filter> = if text.trim() == "none" {
        Vec::new()
    } else {
        let Some(f) = parse::<tb_css::types::paint::Filters>(&text) else { return DONE };
        let style = node.and_then(|n| page(vm).styler.style(n).cloned()).unwrap_or_else(|| Rc::new(Style::initial()));
        tb_paint::to_filters(&f.0, &style, |l| l.px().unwrap_or(0.0))
    };
    let s = &mut this_context(vm, args)?.now;
    (s.filter, s.filters) = (text.into(), filters.into());
    DONE
}

// ---- transforms ----------------------------------------------------------------------------------------------------

/// The numbers of an object like a `DOMMatrix`.
fn matrix_of(vm: &mut Vm, v: Value) -> JsResult<Transform> {
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for (i, names) in
        [["a", "m11"], ["b", "m12"], ["c", "m21"], ["d", "m22"], ["e", "m41"], ["f", "m42"]].iter().enumerate()
    {
        for n in names {
            let x = option(vm, v, n)?;
            if !x.is_undefined() {
                m[i] = vm.to_num(x)?;
                break;
            }
        }
    }
    let [a, b, c, d, e, f] = m.map(|v| v as f32);
    Ok(Transform::new(a, b, c, d, e, f))
}

fn change_transform(vm: &mut Vm, args: Args, m: Transform, replaces: bool) -> R {
    let c = this_context(vm, args)?;
    if replaces {
        c.surface.set_transform(m)
    } else {
        c.surface.concat(&m)
    }
    DONE
}

fn set_transform(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    if v.is_undefined() || v.is_object() {
        let m = matrix_of(vm, v)?;
        return change_transform(vm, args, m, true);
    }
    match numbers(vm, args)? {
        Some([a, b, c, d, e, f]) => change_transform(vm, args, Transform::new(a, b, c, d, e, f), true),
        None => DONE,
    }
}

// ---- the element -----------------------------------------------------------------------------------------------------

/// Makes the context of an element or another object. `None` if there is one of another kind.
pub(crate) fn make_context(vm: &mut Vm, owner: Owner, size: (u32, u32), options: Value) -> JsResult<(u32, Value)> {
    let alpha = option(vm, options, "alpha")?;
    let is_opaque = !alpha.is_undefined() && !vm.truthy(alpha);
    let name =
        if matches!(owner, Owner::Node(_)) { "CanvasRenderingContext2D" } else { "OffscreenCanvasRenderingContext2D" };
    let proto = proto(vm, name);
    let v = new_thing(vm, proto, Context::new(size, owner, is_opaque));
    Ok((super::thing_id(vm, v).unwrap_or(0), v))
}

fn get_context(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let kind = text_arg(vm, args, 0)?;
    let options = args.get(vm, 1);
    page(vm).absorb();
    let known = page(vm).js.canvases.nodes.get(&n).map(|c| c.1);
    let class = if kind == "bitmaprenderer" { 1 } else { 0 };
    if kind != "2d" && kind != "bitmaprenderer" {
        return Ok(Value::NULL);
    }
    if let Some(v) = known {
        return Ok(v);
    }
    let size = size_of(&page(vm).doc, n);
    let (id, v) = make_context(vm, Owner::Node(n), size, options)?;
    if class == 1
        && let Some(o) = v.as_object()
    {
        let p = proto(vm, "ImageBitmapRenderingContext");
        vm.heap.set_proto(o, Some(p));
    }
    page(vm).js.canvases.nodes.insert(n, (id, v));
    Ok(v)
}

/// The picture of a canvas, which is empty before something has been drawn.
pub(crate) fn picture(p: &Page, n: NodeId) -> Image {
    let (w, h) = size_of(&p.doc, n);
    image(&p.js, n).unwrap_or_else(|| Image::new(w, h, vec![0; w as usize * h as usize]))
}

fn set_size(vm: &mut Vm, args: Args, name: tb_dom::Atom) -> R {
    let n = this_node(vm, args)?;
    let v = args.get(vm, 0);
    let v = vm.to_num(v)?;
    let v = if v.is_finite() && v >= 0.0 { v as u32 } else { 0 };
    let p = page(vm);
    p.absorb();
    p.doc.set_attribute(n, name, v.to_string());
    let size = size_of(&p.doc, n);
    let id = p.js.canvases.nodes.get(&n).map(|c| c.0);
    if let Some(c) = id.and_then(|id| p.js.thing::<Context>(id)) {
        c.reset(size);
        p.needs_paint = true;
    }
    DONE
}

pub(crate) fn install(vm: &mut Vm) {
    let gradient = interface(vm, "CanvasGradient", None, None);
    vm.methods(gradient, &[("addColorStop", 2, add_color_stop)]);
    let pattern = interface(vm, "CanvasPattern", None, None);
    let set_pattern: NativeFn = |vm, args| {
        let v = args.get(vm, 0);
        let m = matrix_of(vm, v)?;
        this_thing::<PatternObject>(vm, args)?.0.borrow_mut().transform = m;
        DONE
    };
    vm.methods(pattern, &[("setTransform", 0, set_pattern)]);
    let path = interface(vm, "Path2D", None, Some((0, new_path)));
    vm.methods(path, &[("addPath", 1, add_path)]);
    path_methods(vm, path);
    let metrics = interface(vm, "TextMetrics", None, None);
    properties(
        vm,
        metrics,
        &[
            ("width", |vm, args| metric(vm, args, |m| m.written.width), None),
            ("actualBoundingBoxLeft", |vm, args| metric(vm, args, |m| -m.ink().x), None),
            ("actualBoundingBoxRight", |vm, args| metric(vm, args, |m| m.ink().right()), None),
            ("actualBoundingBoxAscent", |vm, args| metric(vm, args, |m| -m.ink().y), None),
            ("actualBoundingBoxDescent", |vm, args| metric(vm, args, |m| m.ink().bottom()), None),
            (
                "fontBoundingBoxAscent",
                |vm, args| metric(vm, args, |m| m.written.font.heights.ascent.f() - m.written.up),
                None,
            ),
            (
                "fontBoundingBoxDescent",
                |vm, args| metric(vm, args, |m| m.written.font.heights.descent.f() + m.written.up),
                None,
            ),
            ("emHeightAscent", |vm, args| metric(vm, args, |m| em(&m.written.font).0 - m.written.up), None),
            ("emHeightDescent", |vm, args| metric(vm, args, |m| em(&m.written.font).1 + m.written.up), None),
            ("alphabeticBaseline", |vm, args| metric(vm, args, |m| -m.written.up), None),
            (
                "hangingBaseline",
                |vm, args| metric(vm, args, |m| m.written.font.heights.ascent.f() * 0.8 - m.written.up),
                None,
            ),
            (
                "ideographicBaseline",
                |vm, args| metric(vm, args, |m| -m.written.font.heights.descent.f() - m.written.up),
                None,
            ),
        ],
    );

    for name in ["CanvasRenderingContext2D", "OffscreenCanvasRenderingContext2D"] {
        let p = interface(vm, name, None, None);
        path_methods(vm, p);
        context_methods(vm, p);
        context_properties(vm, p);
    }

    let e = proto(vm, "HTMLCanvasElement");
    vm.methods(
        e,
        &[
            ("getContext", 1, get_context),
            ("toDataURL", 0, |vm, args| {
                let n = this_node(vm, args)?;
                page(vm).absorb();
                let image = picture(page(vm), n);
                images::data_url(vm, args, &image)
            }),
            ("toBlob", 1, |vm, args| {
                let n = this_node(vm, args)?;
                page(vm).absorb();
                let image = picture(page(vm), n);
                images::to_blob(vm, args, &image)
            }),
        ],
    );
    let size: [super::Property; 2] = [
        (
            "width",
            |vm, args| {
                let n = this_node(vm, args)?;
                Ok(Value::num(size_of(&page(vm).doc, n).0 as f64))
            },
            Some(|vm, args| set_size(vm, args, names::WIDTH)),
        ),
        (
            "height",
            |vm, args| {
                let n = this_node(vm, args)?;
                Ok(Value::num(size_of(&page(vm).doc, n).1 as f64))
            },
            Some(|vm, args| set_size(vm, args, names::HEIGHT)),
        ),
    ];
    properties(vm, e, &size);
    images::install(vm);
}

fn path_methods(vm: &mut Vm, p: ObjId) {
    vm.methods(
        p,
        &[
            ("closePath", 0, close_path),
            ("moveTo", 2, move_to),
            ("lineTo", 2, line_to),
            ("quadraticCurveTo", 4, quad_to),
            ("bezierCurveTo", 6, cubic_to),
            ("arcTo", 5, arc_to),
            ("rect", 4, add_rect),
            ("roundRect", 4, round_rect),
            ("arc", 5, |vm, args| ellipse(vm, args, true)),
            ("ellipse", 7, |vm, args| ellipse(vm, args, false)),
        ],
    );
}

fn context_methods(vm: &mut Vm, p: ObjId) {
    vm.methods(
        p,
        &[
            ("save", 0, |vm, args| {
                let c = this_context(vm, args)?;
                // Scripts that never go back must not fill the memory.
                if c.stack.len() < 20_000 {
                    c.stack.push(c.now.clone());
                    c.surface.save();
                }
                DONE
            }),
            ("restore", 0, |vm, args| {
                let c = this_context(vm, args)?;
                if let Some(s) = c.stack.pop() {
                    c.now = s;
                    c.surface.restore();
                }
                DONE
            }),
            ("reset", 0, |vm, args| {
                let c = drawing(vm, args)?;
                c.reset(c.size);
                DONE
            }),
            ("isContextLost", 0, |_, _| Ok(Value::FALSE)),
            ("getContextAttributes", 0, |vm, args| {
                let alpha = !this_context(vm, args)?.is_opaque;
                let space = name_value(vm, "srgb");
                let list = [
                    ("alpha", Value::bool(alpha)),
                    ("colorSpace", space),
                    ("desynchronized", Value::FALSE),
                    ("willReadFrequently", Value::FALSE),
                ];
                Ok(plain_object(vm, &list))
            }),
            ("scale", 2, |vm, args| match numbers(vm, args)? {
                Some([x, y]) => change_transform(vm, args, Transform::scale(x, y), false),
                None => DONE,
            }),
            ("rotate", 1, |vm, args| match numbers(vm, args)? {
                Some([a]) => change_transform(vm, args, Transform::rotate(a), false),
                None => DONE,
            }),
            ("translate", 2, |vm, args| match numbers(vm, args)? {
                Some([x, y]) => change_transform(vm, args, Transform::translate(x, y), false),
                None => DONE,
            }),
            ("transform", 6, |vm, args| match numbers(vm, args)? {
                Some([a, b, c, d, e, f]) => change_transform(vm, args, Transform::new(a, b, c, d, e, f), false),
                None => DONE,
            }),
            ("setTransform", 0, set_transform),
            ("resetTransform", 0, |vm, args| change_transform(vm, args, Transform::IDENTITY, true)),
            ("getTransform", 0, |vm, args| {
                let m = this_context(vm, args)?.surface.transform();
                super::svg::matrix(vm, &m)
            }),
            ("beginPath", 0, |vm, args| {
                let c = this_context(vm, args)?;
                c.path.clear();
                c.space = c.surface.transform();
                DONE
            }),
            ("fill", 0, fill),
            ("stroke", 0, stroke),
            ("clip", 0, clip),
            ("isPointInPath", 2, |vm, args| is_in(vm, args, false)),
            ("isPointInStroke", 2, |vm, args| is_in(vm, args, true)),
            ("clearRect", 4, clear_rect),
            ("fillRect", 4, fill_rect),
            ("strokeRect", 4, stroke_rect),
            ("fillText", 3, |vm, args| draw_text(vm, args, false)),
            ("strokeText", 3, |vm, args| draw_text(vm, args, true)),
            ("measureText", 1, measure_text),
            ("drawImage", 3, draw_image),
            ("drawFocusIfNeeded", 1, |_, _| DONE),
            ("createLinearGradient", 4, linear_gradient),
            ("createRadialGradient", 6, radial_gradient),
            ("createConicGradient", 3, conic_gradient),
            ("createPattern", 2, create_pattern),
            ("setLineDash", 1, |vm, args| {
                let v = args.get(vm, 0);
                let mut out = Vec::new();
                for v in vm.iterate_to_vec(v)? {
                    let n = vm.to_num(v)? as f32;
                    if !n.is_finite() || n < 0.0 {
                        return DONE;
                    }
                    out.push(n);
                }
                if out.len() % 2 == 1 {
                    out.extend_from_within(..);
                }
                this_context(vm, args)?.now.line.dash = out;
                DONE
            }),
            ("getLineDash", 0, |vm, args| {
                let all = this_context(vm, args)?.now.line.dash.iter().map(|v| Value::num(*v as f64)).collect();
                Ok(vm.new_array(all))
            }),
            ("createImageData", 1, images::create_image_data),
            ("getImageData", 4, |vm, args| {
                let [x, y, w, h] = all_numbers(vm, args)?;
                let r = positive(x.trunc(), y.trunc(), w.trunc(), h.trunc());
                if r.is_empty() {
                    return Err(dom_error(vm, "IndexSizeError", "The source width or height is 0."));
                }
                if r.w as u64 * r.h as u64 > MAX_PIXELS {
                    return vm.range_error("Out of memory at ImageData creation");
                }
                let c = this_context(vm, args)?;
                let (w, h) = (r.w as u32, r.h as u32);
                let pixels = c.surface.read(r.x as i32, r.y as i32, w, h);
                let bytes: Vec<u8> =
                    pixels.iter().flat_map(|p| tb_gfx::image::unpremultiply(*p).to_le_bytes()).collect();
                images::image_data(vm, w, h, bytes)
            }),
            ("putImageData", 3, put_image_data),
            ("transferFromImageBitmap", 1, |vm, args| {
                let v = args.get(vm, 0);
                let image = images::take_bitmap(vm, v);
                let c = drawing(vm, args)?;
                if let Some(i) = image {
                    c.reset((i.width(), i.height()));
                    let r = Rect::new(0.0, 0.0, i.width() as f32, i.height() as f32);
                    c.surface.draw_image(&i, r, r, Sampling::Pixelated);
                }
                DONE
            }),
        ],
    );
}

fn put_image_data(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let mut at = [0.0; 6];
    for (i, a) in at.iter_mut().enumerate() {
        *a = super::opt_num_arg(vm, args, i + 1, 0.0)?;
    }
    let Some((w, h, bytes)) = images::read_image_data(vm, v)? else {
        return vm.type_error("parameter 1 is not of type 'ImageData'.");
    };
    let mut part = tb_gfx::IRect::sized(w, h);
    if args.len() >= 7 {
        let r = positive(at[2] as f32, at[3] as f32, at[4] as f32, at[5] as f32);
        part = r.round_out().intersect(&part);
    }
    let pixels: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|b| tb_gfx::image::premultiply(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        .collect();
    let c = drawing(vm, args)?;
    c.surface.write(at[0] as i32, at[1] as i32, w, &pixels, part);
    DONE
}

fn context_properties(vm: &mut Vm, p: ObjId) {
    use tb_css::properties::Property as P;
    let list: &[super::Property] = &[
        (
            "canvas",
            |vm, args| {
                Ok(match this_context(vm, args)?.owner {
                    Owner::Node(n) => wrap(vm, n),
                    Owner::Object(v) => v,
                })
            },
            None,
        ),
        (
            "fillStyle",
            |vm, args| {
                let ink = this_context(vm, args)?.now.fill.clone();
                ink_value(vm, ink)
            },
            Some(|vm, args| {
                if let Some(i) = read_ink(vm, args)? {
                    this_context(vm, args)?.now.fill = i;
                }
                DONE
            }),
        ),
        (
            "strokeStyle",
            |vm, args| {
                let ink = this_context(vm, args)?.now.stroke.clone();
                ink_value(vm, ink)
            },
            Some(|vm, args| {
                if let Some(i) = read_ink(vm, args)? {
                    this_context(vm, args)?.now.stroke = i;
                }
                DONE
            }),
        ),
        (
            "lineWidth",
            |vm, args| number(vm, args, |s| s.line.width),
            Some(|vm, args| set_number(vm, args, |v| v > 0.0, |s, v| s.line.width = v)),
        ),
        (
            "miterLimit",
            |vm, args| number(vm, args, |s| s.line.miter_limit),
            Some(|vm, args| set_number(vm, args, |v| v > 0.0, |s, v| s.line.miter_limit = v)),
        ),
        (
            "lineDashOffset",
            |vm, args| number(vm, args, |s| s.line.dash_offset),
            Some(|vm, args| set_number(vm, args, |_| true, |s, v| s.line.dash_offset = v)),
        ),
        (
            "lineCap",
            |vm, args| word(vm, args, |s| CAPS.iter().find(|c| c.1 == s.line.cap).map_or("butt", |c| c.0)),
            Some(|vm, args| {
                set_word(vm, args, &CAPS.map(|c| c.0), |s, w| {
                    s.line.cap = CAPS.iter().find(|c| c.0 == w).map_or(Cap::Butt, |c| c.1);
                })
            }),
        ),
        (
            "lineJoin",
            |vm, args| word(vm, args, |s| JOINS.iter().find(|c| c.1 == s.line.join).map_or("miter", |c| c.0)),
            Some(|vm, args| {
                set_word(vm, args, &JOINS.map(|c| c.0), |s, w| {
                    s.line.join = JOINS.iter().find(|c| c.0 == w).map_or(Join::Miter, |c| c.1);
                })
            }),
        ),
        (
            "globalAlpha",
            |vm, args| number(vm, args, |s| s.alpha),
            Some(|vm, args| set_number(vm, args, |v| (0.0..=1.0).contains(&v), |s, v| s.alpha = v)),
        ),
        (
            "globalCompositeOperation",
            |vm, args| word(vm, args, |s| s.blend.name()),
            Some(|vm, args| {
                let text = text_arg(vm, args, 0)?;
                if let Some(b) = BlendMode::from_name(&text) {
                    this_context(vm, args)?.now.blend = b;
                }
                DONE
            }),
        ),
        (
            "shadowOffsetX",
            |vm, args| number(vm, args, |s| s.shadow.x),
            Some(|vm, args| set_number(vm, args, |_| true, |s, v| s.shadow.x = v)),
        ),
        (
            "shadowOffsetY",
            |vm, args| number(vm, args, |s| s.shadow.y),
            Some(|vm, args| set_number(vm, args, |_| true, |s, v| s.shadow.y = v)),
        ),
        (
            "shadowBlur",
            |vm, args| number(vm, args, |s| s.shadow_blur),
            Some(|vm, args| set_number(vm, args, |v| v >= 0.0, |s, v| s.shadow_blur = v)),
        ),
        (
            "shadowColor",
            |vm, args| {
                let c = this_context(vm, args)?.now.shadow_color;
                Ok(vm.str(&color_text(c)))
            },
            Some(|vm, args| {
                let text = text_arg(vm, args, 0)?;
                let node = node_of(vm, args)?;
                if let Some(c) = color_of(page(vm), node, &text) {
                    this_context(vm, args)?.now.shadow_color = c;
                }
                DONE
            }),
        ),
        (
            "filter",
            |vm, args| {
                let t = this_context(vm, args)?.now.filter.clone();
                Ok(vm.str(&t))
            },
            Some(set_filter),
        ),
        (
            "imageSmoothingEnabled",
            |vm, args| Ok(Value::bool(this_context(vm, args)?.now.smooth)),
            Some(|vm, args| {
                let on = super::bool_arg(vm, args, 0);
                this_context(vm, args)?.now.smooth = on;
                DONE
            }),
        ),
        (
            "imageSmoothingQuality",
            |vm, args| word(vm, args, |s| s.quality),
            Some(|vm, args| set_word(vm, args, &["low", "medium", "high"], |s, w| s.quality = w)),
        ),
        (
            "font",
            |vm, args| {
                let t = this_context(vm, args)?.now.font.clone();
                Ok(vm.str(&t))
            },
            Some(set_font),
        ),
        (
            "textAlign",
            |vm, args| word(vm, args, |s| s.align),
            Some(|vm, args| set_word(vm, args, &["start", "end", "left", "right", "center"], |s, w| s.align = w)),
        ),
        (
            "textBaseline",
            |vm, args| word(vm, args, |s| s.baseline),
            Some(|vm, args| {
                let all = ["top", "hanging", "middle", "alphabetic", "ideographic", "bottom"];
                set_word(vm, args, &all, |s, w| s.baseline = w)
            }),
        ),
        (
            "direction",
            |vm, args| word(vm, args, |s| s.direction),
            Some(|vm, args| set_word(vm, args, &["ltr", "rtl", "inherit"], |s, w| s.direction = w)),
        ),
        (
            "textRendering",
            |vm, args| word(vm, args, |s| s.rendering),
            Some(|vm, args| {
                let all = ["auto", "optimizeSpeed", "optimizeLegibility", "geometricPrecision"];
                set_word(vm, args, &all, |s, w| s.rendering = w)
            }),
        ),
        (
            "letterSpacing",
            |vm, args| style_text(vm, args, P::LetterSpacing),
            Some(|vm, args| set_style(vm, args, "letter-spacing")),
        ),
        (
            "wordSpacing",
            |vm, args| style_text(vm, args, P::WordSpacing),
            Some(|vm, args| set_style(vm, args, "word-spacing")),
        ),
        (
            "fontKerning",
            |vm, args| style_text(vm, args, P::FontKerning),
            Some(|vm, args| set_style(vm, args, "font-kerning")),
        ),
        (
            "fontVariantCaps",
            |vm, args| style_text(vm, args, P::FontCaps),
            Some(|vm, args| set_style(vm, args, "font-variant-caps")),
        ),
    ];
    properties(vm, p, list);
}
