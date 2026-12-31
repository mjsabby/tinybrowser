//! What drawings offer to scripts: their sizes, positions and coordinates.

use super::{
    R, dom_error, interface, name_value, node, num_arg, page, plain_object, properties, proto, text_arg, this_node,
    wrap, wrap_opt,
};
use crate::page::Page;
use tb_dom::{Atom, Document, Namespace, NodeId, names};
use tb_gfx::path::FillRule;
use tb_gfx::{Path, Point, Rect, Size, Stroke, Transform, pt};
use tb_js::{Args, JsResult, Value, Vm};
use tb_paint::Svg;

/// Whether an element is inside of a drawing, so that it has no box.
pub(crate) fn is_drawn(d: &Document, n: NodeId) -> bool {
    let is_svg = |n: NodeId| d.element(n).is_some_and(|e| e.namespace == Namespace::Svg);
    is_svg(n) && d.parent(n).is_some_and(is_svg)
}

/// The `svg` element that has a box in the page.
fn outermost(d: &Document, n: NodeId) -> NodeId {
    let mut at = n;
    while is_drawn(d, at) {
        at = d.parent(at).unwrap_or(at);
        if d.parent(at).is_none() {
            break;
        }
    }
    at
}

fn svg(p: &Page) -> Svg<'_> {
    Svg { doc: &p.doc, styler: &p.styler, fonts: &p.layout.fonts }
}

/// The size of the drawing around an element.
fn area_of(p: &Page, n: NodeId) -> Rect {
    let top = outermost(&p.doc, n);
    let placed = p.box_of(top).and_then(|b| p.layout.placed(b));
    let size = placed.map_or(Size::new(300.0, 150.0), |b| {
        let s = b.fragment.content_area().size();
        Size::new(s.w.f(), s.h.f())
    });
    Rect::new(0.0, 0.0, size.w, size.h)
}

/// The size that percentages refer to.
fn view(p: &Page, n: NodeId) -> Size {
    svg(p).view_of(n, area_of(p, n))
}

/// From the coordinates inside of an element to those of the window.
fn to_window(p: &Page, n: NodeId) -> Transform {
    let area = area_of(p, n);
    let own = svg(p).matrix(n, true, area);
    let Some(id) = p.box_of(outermost(&p.doc, n)) else { return own };
    let Some(placed) = p.layout.placed(id) else { return own };
    let corner = placed.fragment.content_area();
    p.geometry(|g| {
        let l = g.of(id);
        let k = g.scale;
        Transform::scale(1.0 / k, 1.0 / k)
            .then_inner(&l.m)
            .then_inner(&Transform::translate(l.at.x, l.at.y))
            .then_inner(&Transform::scale(k, k))
            .then_inner(&Transform::translate(corner.x0.f(), corner.y0.f()))
            .then_inner(&own)
    })
}

/// The rectangle around a part of a drawing in the window.
pub(crate) fn window_bounds(p: &Page, n: NodeId) -> Rect {
    if p.styler.style(n).is_none() {
        return Rect::default();
    }
    to_window(p, n).apply_rect(&svg(p).bounds(n, view(p, n), 0))
}

fn get_bbox(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let r = if p.styler.style(n).is_some() { svg(p).bounds(n, view(p, n), 0) } else { Rect::default() };
    Ok(super::element::dom_rect(vm, "SVGRect", r.x as f64, r.y as f64, r.w as f64, r.h as f64))
}

/// Makes a `DOMMatrix`.
pub(crate) fn matrix(vm: &mut Vm, m: &Transform) -> R {
    let f = super::window::own(vm, "DOMMatrix")?;
    let all = [m.a, m.b, m.c, m.d, m.e, m.f].iter().map(|v| Value::num(*v as f64)).collect();
    let list = vm.new_array(all);
    vm.construct(f, &[list], f)
}

fn point(vm: &mut Vm, p: Point) -> R {
    let f = super::window::own(vm, "DOMPoint")?;
    vm.construct(f, &[Value::num(p.x as f64), Value::num(p.y as f64)], f)
}

fn point_arg(vm: &mut Vm, args: Args) -> JsResult<Point> {
    let v = args.get(vm, 0);
    let x = super::num_option(vm, v, "x", 0.0)?;
    let y = super::num_option(vm, v, "y", 0.0)?;
    Ok(pt(x as f32, y as f32))
}

fn get_ctm(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    // Relative to the closest drawing around.
    let m = svg(p).matrix(n, true, area_of(p, n));
    let near = p.doc.ancestors(n).find(|a| p.doc.element(*a).is_some_and(|e| e.name == names::SVG));
    let base = near.filter(|a| is_drawn(&p.doc, *a)).map(|a| svg(p).matrix(a, false, area_of(p, a)));
    let m = base.and_then(|b| b.invert()).map_or(m, |b| b.then_inner(&m));
    matrix(vm, &m)
}

fn get_screen_ctm(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let m = to_window(p, n);
    matrix(vm, &m)
}

/// The line around a shape.
fn outline(vm: &mut Vm, args: Args) -> JsResult<std::sync::Arc<Path>> {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_styles();
    Ok(svg(p).outline(n, view(p, n), None).map_or_else(Default::default, |o| o.to_path()))
}

fn total_length(vm: &mut Vm, args: Args) -> R {
    Ok(Value::num(outline(vm, args)?.length() as f64))
}

fn point_at_length(vm: &mut Vm, args: Args) -> R {
    let o = outline(vm, args)?;
    let at = num_arg(vm, args, 0)? as f32;
    let at = at.clamp(0.0, o.length());
    let p = o.point_at(at).map_or(Point::default(), |p| p.0);
    point(vm, p)
}

fn is_point_in_fill(vm: &mut Vm, args: Args) -> R {
    let o = outline(vm, args)?;
    let at = point_arg(vm, args)?;
    let n = this_node(vm, args)?;
    let rule = page(vm).styler.style(n).map_or(FillRule::NonZero, |s| match s.svg.fill_rule {
        tb_css::types::FillRule::EvenOdd => FillRule::EvenOdd,
        _ => FillRule::NonZero,
    });
    Ok(Value::bool(o.contains(at, rule)))
}

fn is_point_in_stroke(vm: &mut Vm, args: Args) -> R {
    let o = outline(vm, args)?;
    let at = point_arg(vm, args)?;
    let n = this_node(vm, args)?;
    let p = page(vm);
    let width = p.styler.style(n).map_or(1.0, |s| s.svg.stroke_width.resolve(view(p, n).w));
    let line = Stroke { width, ..Stroke::default() }.outline(&o, 1.0);
    Ok(Value::bool(line.contains(at, FillRule::NonZero)))
}

// ---- texts ------------------------------------------------------------------------------------

/// The characters of a text with their places: start, end and the line below.
fn characters(p: &Page, n: NodeId) -> Vec<(f32, f32, f32)> {
    let mut out = Vec::new();
    for t in svg(p).texts(n, view(p, n)) {
        let mut x = t.at.x;
        for r in &t.runs {
            for (_, _, width) in r.clusters() {
                out.push((x, x + width, t.at.y));
                x += width;
            }
        }
    }
    out
}

fn text_length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let w: f32 = svg(p).texts(n, view(p, n)).iter().map(|t| t.width).sum();
    Ok(Value::num(w as f64))
}

fn char_count(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = page(vm).doc.text_content(n);
    Ok(Value::num(node::units(text.trim()) as f64))
}

fn sub_length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let (from, count) = (num_arg(vm, args, 0)?.max(0.0) as usize, num_arg(vm, args, 1)?.max(0.0) as usize);
    let p = page(vm);
    p.update_layout();
    let w: f32 = characters(p, n).iter().skip(from).take(count).map(|c| c.1 - c.0).sum();
    Ok(Value::num(w as f64))
}

fn char_place(vm: &mut Vm, args: Args, end: bool) -> R {
    let n = this_node(vm, args)?;
    let i = num_arg(vm, args, 0)?.max(0.0) as usize;
    let p = page(vm);
    p.update_layout();
    match characters(p, n).get(i).copied() {
        Some(c) => point(vm, pt(if end { c.1 } else { c.0 }, c.2)),
        None => Err(dom_error(vm, "IndexSizeError", "The index provided is out of range.")),
    }
}

// ---- values of attributes -----------------------------------------------------------------------

const LENGTHS: [&str; 15] =
    ["x", "y", "width", "height", "cx", "cy", "r", "rx", "ry", "x1", "y1", "x2", "y2", "startOffset", "offset"];

/// A length as an attribute gives it. The object is made anew each time.
fn length(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = LENGTHS[vm.captured(args, 0).as_num() as usize];
    let p = page(vm);
    p.update_layout();
    let v = view(p, n);
    let base = match name {
        "y" | "height" | "cy" | "ry" | "y1" | "y2" => v.h,
        "r" => ((v.w * v.w + v.h * v.h) / 2.0).sqrt(),
        _ => v.w,
    };
    let is_size = matches!(name, "width" | "height") && p.doc.element(n).is_some_and(|e| e.name == names::SVG);
    let value = svg(p).length(n, name, base).unwrap_or(if is_size { base } else { 0.0 });
    let default = if is_size { "100%" } else { "0" };
    let text = p.doc.attribute(n, Atom::new(name)).map_or(default.to_string(), |t| t.to_string());
    let (value, text) = (Value::num(value as f64), vm.str(&text));
    let own = plain_object(vm, &[("value", value), ("valueAsString", text), ("valueInSpecifiedUnits", value)]);
    Ok(plain_object(vm, &[("baseVal", own), ("animVal", own)]))
}

fn view_box(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let r = svg(page(vm)).view_box(n).unwrap_or_default();
    let v = super::element::dom_rect(vm, "SVGRect", r.x as f64, r.y as f64, r.w as f64, r.h as f64);
    Ok(plain_object(vm, &[("baseVal", v), ("animVal", v)]))
}

/// A text that an attribute gives, such as the classes.
fn animated_text(vm: &mut Vm, args: Args, name: Atom) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let text = d.attribute(n, name).or_else(|| d.attribute(n, Atom::find(&format!("xlink:{}", name.as_str()))?));
    let text = text.cloned();
    let v = vm.str(text.as_deref().unwrap_or(""));
    Ok(plain_object(vm, &[("baseVal", v), ("animVal", v)]))
}

fn set_class(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let v = text_arg(vm, args, 0)?;
    page(vm).doc.set_attribute(n, names::CLASS, v);
    Ok(Value::UNDEFINED)
}

fn transform(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let name = [names::TRANSFORM, names::GRADIENT_TRANSFORM, names::PATTERN_TRANSFORM];
    let text = name.iter().find_map(|a| page(vm).doc.attribute(n, *a).cloned());
    let mut all = Vec::new();
    // One entry for each function.
    if let Some(t) = &text {
        for part in t.split_inclusive(')').filter(|p| p.contains('(')) {
            all.push(tb_paint::svg_transform(part));
        }
    }
    let whole = all.iter().fold(Transform::IDENTITY, |a, b| a.then_inner(b));
    let mut entries = Vec::new();
    let outer = vm.new_array(Vec::new());
    for m in &all {
        let m = matrix(vm, m)?;
        let o = plain_object(vm, &[("type", Value::int(1)), ("matrix", m)]);
        entries.push(o);
        // Keeps them while others are made.
        vm.set_str(outer, "last", o)?;
    }
    let count = Value::num(entries.len() as f64);
    let list = vm.new_array(entries);
    let m = matrix(vm, &whole)?;
    let one = if text.is_some_and(|t| !t.trim().is_empty()) {
        plain_object(vm, &[("type", Value::int(1)), ("matrix", m)])
    } else {
        Value::NULL
    };
    vm.set_str(list, "numberOfItems", count)?;
    let consolidate = vm.native_closure("consolidate", 0, |vm, args| Ok(vm.captured(args, 0)), vec![one]);
    vm.set_str(list, "consolidate", consolidate)?;
    let get = vm.native("getItem", 1, |vm, args| {
        let this = args.this(vm);
        let i = args.get(vm, 0);
        let key = vm.to_key(i)?;
        vm.get(this, key)
    });
    vm.set_str(list, "getItem", Value::object(get))?;
    Ok(plain_object(vm, &[("baseVal", list), ("animVal", list)]))
}

fn points(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let text = page(vm).doc.attribute(n, names::POINTS).cloned().unwrap_or_default();
    let numbers: Vec<f64> =
        text.split([' ', ',', '\n', '\t', '\r']).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    let list = vm.new_array(Vec::new());
    for (i, p) in numbers.chunks_exact(2).enumerate() {
        let v = plain_object(vm, &[("x", Value::num(p[0])), ("y", Value::num(p[1]))]);
        vm.set(list, tb_js::PropKey::Index(i as u32), v)?;
    }
    let count = Value::num((numbers.len() / 2) as f64);
    vm.set_str(list, "numberOfItems", count)?;
    Ok(list)
}

fn owner_svg(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let d = &page(vm).doc;
    let found =
        d.ancestors(n).find(|a| d.element(*a).is_some_and(|e| e.name == names::SVG && e.namespace == Namespace::Svg));
    Ok(wrap_opt(vm, found))
}

fn by_id(vm: &mut Vm, args: Args) -> R {
    let n = this_node(vm, args)?;
    let id = text_arg(vm, args, 0)?;
    let d = &page(vm).doc;
    let found = d.descendants(n).find(|c| d.element(*c).and_then(|e| e.id()).is_some_and(|i| **i == *id));
    Ok(found.map_or(Value::NULL, |n| wrap(vm, n)))
}

/// Interfaces with those above and the elements that they are for.
const INTERFACES: &[(&str, &str, &str)] = &[
    ("SVGElement", "Element", ""),
    ("SVGGraphicsElement", "SVGElement", "switch"),
    ("SVGGeometryElement", "SVGGraphicsElement", ""),
    ("SVGSVGElement", "SVGGraphicsElement", "svg"),
    ("SVGGElement", "SVGGraphicsElement", "g"),
    ("SVGAElement", "SVGGraphicsElement", "a"),
    ("SVGDefsElement", "SVGGraphicsElement", "defs"),
    ("SVGUseElement", "SVGGraphicsElement", "use"),
    ("SVGImageElement", "SVGGraphicsElement", "image"),
    ("SVGForeignObjectElement", "SVGGraphicsElement", "foreignObject"),
    ("SVGSymbolElement", "SVGGraphicsElement", "symbol"),
    ("SVGPathElement", "SVGGeometryElement", "path"),
    ("SVGRectElement", "SVGGeometryElement", "rect"),
    ("SVGCircleElement", "SVGGeometryElement", "circle"),
    ("SVGEllipseElement", "SVGGeometryElement", "ellipse"),
    ("SVGLineElement", "SVGGeometryElement", "line"),
    ("SVGPolylineElement", "SVGGeometryElement", "polyline"),
    ("SVGPolygonElement", "SVGGeometryElement", "polygon"),
    ("SVGTextContentElement", "SVGGraphicsElement", ""),
    ("SVGTextPositioningElement", "SVGTextContentElement", ""),
    ("SVGTextElement", "SVGTextPositioningElement", "text"),
    ("SVGTSpanElement", "SVGTextPositioningElement", "tspan"),
    ("SVGTextPathElement", "SVGTextContentElement", "textPath"),
    ("SVGClipPathElement", "SVGElement", "clipPath"),
    ("SVGMaskElement", "SVGElement", "mask"),
    ("SVGMarkerElement", "SVGElement", "marker"),
    ("SVGPatternElement", "SVGElement", "pattern"),
    ("SVGGradientElement", "SVGElement", ""),
    ("SVGLinearGradientElement", "SVGGradientElement", "linearGradient"),
    ("SVGRadialGradientElement", "SVGGradientElement", "radialGradient"),
    ("SVGStopElement", "SVGElement", "stop"),
    ("SVGTitleElement", "SVGElement", "title"),
    ("SVGDescElement", "SVGElement", "desc"),
    ("SVGStyleElement", "SVGElement", "style"),
    ("SVGScriptElement", "SVGElement", "script"),
];

pub(crate) fn interface_of(name: Atom) -> &'static str {
    INTERFACES.iter().find(|i| i.2 == name.as_str() && !i.2.is_empty()).map_or("SVGElement", |i| i.0)
}

pub(crate) fn install(vm: &mut Vm) {
    for (name, parent, _) in INTERFACES {
        interface(vm, name, Some(parent), None);
    }
    let p = proto(vm, "SVGElement");
    super::element::html_or_svg(vm, p);
    properties(
        vm,
        p,
        &[
            ("ownerSVGElement", owner_svg, None),
            ("viewportElement", owner_svg, None),
            ("className", |vm, args| animated_text(vm, args, names::CLASS), Some(set_class)),
        ],
    );
    let p = proto(vm, "SVGGraphicsElement");
    vm.methods(p, &[("getBBox", 0, get_bbox), ("getCTM", 0, get_ctm), ("getScreenCTM", 0, get_screen_ctm)]);
    properties(vm, p, &[("transform", transform, None)]);
    let p = proto(vm, "SVGGeometryElement");
    vm.methods(
        p,
        &[
            ("getTotalLength", 0, total_length),
            ("getPointAtLength", 1, point_at_length),
            ("isPointInFill", 0, is_point_in_fill),
            ("isPointInStroke", 0, is_point_in_stroke),
        ],
    );
    let p = proto(vm, "SVGTextContentElement");
    vm.methods(
        p,
        &[
            ("getComputedTextLength", 0, text_length),
            ("getNumberOfChars", 0, char_count),
            ("getSubStringLength", 2, sub_length),
            ("getStartPositionOfChar", 1, |vm, args| char_place(vm, args, false)),
            ("getEndPositionOfChar", 1, |vm, args| char_place(vm, args, true)),
        ],
    );
    let lengths: [(&str, &str); 13] = [
        ("SVGSVGElement", "x y width height"),
        ("SVGRectElement", "x y width height rx ry"),
        ("SVGImageElement", "x y width height"),
        ("SVGUseElement", "x y width height"),
        ("SVGForeignObjectElement", "x y width height"),
        ("SVGPatternElement", "x y width height"),
        ("SVGMaskElement", "x y width height"),
        ("SVGCircleElement", "cx cy r"),
        ("SVGEllipseElement", "cx cy rx ry"),
        ("SVGLineElement", "x1 y1 x2 y2"),
        ("SVGLinearGradientElement", "x1 y1 x2 y2"),
        ("SVGRadialGradientElement", "cx cy r"),
        ("SVGTextPathElement", "startOffset"),
    ];
    for (name, list) in lengths {
        let p = proto(vm, name);
        for l in list.split(' ') {
            let i = LENGTHS.iter().position(|k| *k == l).unwrap_or(0);
            let Some(k) = LENGTHS.get(i) else { continue };
            vm.accessor_with(p, k, length, None, Value::int(i as i32), tb_js::attr::ALL);
        }
    }
    for name in ["SVGSVGElement", "SVGSymbolElement", "SVGMarkerElement", "SVGPatternElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("viewBox", view_box, None)]);
    }
    for (name, property) in [("SVGGradientElement", "gradientTransform"), ("SVGPatternElement", "patternTransform")] {
        let p = proto(vm, name);
        properties(vm, p, &[(property, transform, None)]);
    }
    for name in ["SVGPolylineElement", "SVGPolygonElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("points", points, None)]);
    }
    for name in ["SVGAElement", "SVGUseElement", "SVGImageElement", "SVGGradientElement", "SVGPatternElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("href", |vm, args| animated_text(vm, args, names::HREF), None)]);
    }
    let p = proto(vm, "SVGSVGElement");
    vm.methods(
        p,
        &[
            ("createSVGPoint", 0, |vm, _| point(vm, Point::default())),
            ("createSVGMatrix", 0, |vm, _| matrix(vm, &Transform::IDENTITY)),
            ("createSVGRect", 0, |vm, _| Ok(super::element::dom_rect(vm, "SVGRect", 0.0, 0.0, 0.0, 0.0))),
            ("getElementById", 1, by_id),
        ],
    );
}
