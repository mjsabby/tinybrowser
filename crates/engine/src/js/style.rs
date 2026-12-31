//! Styles for scripts: the `style` property of elements, computed values and style sheets.

use super::{
    R, Thing, as_node, as_thing, class, dom_error, interface, key_text, name_value, new_thing, opt_text_arg, page,
    part_of, plain_object, properties, proto, text_arg, this_thing, wrap_opt,
};
use crate::page::join;
use crate::page::{Page, PageEnv, page as page_of};
use std::collections::HashMap;
use std::rc::Rc;
use tb_css::condition::{supports, supports_declaration};
use tb_css::custom::Syntax;
use tb_css::declaration::Block;
use tb_css::length::{Context, Length, write_number};
use tb_css::properties::{Property, Style};
use tb_css::selector::{self, Pseudo};
use tb_css::sheet::{Message, RuleKind, Sheet};
use tb_css::shorthand::{self, Shorthand};
use tb_css::styler::resolved;
use tb_css::tokens::{Parser, write_ident};
use tb_css::types::{Auto, BoxSizing, Display, Position};
use tb_dom::{Atom, NodeId, names};
use tb_js::{Args, HostClass, HostRef, JsResult, ObjId, PropKey, Value, Vm, attr};

/// What an object with declarations refers to, in the tag of its reference: the `style`
/// attribute, a rule, or computed values, which can be those of a pseudo-element.
const INLINE: u16 = 0;
pub(crate) const RULE: u16 = 1;
const COMPUTED: u16 = 2;

const PSEUDOS: [Pseudo; 11] = [
    Pseudo::Before,
    Pseudo::After,
    Pseudo::Marker,
    Pseudo::Placeholder,
    Pseudo::Selection,
    Pseudo::Backdrop,
    Pseudo::FileButton,
    Pseudo::SliderTrack,
    Pseudo::SliderThumb,
    Pseudo::ProgressBar,
    Pseudo::ProgressValue,
];

/// The names that scripts use for CSS properties, such as `backgroundColor`.
#[derive(Default)]
pub(crate) struct NameCache(HashMap<PropKey, Option<Rc<str>>>);

fn is_property(name: &str) -> bool {
    name.starts_with("--")
        || Property::from_name(name).is_some()
        || Shorthand::from_name(name).is_some()
        || name == "all"
}

/// The CSS name for the name of a property of a script.
pub(crate) fn css_name(vm: &mut Vm, key: PropKey) -> Option<Rc<str>> {
    if let Some(n) = page(vm).js.names.0.get(&key) {
        return n.clone();
    }
    let text = key_text(vm, key)?;
    let mut name = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if c.is_ascii_uppercase() {
            name.push('-');
        }
        name.push(c.to_ascii_lowercase());
    }
    if name.starts_with("webkit-") {
        name.insert(0, '-');
    }
    let known = !text.starts_with("--") && is_property(&name);
    let name: Option<Rc<str>> = known.then(|| name.into());
    page(vm).js.names.0.insert(key, name.clone());
    name
}

/// The name that scripts use for a property.
pub(crate) fn script_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for c in name.chars() {
        if c == '-' {
            upper = !out.is_empty();
        } else if std::mem::take(&mut upper) {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) const CLASS: HostClass =
    HostClass { name: "CSSStyleDeclaration", get: Some(get), set: Some(set), delete: None, keys: None };

fn get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    if let PropKey::Index(i) = key {
        let name = names_of(vm, r).get(i as usize).cloned();
        return Ok(name.map(|n| name_value(vm, &n)));
    }
    let Some(name) = css_name(vm, key) else { return Ok(None) };
    let text = read(vm, r, &name).0;
    Ok(Some(vm.str(&text)))
}

fn set(vm: &mut Vm, r: HostRef, key: PropKey, v: Value) -> JsResult<bool> {
    let Some(name) = css_name(vm, key) else { return Ok(false) };
    let text = if v.is_null() { String::new() } else { vm.to_text(v)? };
    write(vm, r, &name, &text, false)?;
    Ok(true)
}

fn names_of(vm: &mut Vm, r: HostRef) -> Vec<String> {
    match r.tag {
        INLINE => {
            let p = page(vm);
            let b = inline(p, NodeId::from_index(r.id as usize));
            b.map_or(Vec::new(), |b| b.names().into_iter().map(String::from).collect())
        }
        RULE => rule_block(vm, r.id).map_or(Vec::new(), |b| b.names().into_iter().map(String::from).collect()),
        _ => {
            let mut all: Vec<String> = Property::ALL.iter().map(|p| p.name().to_string()).collect();
            all.retain(|n| !n.starts_with("-tb-"));
            all.sort();
            all
        }
    }
}

/// The declarations in the `style` attribute.
pub(crate) fn inline(p: &mut Page, n: NodeId) -> Option<&Rc<Block>> {
    let env = PageEnv { fonts: &p.fonts, base: &p.base };
    p.styler.read_inline(&p.doc, &env, n);
    p.styler.inline(n)
}

/// Adds declarations to the attribute of an element.
pub(crate) fn add_inline(p: &mut Page, n: NodeId, text: &str) {
    let mut block = inline(p, n).map_or_else(Block::default, |b| (**b).clone());
    let base = p.base.clone();
    let mut any = false;
    for (name, value) in text.split(';').filter_map(|d| d.split_once(':')) {
        any |= block.set_text(name.trim(), value.trim(), false, &|u| join(&base, u));
    }
    if any {
        let text = p.styler.set_inline(n, block);
        p.doc.set_attribute(n, names::STYLE, text);
    }
}

/// The value of a property and whether it is important.
fn read(vm: &mut Vm, r: HostRef, name: &str) -> (String, bool) {
    match r.tag {
        INLINE => {
            let p = page(vm);
            inline(p, NodeId::from_index(r.id as usize)).and_then(|b| b.get(name)).unwrap_or_default()
        }
        RULE => rule_block(vm, r.id).and_then(|b| b.get(name)).unwrap_or_default(),
        t => {
            take_adopted(vm);
            let pseudo = (t > COMPUTED).then(|| PSEUDOS[(t - COMPUTED - 1) as usize]);
            (computed(page(vm), NodeId::from_index(r.id as usize), pseudo, name), false)
        }
    }
}

fn write(vm: &mut Vm, r: HostRef, name: &str, text: &str, important: bool) -> JsResult<()> {
    change(vm, r, |b, join| b.set_text(name, text, important, join))
}

/// Changes the declarations of an attribute or of a rule by a function that returns whether
/// there is anything new.
fn change(vm: &mut Vm, r: HostRef, f: impl FnOnce(&mut Block, &dyn Fn(&str) -> String) -> bool) -> JsResult<()> {
    match r.tag {
        INLINE => {
            let n = NodeId::from_index(r.id as usize);
            let p = page(vm);
            let mut block = inline(p, n).map_or_else(Block::default, |b| (**b).clone());
            let base = p.base.clone();
            if f(&mut block, &|u| join(&base, u)) {
                let text = p.styler.set_inline(n, block);
                p.doc.set_attribute(n, names::STYLE, text);
            }
            Ok(())
        }
        RULE => {
            let p = page(vm);
            let Some(RuleObject { sheet, id }) = p.js.thing::<RuleObject>(r.id) else { return Ok(()) };
            let (sheet, id) = (sheet.clone(), *id);
            let base = p.base.clone();
            let changed = sheet.with_rule(id, |rule| match &mut rule.kind {
                RuleKind::Style { block, .. } => f(Rc::make_mut(block), &|u| join(&base, u)),
                _ => false,
            });
            if changed == Some(true) {
                sheet.touch();
                p.sheets.changed = true;
            }
            Ok(())
        }
        _ => Err(dom_error(
            vm,
            "NoModificationAllowedError",
            "These styles are computed, and therefore the property is read-only.",
        )),
    }
}

fn this_style(vm: &mut Vm, args: Args) -> JsResult<HostRef> {
    match vm.host_ref(args.this(vm)).filter(|r| r.class == class::STYLE) {
        Some(r) => Ok(r),
        None => super::illegal(vm),
    }
}

/// A name as the methods take it.
fn name_arg(vm: &mut Vm, args: Args) -> JsResult<String> {
    let n = text_arg(vm, args, 0)?;
    Ok(if n.starts_with("--") { n } else { n.to_ascii_lowercase() })
}

fn get_property_value(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let name = name_arg(vm, args)?;
    let text = if is_property(&name) { read(vm, r, &name).0 } else { String::new() };
    Ok(vm.str(&text))
}

fn get_property_priority(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let name = name_arg(vm, args)?;
    let important = is_property(&name) && read(vm, r, &name).1;
    Ok(name_value(vm, if important { "important" } else { "" }))
}

fn set_property(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let name = name_arg(vm, args)?;
    let v = args.get(vm, 1);
    let text = if v.is_null() { String::new() } else { vm.to_text(v)? };
    let p = args.get(vm, 2);
    let priority = if p.is_nullish() { String::new() } else { vm.to_text(p)? };
    if (priority.is_empty() || priority.eq_ignore_ascii_case("important")) && is_property(&name) {
        write(vm, r, &name, &text, !priority.is_empty())?;
    }
    Ok(Value::UNDEFINED)
}

fn remove_property(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let name = name_arg(vm, args)?;
    let old = if is_property(&name) { read(vm, r, &name).0 } else { String::new() };
    change(vm, r, |b, _| {
        let before = b.names().len();
        b.remove(&name);
        b.names().len() != before
    })?;
    Ok(vm.str(&old))
}

fn css_text(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let text = match r.tag {
        INLINE => inline(page(vm), NodeId::from_index(r.id as usize)).map_or(String::new(), |b| b.write()),
        RULE => rule_block(vm, r.id).map_or(String::new(), |b| b.write()),
        _ => String::new(),
    };
    Ok(vm.str(&text))
}

fn set_css_text(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    change(vm, r, |b, join| {
        *b = Block::parse_attribute(&text, join, &mut |_, _| {});
        true
    })?;
    Ok(Value::UNDEFINED)
}

fn style_length(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    Ok(Value::num(names_of(vm, r).len() as f64))
}

fn style_item(vm: &mut Vm, args: Args) -> R {
    let r = this_style(vm, args)?;
    let i = super::num_arg(vm, args, 0)?.max(0.0) as usize;
    let name = names_of(vm, r).get(i).cloned().unwrap_or_default();
    Ok(vm.str(&name))
}

/// `element.style`.
pub(crate) fn of_element(vm: &mut Vm, args: Args) -> R {
    let n = super::this_node(vm, args)?;
    Ok(part_of(vm, n, class::STYLE, INLINE, "CSSStyleDeclaration"))
}

/// `element.style = "…"`.
pub(crate) fn set_of_element(vm: &mut Vm, args: Args) -> R {
    let n = super::this_node(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    page(vm).doc.set_attribute(n, names::STYLE, text);
    Ok(Value::UNDEFINED)
}

// ---- computed values ---------------------------------------------------------------------------

fn get_computed_style(vm: &mut Vm, args: Args) -> R {
    let Some(n) = as_node(vm, args.get(vm, 0)).filter(|n| page(vm).doc.element(*n).is_some()) else {
        return vm.type_error("parameter 1 is not of type 'Element'.");
    };
    let mut tag = COMPUTED;
    let v = args.get(vm, 1);
    if !v.is_nullish() {
        let name = vm.to_text(v)?;
        let name = name.trim_start_matches(':');
        if let Some(i) = PSEUDOS.iter().position(|p| p.name().trim_start_matches(':') == name) {
            tag = COMPUTED + 1 + i as u16;
        }
    }
    Ok(part_of(vm, n, class::STYLE, tag, "CSSStyleDeclaration"))
}

fn px(v: f32) -> String {
    let mut out = String::new();
    Length::Px(v).write(&mut out);
    out
}

/// Whether a value depends on the size or the place of the box.
fn needs_layout(p: Property) -> bool {
    use Property::*;
    matches!(
        p,
        Width
            | Height
            | Top
            | Right
            | Bottom
            | Left
            | MarginTop
            | MarginRight
            | MarginBottom
            | MarginLeft
            | PaddingTop
            | PaddingRight
            | PaddingBottom
            | PaddingLeft
            | Transform
            | TransformOrigin
            | GridTemplateColumns
            | GridTemplateRows
    )
}

fn matrix(t: &tb_gfx::Transform) -> String {
    let mut out = "matrix(".to_string();
    for (i, v) in [t.a, t.b, t.c, t.d, t.e, t.f].into_iter().enumerate() {
        out.push_str(if i > 0 { ", " } else { "" });
        write_number(v, &mut out);
    }
    out.push(')');
    out
}

/// The value that a property has for an element as a text.
pub(crate) fn computed(p: &mut Page, n: NodeId, pseudo: Option<Pseudo>, name: &str) -> String {
    if !p.doc.node(n).connected {
        return String::new();
    }
    let property = Property::from_name(name).map(|p| p.0);
    let shorthand = if property.is_none() { Shorthand::from_name(name) } else { None };
    let layout = pseudo.is_none()
        && (property.is_some_and(needs_layout)
            || shorthand.is_some_and(|s| s.longhands.iter().any(|p| needs_layout(*p))));
    if layout {
        p.update_layout()
    } else {
        p.update_styles()
    }
    let env = PageEnv { fonts: &p.fonts, base: &p.base };
    let style = match pseudo {
        Some(q) => p.styler.pseudo(&p.doc, &env, n, q),
        None => p.styler.style(n).cloned().or_else(|| p.styler.compute_hidden(&p.doc, &env, n)),
    };
    let Some(s) = style else { return String::new() };
    if name.starts_with("--") {
        return s.vars.get(Atom::new(name)).map_or(String::new(), |v| v.to_string());
    }
    let value = |q: Property| {
        if layout && let Some(v) = used(p, n, &s, q) {
            return v;
        }
        let line = if q == Property::LineHeight { line_height(p, n, &s) } else { 0.0 };
        resolved(&s, q, line)
    };
    match (property, shorthand) {
        (Some(q), _) => value(q),
        (_, Some(s)) => shorthand::write(s, &|q| Some(value(q))).unwrap_or_default(),
        _ => String::new(),
    }
}

fn line_height(p: &Page, n: NodeId, s: &Rc<Style>) -> f32 {
    let language = p.doc.language(n).map_or(names::EMPTY, |l| Atom::new(l));
    p.fonts.get(s, language).line_height().f()
}

/// Values as they are used for a box.
fn used(p: &Page, n: NodeId, s: &Style, q: Property) -> Option<String> {
    use Property as P;
    let id = p.box_of(n)?;
    let placed = p.layout.placed(id)?;
    let f = &placed.fragment;
    let b = &s.boxes;
    if b.display == Display::None {
        return None;
    }
    let (outer, content) = (f.size, f.content_area().size());
    let border_box = b.box_sizing == BoxSizing::Border;
    // The box around that percentages and offsets refer to.
    let parent = p.layout.placed(placed.parent);
    let is_absolute = matches!(b.position, Position::Absolute | Position::Fixed);
    let around = parent.map(|q| if is_absolute { q.fragment.padding_area() } else { q.fragment.content_area() });
    let base = around.map_or(p.viewport(), |a| (a.size().w.f(), a.size().h.f()));
    let margin = |m: &Auto<Length>| match m {
        Auto::Set(l) => l.resolve(base.0),
        Auto::Auto => 0.0,
    };
    let area = around.map(|a| {
        let (x, y) = (placed.at.x.f() - a.x0.f(), placed.at.y.f() - a.y0.f());
        (x, y, a.size().w.f() - x - outer.w.f(), a.size().h.f() - y - outer.h.f())
    });
    let is_flow_block = !is_absolute && super::html::is_block(b.display) && parent.is_some();
    let auto_margin = |m: &Auto<Length>, gap: Option<f32>| match m {
        Auto::Auto if is_flow_block => px(gap.unwrap_or(0.0).max(0.0)),
        m => px(margin(m)),
    };
    let offset = |own: &Auto<Length>, other: &Auto<Length>, base: f32, used: Option<f32>| match b.position {
        Position::Static => None,
        Position::Relative | Position::Sticky => match (own, other) {
            (Auto::Set(l), _) => Some(px(l.resolve(base))),
            (_, Auto::Set(l)) if b.position == Position::Relative => Some(px(-l.resolve(base))),
            _ if b.position == Position::Relative => Some("0px".into()),
            _ => None,
        },
        _ => match own {
            Auto::Set(l) => Some(px(l.resolve(base))),
            Auto::Auto => used.map(px),
        },
    };
    let (m, i) = (&s.boxes, &s.boxes);
    match q {
        P::Width => Some(px(if border_box { outer.w } else { content.w }.f())),
        P::Height => Some(px(if border_box { outer.h } else { content.h }.f())),
        P::MarginTop => Some(px(margin(&m.margin_top))),
        P::MarginBottom => Some(px(margin(&m.margin_bottom))),
        P::MarginLeft => Some(auto_margin(&m.margin_left, area.map(|a| a.0))),
        P::MarginRight => Some(auto_margin(&m.margin_right, area.map(|a| a.2))),
        P::PaddingTop => Some(px(f.padding.top.f())),
        P::PaddingRight => Some(px(f.padding.right.f())),
        P::PaddingBottom => Some(px(f.padding.bottom.f())),
        P::PaddingLeft => Some(px(f.padding.left.f())),
        P::Top => offset(&i.top, &i.bottom, base.1, area.map(|a| a.1 - margin(&m.margin_top))),
        P::Bottom => offset(&i.bottom, &i.top, base.1, area.map(|a| a.3 - margin(&m.margin_bottom))),
        P::Left => offset(&i.left, &i.right, base.0, area.map(|a| a.0 - margin(&m.margin_left))),
        P::Right => offset(&i.right, &i.left, base.0, area.map(|a| a.2 - margin(&m.margin_right))),
        P::Transform if !s.effects.transform.0.is_empty() => {
            Some(matrix(&s.effects.transform.matrix(outer.w.f(), outer.h.f())))
        }
        P::TransformOrigin => {
            let o = &s.effects.transform_origin;
            Some(format!("{} {}", px(o.0.resolve(outer.w.f())), px(o.1.resolve(outer.h.f()))))
        }
        P::GridTemplateColumns | P::GridTemplateRows => {
            let g = f.grid.as_ref()?;
            let list = if q == P::GridTemplateColumns { &g.columns } else { &g.rows };
            Some(list.iter().map(|v| px(v.f())).collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
        }
        _ => None,
    }
}

/// Reads a length outside of any element, such as those of `sizes`.
pub(crate) fn parse_length(p: &Page, text: &str) -> Option<f32> {
    let mut parser = Parser::new(text);
    let l = tb_css::length::length(&mut parser)?;
    let viewport = p.styler.device().viewport;
    parser.done(l)?.computed(&Context { viewport, ..Context::BASIC }).px()
}

// ---- style sheets ----------------------------------------------------------------------------------

/// A style sheet that a script has got hold of.
pub(crate) struct SheetObject {
    sheet: Rc<Sheet>,
    owner: Option<NodeId>,
    is_made: bool,
}
impl Thing for SheetObject {
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.owner);
    }
}

pub(crate) struct RuleObject {
    sheet: Rc<Sheet>,
    id: u64,
}
impl Thing for RuleObject {}

fn rule_block(vm: &mut Vm, thing: u32) -> Option<Rc<Block>> {
    let r = page(vm).js.thing::<RuleObject>(thing)?;
    let block = r.sheet.with_rule(r.id, |r| match &r.kind {
        RuleKind::Style { block, .. } => Some(block.clone()),
        _ => None,
    });
    block.flatten()
}

/// The object for a sheet, always the same one as long as it is in use.
fn sheet_object(vm: &mut Vm, sheet: &Rc<Sheet>, owner: Option<NodeId>) -> Value {
    if let Some(id) = page(vm).js.find_thing(|s: &SheetObject| Rc::ptr_eq(&s.sheet, sheet)) {
        return super::thing_wrapper(vm, id);
    }
    let proto = proto(vm, "CSSStyleSheet");
    new_thing(vm, proto, SheetObject { sheet: sheet.clone(), owner, is_made: false })
}

/// The `sheet` property of `style` and `link` elements.
fn sheet_of(vm: &mut Vm, args: Args) -> R {
    let n = super::this_node(vm, args)?;
    let p = page(vm);
    p.absorb();
    let sheet = p.sheets.all.iter().find(|s| s.0 == n).and_then(|s| s.1.clone());
    Ok(sheet.map_or(Value::NULL, |s| sheet_object(vm, &s, Some(n))))
}

/// `document.styleSheets`.
pub(crate) fn sheets(vm: &mut Vm, _: Args) -> R {
    let p = page(vm);
    p.absorb();
    p.sheets_in_order();
    let all: Vec<(NodeId, Rc<Sheet>)> =
        p.sheets.all.iter().filter_map(|s| s.1.clone().map(|sheet| (s.0, sheet))).collect();
    let all = all.into_iter().map(|(n, s)| sheet_object(vm, &s, Some(n))).collect();
    Ok(vm.new_array(all))
}

/// `document.adoptedStyleSheets`: an array that is looked at whenever styles are needed, so
/// scripts can add to it as well.
pub(crate) fn adopted(vm: &mut Vm, _: Args) -> R {
    if let Some(v) = page(vm).js.own.get("adopted") {
        return Ok(*v);
    }
    let v = vm.new_array(Vec::new());
    page(vm).js.own.insert("adopted", v);
    Ok(v)
}

pub(crate) fn set_adopted(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let list = vm.iterate_to_vec(v)?;
    for v in &list {
        if as_thing::<SheetObject>(vm, *v).is_none_or(|s| !s.is_made) {
            return vm.type_error("Failed to convert value to 'CSSStyleSheet'.");
        }
    }
    let v = vm.new_array(list);
    page(vm).js.own.insert("adopted", v);
    take_adopted(vm);
    Ok(Value::UNDEFINED)
}

/// Finds out whether a script has changed the list of sheets.
pub(crate) fn take_adopted(vm: &mut Vm) {
    let Some(v) = page(vm).js.own.get("adopted").copied() else { return };
    let list = vm.iterate_to_vec(v).unwrap_or_default();
    let mut new = Vec::new();
    for v in list {
        new.extend(as_thing::<SheetObject>(vm, v).map(|s| s.sheet.clone()));
    }
    let sheets = &mut page(vm).sheets;
    if new.len() != sheets.adopted.len() || new.iter().zip(&sheets.adopted).any(|(a, b)| !Rc::ptr_eq(a, b)) {
        sheets.adopted = new;
        sheets.changed = true;
    }
}

fn new_sheet(vm: &mut Vm, args: Args) -> R {
    let options = args.get(vm, 0);
    let media = super::text_option(vm, options, "media")?.unwrap_or_default();
    let disabled = super::option(vm, options, "disabled")?;
    let base = page(vm).base.to_string();
    let sheet = Sheet { base: base.into(), ..Sheet::default() };
    *sheet.media.borrow_mut() = tb_css::condition::Media::from_text(&media);
    sheet.disabled.set(vm.truthy(disabled));
    let proto = proto(vm, "CSSStyleSheet");
    Ok(new_thing(vm, proto, SheetObject { sheet: Rc::new(sheet), owner: None, is_made: true }))
}

fn this_sheet(vm: &mut Vm, args: Args) -> JsResult<Rc<Sheet>> {
    Ok(this_thing::<SheetObject>(vm, args)?.sheet.clone())
}

fn replace(vm: &mut Vm, args: Args) -> JsResult<()> {
    let sheet = this_sheet(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    let p = page(vm);
    let base = p.base.clone();
    let new = Sheet::parse(&text, &sheet.base, &|u| join(&base, u));
    *sheet.rules.borrow_mut() = new.rules.into_inner();
    sheet.touch();
    p.sheets.changed = true;
    tell(vm, &new.messages);
    Ok(())
}

fn tell(vm: &mut Vm, messages: &[Message]) {
    for m in messages.iter().take(20) {
        page(vm).log(tb_js::LogLevel::Warn, &format!("CSSStyleSheet:{}:{}: {}", m.line, m.column, m.text));
    }
}

/// The sheet and the rule that rules are added to or taken from.
fn place(vm: &mut Vm, args: Args) -> JsResult<(Rc<Sheet>, Option<u64>)> {
    let this = args.this(vm);
    if let Some(r) = as_thing::<RuleObject>(vm, this) {
        return Ok((r.sheet.clone(), Some(r.id)));
    }
    Ok((this_sheet(vm, args)?, None))
}

fn insert_rule(vm: &mut Vm, args: Args) -> R {
    let (sheet, inside) = place(vm, args)?;
    let text = text_arg(vm, args, 0)?;
    let at = super::opt_num_arg(vm, args, 1, 0.0)?;
    let base = page(vm).base.clone();
    match sheet.insert(&text, inside, at.max(0.0) as usize, &|u| join(&base, u)) {
        Ok(messages) => tell(vm, &messages),
        Err(m) => {
            let name = if m.contains("no such place") { "IndexSizeError" } else { "SyntaxError" };
            return Err(dom_error(vm, name, &format!("Failed to parse the rule '{text}': {m}")));
        }
    }
    page(vm).sheets.changed = true;
    Ok(Value::num(at))
}

fn delete_rule(vm: &mut Vm, args: Args) -> R {
    let (sheet, inside) = place(vm, args)?;
    let at = super::num_arg(vm, args, 0)?;
    if !sheet.remove(inside, at.max(0.0) as usize) {
        return Err(dom_error(vm, "IndexSizeError", "The index is out of range"));
    }
    page(vm).sheets.changed = true;
    Ok(Value::UNDEFINED)
}

fn rule_interface(k: &RuleKind) -> &'static str {
    match k {
        RuleKind::Style { .. } => "CSSStyleRule",
        RuleKind::Media(..) => "CSSMediaRule",
        RuleKind::Supports(..) => "CSSSupportsRule",
        RuleKind::Container(..) => "CSSContainerRule",
        RuleKind::Layer(..) => "CSSLayerBlockRule",
        RuleKind::LayerOrder(..) => "CSSLayerStatementRule",
        RuleKind::Scope(..) => "CSSScopeRule",
        RuleKind::StartingStyle(..) => "CSSStartingStyleRule",
        RuleKind::Import(..) => "CSSImportRule",
        RuleKind::Keyframes(..) => "CSSKeyframesRule",
        RuleKind::FontFace(..) => "CSSFontFaceRule",
        RuleKind::Property(..) => "CSSPropertyRule",
    }
}

fn css_rules(vm: &mut Vm, args: Args) -> R {
    let (sheet, inside) = place(vm, args)?;
    let read = |l: &[tb_css::sheet::Rule]| l.iter().map(|r| (r.id, rule_interface(&r.kind))).collect::<Vec<_>>();
    let all = match inside {
        Some(id) => sheet.with_rule(id, |r| read(r.rules())).unwrap_or_default(),
        None => read(&sheet.rules.borrow()),
    };
    let mut out = Vec::new();
    for (id, name) in all {
        let known = page(vm).js.find_thing(|r: &RuleObject| r.id == id);
        let v = match known {
            Some(t) => super::thing_wrapper(vm, t),
            None => {
                let proto = proto(vm, name);
                new_thing(vm, proto, RuleObject { sheet: sheet.clone(), id })
            }
        };
        // The list is only built up here, so nothing is collected in between.
        out.push(v);
    }
    Ok(vm.new_array(out))
}

/// Reads something of the rule that `this` is.
fn of_rule<T>(vm: &mut Vm, args: Args, f: impl FnOnce(&mut tb_css::sheet::Rule) -> T) -> JsResult<Option<T>> {
    let r = this_thing::<RuleObject>(vm, args)?;
    let (sheet, id) = (r.sheet.clone(), r.id);
    Ok(sheet.with_rule(id, f))
}

fn rule_text(vm: &mut Vm, args: Args) -> R {
    let text = of_rule(vm, args, |r| {
        let mut out = String::new();
        r.write(&mut out);
        out
    })?;
    Ok(vm.str(&text.unwrap_or_default()))
}

fn selector_text(vm: &mut Vm, args: Args) -> R {
    let text = of_rule(vm, args, |r| {
        let mut out = String::new();
        if let RuleKind::Style { selectors, .. } = &r.kind {
            selector::write_list(selectors, &mut out);
        }
        out
    })?;
    Ok(vm.str(&text.unwrap_or_default()))
}

fn set_selector_text(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let Ok(new) = selector::parse_text(&text) else { return Ok(Value::UNDEFINED) };
    of_rule(vm, args, |r| {
        if let RuleKind::Style { selectors, .. } = &mut r.kind {
            *selectors = new;
        }
    })?;
    this_thing::<RuleObject>(vm, args)?.sheet.touch();
    page(vm).sheets.changed = true;
    Ok(Value::UNDEFINED)
}

fn rule_style(vm: &mut Vm, args: Args) -> R {
    this_thing::<RuleObject>(vm, args)?;
    let id = super::thing_id(vm, args.this(vm)).unwrap_or(0);
    let proto = proto(vm, "CSSStyleDeclaration");
    let o = vm.new_host_object(proto, HostRef { class: class::STYLE, tag: RULE, id });
    // The numbers of things are only valid as long as their objects are there.
    let key = vm.heap.key("parentRule");
    let this = args.this(vm);
    vm.heap.define(o, key, this, attr::HIDDEN);
    Ok(Value::object(o))
}

/// What is between the name of a rule and its block.
fn condition_text(vm: &mut Vm, args: Args) -> R {
    let text = of_rule(vm, args, |r| {
        let head = r.text.split('{').next().unwrap_or("").trim();
        let at = head.find(|c: char| c.is_ascii_whitespace() || c == '(').unwrap_or(head.len());
        head[at..].trim().trim_end_matches(';').to_string()
    })?;
    Ok(vm.str(&text.unwrap_or_default()))
}

fn media_object(vm: &mut Vm, text: &str) -> Value {
    let v = vm.str(text);
    let count = text.split(',').filter(|t| !t.trim().is_empty()).count();
    plain_object(vm, &[("mediaText", v), ("length", Value::num(count as f64))])
}

fn rule_media(vm: &mut Vm, args: Args) -> R {
    let v = condition_text(vm, args)?;
    let text = vm.to_text(v)?;
    Ok(media_object(vm, &text))
}

fn sheet_disabled(vm: &mut Vm, args: Args) -> R {
    Ok(Value::bool(this_sheet(vm, args)?.disabled.get()))
}

fn set_sheet_disabled(vm: &mut Vm, args: Args) -> R {
    let s = this_sheet(vm, args)?;
    s.disabled.set(super::bool_arg(vm, args, 0));
    s.touch();
    page(vm).sheets.changed = true;
    Ok(Value::UNDEFINED)
}

// ---- `CSS` -----------------------------------------------------------------------------------------

fn css_supports(vm: &mut Vm, args: Args) -> R {
    let a = text_arg(vm, args, 0)?;
    let ok = match opt_text_arg(vm, args, 1)? {
        Some(v) => supports_declaration(&a, Parser::new(&v)),
        None => {
            // The parentheses around a single declaration can be left out.
            supports(&mut Parser::new(&a)) || supports(&mut Parser::new(&format!("({a})")))
        }
    };
    Ok(Value::bool(ok))
}

fn css_escape(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let mut out = String::new();
    write_ident(&text, &mut out);
    Ok(vm.str(&out))
}

fn register_property(vm: &mut Vm, args: Args) -> R {
    let o = args.get(vm, 0);
    let name = super::text_option(vm, o, "name")?.unwrap_or_default();
    let syntax = super::text_option(vm, o, "syntax")?.unwrap_or_else(|| "*".into());
    let inherits = super::option(vm, o, "inherits")?;
    let inherits = vm.truthy(inherits);
    let initial = super::text_option(vm, o, "initialValue")?;
    let known = Syntax::parse(&syntax);
    let fits = known.as_ref().is_some_and(|s| match &initial {
        Some(i) => s.is_any() || s.accepts(i),
        None => s.is_any(),
    });
    if !name.starts_with("--") || !fits {
        return Err(dom_error(vm, "SyntaxError", "The name, the syntax or the initial value is not valid."));
    }
    let mut text = format!("@property {name} {{ syntax: \"{syntax}\"; inherits: {inherits};");
    if let Some(i) = initial {
        text.push_str(&format!(" initial-value: {i};"));
    }
    text.push('}');
    let p = page_of(vm);
    let is_there = p.sheets.registered.iter().any(|s| {
        s.rules.borrow().iter().any(|r| match &r.kind {
            RuleKind::Property(q) => q.name.as_str() == name,
            _ => false,
        })
    });
    if is_there {
        return Err(dom_error(vm, "InvalidModificationError", "The name provided has already been registered."));
    }
    let sheet = Sheet::parse(&text, &"".into(), &|u| u.to_string());
    p.sheets.registered.push(Rc::new(sheet));
    p.sheets.changed = true;
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "CSSStyleDeclaration", None, None);
    properties(vm, p, &[("cssText", css_text, Some(set_css_text)), ("length", style_length, None)]);
    vm.methods(
        p,
        &[
            ("getPropertyValue", 1, get_property_value),
            ("getPropertyPriority", 1, get_property_priority),
            ("setProperty", 2, set_property),
            ("removeProperty", 1, remove_property),
            ("item", 1, style_item),
        ],
    );
    vm.set_global_fn("getComputedStyle", 1, get_computed_style);

    interface(vm, "StyleSheet", None, None);
    let p = interface(vm, "CSSStyleSheet", Some("StyleSheet"), Some((0, new_sheet)));
    properties(
        vm,
        p,
        &[
            ("cssRules", css_rules, None),
            ("rules", css_rules, None),
            ("disabled", sheet_disabled, Some(set_sheet_disabled)),
            ("type", |vm, _| Ok(name_value(vm, "text/css")), None),
            (
                "ownerNode",
                |vm, args| {
                    let n = this_thing::<SheetObject>(vm, args)?.owner;
                    Ok(wrap_opt(vm, n))
                },
                None,
            ),
            (
                "href",
                |vm, args| {
                    let s = this_thing::<SheetObject>(vm, args)?;
                    let (base, owner) = (s.sheet.base.clone(), s.owner);
                    let is_link = owner.is_some_and(|n| page(vm).doc.is_element(n, names::LINK));
                    Ok(if is_link { vm.str(&base) } else { Value::NULL })
                },
                None,
            ),
            (
                "title",
                |vm, args| {
                    let n = this_thing::<SheetObject>(vm, args)?.owner;
                    let t = n.and_then(|n| page(vm).doc.attribute(n, Atom::new("title")).cloned());
                    Ok(t.map_or(Value::NULL, |t| vm.str(&t)))
                },
                None,
            ),
            (
                "media",
                |vm, args| {
                    let text = this_sheet(vm, args)?.media.borrow().text.to_string();
                    Ok(media_object(vm, &text))
                },
                None,
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("insertRule", 1, insert_rule),
            ("deleteRule", 1, delete_rule),
            ("replaceSync", 1, |vm, args| {
                replace(vm, args)?;
                Ok(Value::UNDEFINED)
            }),
            ("replace", 1, |vm, args| {
                replace(vm, args)?;
                let promise = vm.new_promise();
                let this = args.this(vm);
                vm.resolve_promise(promise, this);
                Ok(Value::object(promise))
            }),
        ],
    );
    for name in ["HTMLStyleElement", "HTMLLinkElement"] {
        let p = proto(vm, name);
        properties(vm, p, &[("sheet", sheet_of, None)]);
    }

    let p = interface(vm, "CSSRule", None, None);
    properties(vm, p, &[("cssText", rule_text, None)]);
    let p = interface(vm, "CSSGroupingRule", Some("CSSRule"), None);
    grouping(vm, p);
    interface(vm, "CSSConditionRule", Some("CSSGroupingRule"), None);
    let p = proto(vm, "CSSConditionRule");
    properties(vm, p, &[("conditionText", condition_text, None)]);
    let p = interface(vm, "CSSStyleRule", Some("CSSRule"), None);
    grouping(vm, p);
    properties(vm, p, &[("selectorText", selector_text, Some(set_selector_text)), ("style", rule_style, None)]);
    let p = interface(vm, "CSSMediaRule", Some("CSSConditionRule"), None);
    properties(vm, p, &[("media", rule_media, None)]);
    for name in ["CSSSupportsRule", "CSSContainerRule"] {
        interface(vm, name, Some("CSSConditionRule"), None);
    }
    for name in ["CSSLayerBlockRule", "CSSScopeRule", "CSSStartingStyleRule"] {
        interface(vm, name, Some("CSSGroupingRule"), None);
    }
    let named = ["CSSLayerStatementRule", "CSSImportRule", "CSSKeyframesRule", "CSSFontFaceRule", "CSSPropertyRule"];
    for name in named {
        interface(vm, name, Some("CSSRule"), None);
    }
    for name in ["CSSLayerBlockRule", "CSSKeyframesRule", "CSSPropertyRule"] {
        let p = proto(vm, name);
        properties(vm, p, &[("name", condition_text, None)]);
    }

    let css = vm.new_object();
    vm.methods(
        css,
        &[("supports", 1, css_supports), ("escape", 1, css_escape), ("registerProperty", 1, register_property)],
    );
    vm.tag(css, "CSS");
    vm.set_global("CSS", Value::object(css));
}

fn grouping(vm: &mut Vm, p: ObjId) {
    properties(vm, p, &[("cssRules", css_rules, None)]);
    vm.methods(p, &[("insertRule", 1, insert_rule), ("deleteRule", 1, delete_rule)]);
}
