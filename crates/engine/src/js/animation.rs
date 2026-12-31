//! Animations and transitions as scripts see them, and their events.

use super::events::{self, Init, Owner};
use super::{
    Js, R, Thing, as_node, dom_error, interface, name_value, new_thing, option, page, plain_object, properties, proto,
    style, text_option, this_thing, wrap,
};
use crate::page::{Page, PageEnv};
use crate::timers::What;
use std::collections::HashMap;
use tb_css::animate::{Animation, EventKind, Source, Target, Timing};
use tb_css::declaration::Block;
use tb_css::properties::Property;
use tb_css::selector::Pseudo;
use tb_css::tokens::Parser;
use tb_css::types::Css;
use tb_css::types::FillMode;
use tb_css::types::time::Easing;
use tb_dom::{Document, NodeId};
use tb_js::{Args, JsResult, Marker, NativeFn, PropKey, Value, Vm};

/// The objects for what is running, by the numbers of the styles.
#[derive(Default)]
pub(crate) struct Motions {
    map: HashMap<u32, u32>,
    /// Those that have finished, which scripts are still to be told, with their own time and
    /// that of the page.
    finished: Vec<(u32, Value, Value)>,
}

impl Motions {
    pub fn trace(&self, js: &Js, m: &mut Marker) {
        for id in self.map.values().chain(self.finished.iter().map(|f| &f.0)) {
            if let Some(w) = js.wrapper_of_thing(*id) {
                m.mark(w);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    /// It is known to the styles.
    Active,
    /// It has ended and has no effect any more.
    Finished,
    /// The time was set before it has started.
    Held,
}

/// An `Animation` object.
struct Motion {
    effect: Value,
    source: Source,
    name: String,
    /// The number that styles know it by.
    id: Option<u32>,
    state: State,
    /// Seconds at which it stands while styles do not know it.
    at: f64,
    rate: f64,
    finished: Option<Value>,
}

impl Thing for Motion {
    fn trace(&self, m: &mut Marker) {
        m.mark(self.effect);
        self.finished.iter().for_each(|f| m.mark(*f));
    }
    fn is_target(&self) -> bool {
        true
    }
}

/// A `KeyframeEffect` object.
struct Effect {
    target: Option<Target>,
    timing: Timing,
    frames: Vec<(f32, Easing, Block)>,
    motion: Option<u32>,
}

impl Thing for Effect {
    fn nodes(&self, out: &mut Vec<NodeId>) {
        out.extend(self.target.map(|t| t.node));
    }
}

const PSEUDOS: [(&str, Pseudo); 6] = [
    ("::before", Pseudo::Before),
    ("::after", Pseudo::After),
    ("::marker", Pseudo::Marker),
    ("::backdrop", Pseudo::Backdrop),
    ("::placeholder", Pseudo::Placeholder),
    ("::selection", Pseudo::Selection),
];

fn pseudo_name(p: Option<Pseudo>) -> &'static str {
    PSEUDOS.iter().find(|x| Some(x.1) == p).map_or("", |x| x.0)
}

// ---- reading keyframes and options -------------------------------------------------------------

fn parse<T: Css>(text: &str) -> Option<T> {
    let mut p = Parser::new(text);
    let v = T::parse(&mut p)?;
    p.done(v)
}

fn easing_of(vm: &mut Vm, text: &str) -> JsResult<Easing> {
    match parse(text) {
        Some(e) => Ok(e),
        None => vm.type_error(format!("'{text}' is not a valid value for easing")),
    }
}

/// The names and values of an object that are properties of CSS.
fn declarations(vm: &mut Vm, o: Value) -> JsResult<Vec<(std::rc::Rc<str>, Value)>> {
    let Some(id) = o.as_object() else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for k in vm.own_keys(id)? {
        let Some(text) = super::key_text(vm, k) else { continue };
        if matches!(&text[..], "offset" | "easing" | "composite") {
            continue;
        }
        let name = match &text[..] {
            "cssOffset" => Some("offset".into()),
            t if t.starts_with("--") => Some(t.into()),
            _ => style::css_name(vm, k),
        };
        if let Some(name) = name {
            out.push((name, vm.get(o, k)?));
        }
    }
    Ok(out)
}

fn read_frames(vm: &mut Vm, v: Value) -> JsResult<Vec<(f32, Easing, Block)>> {
    if !v.is_object() {
        return Ok(Vec::new());
    }
    let base = page(vm).base.clone();
    let join = |url: &str| crate::page::join(&base, url);
    let mut out: Vec<(Option<f64>, Easing, Block)> = Vec::new();
    let iterator = vm.get(v, PropKey::from(tb_js::names::sym::ITERATOR))?;
    if !iterator.is_nullish() {
        for f in vm.iterate_to_vec(v)? {
            let offset = option(vm, f, "offset")?;
            let offset = if offset.is_nullish() { None } else { Some(vm.to_num(offset)?) };
            let easing = match text_option(vm, f, "easing")? {
                Some(t) => easing_of(vm, &t)?,
                None => Easing::Linear,
            };
            let mut block = Block::default();
            for (name, v) in declarations(vm, f)? {
                let text = vm.to_text(v)?;
                block.set_text(&name, &text, false, &join);
            }
            out.push((offset, easing, block));
        }
    } else {
        // Lists of values for each property.
        let list = |vm: &mut Vm, v: Value| {
            if v.is_object() { vm.iterate_to_vec(v) } else { Ok(vec![v]) }
        };
        let mut sorted: Vec<(f64, Block)> = Vec::new();
        for (name, v) in declarations(vm, v)? {
            let all = list(vm, v)?;
            let last = all.len().max(2) as f64 - 1.0;
            let only = all.len() == 1;
            for (i, v) in all.into_iter().enumerate() {
                let text = vm.to_text(v)?;
                let at = if only { 1.0 } else { i as f64 / last };
                let k = sorted.partition_point(|s| s.0 < at);
                if sorted.get(k).is_none_or(|s| s.0 != at) {
                    sorted.insert(k, (at, Block::default()));
                }
                sorted[k].1.set_text(&name, &text, false, &join);
            }
        }
        let easings = option(vm, v, "easing")?;
        let easings = if easings.is_undefined() { Vec::new() } else { list(vm, easings)? };
        let offsets = option(vm, v, "offset")?;
        let offsets = if offsets.is_undefined() { Vec::new() } else { list(vm, offsets)? };
        for (i, (at, block)) in sorted.into_iter().enumerate() {
            let easing = match easings.get(i % easings.len().max(1)) {
                Some(v) => {
                    let text = vm.to_text(*v)?;
                    easing_of(vm, &text)?
                }
                None => Easing::Linear,
            };
            let offset = match offsets.get(i) {
                Some(v) if !v.is_nullish() => vm.to_num(*v)?,
                _ => at,
            };
            out.push((Some(offset), easing, block));
        }
    }
    // Those without a place are spread evenly between the others.
    let n = out.len();
    if n > 0 {
        out[n - 1].0.get_or_insert(1.0);
        if n > 1 {
            out[0].0.get_or_insert(0.0);
        }
    }
    let mut i = 0;
    while i < n {
        if out[i].0.is_none() {
            let to = (i..n).find(|k| out[*k].0.is_some()).unwrap_or(n - 1);
            let (a, b) = (out[i - 1].0.unwrap_or(0.0), out[to].0.unwrap_or(1.0));
            let steps = (to - i + 1) as f64;
            for k in i..to {
                out[k].0 = Some(a + (b - a) * (k - i + 1) as f64 / steps);
            }
            i = to;
        }
        i += 1;
    }
    let mut last = 0.0;
    for f in &out {
        let at = f.0.unwrap_or(0.0);
        if !(last..=1.0).contains(&at) {
            return vm.type_error("Offsets must be null or in the range [0,1] and in increasing order.");
        }
        last = at;
    }
    Ok(out.into_iter().map(|(o, e, b)| (o.unwrap_or(0.0) as f32, e, b)).collect())
}

/// Changes a timing by the options of a script.
fn read_timing(vm: &mut Vm, options: Value, t: &mut Timing) -> JsResult<()> {
    if options.is_undefined() {
        return Ok(());
    }
    if !options.is_object() {
        t.duration = vm.to_num(options)? / 1000.0;
        return Ok(());
    }
    let mut num = |name: &str, old: f64, k: f64| -> JsResult<f64> {
        let v = option(vm, options, name)?;
        if v.is_undefined() || v.is_string() { Ok(old) } else { Ok(vm.to_num(v)? / k) }
    };
    t.duration = num("duration", t.duration, 1000.0)?;
    t.delay = num("delay", t.delay, 1000.0)?;
    t.end_delay = num("endDelay", t.end_delay, 1000.0)?;
    t.iterations = num("iterations", t.iterations, 1.0)?;
    t.iteration_start = num("iterationStart", t.iteration_start, 1.0)?;
    if t.duration < 0.0 || t.duration.is_nan() || t.iterations < 0.0 || t.iterations.is_nan() {
        return vm.type_error("duration and iterations must be non-negative numbers or auto.");
    }
    if let Some(d) = text_option(vm, options, "direction")? {
        match parse(&d) {
            Some(d) => t.direction = d,
            None => {
                return vm.type_error(format!(
                    "The provided value '{d}' is not a valid enum value of type PlaybackDirection."
                ));
            }
        }
    }
    if let Some(f) = text_option(vm, options, "fill")? {
        t.fill = if f == "auto" { FillMode::None } else { parse(&f).unwrap_or(t.fill) };
    }
    if let Some(e) = text_option(vm, options, "easing")? {
        t.easing = easing_of(vm, &e)?;
    }
    Ok(())
}

fn new_effect(vm: &mut Vm, target: Value, frames: Value, options: Value) -> JsResult<(Value, u32)> {
    let frames = read_frames(vm, frames)?;
    let mut timing = Timing::default();
    read_timing(vm, options, &mut timing)?;
    let pseudo = text_option(vm, options, "pseudoElement")?;
    let pseudo = pseudo.and_then(|t| PSEUDOS.iter().find(|p| p.0 == t).map(|p| p.1));
    let target = as_node(vm, target).map(|node| Target { node, pseudo });
    let proto = proto(vm, "KeyframeEffect");
    let v = new_thing(vm, proto, Effect { target, timing, frames, motion: None });
    Ok((v, super::thing_id(vm, v).unwrap_or(0)))
}

// ---- running --------------------------------------------------------------------------------------

/// Seconds of the page.
fn now(p: &Page) -> f64 {
    p.now / 1000.0
}

fn new_motion(vm: &mut Vm, interface: &str, effect: (Value, u32), source: Source, name: String) -> (Value, u32) {
    let slot = vm.protect(effect.0);
    let proto = proto(vm, interface);
    let motion =
        Motion { effect: effect.0, source, name, id: None, state: State::Idle, at: 0.0, rate: 1.0, finished: None };
    let v = new_thing(vm, proto, motion);
    let id = super::thing_id(vm, v).unwrap_or(0);
    if let Some(e) = page(vm).js.thing::<Effect>(effect.1) {
        e.motion = Some(id);
    }
    vm.unprotect(slot);
    (v, id)
}

/// What styles know of an animation.
fn running(p: &mut Page, id: u32) -> Option<(Target, &mut Animation)> {
    let id = p.js.thing::<Motion>(id)?.id?;
    p.styler.animations.find(id)
}

/// Hands an animation over to the styles at a certain time.
fn start(vm: &mut Vm, id: u32, at: f64) {
    let Some((effect, rate)) = page(vm).js.thing::<Motion>(id).map(|m| (m.effect, m.rate)) else { return };
    let Some(effect) = super::thing_id(vm, effect) else { return };
    let p = page(vm);
    p.update_styles();
    let Some(e) = p.js.thing::<Effect>(effect) else { return };
    let (target, timing, frames) = (e.target, e.timing.clone(), e.frames.clone());
    let end = timing.end();
    let is_done = if rate < 0.0 { at <= 0.0 } else { at >= end };
    let Some(target) = target.filter(|_| !is_done || timing.progress(end).is_some()) else {
        // Nothing would ever be seen of it.
        if let Some(m) = p.js.thing::<Motion>(id) {
            (m.state, m.at) = (State::Finished, at);
        }
        return finish(vm, id);
    };
    let env = PageEnv { fonts: &p.fonts, base: &p.base };
    let frames = p.styler.keyframes(&p.doc, &env, target, &frames);
    let now = p.now / 1000.0;
    let number = p.styler.animations.play(target, timing, &frames, now);
    if let Some(a) = p.styler.animations.get(target, number) {
        a.rate = rate;
        a.set_time(at, now);
    }
    p.styler.note_animation(&p.doc, target.node);
    p.js.motions.map.insert(number, id);
    if let Some(m) = p.js.thing::<Motion>(id) {
        (m.id, m.state) = (Some(number), State::Active);
    }
}

/// Takes an animation away from the styles without telling anybody.
fn stop(p: &mut Page, id: u32) {
    let Some(number) = p.js.thing::<Motion>(id).and_then(|m| m.id.take()) else { return };
    p.js.motions.map.remove(&number);
    let now = now(p);
    let before = p.styler.animations.events.len();
    if let Some(t) = p.styler.animations.cancel(number, now) {
        p.styler.animations.events.truncate(before);
        p.styler.note_animation(&p.doc, t.node);
    }
}

/// An animation has come to its end.
fn finish(vm: &mut Vm, id: u32) {
    let w = super::thing_wrapper(vm, id);
    let slot = vm.protect(w);
    let p = page(vm);
    let time = (p.now * 1000.0).floor() / 1000.0;
    if let Some(m) = p.js.thing::<Motion>(id) {
        let at = Value::num(m.at * 1000.0);
        if let Some(f) = m.finished.and_then(|f| f.as_object()) {
            vm.resolve_promise(f, w);
        }
        page(vm).js.motions.finished.push((id, at, Value::num(time)));
        let now = page(vm).time();
        page(vm).timers.post(now, What::Own(tell_finished));
    }
    vm.unprotect(slot);
}

/// The events for what has finished come after what waits for the promise.
fn tell_finished(vm: &mut Vm) {
    for (id, at, time) in std::mem::take(&mut page(vm).js.motions.finished) {
        let init = Init::new(&events::PLAYBACK, "finish").with("currentTime", at).with("timelineTime", time);
        events::fire(vm, Owner::Thing(id), init);
        super::checkpoint(vm);
    }
}

fn time_of(p: &mut Page, id: u32) -> Option<f64> {
    let now = now(p);
    if let Some((_, a)) = running(p, id) {
        let end = a.timing.end();
        let t = a.time(now);
        return Some(if a.paused.is_some() {
            t
        } else if a.rate < 0.0 {
            t.max(0.0)
        } else {
            t.min(end)
        });
    }
    p.js.thing::<Motion>(id).filter(|m| m.state != State::Idle).map(|m| m.at)
}

/// Sends the events of animations and transitions.
pub(crate) fn send_events(vm: &mut Vm) {
    let p = page(vm);
    if p.styler.animations.events.is_empty() {
        return;
    }
    for e in std::mem::take(&mut p.styler.animations.events) {
        let p = page(vm);
        let motion = p.js.motions.map.get(&e.id).copied();
        if let Some(id) = motion {
            let ended = matches!(e.kind, EventKind::Finish | EventKind::TransitionEnd | EventKind::AnimationEnd);
            let cancelled =
                matches!(e.kind, EventKind::Cancel | EventKind::TransitionCancel | EventKind::AnimationCancel);
            if ended || cancelled {
                let gone = p.styler.animations.find(e.id).is_none();
                if gone {
                    p.js.motions.map.remove(&e.id);
                }
                if let Some(m) = p.js.thing::<Motion>(id) {
                    if gone {
                        m.id = None;
                        m.state = if ended { State::Finished } else { State::Idle };
                    }
                    let end = p.js.thing::<Motion>(id).map(|m| (m.effect, m.rate));
                    if let Some((effect, rate)) = end
                        && let Some(e) = super::thing_id(vm, effect)
                    {
                        let end = page(vm).js.thing::<Effect>(e).map_or(0.0, |e| e.timing.end());
                        if let Some(m) = page(vm).js.thing::<Motion>(id) {
                            m.at = if rate < 0.0 { 0.0 } else { end };
                        }
                    }
                }
                if ended {
                    finish(vm, id)
                } else {
                    cancelled_by(vm, id)
                }
                super::checkpoint(vm);
            }
        }
        let (class, name, kind) = match e.kind {
            EventKind::TransitionRun => (&events::TRANSITION, "propertyName", "transitionrun"),
            EventKind::TransitionStart => (&events::TRANSITION, "propertyName", "transitionstart"),
            EventKind::TransitionEnd => (&events::TRANSITION, "propertyName", "transitionend"),
            EventKind::TransitionCancel => (&events::TRANSITION, "propertyName", "transitioncancel"),
            EventKind::AnimationStart => (&events::ANIMATION, "animationName", "animationstart"),
            EventKind::AnimationIteration => (&events::ANIMATION, "animationName", "animationiteration"),
            EventKind::AnimationEnd => (&events::ANIMATION, "animationName", "animationend"),
            EventKind::AnimationCancel => (&events::ANIMATION, "animationName", "animationcancel"),
            EventKind::Finish | EventKind::Cancel => continue,
        };
        let p = page(vm);
        if matches!(p.doc.node(e.target.node).data, tb_dom::Data::Free)
            || !events::is_heard(vm, Owner::Node(e.target.node), kind)
        {
            continue;
        }
        let what = vm.str(&e.name);
        let slot = vm.protect(what);
        let pseudo = name_value(vm, pseudo_name(e.target.pseudo));
        let init = Init::new(class, kind)
            .bubbling()
            .with(name, what)
            .with("elapsedTime", Value::num(e.elapsed))
            .with("pseudoElement", pseudo);
        events::fire(vm, Owner::Node(e.target.node), init);
        vm.unprotect(slot);
        super::checkpoint(vm);
    }
}

fn cancelled_by(vm: &mut Vm, id: u32) {
    let w = super::thing_wrapper(vm, id);
    let slot = vm.protect(w);
    let promise = page(vm).js.thing::<Motion>(id).and_then(|m| m.finished.take());
    if let Some(f) = promise.and_then(|f| f.as_object()) {
        vm.protect(Value::object(f));
        let e = dom_error(vm, "AbortError", "The user aborted a request.");
        vm.ignore_rejection(f);
        vm.reject_promise(f, e.0);
    }
    events::fire(vm, Owner::Thing(id), Init::new(&events::PLAYBACK, "cancel"));
    vm.unprotect(slot);
}

// ---- Animation --------------------------------------------------------------------------------------

fn this_motion(vm: &mut Vm, args: Args) -> JsResult<u32> {
    this_thing::<Motion>(vm, args)?;
    let this = args.this(vm);
    match super::thing_id(vm, this) {
        Some(id) => Ok(id),
        None => super::illegal(vm),
    }
}

/// Changes what is running and has it drawn anew.
fn change(vm: &mut Vm, id: u32, f: impl FnOnce(&mut Animation, f64)) -> bool {
    let p = page(vm);
    let now = now(p);
    let Some((target, a)) = running(p, id) else { return false };
    f(a, now);
    p.styler.note_animation(&p.doc, target.node);
    true
}

fn duration_of(vm: &mut Vm, id: u32) -> f64 {
    let Some(effect) = page(vm).js.thing::<Motion>(id).map(|m| m.effect) else { return 0.0 };
    super::as_thing::<Effect>(vm, effect).map_or(0.0, |e| e.timing.end())
}

fn play(vm: &mut Vm, id: u32) {
    renew_promise(vm, id);
    if change(vm, id, |a, now| {
        if a.paused.is_none() && a.is_finished(now) {
            a.pause(now);
        }
        a.resume(now);
    }) {
        return;
    }
    let end = duration_of(vm, id);
    let Some(m) = page(vm).js.thing::<Motion>(id) else { return };
    let fresh = if m.rate < 0.0 { end } else { 0.0 };
    let at = match m.state {
        State::Idle => fresh,
        _ if m.rate < 0.0 && m.at <= 0.0 || m.rate >= 0.0 && m.at >= end => fresh,
        _ => m.at,
    };
    start(vm, id, at);
}

/// An animation that has ended gets a new promise when it starts again.
fn renew_promise(vm: &mut Vm, id: u32) {
    let old = page(vm).js.thing::<Motion>(id).and_then(|m| m.finished);
    if let Some(f) = old
        && vm.promise_state(f).is_some_and(|s| s.0 != tb_js::vm::promise::PromiseState::Pending)
        && let Some(m) = page(vm).js.thing::<Motion>(id)
    {
        m.finished = None;
    }
}

fn pause(vm: &mut Vm, id: u32) {
    if change(vm, id, |a, now| a.pause(now)) {
        return;
    }
    let end = duration_of(vm, id);
    let Some(m) = page(vm).js.thing::<Motion>(id) else { return };
    let at = if m.state == State::Idle { if m.rate < 0.0 { end } else { 0.0 } } else { m.at };
    hold(vm, id, at);
}

/// Starts an animation that stands still.
fn hold(vm: &mut Vm, id: u32, at: f64) {
    let end = duration_of(vm, id);
    // At its end it would be taken for one that has finished.
    start(vm, id, if at >= end { 0.0 } else { at.max(0.0) });
    let done = change(vm, id, |a, now| {
        a.pause(now);
        a.set_time(at, now);
    });
    if !done && let Some(m) = page(vm).js.thing::<Motion>(id) {
        (m.state, m.at) = (State::Held, at);
    }
}

fn set_current_time(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let v = args.get(vm, 0);
    if v.is_nullish() {
        return Ok(Value::UNDEFINED);
    }
    let at = vm.to_num(v)? / 1000.0;
    if !change(vm, id, |a, now| a.set_time(at, now)) {
        let idle = page(vm).js.thing::<Motion>(id).is_some_and(|m| matches!(m.state, State::Idle | State::Held));
        if idle { hold(vm, id, at) } else { start(vm, id, at) }
    }
    Ok(Value::UNDEFINED)
}

fn set_rate(vm: &mut Vm, id: u32, rate: f64) {
    if let Some(m) = page(vm).js.thing::<Motion>(id) {
        m.rate = rate;
    }
    change(vm, id, |a, now| a.set_rate(rate, now));
}

fn play_state(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let p = page(vm);
    let now = now(p);
    let state = match running(p, id) {
        Some((_, a)) if a.paused.is_some() => "paused",
        Some((_, a)) if a.is_finished(now) => "finished",
        Some(_) => "running",
        None => match p.js.thing::<Motion>(id).map(|m| m.state) {
            Some(State::Finished) => "finished",
            Some(State::Held) => "paused",
            _ => "idle",
        },
    };
    Ok(name_value(vm, state))
}

fn finished(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let this = args.this(vm);
    if let Some(f) = this_thing::<Motion>(vm, args)?.finished {
        return Ok(f);
    }
    let f = vm.new_promise();
    this_thing::<Motion>(vm, args)?.finished = Some(Value::object(f));
    let p = page(vm);
    let now = now(p);
    let ended = running(p, id).map(|(_, a)| a.is_finished(now));
    let state = p.js.thing::<Motion>(id).map(|m| m.state);
    if ended.unwrap_or(state == Some(State::Finished)) {
        vm.resolve_promise(f, this);
    }
    Ok(Value::object(f))
}

fn cancel(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let was_active = this_thing::<Motion>(vm, args)?.state != State::Idle;
    stop(page(vm), id);
    this_thing::<Motion>(vm, args)?.state = State::Idle;
    if was_active {
        cancelled_by(vm, id);
    }
    Ok(Value::UNDEFINED)
}

fn finish_now(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let end = duration_of(vm, id);
    if end.is_infinite() {
        return Err(dom_error(vm, "InvalidStateError", "Cannot finish Animation with an infinite target effect end."));
    }
    let done = change(vm, id, |a, now| {
        let at = if a.rate < 0.0 { 0.0 } else { end };
        a.paused = None;
        a.set_time(at, now);
    });
    if !done {
        let rate = this_thing::<Motion>(vm, args)?.rate;
        start(vm, id, if rate < 0.0 { 0.0 } else { end });
    }
    Ok(Value::UNDEFINED)
}

fn reverse(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let rate = -this_thing::<Motion>(vm, args)?.rate;
    let at = time_of(page(vm), id);
    set_rate(vm, id, rate);
    if let Some(at) = at {
        change(vm, id, |a, now| a.set_time(at, now));
    }
    play(vm, id);
    Ok(Value::UNDEFINED)
}

/// Writes what the animation has done to the element into its `style`.
fn commit_styles(vm: &mut Vm, args: Args) -> R {
    let id = this_motion(vm, args)?;
    let p = page(vm);
    p.update_layout();
    let Some((target, a)) = running(p, id) else { return Ok(Value::UNDEFINED) };
    let names = a.properties();
    let node = target.node;
    let Some(s) = p.styler.style(node).cloned() else { return Ok(Value::UNDEFINED) };
    let base = p.base.clone();
    let join = |url: &str| crate::page::join(&base, url);
    let mut block = style::inline(p, node).map(|b| (**b).clone()).unwrap_or_default();
    for n in names {
        let text = match Property::from_name(n) {
            Some((q, _)) => {
                let mut t = String::new();
                s.write(q, &mut t);
                t
            }
            None => match s.vars.get(tb_dom::Atom::new(n)) {
                Some(v) => v.to_string(),
                None => continue,
            },
        };
        block.set_text(n, &text, false, &join);
    }
    let text = p.styler.set_inline(node, block);
    p.doc.set_attribute(node, tb_dom::names::STYLE, text);
    Ok(Value::UNDEFINED)
}

fn animate(vm: &mut Vm, args: Args) -> R {
    let this = args.this(vm);
    super::this_node(vm, args)?;
    let (frames, options) = (args.get(vm, 0), args.get(vm, 1));
    let effect = new_effect(vm, this, frames, options)?;
    let name = text_option(vm, options, "id")?.unwrap_or_default();
    let (v, id) = new_motion(vm, "Animation", effect, Source::Script, name);
    let slot = vm.protect(v);
    play(vm, id);
    vm.unprotect(slot);
    Ok(v)
}

fn construct(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let effect = args.get(vm, 0);
    let effect = match super::thing_id(vm, effect).filter(|_| super::as_thing::<Effect>(vm, effect).is_some()) {
        Some(id) => (effect, id),
        None => new_effect(vm, Value::NULL, Value::NULL, Value::UNDEFINED)?,
    };
    Ok(new_motion(vm, "Animation", effect, Source::Script, String::new()).0)
}

fn construct_effect(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let (target, frames, options) = (args.get(vm, 0), args.get(vm, 1), args.get(vm, 2));
    Ok(new_effect(vm, target, frames, options)?.0)
}

/// Objects for everything that is running on some elements.
fn list(vm: &mut Vm, fits: impl Fn(&Page, Target) -> bool) -> R {
    let p = page(vm);
    p.update_styles();
    let now = now(p);
    let mut targets: Vec<Target> = p.styler.animations.targets().into_iter().filter(|t| fits(p, *t)).collect();
    targets.sort_by(|a, b| p.doc.compare(a.node, b.node).then(a.pseudo.is_some().cmp(&b.pseudo.is_some())));
    let mut found = Vec::new();
    for t in targets {
        let relevant = p.styler.animations.of(t).iter().filter(|a| a.is_relevant(now));
        found.extend(relevant.map(|a| (t, a.id, a.source.clone(), a.timing.clone(), a.name(), a.rate)));
    }
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for (target, number, source, timing, name, rate) in found {
        let v = match page(vm).js.motions.map.get(&number).copied() {
            Some(id) => super::thing_wrapper(vm, id),
            None => {
                let effect_proto = proto(vm, "KeyframeEffect");
                let effect = Effect { target: Some(target), timing, frames: Vec::new(), motion: None };
                let e = new_thing(vm, effect_proto, effect);
                let e = (e, super::thing_id(vm, e).unwrap_or(0));
                let class = if matches!(source, Source::Css(_)) { "CSSAnimation" } else { "CSSTransition" };
                let (v, id) = new_motion(vm, class, e, source, name.to_string());
                if let Some(m) = page(vm).js.thing::<Motion>(id) {
                    (m.id, m.state, m.rate) = (Some(number), State::Active, rate);
                }
                page(vm).js.motions.map.insert(number, id);
                v
            }
        };
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    Ok(v)
}

// ---- KeyframeEffect -----------------------------------------------------------------------------------

fn timing_value(vm: &mut Vm, args: Args, computed: bool) -> R {
    let e = this_thing::<Effect>(vm, args)?;
    let (t, motion) = (e.timing.clone(), e.motion);
    let direction = text_of(&t.direction);
    let easing = text_of(&t.easing);
    let fill = if t.fill == FillMode::None && !computed { "auto".into() } else { text_of(&t.fill) };
    let easing = vm.str(&easing);
    let slot = vm.protect(easing);
    let (direction, fill) = (name_value(vm, &direction), name_value(vm, &fill));
    let mut all = vec![
        ("delay", Value::num(t.delay * 1000.0)),
        ("direction", direction),
        ("duration", Value::num(t.duration * 1000.0)),
        ("easing", easing),
        ("endDelay", Value::num(t.end_delay * 1000.0)),
        ("fill", fill),
        ("iterationStart", Value::num(t.iteration_start)),
        ("iterations", Value::num(t.iterations)),
    ];
    if computed {
        let time = motion.and_then(|m| time_of(page(vm), m));
        let progress = time.and_then(|at| t.progress(at));
        let or_null = |v: Option<f64>| v.map_or(Value::NULL, Value::num);
        let active = if t.duration == 0.0 || t.iterations == 0.0 { 0.0 } else { t.duration * t.iterations };
        all.extend([
            ("activeDuration", Value::num(active * 1000.0)),
            ("currentIteration", or_null(progress.map(|p| p.0))),
            ("endTime", Value::num(t.end() * 1000.0)),
            ("localTime", or_null(time.map(|t| t * 1000.0))),
            ("progress", or_null(progress.map(|p| p.1 as f64))),
        ]);
    }
    let v = plain_object(vm, &all);
    vm.unprotect(slot);
    Ok(v)
}

fn text_of(v: &impl Css) -> String {
    let mut s = String::new();
    v.write(&mut s);
    s
}

fn get_keyframes(vm: &mut Vm, args: Args) -> R {
    let frames = this_thing::<Effect>(vm, args)?.frames.clone();
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for (offset, easing, block) in frames {
        let easing = vm.str(&text_of(&easing));
        vm.protect(easing);
        let composite = name_value(vm, "auto");
        let at = Value::num(offset as f64);
        let list = [("offset", at), ("easing", easing), ("composite", composite), ("computedOffset", at)];
        let o = plain_object(vm, &list);
        vm.protect(o);
        for name in block.names() {
            let text = block.get(name).map_or(String::new(), |t| t.0);
            let text = vm.str(&text);
            let key = if name.starts_with("--") { name.to_string() } else { style::script_name(name) };
            let key: PropKey = vm.heap.key(&key);
            vm.set(o, key, text)?;
        }
        out.push(o);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    Ok(v)
}

/// Gives what is running the timing or the frames of its effect again.
fn renew(vm: &mut Vm, args: Args) -> JsResult<()> {
    let e = this_thing::<Effect>(vm, args)?;
    let (Some(id), timing) = (e.motion, e.timing.clone()) else { return Ok(()) };
    change(vm, id, |a, _| a.timing = timing);
    Ok(())
}

fn update_timing(vm: &mut Vm, args: Args) -> R {
    let options = args.get(vm, 0);
    let mut t = this_thing::<Effect>(vm, args)?.timing.clone();
    read_timing(vm, options, &mut t)?;
    this_thing::<Effect>(vm, args)?.timing = t;
    renew(vm, args)?;
    Ok(Value::UNDEFINED)
}

fn set_keyframes(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let frames = read_frames(vm, v)?;
    let e = this_thing::<Effect>(vm, args)?;
    e.frames = frames;
    let Some(id) = e.motion else { return Ok(Value::UNDEFINED) };
    // It starts anew at the same time.
    let p = page(vm);
    let paused = running(p, id).map(|(_, a)| a.paused.is_some());
    let at = time_of(p, id);
    if let (Some(paused), Some(at)) = (paused, at) {
        stop(p, id);
        if paused { hold(vm, id, at) } else { start(vm, id, at) }
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "Animation", Some("EventTarget"), Some((0, construct)));
    events::handlers(vm, p, "finish cancel remove");
    let start_time: NativeFn = |vm, args| {
        let id = this_motion(vm, args)?;
        let p = page(vm);
        let now = now(p);
        Ok(match running(p, id) {
            Some((_, a)) if a.paused.is_none() && a.rate != 0.0 => Value::num((now - a.time(now) / a.rate) * 1000.0),
            _ => Value::NULL,
        })
    };
    let set_start_time: NativeFn = |vm, args| {
        let id = this_motion(vm, args)?;
        let v = args.get(vm, 0);
        if !v.is_nullish() {
            let at = vm.to_num(v)? / 1000.0;
            let now = now(page(vm));
            let rate = this_thing::<Motion>(vm, args)?.rate;
            if !change(vm, id, |a, now| a.set_time((now - at) * a.rate, now)) {
                start(vm, id, (now - at) * rate);
            }
        }
        Ok(Value::UNDEFINED)
    };
    let set_effect: NativeFn = |vm, args| {
        let v = args.get(vm, 0);
        if super::as_thing::<Effect>(vm, v).is_some() {
            let id = this_motion(vm, args)?;
            stop(page(vm), id);
            this_thing::<Motion>(vm, args)?.effect = v;
            if let Some(e) = super::as_thing::<Effect>(vm, v) {
                e.motion = Some(id);
            }
        }
        Ok(Value::UNDEFINED)
    };
    properties(
        vm,
        p,
        &[
            ("effect", |vm, args| Ok(this_thing::<Motion>(vm, args)?.effect), Some(set_effect)),
            (
                "id",
                |vm, args| {
                    let m = this_thing::<Motion>(vm, args)?;
                    let name = if m.source == Source::Script { m.name.clone() } else { String::new() };
                    Ok(vm.str(&name))
                },
                Some(|vm, args| {
                    let text = super::text_arg(vm, args, 0)?;
                    this_thing::<Motion>(vm, args)?.name = text;
                    Ok(Value::UNDEFINED)
                }),
            ),
            (
                "currentTime",
                |vm, args| {
                    let id = this_motion(vm, args)?;
                    Ok(time_of(page(vm), id).map_or(Value::NULL, |t| Value::num((t * 1e6).round() / 1000.0)))
                },
                Some(set_current_time),
            ),
            ("startTime", start_time, Some(set_start_time)),
            (
                "playbackRate",
                |vm, args| Ok(Value::num(this_thing::<Motion>(vm, args)?.rate)),
                Some(|vm, args| {
                    let id = this_motion(vm, args)?;
                    let rate = super::num_arg(vm, args, 0)?;
                    set_rate(vm, id, rate);
                    Ok(Value::UNDEFINED)
                }),
            ),
            ("playState", play_state, None),
            ("replaceState", |vm, _| Ok(name_value(vm, "active")), None),
            ("pending", |_, _| Ok(Value::FALSE), None),
            ("finished", finished, None),
            (
                "ready",
                |vm, args| {
                    let this = args.this(vm);
                    Ok(Value::object(vm.promise_resolve(this)?))
                },
                None,
            ),
            (
                "timeline",
                |vm, _| {
                    let d = wrap(vm, Document::ROOT);
                    vm.get_str(d, "timeline")
                },
                None,
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("play", 0, |vm, args| {
                let id = this_motion(vm, args)?;
                play(vm, id);
                Ok(Value::UNDEFINED)
            }),
            ("pause", 0, |vm, args| {
                let id = this_motion(vm, args)?;
                pause(vm, id);
                Ok(Value::UNDEFINED)
            }),
            ("cancel", 0, cancel),
            ("finish", 0, finish_now),
            ("reverse", 0, reverse),
            ("persist", 0, |_, _| Ok(Value::UNDEFINED)),
            ("commitStyles", 0, commit_styles),
            ("updatePlaybackRate", 1, |vm, args| {
                let id = this_motion(vm, args)?;
                let rate = super::num_arg(vm, args, 0)?;
                set_rate(vm, id, rate);
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    let named: NativeFn = |vm, args| {
        let name = this_thing::<Motion>(vm, args)?.name.clone();
        Ok(vm.str(&name))
    };
    let p = interface(vm, "CSSAnimation", Some("Animation"), None);
    properties(vm, p, &[("animationName", named, None)]);
    let p = interface(vm, "CSSTransition", Some("Animation"), None);
    properties(vm, p, &[("transitionProperty", named, None)]);

    interface(vm, "AnimationEffect", None, None);
    let p = interface(vm, "KeyframeEffect", Some("AnimationEffect"), Some((1, construct_effect)));
    properties(
        vm,
        p,
        &[
            (
                "target",
                |vm, args| {
                    let t = this_thing::<Effect>(vm, args)?.target;
                    Ok(t.map_or(Value::NULL, |t| wrap(vm, t.node)))
                },
                None,
            ),
            (
                "pseudoElement",
                |vm, args| {
                    let t = this_thing::<Effect>(vm, args)?.target.and_then(|t| t.pseudo);
                    Ok(if t.is_some() { name_value(vm, pseudo_name(t)) } else { Value::NULL })
                },
                None,
            ),
            ("composite", |vm, _| Ok(name_value(vm, "replace")), None),
        ],
    );
    vm.methods(
        p,
        &[
            ("getTiming", 0, |vm, args| timing_value(vm, args, false)),
            ("getComputedTiming", 0, |vm, args| timing_value(vm, args, true)),
            ("getKeyframes", 0, get_keyframes),
            ("setKeyframes", 1, set_keyframes),
            ("updateTiming", 0, update_timing),
        ],
    );

    let p = proto(vm, "Element");
    vm.methods(
        p,
        &[
            ("animate", 1, animate),
            ("getAnimations", 0, |vm, args| {
                let n = super::this_node(vm, args)?;
                let options = args.get(vm, 0);
                let deep = option(vm, options, "subtree")?;
                let deep = vm.truthy(deep);
                list(vm, |p, t| if deep { p.doc.contains(n, t.node) } else { t.node == n && t.pseudo.is_none() })
            }),
        ],
    );
    let p = proto(vm, "Document");
    vm.methods(p, &[("getAnimations", 0, |vm, _| list(vm, |_, _| true))]);
    let t = interface(vm, "DocumentTimeline", None, None);
    properties(vm, t, &[("currentTime", |vm, _| Ok(Value::num(page(vm).now)), None)]);
    let timeline = Value::object(vm.heap.new_object(Some(t), tb_js::Kind::Ordinary));
    page(vm).js.own.insert("timeline", timeline);
    let get: NativeFn = |vm, _| Ok(page(vm).js.own.get("timeline").copied().unwrap_or(Value::NULL));
    properties(vm, p, &[("timeline", get, None)]);
}
