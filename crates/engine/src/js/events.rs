//! Events: who listens, and how they travel through the document.

use super::{
    R, Thing, as_node, as_thing, bool_arg, call_reporting, dom_error, illegal, interface, name_value, new_thing,
    option, page, properties, proto, text_arg, thing_id, thing_wrapper, this_thing, wrap,
};
use std::collections::HashMap;
use std::rc::Rc;
use tb_dom::{Atom, Document, NodeId};
use tb_js::{Args, JsResult, Marker, NativeFn, ObjId, Value, Vm, attr};

/// Something that events happen to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Owner {
    Window,
    Node(NodeId),
    Thing(u32),
}

struct Listener {
    id: u32,
    kind: Atom,
    callback: Value,
    capture: bool,
    once: bool,
    passive: bool,
    /// Set by a property such as `onclick`.
    is_handler: bool,
    /// The attribute that it comes from.
    source: Option<Rc<str>>,
}

#[derive(Default)]
pub(crate) struct Listeners {
    map: HashMap<Owner, Vec<Listener>>,
    /// How many there are for each type, to find out quickly that nobody cares.
    count: HashMap<Atom, u32>,
    next: u32,
    /// Nodes that an event is travelling through.
    pub pinned: Vec<NodeId>,
}

impl Listeners {
    pub fn trace(&self, owner: Owner, m: &mut Marker) {
        for l in self.map.get(&owner).into_iter().flatten() {
            m.mark(l.callback);
        }
    }
    pub fn remove_all(&mut self, owner: Owner) {
        for l in self.map.remove(&owner).into_iter().flatten() {
            self.uncount(l.kind);
        }
    }
    fn uncount(&mut self, kind: Atom) {
        if let Some(c) = self.count.get_mut(&kind) {
            *c -= 1;
        }
    }
    fn add(&mut self, owner: Owner, mut l: Listener) {
        self.next += 1;
        l.id = self.next;
        *self.count.entry(l.kind).or_default() += 1;
        self.map.entry(owner).or_default().push(l);
    }
    fn remove(&mut self, owner: Owner, id: u32) {
        let Some(list) = self.map.get_mut(&owner) else { return };
        if let Some(i) = list.iter().position(|l| l.id == id) {
            let l = list.remove(i);
            self.uncount(l.kind);
        }
    }
    /// Whether there can be anyone who listens to this.
    pub fn any(&self, kind: Atom) -> bool {
        self.count.get(&kind).is_some_and(|c| *c > 0)
    }
    pub fn has(&self, owner: Owner, kind: &str) -> bool {
        let Some(kind) = Atom::find(kind) else { return false };
        self.map.get(&owner).is_some_and(|l| l.iter().any(|l| l.kind == kind))
    }
}

// ---- classes of events ---------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Start {
    Zero,
    One,
    False,
    Null,
    Empty,
}
use Start::*;

/// An interface of events with the properties that it adds.
pub(crate) struct EventClass {
    pub name: &'static str,
    parent: Option<&'static EventClass>,
    fields: &'static [(&'static str, Start)],
}

impl EventClass {
    fn start(&self) -> usize {
        self.parent.map_or(0, |p| p.len())
    }
    fn len(&self) -> usize {
        self.start() + self.fields.len()
    }
    /// All fields, those of the interfaces above first.
    fn all(&self) -> Vec<(&'static str, Start)> {
        let mut out = self.parent.map_or(Vec::new(), |p| p.all());
        out.extend(self.fields);
        out
    }
    fn find(&self, name: &str) -> Option<usize> {
        match self.fields.iter().position(|f| f.0 == name) {
            Some(i) => Some(self.start() + i),
            None => self.parent?.find(name),
        }
    }
}

macro_rules! event_classes {
    ($($id:ident $name:literal ($($parent:ident)?) { $($field:literal $default:ident)* })*) => {
        $(pub(crate) static $id: EventClass = EventClass {
            name: $name,
            parent: event_classes!(@parent $($parent)?),
            fields: &[$(($field, $default)),*],
        };)*
        static ALL: &[&EventClass] = &[$(&$id),*];
    };
    (@parent $parent:ident) => { Some(&$parent) };
    (@parent) => { None };
}

event_classes! {
    EVENT "Event" () {}
    CUSTOM "CustomEvent" (EVENT) { "detail" Null }
    UI "UIEvent" (EVENT) { "view" Null "detail" Zero "which" Zero }
    MOUSE "MouseEvent" (UI) {
        "screenX" Zero "screenY" Zero "clientX" Zero "clientY" Zero "ctrlKey" False "shiftKey" False "altKey" False
        "metaKey" False "button" Zero "buttons" Zero "relatedTarget" Null "movementX" Zero "movementY" Zero
    }
    POINTER "PointerEvent" (MOUSE) {
        "pointerId" Zero "width" One "height" One "pressure" Zero "tangentialPressure" Zero "tiltX" Zero "tiltY" Zero
        "twist" Zero "pointerType" Empty "isPrimary" False
    }
    WHEEL "WheelEvent" (MOUSE) { "deltaX" Zero "deltaY" Zero "deltaZ" Zero "deltaMode" Zero }
    DRAG "DragEvent" (MOUSE) { "dataTransfer" Null }
    KEYBOARD "KeyboardEvent" (UI) {
        "key" Empty "code" Empty "location" Zero "ctrlKey" False "shiftKey" False "altKey" False "metaKey" False
        "repeat" False "isComposing" False "keyCode" Zero "charCode" Zero
    }
    INPUT "InputEvent" (UI) { "data" Null "isComposing" False "inputType" Empty "dataTransfer" Null }
    COMPOSITION "CompositionEvent" (UI) { "data" Empty }
    FOCUS "FocusEvent" (UI) { "relatedTarget" Null }
    TOUCH "TouchEvent" (UI) {
        "touches" Null "targetTouches" Null "changedTouches" Null "ctrlKey" False "shiftKey" False "altKey" False
        "metaKey" False
    }
    MESSAGE "MessageEvent" (EVENT) { "data" Null "origin" Empty "lastEventId" Empty "source" Null "ports" Null }
    ERROR "ErrorEvent" (EVENT) { "message" Empty "filename" Empty "lineno" Zero "colno" Zero "error" Null }
    REJECTION "PromiseRejectionEvent" (EVENT) { "promise" Null "reason" Null }
    PROGRESS "ProgressEvent" (EVENT) { "lengthComputable" False "loaded" Zero "total" Zero }
    HASH_CHANGE "HashChangeEvent" (EVENT) { "oldURL" Empty "newURL" Empty }
    POP_STATE "PopStateEvent" (EVENT) { "state" Null }
    STORAGE "StorageEvent" (EVENT) { "key" Null "oldValue" Null "newValue" Null "url" Empty "storageArea" Null }
    ANIMATION "AnimationEvent" (EVENT) { "animationName" Empty "elapsedTime" Zero "pseudoElement" Empty }
    TRANSITION "TransitionEvent" (EVENT) { "propertyName" Empty "elapsedTime" Zero "pseudoElement" Empty }
    PLAYBACK "AnimationPlaybackEvent" (EVENT) { "currentTime" Null "timelineTime" Null }
    SUBMIT "SubmitEvent" (EVENT) { "submitter" Null }
    FORM_DATA "FormDataEvent" (EVENT) { "formData" Null }
    TOGGLE "ToggleEvent" (EVENT) { "oldState" Empty "newState" Empty "source" Null }
    MEDIA_QUERY "MediaQueryListEvent" (EVENT) { "media" Empty "matches" False }
    CLIPBOARD "ClipboardEvent" (EVENT) { "clipboardData" Null }
    FONTS "FontFaceSetLoadEvent" (EVENT) { "fontfaces" Null }
    CLOSE "CloseEvent" (EVENT) { "wasClean" False "code" Zero "reason" Empty }
}

/// The classes by their constructors.
#[derive(Default)]
pub(crate) struct Classes(HashMap<ObjId, &'static EventClass>);

impl Default for &'static EventClass {
    fn default() -> Self {
        &EVENT
    }
}

// ---- events --------------------------------------------------------------------------------

pub(crate) struct EventData {
    class: &'static EventClass,
    kind: Atom,
    bubbles: bool,
    cancelable: bool,
    composed: bool,
    trusted: bool,
    prevented: bool,
    stopped: bool,
    stopped_now: bool,
    in_passive: bool,
    active: bool,
    phase: u8,
    time: f64,
    target: Value,
    current: Value,
    values: Vec<Value>,
    path: Vec<Owner>,
}

impl Thing for EventData {
    fn trace(&self, m: &mut Marker) {
        m.mark(self.target);
        m.mark(self.current);
        m.mark_all(&self.values);
    }
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.path.iter().filter_map(|o| match o {
            Owner::Node(n) => Some(*n),
            _ => None,
        }));
    }
}

/// How an event starts out.
pub(crate) struct Init {
    pub class: &'static EventClass,
    pub kind: &'static str,
    pub bubbles: bool,
    pub cancelable: bool,
    pub values: Vec<(&'static str, Value)>,
}

impl Init {
    pub fn new(class: &'static EventClass, kind: &'static str) -> Init {
        Init { class, kind, bubbles: false, cancelable: false, values: Vec::new() }
    }
    pub fn bubbling(mut self) -> Init {
        self.bubbles = true;
        self
    }
    pub fn cancelable(mut self) -> Init {
        self.cancelable = true;
        self
    }
    pub fn with(mut self, name: &'static str, v: Value) -> Init {
        self.values.push((name, v));
        self
    }
}

fn default_value(vm: &mut Vm, d: Start) -> Value {
    match d {
        Zero => Value::int(0),
        One => Value::int(1),
        False => Value::FALSE,
        Null => Value::NULL,
        Empty => name_value(vm, ""),
    }
}

/// Makes an event object.
pub(crate) fn make(vm: &mut Vm, init: Init) -> Value {
    let mut values: Vec<Value> = init.class.all().into_iter().map(|f| default_value(vm, f.1)).collect();
    for (name, v) in init.values {
        if let Some(i) = init.class.find(name) {
            values[i] = v;
        }
    }
    let kind = Atom::new(init.kind);
    let mut e = data(vm, init.class, kind, values);
    (e.bubbles, e.cancelable, e.trusted) = (init.bubbles, init.cancelable, true);
    let proto = proto(vm, init.class.name);
    new_thing(vm, proto, e)
}

fn data(vm: &mut Vm, class: &'static EventClass, kind: Atom, values: Vec<Value>) -> EventData {
    EventData {
        class,
        kind,
        bubbles: false,
        cancelable: false,
        composed: false,
        trusted: false,
        prevented: false,
        stopped: false,
        stopped_now: false,
        in_passive: false,
        active: false,
        phase: 0,
        time: page(vm).time(),
        target: Value::NULL,
        current: Value::NULL,
        values,
        path: Vec::new(),
    }
}

/// Whether anyone could notice an event of this type at a place.
pub(crate) fn is_heard(vm: &mut Vm, owner: Owner, kind: &str) -> bool {
    let p = page(vm);
    if Atom::find(kind).is_some_and(|k| p.js.listeners.any(k)) {
        return true;
    }
    let Owner::Node(n) = owner else { return false };
    let Some(attribute) = Atom::find(&format!("on{kind}")) else { return false };
    [n].into_iter().chain(p.doc.ancestors(n)).any(|n| p.doc.has_attribute(n, attribute))
}

/// Sends an event on its way. Returns false if its default action was prevented.
pub(crate) fn fire(vm: &mut Vm, owner: Owner, init: Init) -> bool {
    if !is_heard(vm, owner, init.kind) {
        return true;
    }
    let slot = vm.protect(Value::UNDEFINED);
    for (_, v) in &init.values {
        vm.protect(*v);
    }
    let event = make(vm, init);
    vm.set_protected(slot, event);
    let ok = dispatch(vm, owner, event);
    vm.unprotect(slot);
    ok
}

pub(crate) fn fire_simple(vm: &mut Vm, owner: Owner, kind: &'static str) -> bool {
    fire(vm, owner, Init::new(&EVENT, kind))
}

pub(crate) fn fire_bubbling(vm: &mut Vm, owner: Owner, kind: &'static str) -> bool {
    fire(vm, owner, Init::new(&EVENT, kind).bubbling())
}

/// Tells the window about an error. Returns whether someone has taken care of it.
pub(crate) fn fire_error(vm: &mut Vm, error: Value, text: &str) -> bool {
    if !is_heard(vm, Owner::Window, "error") {
        return false;
    }
    let message = text.lines().next().unwrap_or("").to_string();
    // The first place in the trace of calls: `at name (file:line:column)`.
    let place = text.lines().find_map(|l| l.trim_start().strip_prefix("at ")).unwrap_or("");
    let place = place.rsplit('(').next().unwrap_or("").trim_end_matches(')');
    let mut parts = place.rsplitn(3, ':');
    let column = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let line = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let file = parts.next().unwrap_or("").to_string();
    let slot = vm.protect(error);
    let message = vm.str(&format!("Uncaught {message}"));
    let file = vm.str(&file);
    let init = Init::new(&ERROR, "error")
        .cancelable()
        .with("message", message)
        .with("filename", file)
        .with("lineno", Value::uint(line))
        .with("colno", Value::uint(column))
        .with("error", error);
    let handled = !fire(vm, Owner::Window, init);
    vm.unprotect(slot);
    handled
}

pub(crate) fn fire_rejection(vm: &mut Vm, promise: Value, reason: Value) -> bool {
    let init = Init::new(&REJECTION, "unhandledrejection").cancelable().with("promise", promise).with("reason", reason);
    !fire(vm, Owner::Window, init)
}

/// The object that stands for an owner.
pub(crate) fn wrapper_of(vm: &mut Vm, owner: Owner) -> Value {
    match owner {
        Owner::Window => Value::object(vm.global()),
        Owner::Node(n) => wrap(vm, n),
        Owner::Thing(id) => thing_wrapper(vm, id),
    }
}

/// What an object stands for if it can receive events.
pub(crate) fn owner_of(vm: &mut Vm, v: Value) -> Option<Owner> {
    if v.is_nullish() || v == Value::object(vm.global()) {
        return Some(Owner::Window);
    }
    if let Some(n) = as_node(vm, v) {
        return Some(Owner::Node(n));
    }
    let id = thing_id(vm, v)?;
    page(vm).js.is_target(id).then_some(Owner::Thing(id))
}

/// Compiles the function in an attribute such as `onclick` unless that has been done.
fn read_handler(vm: &mut Vm, owner: Owner, kind: Atom, attribute: Atom) {
    let Owner::Node(n) = owner else { return };
    let p = page(vm);
    let Some(text) = p.doc.attribute(n, attribute).cloned() else { return };
    let known = p.js.listeners.map.get(&owner).and_then(|l| l.iter().find(|l| l.kind == kind && l.is_handler));
    if known.is_some_and(|l| l.source.as_ref().is_none_or(|s| **s == *text)) {
        return;
    }
    let function = vm.heap.key("Function");
    let global = Value::object(vm.global());
    let made = vm.get(global, function).and_then(|f| {
        let (a, b) = (vm.str("event"), vm.str(&text));
        vm.construct(f, &[a, b], f)
    });
    match made {
        Ok(f) => set_handler(vm, owner, kind, f, Some(text)),
        Err(t) => super::report(vm, t),
    }
}

fn set_handler(vm: &mut Vm, owner: Owner, kind: Atom, callback: Value, source: Option<Rc<str>>) {
    let l = &mut page(vm).js.listeners;
    let old = l.map.get_mut(&owner).and_then(|l| l.iter_mut().find(|l| l.kind == kind && l.is_handler));
    match old {
        // It keeps its place in the order.
        Some(o) if callback.is_object() => (o.callback, o.source) = (callback, source),
        Some(o) => {
            let id = o.id;
            l.remove(owner, id);
        }
        None if callback.is_object() => l.add(
            owner,
            Listener { id: 0, kind, callback, capture: false, once: false, passive: false, is_handler: true, source },
        ),
        None => {}
    }
}

/// Lets an event object travel. Returns false if its default action was prevented.
pub(crate) fn dispatch(vm: &mut Vm, owner: Owner, event: Value) -> bool {
    let start = vm.protect(event);
    let target = wrapper_of(vm, owner);
    vm.protect(target);
    let p = page(vm);
    let mut path = vec![owner];
    if let Owner::Node(n) = owner {
        path.extend(p.doc.ancestors(n).map(Owner::Node));
        let top = p.doc.root_of(n);
        let is_load = as_thing::<EventData>(vm, event).is_some_and(|e| e.kind.as_str() == "load");
        if top == Document::ROOT && !is_load {
            path.push(Owner::Window);
        }
    }
    let pinned = page(vm).js.listeners.pinned.len();
    let nodes = path.iter().filter_map(|o| match o {
        Owner::Node(n) => Some(*n),
        _ => None,
    });
    page(vm).js.listeners.pinned.extend(nodes);
    let Some(e) = as_thing::<EventData>(vm, event) else { return true };
    (e.active, e.target, e.path) = (true, target, path.clone());
    let (kind, bubbles) = (e.kind, e.bubbles);
    let attribute = Atom::find(&format!("on{}", kind.as_str()));
    let steps = (1..path.len()).rev().map(|i| (i, true)).chain([(0, true), (0, false)]);
    let steps: Vec<(usize, bool)> = steps.chain((1..path.len()).filter(|_| bubbles).map(|i| (i, false))).collect();
    for (i, capture) in steps {
        let at = path[i];
        if !capture && let Some(a) = attribute {
            read_handler(vm, at, kind, a);
        }
        let phase = if i == 0 {
            2
        } else if capture {
            1
        } else {
            3
        };
        invoke(vm, at, event, kind, capture, phase);
        if as_thing::<EventData>(vm, event).is_none_or(|e| e.stopped) {
            break;
        }
    }
    page(vm).js.listeners.pinned.truncate(pinned);
    vm.unprotect(start);
    let Some(e) = as_thing::<EventData>(vm, event) else { return true };
    (e.active, e.stopped, e.stopped_now, e.phase, e.current) = (false, false, false, 0, Value::NULL);
    !e.prevented
}

/// Calls those who listen at one place.
fn invoke(vm: &mut Vm, at: Owner, event: Value, kind: Atom, capture: bool, phase: u8) {
    let Some(list) = page(vm).js.listeners.map.get(&at) else { return };
    let fits = |l: &&Listener| l.kind == kind && l.capture == capture;
    let ids: Vec<u32> = list.iter().filter(fits).map(|l| l.id).collect();
    if ids.is_empty() {
        return;
    }
    let current = wrapper_of(vm, at);
    if let Some(e) = as_thing::<EventData>(vm, event) {
        (e.current, e.phase) = (current, phase);
    }
    for id in ids {
        let listeners = &mut page(vm).js.listeners;
        let Some(l) = listeners.map.get(&at).and_then(|l| l.iter().find(|l| l.id == id)) else { continue };
        let (callback, once, passive, is_handler) = (l.callback, l.once, l.passive, l.is_handler);
        if once {
            listeners.remove(at, id);
        }
        if let Some(e) = as_thing::<EventData>(vm, event) {
            e.in_passive = passive;
        }
        let slot = vm.protect(callback);
        let result = if vm.is_callable(callback) {
            let is_error = is_handler && at == Owner::Window && kind.as_str() == "error";
            let details = as_thing::<EventData>(vm, event).filter(|e| is_error && std::ptr::eq(e.class, &ERROR));
            match details.map(|e| e.values.clone()) {
                // This one gets the parts of the event instead.
                Some(v) => match call_reporting(vm, callback, current, &v) {
                    Some(Value::TRUE) => Some(Value::FALSE),
                    _ => None,
                },
                None => call_reporting(vm, callback, current, &[event]),
            }
        } else {
            match vm.get_str(callback, "handleEvent") {
                Ok(f) => call_reporting(vm, f, callback, &[event]),
                Err(t) => {
                    super::report(vm, t);
                    None
                }
            }
        };
        vm.unprotect(slot);
        if is_handler && result == Some(Value::FALSE) {
            prevent(vm, event);
        }
        if !vm.is_running()
            && let Err(t) = vm.run_jobs()
        {
            super::report(vm, t);
        }
        let Some(e) = as_thing::<EventData>(vm, event) else { return };
        e.in_passive = false;
        if e.stopped_now {
            return;
        }
    }
}

fn prevent(vm: &mut Vm, event: Value) {
    if let Some(e) = as_thing::<EventData>(vm, event)
        && e.cancelable
        && !e.in_passive
    {
        e.prevented = true;
    }
}

/// Changes a value of an event that is sent several times.
pub(crate) fn set_field(vm: &mut Vm, event: Value, name: &str, v: Value) {
    if let Some(e) = as_thing::<EventData>(vm, event)
        && let Some(i) = e.class.find(name)
    {
        e.values[i] = v;
    }
}

// ---- EventTarget -----------------------------------------------------------------------------

/// An object of a script that is nothing but a target for events.
pub(crate) struct Target;
impl Thing for Target {
    fn is_target(&self) -> bool {
        true
    }
}

fn new_target(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let default = proto(vm, "EventTarget");
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, Target))
}

fn this_owner(vm: &mut Vm, args: Args) -> JsResult<Owner> {
    let this = args.this(vm);
    match owner_of(vm, this) {
        Some(o) => Ok(o),
        None => illegal(vm),
    }
}

fn add_listener(vm: &mut Vm, args: Args) -> R {
    let owner = this_owner(vm, args)?;
    let kind = Atom::new(&text_arg(vm, args, 0)?);
    let callback = args.get(vm, 1);
    if !callback.is_object() {
        if callback.is_nullish() {
            return Ok(Value::UNDEFINED);
        }
        return vm.type_error("parameter 2 is not of type 'Object'.");
    }
    let options = args.get(vm, 2);
    let (mut capture, mut once, mut passive) = (vm.truthy(options), false, false);
    if options.is_object() {
        let mut read = |name| {
            let v = option(vm, options, name)?;
            Ok(vm.truthy(v))
        };
        (capture, once, passive) = (read("capture")?, read("once")?, read("passive")?);
        let signal = option(vm, options, "signal")?;
        if signal.is_object() {
            let aborted = vm.get_str(signal, "aborted")?;
            if vm.truthy(aborted) {
                return Ok(Value::UNDEFINED);
            }
            let this = args.this(vm);
            let captures = vec![this, args.get(vm, 0), callback, Value::bool(capture)];
            let stop = vm.native_closure("", 0, stop_listening, captures);
            let abort = name_value(vm, "abort");
            vm.invoke(signal, "addEventListener", &[abort, stop])?;
        }
    }
    let list = &mut page(vm).js.listeners;
    let same = |l: &Listener| l.kind == kind && l.callback == callback && l.capture == capture && !l.is_handler;
    if !list.map.get(&owner).is_some_and(|l| l.iter().any(same)) {
        list.add(owner, Listener { id: 0, kind, callback, capture, once, passive, is_handler: false, source: None });
        vm.heap.charge(64);
    }
    Ok(Value::UNDEFINED)
}

fn remove(vm: &mut Vm, this: Value, kind: Value, callback: Value, capture: bool) -> JsResult<()> {
    let Some(owner) = owner_of(vm, this) else { return illegal(vm) };
    let kind = vm.to_text(kind)?;
    let Some(kind) = Atom::find(&kind) else { return Ok(()) };
    let list = &mut page(vm).js.listeners;
    let same = |l: &&Listener| l.kind == kind && l.callback == callback && l.capture == capture && !l.is_handler;
    if let Some(id) = list.map.get(&owner).and_then(|l| l.iter().find(same)).map(|l| l.id) {
        list.remove(owner, id);
    }
    Ok(())
}

/// Removes a listener whose signal says so.
fn stop_listening(vm: &mut Vm, args: Args) -> R {
    let v: Vec<Value> = (0..4).map(|i| vm.captured(args, i)).collect();
    remove(vm, v[0], v[1], v[2], v[3].is_true())?;
    Ok(Value::UNDEFINED)
}

fn remove_listener(vm: &mut Vm, args: Args) -> R {
    let options = args.get(vm, 2);
    let capture = if options.is_object() { vm.get_str(options, "capture")? } else { options };
    let capture = vm.truthy(capture);
    let (this, kind, callback) = (args.this(vm), args.get(vm, 0), args.get(vm, 1));
    remove(vm, this, kind, callback, capture)?;
    Ok(Value::UNDEFINED)
}

fn dispatch_event(vm: &mut Vm, args: Args) -> R {
    let owner = this_owner(vm, args)?;
    let event = args.get(vm, 0);
    let Some(e) = as_thing::<EventData>(vm, event) else {
        return vm.type_error("parameter 1 is not of type 'Event'.");
    };
    if e.active {
        return Err(dom_error(vm, "InvalidStateError", "The event is already being dispatched."));
    }
    e.trusted = false;
    let kind = e.kind;
    let ok = dispatch(vm, owner, event);
    // A click made by a script does what a real one does.
    if ok
        && kind.as_str() == "click"
        && let Owner::Node(n) = owner
    {
        crate::input::activate(vm, n, event);
    }
    Ok(Value::bool(ok))
}

// ---- properties of events ----------------------------------------------------------------------

fn new_event(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm
            .type_error("Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    let class = match args.callee(vm).as_object() {
        Some(o) => page(vm).js.classes.0.get(&o).copied().unwrap_or_default(),
        None => &EVENT,
    };
    let kind = Atom::new(&text_arg(vm, args, 0)?);
    let init = args.get(vm, 1);
    let mut values = Vec::with_capacity(class.len());
    for (name, d) in class.all() {
        let given = option(vm, init, name)?;
        let v = if given.is_undefined() {
            default_value(vm, d)
        } else {
            match d {
                Zero | One => Value::num(vm.to_num(given)?),
                False => Value::bool(vm.truthy(given)),
                Empty => Value::string(vm.to_str(given)?),
                Null => given,
            }
        };
        vm.protect(v);
        values.push(v);
    }
    let mut flags = [false; 3];
    for (f, name) in flags.iter_mut().zip(["bubbles", "cancelable", "composed"]) {
        let v = option(vm, init, name)?;
        *f = vm.truthy(v);
    }
    let mut e = data(vm, class, kind, values);
    [e.bubbles, e.cancelable, e.composed] = flags;
    let default = proto(vm, class.name);
    let proto = vm.proto_from(args.new_target(), default)?;
    Ok(new_thing(vm, proto, e))
}

fn this_event(vm: &mut Vm, args: Args) -> JsResult<&mut EventData> {
    this_thing(vm, args)
}

fn field<const I: usize>(vm: &mut Vm, args: Args) -> R {
    let v = this_event(vm, args)?.values.get(I).copied();
    match v {
        Some(v) => Ok(v),
        None => illegal(vm),
    }
}

macro_rules! getters {
    ($($i:literal)*) => { [$(field::<$i> as NativeFn),*] };
}
static GETTERS: [NativeFn; 28] = getters!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27);

fn composed_path(vm: &mut Vm, args: Args) -> R {
    let e = this_event(vm, args)?;
    let path = if e.active { e.path.clone() } else { Vec::new() };
    let all = path.into_iter().map(|o| wrapper_of(vm, o)).collect();
    Ok(vm.new_array(all))
}

/// The position of an event relative to the element that it happened to.
fn offset(vm: &mut Vm, args: Args) -> JsResult<(f64, f64)> {
    let e = this_event(vm, args)?;
    let get = |e: &EventData, name| e.class.find(name).map_or(0.0, |i| e.values[i].as_num());
    let (x, y, target) = (get(e, "clientX"), get(e, "clientY"), e.target);
    let Some(n) = as_node(vm, target) else { return Ok((x, y)) };
    let p = page(vm);
    p.update_layout();
    let at = tb_gfx::pt(x as f32, y as f32);
    let own = p.box_of(n).and_then(|b| {
        let border = p.layout.placed(b)?.fragment.border;
        let q = p.geometry(|g| g.to_box(b, at))?;
        Some((q.x - border.left.f(), q.y - border.top.f()))
    });
    let (ox, oy) = own.unwrap_or_else(|| {
        let r = p.bounds(n);
        (at.x - r.x, at.y - r.y)
    });
    // Whole numbers stay whole numbers.
    let clean = |v: f32| (v as f64 * 100.0).round() / 100.0;
    Ok((clean(ox), clean(oy)))
}

fn page_position(vm: &mut Vm, args: Args, name: &str, vertical: bool) -> R {
    let e = this_event(vm, args)?;
    let v = e.class.find(name).map_or(0.0, |i| e.values[i].as_num());
    let s = page(vm).scroll_offset(Document::ROOT);
    Ok(Value::num(v + if vertical { s.1 } else { s.0 } as f64))
}

fn modifier_state(vm: &mut Vm, args: Args) -> R {
    let name = match &text_arg(vm, args, 0)?[..] {
        "Control" => "ctrlKey",
        "Shift" => "shiftKey",
        "Alt" => "altKey",
        "Meta" => "metaKey",
        _ => return Ok(Value::FALSE),
    };
    let e = this_event(vm, args)?;
    Ok(e.class.find(name).map_or(Value::FALSE, |i| e.values[i]))
}

/// The functions for a property such as `onclick`, whose type is what they carry with them.
fn get_on(vm: &mut Vm, args: Args) -> R {
    let owner = this_owner(vm, args)?;
    let kind = vm.captured(args, 0);
    let kind = Atom::new(&vm.to_text(kind)?);
    read_handler(vm, owner, kind, Atom::new(&format!("on{}", kind.as_str())));
    let list = page(vm).js.listeners.map.get(&owner);
    let found = list.and_then(|l| l.iter().find(|l| l.is_handler && l.kind == kind));
    Ok(found.map_or(Value::NULL, |l| l.callback))
}

fn set_on(vm: &mut Vm, args: Args) -> R {
    let owner = this_owner(vm, args)?;
    let kind = vm.captured(args, 0);
    let kind = Atom::new(&vm.to_text(kind)?);
    let f = args.get(vm, 0);
    set_handler(vm, owner, kind, if vm.is_callable(f) { f } else { Value::NULL }, None);
    Ok(Value::UNDEFINED)
}

/// Defines properties for functions that are called for events.
pub(crate) fn handlers(vm: &mut Vm, target: ObjId, kinds: &str) {
    for k in kinds.split_ascii_whitespace() {
        let data = name_value(vm, k);
        vm.accessor_with(target, &format!("on{k}"), get_on, Some(set_on), data, attr::E | attr::C);
    }
}

pub(crate) const COMMON_HANDLERS: &str = "abort animationcancel animationend animationiteration animationstart \
    auxclick beforeinput beforetoggle blur cancel change click close contextmenu copy cut dblclick drag dragend \
    dragenter dragleave dragover dragstart drop error focus formdata gotpointercapture input invalid keydown keypress \
    keyup load lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste \
    pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup reset resize \
    scroll scrollend select selectionchange selectstart submit toggle touchcancel touchend touchmove touchstart \
    transitioncancel transitionend transitionrun transitionstart wheel";

macro_rules! event_property {
    ($(#[$m:meta])* $name:ident, |$e:ident, $vm:ident| $v:expr) => {
        $(#[$m])*
        fn $name($vm: &mut Vm, args: Args) -> R {
            let $e = this_event($vm, args)?;
            Ok($v)
        }
    };
}
event_property!(is_trusted, |e, vm| Value::bool(e.trusted));
event_property!(time_stamp, |e, vm| Value::num(e.time));
event_property!(get_target, |e, vm| e.target);
event_property!(current_target, |e, vm| e.current);
event_property!(event_phase, |e, vm| Value::int(e.phase as i32));
event_property!(get_bubbles, |e, vm| Value::bool(e.bubbles));
event_property!(get_cancelable, |e, vm| Value::bool(e.cancelable));
event_property!(get_composed, |e, vm| Value::bool(e.composed));
event_property!(get_prevented, |e, vm| Value::bool(e.prevented));
event_property!(return_value, |e, vm| Value::bool(!e.prevented));
event_property!(cancel_bubble, |e, vm| Value::bool(e.stopped));

fn get_type(vm: &mut Vm, args: Args) -> R {
    let kind = this_event(vm, args)?.kind;
    Ok(name_value(vm, kind.as_str()))
}
fn prevent_default(vm: &mut Vm, args: Args) -> R {
    this_event(vm, args)?;
    let this = args.this(vm);
    prevent(vm, this);
    Ok(Value::UNDEFINED)
}
fn set_return_value(vm: &mut Vm, args: Args) -> R {
    if bool_arg(vm, args, 0) { Ok(Value::UNDEFINED) } else { prevent_default(vm, args) }
}
fn stop_propagation(vm: &mut Vm, args: Args) -> R {
    this_event(vm, args)?.stopped = true;
    Ok(Value::UNDEFINED)
}
fn set_cancel_bubble(vm: &mut Vm, args: Args) -> R {
    if bool_arg(vm, args, 0) { stop_propagation(vm, args) } else { Ok(Value::UNDEFINED) }
}
fn stop_immediate(vm: &mut Vm, args: Args) -> R {
    let e = this_event(vm, args)?;
    (e.stopped, e.stopped_now) = (true, true);
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let target = interface(vm, "EventTarget", None, Some((0, new_target)));
    vm.methods(
        target,
        &[
            ("addEventListener", 2, add_listener),
            ("removeEventListener", 2, remove_listener),
            ("dispatchEvent", 1, dispatch_event),
        ],
    );
    let mut index = 0;
    for class in ALL {
        let proto = interface(vm, class.name, class.parent.map(|p| p.name), Some((1, new_event)));
        let key = vm.heap.key("constructor");
        if let Some(c) = vm.heap.get_own(proto, key).and_then(|p| p.value.as_object()) {
            page(vm).js.classes.0.insert(c, class);
        }
        for (i, (name, _)) in class.fields.iter().enumerate() {
            index = index.max(class.start() + i);
            vm.accessor(proto, name, GETTERS[class.start() + i], None, attr::ALL);
        }
    }
    debug_assert!(index < GETTERS.len());
    let event = proto(vm, "Event");
    properties(
        vm,
        event,
        &[
            ("type", get_type, None),
            ("target", get_target, None),
            ("srcElement", get_target, None),
            ("currentTarget", current_target, None),
            ("eventPhase", event_phase, None),
            ("bubbles", get_bubbles, None),
            ("cancelable", get_cancelable, None),
            ("composed", get_composed, None),
            ("defaultPrevented", get_prevented, None),
            ("isTrusted", is_trusted, None),
            ("timeStamp", time_stamp, None),
            ("returnValue", return_value, Some(set_return_value)),
            ("cancelBubble", cancel_bubble, Some(set_cancel_bubble)),
        ],
    );
    vm.methods(
        event,
        &[
            ("preventDefault", 0, prevent_default),
            ("stopPropagation", 0, stop_propagation),
            ("stopImmediatePropagation", 0, stop_immediate),
            ("composedPath", 0, composed_path),
        ],
    );
    super::constants(vm, event, &[("NONE", 0), ("CAPTURING_PHASE", 1), ("AT_TARGET", 2), ("BUBBLING_PHASE", 3)]);
    let mouse = proto(vm, "MouseEvent");
    properties(
        vm,
        mouse,
        &[
            ("x", |vm, a| field::<5>(vm, a), None),
            ("y", |vm, a| field::<6>(vm, a), None),
            ("pageX", |vm, a| page_position(vm, a, "clientX", false), None),
            ("pageY", |vm, a| page_position(vm, a, "clientY", true), None),
            ("layerX", |vm, a| Ok(Value::num(offset(vm, a)?.0)), None),
            ("layerY", |vm, a| Ok(Value::num(offset(vm, a)?.1)), None),
            ("offsetX", |vm, a| Ok(Value::num(offset(vm, a)?.0)), None),
            ("offsetY", |vm, a| Ok(Value::num(offset(vm, a)?.1)), None),
        ],
    );
    for name in ["MouseEvent", "KeyboardEvent"] {
        let p = proto(vm, name);
        vm.methods(p, &[("getModifierState", 1, modifier_state)]);
    }
    let pointer = proto(vm, "PointerEvent");
    vm.methods(
        pointer,
        &[
            ("getCoalescedEvents", 0, |vm, args| {
                let this = args.this(vm);
                Ok(vm.new_array(vec![this]))
            }),
            ("getPredictedEvents", 0, |vm, _| Ok(vm.new_array(Vec::new()))),
        ],
    );
    let wheel = proto(vm, "WheelEvent");
    super::constants(vm, wheel, &[("DOM_DELTA_PIXEL", 0), ("DOM_DELTA_LINE", 1), ("DOM_DELTA_PAGE", 2)]);
    let keyboard = proto(vm, "KeyboardEvent");
    let places = [
        ("DOM_KEY_LOCATION_STANDARD", 0),
        ("DOM_KEY_LOCATION_LEFT", 1),
        ("DOM_KEY_LOCATION_RIGHT", 2),
        ("DOM_KEY_LOCATION_NUMPAD", 3),
    ];
    super::constants(vm, keyboard, &places);
}
