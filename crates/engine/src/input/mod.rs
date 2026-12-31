//! What the user does with the page: pointers, keys, text, and where the focus is.

mod clicks;
mod drag;
mod focus;
mod keys;
mod mouse;
mod scroll;
mod touch;

use crate::config::{Event, TextInput};
use crate::forms::{self, File, Kind};
use crate::js::events::{self, Init, Owner};
use crate::js::range::Edge;
use crate::js::{name_value, wrap_opt};
use crate::page::{Page, page};
use crate::popup::{self, Popup};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::selector::is_disabled;
use tb_css::types::{Interactivity, UserSelect};
use tb_dom::{Document, NodeId, names, state};
use tb_js::{Marker, Value, Vm};
use tb_layout::BoxId;
use tb_paint::{Handle, Spot};

pub(crate) use clicks::{click, click_with, report_validity, send_form, submit};
pub(crate) use drag::paint_carried;
pub(crate) use focus::{focus, focus_by_script, focus_window, stay_at_field};
pub(crate) use keys::{choose, command, compose, fill, insert, key, paste, put_value, text, today};
pub(crate) use mouse::pointer;
pub(crate) use scroll::{inner_scroll, set_inner_scroll, wheel};

/// The keys that are held down together with something else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// The Windows key or the command key.
    pub meta: bool,
}

impl Modifiers {
    /// The key for commands such as copying.
    fn command(self) -> bool {
        if IS_APPLE { self.meta } else { self.control }
    }
    /// The key that makes steps as long as a word.
    fn word(self) -> bool {
        if IS_APPLE { self.alt } else { self.control }
    }
    fn any(self) -> bool {
        self.control || self.alt || self.meta
    }
}

const IS_APPLE: bool = cfg!(any(target_os = "macos", target_os = "ios"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl Button {
    /// The number of a button and its bit, as scripts know them.
    fn codes(self) -> (i32, u32) {
        match self {
            Button::Left => (0, 1),
            Button::Middle => (1, 4),
            Button::Right => (2, 2),
            Button::Back => (3, 8),
            Button::Forward => (4, 16),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerKind {
    #[default]
    Mouse,
    Touch,
    Pen,
}

impl PointerKind {
    fn name(self) -> &'static str {
        match self {
            PointerKind::Mouse => "mouse",
            PointerKind::Touch => "touch",
            PointerKind::Pen => "pen",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerPhase {
    #[default]
    Move,
    Down,
    Up,
    /// The system has taken the pointer away.
    Cancel,
    /// The pointer has left the window.
    Leave,
}

/// What a mouse, a finger or a pen does.
#[derive(Clone, Copy, Debug, Default)]
pub struct PointerEvent {
    pub phase: PointerPhase,
    /// The place in the window in CSS pixels: device pixels divided by the scale.
    pub x: f32,
    pub y: f32,
    /// The button that goes down or up.
    pub button: Button,
    pub kind: PointerKind,
    /// Tells fingers apart.
    pub id: i32,
    /// Between 0 and 1, or 0 if it is not known.
    pub pressure: f32,
    pub modifiers: Modifiers,
}

impl PointerEvent {
    pub fn mouse(phase: PointerPhase, x: f32, y: f32) -> PointerEvent {
        PointerEvent { phase, x, y, ..PointerEvent::default() }
    }
    pub fn touch(id: i32, phase: PointerPhase, x: f32, y: f32) -> PointerEvent {
        PointerEvent { phase, x, y, id, kind: PointerKind::Touch, ..PointerEvent::default() }
    }
}

/// A key that goes down or up. The text that it makes follows separately with
/// [`crate::View::text`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Key {
    /// What the key means, as in scripts: a character such as `a` or a name such as `Enter`.
    pub key: String,
    /// Where it is on the keyboard, such as `KeyA`.
    pub code: String,
    pub down: bool,
    /// It has been held down for some time.
    pub repeat: bool,
    pub modifiers: Modifiers,
}

impl Key {
    pub fn down(key: &str, code: &str, modifiers: Modifiers) -> Key {
        Key { key: key.into(), code: code.into(), down: true, repeat: false, modifiers }
    }
    pub fn up(key: &str, code: &str, modifiers: Modifiers) -> Key {
        Key { down: false, ..Key::down(key, code, modifiers) }
    }
}

/// What browsers do with some keys. Views do not do this themselves, but a window can, with
/// keys that the page has not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Back,
    Forward,
    Reload,
    Fullscreen,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

impl Shortcut {
    pub fn of(k: &Key) -> Option<Shortcut> {
        let m = k.modifiers;
        let only = |control: bool, alt: bool| m.control == control && m.alt == alt && !m.meta;
        Some(match &k.key[..] {
            _ if !k.down => return None,
            "BrowserBack" => Shortcut::Back,
            "BrowserForward" => Shortcut::Forward,
            "BrowserRefresh" => Shortcut::Reload,
            "ArrowLeft" if only(false, true) => Shortcut::Back,
            "ArrowRight" if only(false, true) => Shortcut::Forward,
            "F5" if !m.alt && !m.meta => Shortcut::Reload,
            "r" | "R" if only(true, false) => Shortcut::Reload,
            "F11" if only(false, false) => Shortcut::Fullscreen,
            "+" | "=" if only(true, false) => Shortcut::ZoomIn,
            "-" if only(true, false) => Shortcut::ZoomOut,
            "0" if only(true, false) => Shortcut::ZoomReset,
            _ => return None,
        })
    }

    /// The next size of a page that is shown with `zoom` now.
    pub fn zoom(self, zoom: f32) -> f32 {
        const STEPS: [f32; 15] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0];
        match self {
            Shortcut::ZoomIn => STEPS.into_iter().find(|s| *s > zoom + 0.01).unwrap_or(zoom),
            Shortcut::ZoomOut => STEPS.into_iter().rfind(|s| *s < zoom - 0.01).unwrap_or(zoom),
            Shortcut::ZoomReset => 1.0,
            _ => zoom,
        }
    }
}

#[derive(Default)]
pub(crate) struct Input {
    pub autofocus: Option<NodeId>,
    pub target: Option<NodeId>,
    pub focus: Option<NodeId>,
    /// Another window has the focus.
    is_away: bool,
    /// The last thing that happened came from the keyboard.
    by_keyboard: bool,
    /// Whether the element with the focus shows it.
    is_visible: bool,
    /// The value of a field when it got the focus.
    before: Option<(NodeId, String)>,
    /// Where the tabulator key goes on if nothing has the focus.
    start: Option<NodeId>,

    keys: Modifiers,
    /// Where the mouse is.
    at: Option<(f32, f32)>,
    buttons: u32,
    hover: Option<NodeId>,
    active: Option<NodeId>,
    pressed: Option<NodeId>,
    clicks: Clicks,
    drag: drag::Drag,
    /// The page has taken care of the pointer itself, so there are no events of the mouse.
    is_taken: bool,
    /// Elements that get all events of a pointer: what is wanted, and what has been told.
    captures: HashMap<i32, NodeId>,
    captured: HashMap<i32, NodeId>,
    cursor: &'static str,
    /// The handle for scrolling below the mouse.
    bar: Option<(NodeId, bool)>,
    fingers: Vec<touch::Finger>,
    next_finger: i32,
    fling: Option<touch::Fling>,
    /// When something was last scrolled by a mouse that is held outside of it.
    pulled: f64,
    latch: Option<scroll::Latch>,

    /// When the caret was last shown.
    blink: f64,
    is_caret_shown: bool,
    /// The text that belongs to the last key is not wanted.
    drops_text: bool,
    /// Where the latest press was.
    pressed_in: crate::js::html::Pressed,
    /// Letters that have been typed to find something in a list.
    typed: (f64, String),
    told: Option<TextInput>,
    /// The field that files are chosen for.
    chooser: Option<NodeId>,
    pub popup: Option<Popup>,
    pub tip: popup::Tip,
    /// The style of texts that do not belong to the page.
    plain: OnceCell<Rc<Style>>,
}

#[derive(Default)]
struct Clicks {
    count: u32,
    time: f64,
    at: (f32, f32),
    button: Button,
}

/// Half of the time in which the caret appears and disappears.
const BLINK: f64 = 500.0;

impl Input {
    pub fn trace(&self, m: &mut Marker) {
        self.drag.trace(m);
    }

    pub fn plain(&self) -> Rc<Style> {
        self.plain.get_or_init(popup::plain_style).clone()
    }

    /// Whether a button of the mouse is down.
    pub fn is_pressed(&self) -> bool {
        self.buttons != 0
    }

    pub fn window_has_focus(&self) -> bool {
        !self.is_away
    }

    pub fn caret_is_on(&self, now: f64) -> bool {
        !self.is_away && ((now - self.blink) / BLINK).max(0.0) as u64 % 2 == 0
    }

    pub fn handle(&self, p: &Page, node: NodeId, vertical: bool) -> Handle {
        let it = Some((node, vertical));
        if !p.shared.config.scrollbars {
            Handle::Hidden
        } else if self.drag.bar() == it {
            Handle::Pressed
        } else if self.bar == it {
            Handle::Hovered
        } else {
            Handle::Idle
        }
    }

    /// When something changes by itself, seen from a time. That is `now` if it is due.
    pub fn next_change(&self, p: &Page, now: f64) -> Option<f64> {
        if self.fling.is_some() || self.drag.scrolls(p) {
            return Some(now);
        }
        let mut next: Option<f64> = None;
        let mut at = |t: Option<f64>| {
            if let Some(t) = t {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        };
        if self.shows_caret(p) {
            let turns = ((now - self.blink) / BLINK).max(0.0).floor() + 1.0;
            at(Some(if self.is_caret_shown == self.caret_is_on(now) { self.blink + turns * BLINK } else { now }));
        }
        at(self.fingers.iter().filter_map(|f| f.press_at()).reduce(f64::min));
        at(self.tip.next_change());
        at(self.popup.as_ref().and_then(|p| p.end()));
        next
    }

    /// Whether there is a caret in the field with the focus.
    fn shows_caret(&self, p: &Page) -> bool {
        self.focus.is_some_and(|n| {
            Kind::of(&p.doc, n).is_some_and(Kind::is_text)
                && !self.is_away
                && p.forms.get(n).is_none_or(|c| c.edit.is_caret())
        })
    }
}

impl Page {
    /// An element is no longer part of the document.
    pub fn input_removed(&mut self, n: NodeId) {
        let i = &mut self.input;
        let (a, b) = &mut i.pressed_in;
        for slot in [&mut i.focus, &mut i.hover, &mut i.active, &mut i.pressed, &mut i.start, &mut i.chooser, a, b] {
            if *slot == Some(n) {
                *slot = None;
            }
        }
        i.captures.retain(|_, c| *c != n);
        i.captured.retain(|_, c| *c != n);
        i.drag.forget(n);
        if i.popup.as_ref().is_some_and(|p| p.node == n) {
            i.popup = None;
            self.needs_paint = true;
        }
    }

    /// The position in a text that is nearest to a point of the window.
    pub fn text_position(&mut self, x: f32, y: f32) -> Option<Edge> {
        self.refresh_scene();
        let k = self.scale();
        let q = tb_gfx::pt(x * k, y * k);
        let scene = &self.scene;
        let far = |a: f32, b: f32, v: f32| (a - v).max(v - b).max(0.0);
        let nearest = scene
            .targets
            .iter()
            .filter(|t| t.spot == Spot::Text && self.is_selectable(t.node))
            .map(|t| {
                let r = scene.states[t.state as usize].transform.apply_rect(&t.shape.bounds());
                ((far(r.y, r.bottom(), q.y), far(r.x, r.right(), q.x)), t.id)
            })
            .min_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)))?;
        let at = self.geometry(|g| g.to_box(nearest.1, tb_gfx::pt(x, y)))?;
        let (node, byte) = self.layout.text_at(nearest.1, at.x, at.y)?;
        Some(Edge::text(node, byte))
    }

    /// Whether the text in an element can be selected.
    pub fn is_selectable(&self, node: NodeId) -> bool {
        let e = if self.doc.element(node).is_some() { Some(node) } else { self.doc.parent_element(node) };
        e.and_then(|e| self.styler.style(e)).is_none_or(|s| s.ink.user_select != UserSelect::None)
    }

    /// The dialog that everything else has to wait for.
    fn modal(&self) -> Option<usize> {
        self.top.iter().rposition(|n| self.doc.has_state(*n, state::MODAL))
    }

    /// Whether the user cannot reach an element at the moment.
    pub fn is_inert(&self, node: NodeId) -> bool {
        if self.styler.style(node).is_some_and(|s| s.ink.interactivity == Interactivity::Inert) {
            return true;
        }
        let inside = |top: &[NodeId]| top.iter().any(|t| self.doc.contains(*t, node));
        self.modal().is_some_and(|i| !inside(&self.top[i..]))
    }

    /// What is at a point of the window.
    fn hit(&mut self, x: f32, y: f32) -> Option<Hit> {
        self.refresh_scene();
        let k = self.scale();
        let q = tb_gfx::pt(x * k, y * k);
        let (w, h) = self.viewport();
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return None;
        }
        for t in self.scene.hits(q) {
            let d = &self.doc;
            let bar = match t.spot {
                Spot::ScrollbarX => Some(false),
                Spot::ScrollbarY => Some(true),
                _ => None,
            };
            let node = if d.element(t.node).is_some() { Some(t.node) } else { d.parent_element(t.node) };
            if let Some(node) = node.or(d.document_element())
                && !self.is_inert(node)
            {
                let is_text = t.spot == Spot::Text;
                let node = if t.spot == Spot::Box { drag::row_at(self, node, y).unwrap_or(node) } else { node };
                return Some(Hit { node, owner: t.node, id: t.id, is_text, is_corner: t.spot == Spot::Corner, bar });
            }
        }
        let node = self.doc.document_element().filter(|n| !self.is_inert(*n))?;
        Some(Hit { node, owner: node, id: BoxId::VIEW, is_text: false, is_corner: false, bar: None })
    }

    /// Opens or closes something on top of the page.
    pub fn set_popup(&mut self, popup: Option<Popup>) {
        if popup.is_some() || self.input.popup.is_some() {
            self.input.popup = popup;
            self.needs_paint = true;
        }
    }
}

/// What the pointer has met.
#[derive(Clone, Copy)]
struct Hit {
    node: NodeId,
    /// The node that the area belongs to, which is the document for the window.
    owner: NodeId,
    id: BoxId,
    is_text: bool,
    is_corner: bool,
    /// Whether it is a handle for scrolling, and a vertical one.
    bar: Option<bool>,
}

/// The control that a label belongs to.
pub(crate) fn labelled(doc: &Document, label: NodeId) -> Option<NodeId> {
    let e = doc.element(label).filter(|e| e.is_html(names::LABEL))?;
    match e.attribute(names::FOR) {
        Some(id) => doc.by_id(id).filter(|n| can_be_labelled(doc, *n)),
        None => doc.descendants(label).find(|n| can_be_labelled(doc, *n)),
    }
}

fn can_be_labelled(doc: &Document, n: NodeId) -> bool {
    let Some(e) = doc.element(n) else { return false };
    Kind::of_element(e).is_some_and(|k| k != Kind::Hidden)
        || [names::BUTTON, names::METER, names::OUTPUT, names::PROGRESS].iter().any(|n| e.is_html(*n))
}

/// The control around a node that is switched off, if there is one.
fn disabled_at(doc: &Document, n: NodeId) -> Option<NodeId> {
    let is_control = |n: &NodeId| {
        let e = doc.element(*n);
        e.is_some_and(|e| [names::BUTTON, names::INPUT, names::SELECT, names::TEXTAREA].iter().any(|n| e.is_html(*n)))
    };
    [n].into_iter().chain(doc.ancestors(n)).find(|a| is_control(a) && is_disabled(doc, *a))
}

/// Begins to work on something that has happened just now.
fn begin(vm: &mut Vm, keyboard: bool) {
    let p = page(vm);
    p.now = p.time();
    p.input.by_keyboard = keyboard;
}

/// Sends an event for a change that the user has made in a control.
pub(crate) fn tell(vm: &mut Vm, n: NodeId, kind: &'static str) -> bool {
    events::fire_bubbling(vm, Owner::Node(n), kind)
}

/// Lets the page know about a new value: first what is being entered, then what stays.
pub(crate) fn tell_both(vm: &mut Vm, n: NodeId) {
    tell(vm, n, "input");
    if page(vm).doc.element(n).is_some() {
        tell(vm, n, "change");
    }
}

// ---- pointers that belong to an element ----------------------------------------------------------

pub(crate) fn set_capture(p: &mut Page, n: NodeId, id: i32, on: bool) -> bool {
    let i = &mut p.input;
    let is_down = if id == mouse::MOUSE { i.buttons != 0 } else { i.fingers.iter().any(|f| f.pointer == id) };
    if on && is_down {
        i.captures.insert(id, n);
    } else if !on && i.captures.get(&id) == Some(&n) {
        i.captures.remove(&id);
    }
    is_down
}

pub(crate) fn has_capture(p: &mut Page, n: NodeId, id: i32) -> bool {
    p.input.captures.get(&id) == Some(&n)
}

// ---- things that wait for the application --------------------------------------------------------

/// Lets the user choose something for a control.
pub(crate) fn open_picker(vm: &mut Vm, n: NodeId) {
    let p = page(vm);
    if is_disabled(&p.doc, n) {
        return;
    }
    if Kind::of(&p.doc, n) == Some(Kind::File) {
        let multiple = forms::is_multiple(&p.doc, n);
        let accept = p.doc.attribute(n, names::ACCEPT).map_or(String::new(), |a| a.to_string());
        p.input.chooser = Some(n);
        p.out.push_back(Event::ChooseFiles { multiple, accept });
    } else {
        popup::open(vm, n);
    }
}

pub(crate) fn choose_files(vm: &mut Vm, mut files: Vec<File>) {
    begin(vm, false);
    let p = page(vm);
    let Some(n) = p.input.chooser.take() else { return };
    if files.is_empty() {
        tell(vm, n, "cancel");
        return;
    }
    if !forms::is_multiple(&p.doc, n) {
        files.truncate(1);
    }
    p.forms.set_files(&mut p.doc, n, files);
    p.control_changed(n);
    tell_both(vm, n);
}

// ---- as time goes by -------------------------------------------------------------------------------

/// Brings everything up to date that depends on where things are.
pub(crate) fn after_layout(vm: &mut Vm) {
    focus::check(vm);
    touch::go_on(vm);
    drag::go_on(vm);
    popup::go_on(vm);
    mouse::after_layout(vm);
    let p = page(vm);
    let on = p.input.shows_caret(p) && p.input.caret_is_on(p.now);
    if on != p.input.is_caret_shown {
        p.input.is_caret_shown = on;
        p.needs_paint = true;
    }
    keys::tell_place(p);
}

/// An event with the values of a class that several kinds of events have in common.
fn with_keys(init: Init, k: Modifiers) -> Init {
    init.with("ctrlKey", Value::bool(k.control))
        .with("shiftKey", Value::bool(k.shift))
        .with("altKey", Value::bool(k.alt))
        .with("metaKey", Value::bool(k.meta))
}

/// Everything that events of pointers have in common.
#[derive(Clone, Copy, Debug)]
struct Point {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    button: i32,
    buttons: u32,
    detail: u32,
    keys: Modifiers,
    id: i32,
    kind: PointerKind,
    is_first: bool,
    pressure: f32,
}

impl Point {
    fn new(e: &PointerEvent) -> Point {
        Point {
            x: e.x,
            y: e.y,
            dx: 0.0,
            dy: 0.0,
            button: 0,
            buttons: 0,
            detail: 0,
            keys: e.modifiers,
            id: mouse::MOUSE,
            kind: e.kind,
            is_first: true,
            pressure: e.pressure,
        }
    }

    /// The event for a script. Those of the mouse have whole numbers.
    fn init(&self, vm: &mut Vm, class: &'static events::EventClass, kind: &'static str, other: Option<NodeId>) -> Init {
        let is_pointer = std::ptr::eq(class, &events::POINTER);
        let clean = |v: f32| Value::num(if kind.starts_with("pointer") { v as f64 } else { v.floor() as f64 });
        let related = wrap_opt(vm, other);
        let view = Value::object(vm.global());
        let mut init = with_keys(Init::new(class, kind), self.keys)
            .with("view", view)
            .with("clientX", clean(self.x))
            .with("clientY", clean(self.y))
            .with("screenX", clean(self.x))
            .with("screenY", clean(self.y))
            .with("movementX", Value::num(self.dx as f64))
            .with("movementY", Value::num(self.dy as f64))
            .with("button", Value::int(self.button))
            .with("buttons", Value::uint(self.buttons))
            .with("detail", Value::uint(self.detail))
            .with("relatedTarget", related);
        if self.button >= 0 && self.buttons | self.detail != 0 {
            init = init.with("which", Value::int(self.button + 1));
        }
        if is_pointer {
            let name = name_value(vm, self.kind.name());
            init = init
                .with("pointerId", Value::int(self.id))
                .with("pointerType", name)
                .with("isPrimary", Value::bool(self.is_first))
                .with("pressure", Value::num(self.pressure as f64));
        }
        init
    }

    /// Sends an event of a pointer or a mouse. Returns false if it was prevented.
    fn fire(&self, vm: &mut Vm, n: NodeId, kind: &'static str, other: Option<NodeId>) -> bool {
        let owner = Owner::Node(n);
        if page(vm).doc.element(n).is_none() || !events::is_heard(vm, owner, kind) {
            return true;
        }
        let is_pointer = kind.contains("pointer") || kind.ends_with("click") || kind == "contextmenu";
        let class = if is_pointer { &events::POINTER } else { &events::MOUSE };
        let mut init = self.init(vm, class, kind, other);
        init.bubbles = !kind.ends_with("enter") && !kind.ends_with("leave");
        init.cancelable = init.bubbles && !kind.ends_with("capture") && kind != "pointercancel";
        events::fire(vm, owner, init)
    }
}
