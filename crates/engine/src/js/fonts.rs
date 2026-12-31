//! `document.fonts` and the `FontFace` objects.

use super::events::{self, Init, Owner};
use super::{
    R, Thing, dom_error, interface, name_value, new_thing, opt_text_arg, page, properties, proto, text_arg,
    text_option, this_thing,
};
use crate::page::{Page, PageEnv, join};
use crate::resources::FaceState;
use crate::timers::What;
use std::rc::Rc;
use tb_css::animate::Target;
use tb_css::declaration::Block;
use tb_css::properties::Style;
use tb_css::sheet::{FaceStyle, FontFace};
use tb_css::types::text::{FontFamily, FontStyle};
use tb_css::types::time::Easing;
use tb_dom::NodeId;
use tb_js::{Args, JsResult, Marker, NativeFn, Root, Value, Vm};

/// Promises that wait for fonts.
#[derive(Default)]
pub(crate) struct Waiting {
    /// For everything that is in use.
    ready: Option<Root>,
    /// For the faces with these numbers.
    some: Vec<(Vec<usize>, Root)>,
    is_loading: bool,
    /// Faces that have been loaded since loading began.
    done: Vec<usize>,
    /// Those that scripts have made but not added.
    unlisted: Vec<usize>,
}

/// A `FontFace` object: one of the page by its number, or one that is not known to it.
struct Face {
    face: Rc<FontFace>,
    number: Option<usize>,
    data: Option<Vec<u8>>,
    loaded: Option<Value>,
}

impl Thing for Face {
    fn trace(&self, m: &mut Marker) {
        self.loaded.iter().for_each(|l| m.mark(*l));
    }
}

struct Set;
impl Thing for Set {
    fn is_target(&self) -> bool {
        true
    }
}

/// The style that a text such as `bold 12px Arial` stands for. Relative sizes refer to an
/// element.
pub(crate) fn parse_font(p: &Page, node: Option<NodeId>, text: &str) -> Option<Style> {
    let mut block = Block::default();
    if !block.set_text("font", text, false, &|u| u.to_string()) {
        return None;
    }
    let mut style = Style::initial();
    let env = PageEnv { fonts: &p.fonts, base: &p.base };
    let node = node.or(p.doc.document_element())?;
    let frames = [(0.0, Easing::Linear, block)];
    for v in p.styler.keyframes(&p.doc, &env, Target { node, pseudo: None }, &frames).remove(0).values {
        style.set(v);
    }
    Some(style)
}

/// The faces of the page that fit a font, and whether there are any for its families.
fn matching(p: &Page, style: &Style, text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let weight = style.font.weight.value();
    let is_italic = style.font.style != FontStyle::Normal;
    for family in style.font.family.iter() {
        let FontFamily::Named(name) = family else { continue };
        let name = name.to_lowercase();
        let far = |i: &usize| {
            let f = &p.res.faces[*i].face;
            let slope = (f.style != FaceStyle::Normal) != is_italic;
            let off = (f.weight.0 - weight).max(weight - f.weight.1).max(0.0);
            (slope, off as u32)
        };
        let all: Vec<usize> =
            (0..p.res.faces.len()).filter(|i| p.res.faces[*i].face.family.to_lowercase() == name).collect();
        let covers = |i: &usize| {
            let r = &p.res.faces[*i].face.ranges;
            r.is_empty() || text.chars().any(|c| r.iter().any(|r| (r.0..=r.1).contains(&u32::from(c))))
        };
        if let Some(best) = all.iter().map(far).min() {
            out.extend(all.into_iter().filter(|i| far(i) == best && covers(i)));
        }
    }
    out
}

/// A face has been loaded or has failed, or the page has nothing more to load.
pub(crate) fn face_done(vm: &mut Vm) {
    let ended = |p: &Page, i: usize| {
        p.res.faces.get(i).is_none_or(|f| f.state == FaceState::Loaded || f.state == FaceState::Failed)
    };
    // Promises of single faces.
    for id in 0..page(vm).js.count_things() {
        let Some(f) = page(vm).js.thing::<Face>(id) else { continue };
        let (Some(i), Some(l)) = (f.number, f.loaded.and_then(|l| l.as_object())) else { continue };
        let state = page(vm).res.faces[i].state;
        if state == FaceState::Loaded {
            let w = super::thing_wrapper(vm, id);
            vm.resolve_promise(l, w);
        } else if state == FaceState::Failed {
            let e = dom_error(vm, "NetworkError", "A network error occurred.");
            vm.reject_promise(l, e.0);
        }
    }
    let mut i = 0;
    while i < page(vm).js.fonts.some.len() {
        let p = page(vm);
        if !p.js.fonts.some[i].0.iter().all(|f| ended(p, *f)) {
            i += 1;
            continue;
        }
        let (faces, promise) = p.js.fonts.some.remove(i);
        let failed = faces.iter().any(|f| p.res.faces[*f].state == FaceState::Failed);
        let Some(o) = promise.get().as_object() else { continue };
        if failed {
            let e = dom_error(vm, "NetworkError", "A network error occurred.");
            vm.reject_promise(o, e.0);
        } else {
            let v = face_list(vm, &faces);
            vm.resolve_promise(o, v);
        }
    }
    settle(vm);
}

/// Something may have begun or ended, which scripts hear later.
pub(crate) fn settle(vm: &mut Vm) {
    let p = page(vm);
    let now = p.time();
    p.timers.post(now, What::Own(tell));
}

fn tell(vm: &mut Vm) {
    let p = page(vm);
    let loading = p.res.faces.iter().any(|f| f.state == FaceState::Loading);
    let Some(set) = p.js.own.get("fonts").copied() else { return };
    let Some(id) = super::thing_id(vm, set) else { return };
    let p = page(vm);
    if loading != p.js.fonts.is_loading {
        p.js.fonts.is_loading = loading;
        let states = p.res.faces.iter().enumerate();
        let ended: Vec<usize> =
            states.filter(|(_, f)| matches!(f.state, FaceState::Loaded | FaceState::Failed)).map(|f| f.0).collect();
        if loading {
            p.js.fonts.done = ended;
            events::fire(vm, Owner::Thing(id), Init::new(&events::FONTS, "loading"));
        } else {
            let old = std::mem::take(&mut p.js.fonts.done);
            let (good, bad): (Vec<usize>, Vec<usize>) = ended
                .into_iter()
                .filter(|i| !old.contains(i))
                .partition(|i| p.res.faces[*i].state == FaceState::Loaded);
            let list = face_list(vm, &good);
            events::fire(vm, Owner::Thing(id), Init::new(&events::FONTS, "loadingdone").with("fontfaces", list));
            if !bad.is_empty() {
                let list = face_list(vm, &bad);
                events::fire(vm, Owner::Thing(id), Init::new(&events::FONTS, "loadingerror").with("fontfaces", list));
            }
        }
    }
    let p = page(vm);
    if !loading
        && p.load.state != crate::load::ReadyState::Loading
        && let Some(o) = p.js.fonts.ready.take().and_then(|r| r.get().as_object())
    {
        vm.resolve_promise(o, set);
    }
}

/// The objects for faces of the page.
fn face_list(vm: &mut Vm, numbers: &[usize]) -> Value {
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for i in numbers {
        let v = face_value(vm, *i);
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    v
}

fn face_value(vm: &mut Vm, i: usize) -> Value {
    let p = page(vm);
    if let Some(id) = p.js.find_thing::<Face>(|f| f.number == Some(i)) {
        return super::thing_wrapper(vm, id);
    }
    let face = p.res.faces[i].face.clone();
    let proto = proto(vm, "FontFace");
    new_thing(vm, proto, Face { face, number: Some(i), data: None, loaded: None })
}

// ---- FontFace -------------------------------------------------------------------------------------

const DESCRIPTORS: [(&str, &str); 4] = [
    ("weight", "font-weight"),
    ("style", "font-style"),
    ("stretch", "font-stretch"),
    ("unicodeRange", "unicode-range"),
];

fn construct(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let (family, source, options) = (text_arg(vm, args, 0)?, args.get(vm, 1), args.get(vm, 2));
    let base = page(vm).base.clone();
    let url = |u: &str| join(&base, u);
    let mut face = FontFace { family: family.trim_matches(['"', '\'']).into(), ..FontFace::default() };
    let data = vm.buffer_source(source).map(<[u8]>::to_vec);
    if data.is_none() {
        let text = vm.to_text(source)?;
        if !face.set("src", &text, &url) {
            let m = format!("The source provided ('{text}') could not be parsed as a value list.");
            return Err(dom_error(vm, "SyntaxError", &m));
        }
    }
    for (name, css) in DESCRIPTORS {
        if let Some(t) = text_option(vm, options, name)?
            && !face.set(css, &t, &url)
        {
            return Err(dom_error(vm, "SyntaxError", &format!("Failed to set '{name}'.")));
        }
    }
    let default = proto(vm, "FontFace");
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, Face { face: Rc::new(face), number: None, data, loaded: None }))
}

/// Makes a face known to the page, which is when its data is read. Returns its number.
fn enter(vm: &mut Vm, args_face: Value) -> Option<usize> {
    let f = super::as_thing::<Face>(vm, args_face)?;
    if let Some(i) = f.number {
        return Some(i);
    }
    let (face, data) = (f.face.clone(), f.data.take());
    let p = page(vm);
    let i = p.res.add_face(face);
    p.js.fonts.unlisted.push(i);
    if let Some(d) = data {
        let fonts = p.fonts.clone();
        if fonts.db.add(&crate::resources::web_font(&p.res.faces[i].face), d) {
            p.res.faces[i].state = FaceState::Loaded;
            p.fonts_changed();
        } else {
            p.res.faces[i].state = FaceState::Failed;
        }
    }
    super::as_thing::<Face>(vm, args_face)?.number = Some(i);
    Some(i)
}

/// Starts to load a face unless that has been done.
fn load(vm: &mut Vm, i: usize) {
    let p = page(vm);
    if p.res.faces[i].state == FaceState::Unloaded {
        let fonts = p.fonts.clone();
        if p.res.load_face(i, &fonts) {
            p.fonts_changed();
        }
        settle(vm);
    }
}

fn load_this(vm: &mut Vm, args: Args) -> R {
    this_thing::<Face>(vm, args)?;
    let this = args.this(vm);
    if let Some(i) = enter(vm, this) {
        load(vm, i);
    }
    loaded(vm, args)
}

fn loaded(vm: &mut Vm, args: Args) -> R {
    let this = args.this(vm);
    if let Some(l) = this_thing::<Face>(vm, args)?.loaded {
        return Ok(l);
    }
    let l = vm.new_promise();
    let f = this_thing::<Face>(vm, args)?;
    f.loaded = Some(Value::object(l));
    let (number, has_data) = (f.number, f.data.is_some());
    let state = number.map(|i| page(vm).res.faces[i].state);
    if has_data || state == Some(FaceState::Loaded) {
        vm.resolve_promise(l, this);
    } else if state == Some(FaceState::Failed) {
        let e = dom_error(vm, "NetworkError", "A network error occurred.");
        vm.reject_promise(l, e.0);
    }
    Ok(Value::object(l))
}

fn face_status(vm: &mut Vm, args: Args) -> R {
    let f = this_thing::<Face>(vm, args)?;
    let (number, has_data) = (f.number, f.data.is_some());
    let state =
        number.map_or(if has_data { FaceState::Loaded } else { FaceState::Unloaded }, |i| page(vm).res.faces[i].state);
    let text = match state {
        FaceState::Unloaded => "unloaded",
        FaceState::Loading => "loading",
        FaceState::Loaded => "loaded",
        FaceState::Failed => "error",
    };
    Ok(name_value(vm, text))
}

fn range_text(r: (f32, f32), unit: &str) -> String {
    if r.0 == r.1 { format!("{}{unit}", r.0) } else { format!("{}{unit} {}{unit}", r.0, r.1) }
}

fn describe(vm: &mut Vm, args: Args, f: impl Fn(&FontFace) -> String) -> R {
    let text = f(&this_thing::<Face>(vm, args)?.face);
    Ok(vm.str(&text))
}

// ---- FontFaceSet -------------------------------------------------------------------------------------

fn font_arg(vm: &mut Vm, args: Args) -> JsResult<Vec<usize>> {
    let font = text_arg(vm, args, 0)?;
    let text = opt_text_arg(vm, args, 1)?.unwrap_or_else(|| " ".into());
    page(vm).update_styles();
    match parse_font(page(vm), None, &font) {
        Some(s) => Ok(matching(page(vm), &s, &text)),
        None => Err(dom_error(vm, "SyntaxError", &format!("Could not resolve '{font}' as a font."))),
    }
}

fn load_font(vm: &mut Vm, args: Args) -> R {
    let promise = vm.new_promise();
    let slot = vm.protect(Value::object(promise));
    match font_arg(vm, args) {
        Ok(faces) => {
            for i in &faces {
                load(vm, *i);
            }
            let root = vm.root(Value::object(promise));
            page(vm).js.fonts.some.push((faces, root));
            // Those that are there already can answer at once.
            face_done(vm);
        }
        Err(e) => vm.reject_promise(promise, e.0),
    }
    vm.unprotect(slot);
    Ok(Value::object(promise))
}

fn ready(vm: &mut Vm, _: Args) -> R {
    let p = page(vm);
    p.update_layout();
    if let Some(r) = &p.js.fonts.ready {
        return Ok(r.get());
    }
    let promise = Value::object(vm.new_promise());
    let root = vm.root(promise);
    page(vm).js.fonts.ready = Some(root);
    settle(vm);
    Ok(promise)
}

/// The faces of style sheets and those that scripts have added.
fn listed(p: &Page) -> Vec<usize> {
    (0..p.res.faces.len()).filter(|i| !p.js.fonts.unlisted.contains(i)).collect()
}

fn all(vm: &mut Vm) -> Value {
    page(vm).update_styles();
    let n = listed(page(vm));
    face_list(vm, &n)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "FontFace", None, Some((2, construct)));
    properties(
        vm,
        p,
        &[
            ("family", |vm, args| describe(vm, args, |f| f.family.to_string()), None),
            (
                "style",
                |vm, args| {
                    describe(vm, args, |f| match f.style {
                        FaceStyle::Normal => "normal".into(),
                        FaceStyle::Italic => "italic".into(),
                        FaceStyle::Oblique(a) => format!("oblique {a}deg"),
                    })
                },
                None,
            ),
            (
                "weight",
                |vm, args| {
                    describe(vm, args, |f| {
                        if f.weight == (400.0, 400.0) { "normal".into() } else { range_text(f.weight, "") }
                    })
                },
                None,
            ),
            (
                "stretch",
                |vm, args| {
                    describe(vm, args, |f| {
                        if f.stretch == (100.0, 100.0) { "normal".into() } else { range_text(f.stretch, "%") }
                    })
                },
                None,
            ),
            (
                "unicodeRange",
                |vm, args| {
                    describe(vm, args, |f| {
                        let one = |r: &(u32, u32)| {
                            if r.0 == r.1 { format!("U+{:X}", r.0) } else { format!("U+{:X}-{:X}", r.0, r.1) }
                        };
                        let all: Vec<String> = f.ranges.iter().map(one).collect();
                        if all.is_empty() { "U+0-10FFFF".into() } else { all.join(", ") }
                    })
                },
                None,
            ),
            ("display", |vm, _| Ok(name_value(vm, "auto")), None),
            ("status", face_status, None),
            ("loaded", loaded, None),
        ],
    );
    vm.methods(p, &[("load", 0, load_this)]);

    let p = interface(vm, "FontFaceSet", Some("EventTarget"), None);
    events::handlers(vm, p, "loading loadingdone loadingerror");
    properties(
        vm,
        p,
        &[
            ("ready", ready, None),
            (
                "status",
                |vm, _| {
                    let loading = page(vm).res.faces.iter().any(|f| f.state == FaceState::Loading);
                    Ok(name_value(vm, if loading { "loading" } else { "loaded" }))
                },
                None,
            ),
            (
                "size",
                |vm, _| {
                    page(vm).update_styles();
                    Ok(Value::num(listed(page(vm)).len() as f64))
                },
                None,
            ),
        ],
    );
    let each: NativeFn = |vm, args| {
        let f = args.get(vm, 0);
        let list = all(vm);
        vm.invoke(list, "forEach", &[f])
    };
    let values: NativeFn = |vm, _| {
        let list = all(vm);
        vm.invoke(list, "values", &[])
    };
    vm.methods(
        p,
        &[
            ("check", 1, |vm, args| {
                let faces = font_arg(vm, args)?;
                let p = page(vm);
                Ok(Value::bool(faces.iter().all(|i| p.res.faces[*i].state == FaceState::Loaded)))
            }),
            ("load", 1, load_font),
            ("add", 1, |vm, args| {
                let v = args.get(vm, 0);
                let Some(i) = enter(vm, v) else {
                    return vm.type_error("parameter 1 is not of type 'FontFace'.");
                };
                let p = page(vm);
                p.js.fonts.unlisted.retain(|u| *u != i);
                p.needs_layout = true;
                p.fonts_changed();
                Ok(args.this(vm))
            }),
            ("delete", 1, |_, _| Ok(Value::FALSE)),
            ("clear", 0, |_, _| Ok(Value::UNDEFINED)),
            ("has", 1, |vm, args| {
                let v = args.get(vm, 0);
                let number = super::as_thing::<Face>(vm, v).and_then(|f| f.number);
                Ok(Value::bool(number.is_some_and(|i| !page(vm).js.fonts.unlisted.contains(&i))))
            }),
            ("forEach", 1, each),
            ("values", 0, values),
            ("keys", 0, values),
        ],
    );
    let f = Value::object(vm.native("values", 0, values));
    vm.heap.define(p, tb_js::PropKey::from(tb_js::names::sym::ITERATOR), f, tb_js::attr::HIDDEN);
    let set = new_thing(vm, p, Set);
    page(vm).js.own.insert("fonts", set);
    let d = proto(vm, "Document");
    properties(vm, d, &[("fonts", |vm, _| Ok(page(vm).js.own.get("fonts").copied().unwrap_or(Value::NULL)), None)]);
}
