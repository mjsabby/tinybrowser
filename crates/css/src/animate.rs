//! Animations and transitions.

use crate::custom::Registration;
use crate::hash::Map;
use crate::properties::{Property, Style, Value};
use crate::rules::RuleSet;
use crate::selector::Pseudo;
use crate::shorthand::Shorthand;
use crate::types::{time::*, *};
use std::rc::Rc;
use tb_dom::{Atom, NodeId};

/// What is animated: an element or one of its pseudo-elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub node: NodeId,
    pub pseudo: Option<Pseudo>,
}

/// The time an animation takes, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    pub delay: f64,
    pub end_delay: f64,
    pub duration: f64,
    pub iterations: f64,
    pub iteration_start: f64,
    pub direction: AnimationDirection,
    pub fill: FillMode,
    /// Applies to a whole iteration. Keyframes have their own in addition.
    pub easing: Easing,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            delay: 0.0,
            end_delay: 0.0,
            duration: 0.0,
            iterations: 1.0,
            iteration_start: 0.0,
            direction: AnimationDirection::Normal,
            fill: FillMode::None,
            easing: Easing::Linear,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Before,
    Active,
    After,
}

impl Timing {
    fn active_duration(&self) -> f64 {
        if self.duration == 0.0 || self.iterations == 0.0 { 0.0 } else { self.duration * self.iterations }
    }
    pub fn end(&self) -> f64 {
        (self.delay + self.active_duration() + self.end_delay).max(0.0)
    }

    pub fn phase(&self, time: f64) -> Phase {
        let end = (self.delay + self.active_duration()).min(self.end().max(0.0)).max(0.0);
        if time < self.delay.clamp(0.0, end) {
            Phase::Before
        } else if time >= end {
            Phase::After
        } else {
            Phase::Active
        }
    }

    /// The number of the iteration and the progress in it, after its easing. `None` if the
    /// animation has no effect at this time.
    pub fn progress(&self, time: f64) -> Option<(f64, f32)> {
        let phase = self.phase(time);
        let backwards = matches!(self.fill, FillMode::Backwards | FillMode::Both);
        let forwards = matches!(self.fill, FillMode::Forwards | FillMode::Both);
        let active = match phase {
            Phase::Before if backwards => 0.0,
            Phase::Active => (time - self.delay).max(0.0),
            Phase::After if forwards => (time - self.delay).clamp(0.0, self.active_duration()),
            _ => return None,
        };
        let overall = self.iteration_start
            + if self.duration > 0.0 {
                active / self.duration
            } else if phase == Phase::Before {
                0.0
            } else {
                self.iterations
            };
        let at_end = phase == Phase::After && self.iterations != 0.0 && active == self.active_duration();
        let mut part = if overall.is_infinite() { self.iteration_start.fract() } else { overall.fract() };
        let mut iteration = overall.floor();
        if part == 0.0 && at_end && overall > 0.0 {
            part = 1.0;
            iteration -= 1.0;
        }
        let odd = iteration.rem_euclid(2.0) == 1.0;
        let backward = match self.direction {
            AnimationDirection::Normal => false,
            AnimationDirection::Reverse => true,
            AnimationDirection::Alternate => odd,
            AnimationDirection::AlternateReverse => !odd,
        };
        let part = if backward { 1.0 - part } else { part } as f32;
        let before = phase == Phase::Before && !backward || phase == Phase::After && backward;
        Some((iteration, self.easing.at(part, before)))
    }
}

/// The values of one property over time.
#[derive(Clone, Debug)]
struct Track {
    what: What,
    /// Offset, the easing up to the next one, and the value: `None` for that without the
    /// animation.
    keys: Vec<(f32, Easing, Option<Kept>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Property(Property),
    Custom(Atom),
}

#[derive(Clone, Debug, PartialEq)]
enum Kept {
    Value(Value),
    Text(Rc<str>),
}

/// The computed values of one keyframe.
pub struct Frame {
    pub offset: f32,
    pub easing: Easing,
    pub values: Vec<Value>,
    pub custom: Vec<(Atom, Rc<str>)>,
}

/// The values by property. `easing` is for the ends where they are not given.
fn tracks(frames: &[Frame], easing: &Easing) -> Vec<Track> {
    let mut out: Vec<Track> = Vec::new();
    for f in frames {
        let values = f.values.iter().map(|v| (What::Property(v.property()), Kept::Value(v.clone())));
        let custom = f.custom.iter().map(|c| (What::Custom(c.0), Kept::Text(c.1.clone())));
        for (what, value) in values.chain(custom) {
            let i = out.iter().position(|t| t.what == what).unwrap_or_else(|| {
                out.push(Track { what, keys: Vec::new() });
                out.len() - 1
            });
            out[i].keys.push((f.offset, f.easing.clone(), Some(value)));
        }
    }
    let easing_at = |o: f32| frames.iter().find(|f| f.offset == o).map_or(easing.clone(), |f| f.easing.clone());
    for t in &mut out {
        if t.keys[0].0 > 0.0 {
            t.keys.insert(0, (0.0, easing_at(0.0), None));
        }
        if t.keys[t.keys.len() - 1].0 < 1.0 {
            t.keys.push((1.0, Easing::Linear, None));
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Transition(Property),
    CustomTransition(Atom),
    Css(Rc<str>),
    Script,
}

#[derive(Debug)]
pub struct Animation {
    pub id: u32,
    pub source: Source,
    pub timing: Timing,
    tracks: Vec<Track>,
    /// The time of the page at which it started, moved by the pauses.
    start: f64,
    /// Its own time while it is paused.
    pub paused: Option<f64>,
    pub rate: f64,
    /// The phase and iteration for which events were sent.
    seen: Option<(Phase, f64)>,
    /// The style for which the keyframes were computed.
    computed_for: Option<Rc<Style>>,
    /// For a transition: where it started, had it not been turned around, and which part
    /// of the way it goes.
    origin: Option<(Kept, f64)>,
}

impl Animation {
    pub fn time(&self, now: f64) -> f64 {
        self.paused.unwrap_or((now - self.start) * self.rate)
    }
    /// How far it is, unless it has no effect.
    fn progress(&self, now: f64) -> Option<(f64, f32)> {
        let (time, end) = (self.time(now), self.timing.end());
        // Backwards it starts with the end.
        let at_end = self.rate < 0.0 && time >= end && self.phase(now) == Phase::Active;
        self.timing.progress(if at_end { end - 1e-9 } else { time })
    }
    /// Its phase as it goes, which is the other way round for one that runs backwards.
    fn phase(&self, now: f64) -> Phase {
        let time = self.time(now);
        let phase = self.timing.phase(time);
        if self.rate >= 0.0 {
            return phase;
        }
        match phase {
            _ if time <= 0.0 => Phase::After,
            Phase::Before => Phase::Active,
            _ if time <= self.timing.end() => Phase::Active,
            _ => Phase::Before,
        }
    }
    pub fn is_running(&self, now: f64) -> bool {
        self.paused.is_none() && self.phase(now) != Phase::After
    }
    pub fn is_finished(&self, now: f64) -> bool {
        self.paused.is_none() && self.phase(now) == Phase::After
    }
    /// Whether it has an effect or will have one.
    pub fn is_relevant(&self, now: f64) -> bool {
        !self.is_finished(now) || self.progress(now).is_some()
    }
    /// Custom properties and others that it changes.
    pub fn properties(&self) -> Vec<&'static str> {
        self.tracks.iter().map(|t| t.what.name()).collect()
    }
    pub fn set_time(&mut self, time: f64, now: f64) {
        if self.paused.is_some() {
            self.paused = Some(time);
        } else {
            self.start = if self.rate == 0.0 { now } else { now - time / self.rate };
        }
    }
    pub fn pause(&mut self, now: f64) {
        self.paused.get_or_insert(self.time(now));
    }
    pub fn resume(&mut self, now: f64) {
        if let Some(t) = self.paused.take() {
            let end = self.timing.end();
            let t = match self.rate < 0.0 {
                true if t <= 0.0 => end,
                false if t >= end => 0.0,
                _ => t,
            };
            self.start = now - t / self.rate;
        }
    }
    pub fn set_rate(&mut self, rate: f64, now: f64) {
        let t = self.time(now);
        self.rate = rate;
        if self.paused.is_none() {
            self.start = now - t / rate;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    TransitionRun,
    TransitionStart,
    TransitionEnd,
    TransitionCancel,
    AnimationStart,
    AnimationIteration,
    AnimationEnd,
    AnimationCancel,
    /// Of an animation started by a script.
    Finish,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub target: Target,
    pub kind: EventKind,
    /// Of the property or the keyframes.
    pub name: Rc<str>,
    /// Seconds since the start, without the delay.
    pub elapsed: f64,
    pub id: u32,
}

#[derive(Debug, Default)]
pub struct Animations {
    running: Map<Target, Vec<Animation>>,
    pub events: Vec<Event>,
    next: u32,
    /// The time of the last look at all of them, and which ones have been changed since.
    ticked: Option<f64>,
    touched: Vec<Target>,
}

/// Computes the values of keyframes for an element.
pub type Resolve<'a> = &'a dyn Fn(&crate::declaration::Block) -> (Vec<Value>, Vec<(Atom, Rc<str>)>);

/// Collects the events of the animations of an element and removes those that are over. Returns
/// whether the element looks different now.
fn tick_all(target: Target, l: &mut Vec<Animation>, now: f64, events: &mut Vec<Event>) -> bool {
    let mut changes = false;
    l.retain_mut(|a| {
        let time = a.time(now);
        let phase = a.phase(now);
        let iteration = a.progress(now).map_or(0.0, |p| p.0);
        let before = a.seen.replace((phase, iteration));
        let old = before.map_or(Phase::Before, |b| b.0);
        changes |= phase == Phase::Active && a.paused.is_none() || before.is_none() || old != phase;
        let (start, end, step) = match a.source {
            Source::Transition(_) | Source::CustomTransition(_) => {
                (Some(EventKind::TransitionStart), EventKind::TransitionEnd, None)
            }
            Source::Css(_) => {
                (Some(EventKind::AnimationStart), EventKind::AnimationEnd, Some(EventKind::AnimationIteration))
            }
            Source::Script => (None, EventKind::Finish, None),
        };
        let mut send = |kind, elapsed: f64| {
            events.push(Event { target, kind, name: a.name(), elapsed, id: a.id });
        };
        let skipped = (-a.timing.delay).max(0.0);
        if old == Phase::Before && phase != Phase::Before {
            start.into_iter().for_each(|k| send(k, skipped.min(a.timing.active_duration())));
        }
        if let Some(k) = step
            && old == Phase::Active
            && phase == Phase::Active
            && before.is_some_and(|b| b.1 != iteration)
        {
            send(k, iteration * a.timing.duration);
        }
        if phase == Phase::After && old != Phase::After {
            send(end, a.timing.active_duration());
        }
        // What stays as it is at the end can still be used; others cannot start again.
        let ends = !matches!(a.source, Source::Css(_)) && a.timing.progress(time).is_none();
        !(ends && phase == Phase::After)
    });
    changes
}

impl Animations {
    pub fn is_empty(&self) -> bool {
        self.running.is_empty()
    }
    pub fn of(&self, target: Target) -> &[Animation] {
        self.running.get(&target).map_or(&[], |l| l)
    }
    pub fn targets(&self) -> Vec<Target> {
        self.running.keys().copied().collect()
    }
    pub fn find(&mut self, id: u32) -> Option<(Target, &mut Animation)> {
        let (target, a) =
            self.running.iter_mut().find_map(|(t, l)| l.iter_mut().find(|a| a.id == id).map(|a| (*t, a)))?;
        self.touched.push(target);
        Some((target, a))
    }
    pub fn get(&mut self, target: Target, id: u32) -> Option<&mut Animation> {
        self.touched.push(target);
        self.running.get_mut(&target)?.iter_mut().find(|a| a.id == id)
    }

    fn add(&mut self, target: Target, source: Source, timing: Timing, tracks: Vec<Track>, now: f64) -> &mut Animation {
        self.next += 1;
        let new = Animation {
            id: self.next,
            source,
            timing,
            tracks,
            start: now,
            paused: None,
            rate: 1.0,
            seen: None,
            computed_for: None,
            origin: None,
        };
        self.touched.push(target);
        let l = self.running.entry(target).or_default();
        l.push(new);
        let i = l.len() - 1;
        &mut l[i]
    }

    /// Starts an animation of a script and returns its number.
    pub fn play(&mut self, target: Target, timing: Timing, frames: &[Frame], now: f64) -> u32 {
        self.add(target, Source::Script, timing, tracks(frames, &Easing::Linear), now).id
    }

    /// Ends all animations of an element that is gone.
    pub fn remove(&mut self, node: NodeId, now: f64) {
        if self.running.is_empty() {
            return;
        }
        let gone: Vec<Target> = self.running.keys().filter(|t| t.node == node).copied().collect();
        for t in gone {
            for a in self.running.remove(&t).unwrap_or_default() {
                self.cancelled(t, &a, now);
            }
        }
    }

    pub fn cancel(&mut self, id: u32, now: f64) -> Option<Target> {
        let target = self.find(id)?.0;
        let l = self.running.get_mut(&target)?;
        let a = l.remove(l.iter().position(|a| a.id == id)?);
        if l.is_empty() {
            self.running.remove(&target);
        }
        self.cancelled(target, &a, now);
        Some(target)
    }

    fn cancelled(&mut self, target: Target, a: &Animation, now: f64) {
        let kind = match a.source {
            Source::Transition(_) | Source::CustomTransition(_) => EventKind::TransitionCancel,
            Source::Css(_) => EventKind::AnimationCancel,
            Source::Script => EventKind::Cancel,
        };
        if a.seen.is_none_or(|s| s.0 != Phase::After) {
            let elapsed = (a.time(now) - a.timing.delay).max(0.0);
            self.events.push(Event { target, kind, name: a.name(), elapsed, id: a.id });
        }
    }

    /// Whether the element has custom properties that are animated, which others may use.
    pub fn custom(
        &self,
        target: Target,
        base: &Style,
        properties: &Map<Atom, Rc<Registration>>,
        now: f64,
    ) -> Vec<(Atom, Option<Rc<str>>)> {
        let mut out: Vec<(Atom, Option<Rc<str>>)> = Vec::new();
        for a in self.of(target) {
            let Some((_, t)) = a.progress(now) else { continue };
            for track in &a.tracks {
                let What::Custom(name) = track.what else { continue };
                let own = base.vars.get(name).cloned();
                let value = |k: &Option<Kept>| match k {
                    Some(Kept::Text(t)) => Some(t.clone()),
                    _ => own.clone(),
                };
                let (from, to, t) = track.at(t);
                let mixed = value(from).zip(value(to)).map(|(a, b)| {
                    let mixed = properties.get(&name).and_then(|r| r.syntax.mix(&a, &b, t));
                    mixed.map(Rc::from).unwrap_or(if t < 0.5 { a } else { b })
                });
                out.retain(|o| o.0 != name);
                out.push((name, mixed));
            }
        }
        out
    }

    /// The style with all animations applied to it. Those of properties for which `skip`
    /// holds have no effect, unless they are transitions.
    pub fn apply(&self, target: Target, base: &Rc<Style>, skip: &dyn Fn(Property) -> bool, now: f64) -> Rc<Style> {
        let mut style: Option<Style> = None;
        let running = self.of(target);
        // Transitions come last so that they win.
        let (first, last): (Vec<_>, Vec<_>) = running.iter().partition(|a| !matches!(a.source, Source::Transition(_)));
        for a in first.into_iter().chain(last) {
            let Some((_, t)) = a.progress(now) else { continue };
            let is_transition = matches!(a.source, Source::Transition(_));
            for track in &a.tracks {
                let What::Property(p) = track.what else { continue };
                if !is_transition && skip(p) {
                    continue;
                }
                let style = style.get_or_insert_with(|| (**base).clone());
                let value = |k: &Option<Kept>| match k {
                    Some(Kept::Value(v)) => v.clone(),
                    _ => base.get(p),
                };
                let (from, to, t) = track.at(t);
                style.set(mix(&value(from), &value(to), t, base));
            }
        }
        style.map_or_else(|| base.clone(), Rc::new)
    }

    /// Starts, changes and ends what follows from a new style of an element. `old` is the
    /// one before, if it had one.
    pub fn restyle(
        &mut self,
        target: Target,
        old: Option<&Rc<Style>>,
        new: &Rc<Style>,
        set: &RuleSet,
        resolve: Resolve,
        now: f64,
    ) {
        if let Some(old) = old
            && !Rc::ptr_eq(old, new)
            && old.boxes.display != Display::None
        {
            self.transitions(target, old, new, set, now);
        }
        let is_display = |a: &Animation| a.source == Source::Transition(Property::Display);
        if new.boxes.display == Display::None && !self.of(target).iter().any(is_display) {
            // Without a box nothing goes on except for what scripts have started.
            let l = self.running.remove(&target).unwrap_or_default();
            let (keep, gone): (Vec<_>, Vec<_>) = l.into_iter().partition(|a| a.source == Source::Script);
            for a in &gone {
                self.cancelled(target, a, now);
            }
            if !keep.is_empty() {
                self.running.insert(target, keep);
            }
            return;
        }
        self.css_animations(target, new, set, resolve, now);
        if self.running.get(&target).is_some_and(|l| l.is_empty()) {
            self.running.remove(&target);
        }
    }

    fn transitions(&mut self, target: Target, old: &Rc<Style>, new: &Rc<Style>, set: &RuleSet, now: f64) {
        let a = &new.animation;
        let active = a.transition_duration.iter().any(|d| d.0 > 0.0);
        if !active && !self.running.contains_key(&target) {
            return;
        }
        let at = |i: usize| {
            let duration = a.transition_duration[i % a.transition_duration.len()].0.max(0.0) as f64;
            let delay = a.transition_delay[i % a.transition_delay.len()].0 as f64;
            let easing = a.transition_easing[i % a.transition_easing.len()].clone();
            let discrete = a.transition_behavior[i % a.transition_behavior.len()] == TransitionBehavior::Discrete;
            (duration, delay, easing, discrete)
        };
        // The last entry that names a property counts.
        let find = |name: &str| {
            a.transition.iter().rposition(|t| match t {
                TransitionTarget::All => true,
                TransitionTarget::Name(n) => {
                    **n == *name
                        || Property::from_name(n).is_some_and(|p| p.0.name() == name)
                        || Shorthand::from_name(n).is_some_and(|s| s.longhands.iter().any(|l| l.name() == name))
                }
            })
        };
        // Ends those that are not wanted any more or lead elsewhere.
        let mut changed: Vec<(What, Kept, Kept)> = Vec::new();
        old.differences(new, |p| {
            changed.push((What::Property(p), Kept::Value(old.get(p)), Kept::Value(new.get(p))));
        });
        if !Rc::ptr_eq(&old.vars, &new.vars) {
            for (name, value) in new.vars.all() {
                if set.properties.contains_key(&name)
                    && let Some(before) = old.vars.get(name)
                    && *before != value
                {
                    changed.push((What::Custom(name), Kept::Text(before.clone()), Kept::Text(value)));
                }
            }
        }
        let mut running = self.running.remove(&target).unwrap_or_default();
        let mut cancelled = Vec::new();
        running.retain(|r| {
            let what = match r.source {
                Source::Transition(p) => What::Property(p),
                Source::CustomTransition(n) => What::Custom(n),
                _ => return true,
            };
            let keep = find(what.name()).is_some();
            if !keep {
                cancelled.push((r.id, r.name(), r.time(now) - r.timing.delay));
            }
            keep
        });
        for (id, name, elapsed) in cancelled {
            let kind = EventKind::TransitionCancel;
            self.events.push(Event { target, kind, name, elapsed: elapsed.max(0.0), id });
        }
        let mut started = Vec::new();
        for (what, mut from, to) in changed {
            if let What::Property(p) = what
                && matches!(p.name().split('-').next(), Some("transition" | "animation"))
            {
                continue;
            }
            let i = running.iter().position(|r| match (&r.source, what) {
                (Source::Transition(p), What::Property(q)) => *p == q,
                (Source::CustomTransition(n), What::Custom(m)) => *n == m,
                _ => false,
            });
            let previous = i.map(|i| running.remove(i));
            let mut origin = (from.clone(), 1.0);
            let Some(entry) = find(what.name()) else { continue };
            let (mut duration, mut delay, easing, discrete) = at(entry);
            if let Some(r) = &previous {
                let progress = r.progress(now).map_or(0.0, |p| p.1);
                let (a, b, t) = r.tracks[0].at(progress);
                if let (Some(a), Some(b)) = (a, b) {
                    from = mix_kept(a, b, t, old, set, what);
                }
                // On the way back it takes as long as it took to get here.
                if let Some((start, factor)) = &r.origin
                    && *start == to
                {
                    let part = (progress as f64 * factor + 1.0 - factor).abs().clamp(0.0, 1.0);
                    duration *= part;
                    if delay < 0.0 {
                        delay *= part;
                    }
                    let end = r.tracks[0].keys[r.tracks[0].keys.len() - 1].2.clone();
                    origin = (end.unwrap_or(to.clone()), part);
                }
            }
            let mixable = can_mix(&from, &to, new, set, what);
            if duration.max(0.0) + delay <= 0.0 || from == to || !(mixable || discrete) {
                if let Some(r) = previous {
                    let kind = EventKind::TransitionCancel;
                    let elapsed = (r.time(now) - r.timing.delay).max(0.0);
                    self.events.push(Event { target, kind, name: r.name(), elapsed, id: r.id });
                }
                continue;
            }
            started.push((what, from, to, duration, delay, easing, origin));
        }
        if !running.is_empty() {
            self.running.insert(target, running);
        }
        for (what, from, to, duration, delay, easing, origin) in started {
            let source = match what {
                What::Property(p) => Source::Transition(p),
                What::Custom(n) => Source::CustomTransition(n),
            };
            let timing = Timing { delay, duration, easing, fill: FillMode::Backwards, ..Timing::default() };
            let keys = vec![(0.0, Easing::Linear, Some(from)), (1.0, Easing::Linear, Some(to))];
            let a = self.add(target, source, timing, vec![Track { what, keys }], now);
            a.origin = Some(origin);
            let (id, name) = (a.id, a.name());
            self.events.push(Event { target, kind: EventKind::TransitionRun, name, elapsed: 0.0, id });
        }
    }

    fn css_animations(&mut self, target: Target, new: &Rc<Style>, set: &RuleSet, resolve: Resolve, now: f64) {
        let a = &new.animation;
        let none = a.name.iter().all(|n| n.0.is_empty());
        if none && !self.running.contains_key(&target) {
            return;
        }
        let mut l = self.running.remove(&target).unwrap_or_default();
        let mut before = Vec::new();
        let mut i = 0;
        while i < l.len() {
            if matches!(l[i].source, Source::Css(_)) { before.push(l.remove(i)) } else { i += 1 }
        }
        let mut wanted = Vec::new();
        for (i, name) in a.name.iter().enumerate().filter(|n| !n.1.0.is_empty()) {
            let Some(keyframes) = set.keyframes.get(&name.0) else { continue };
            let at = |n: usize| i % n;
            let timing = Timing {
                delay: a.delay[at(a.delay.len())].0 as f64,
                duration: a.duration[at(a.duration.len())].0.max(0.0) as f64,
                iterations: a.iterations[at(a.iterations.len())].0 as f64,
                direction: a.direction[at(a.direction.len())],
                fill: a.fill[at(a.fill.len())],
                ..Timing::default()
            };
            let easing = &a.easing[at(a.easing.len())];
            let paused = a.state[at(a.state.len())] == PlayState::Paused;
            let old = before.iter().position(|b| b.source == Source::Css(name.0.clone()));
            let mut animation = match old {
                Some(i) => before.remove(i),
                None => {
                    self.next += 1;
                    Animation {
                        id: self.next,
                        source: Source::Css(name.0.clone()),
                        timing: timing.clone(),
                        tracks: Vec::new(),
                        start: now,
                        paused: None,
                        rate: 1.0,
                        seen: None,
                        computed_for: None,
                        origin: None,
                    }
                }
            };
            animation.timing = timing;
            if paused != animation.paused.is_some() {
                if paused { animation.pause(now) } else { animation.resume(now) }
            }
            if animation.computed_for.as_ref().is_none_or(|s| !Rc::ptr_eq(s, new)) {
                let frames = keyframes.frames.iter().map(|(offset, block)| {
                    let (mut values, custom) = resolve(block);
                    let own = values.iter().position(|v| v.property() == Property::AnimationTimingFunction);
                    let easing = match own.map(|i| values.remove(i)) {
                        Some(Value::AnimationTimingFunction(l)) => l[0].clone(),
                        _ => easing.clone(),
                    };
                    Frame { offset: *offset, easing, values, custom }
                });
                animation.tracks = tracks(&frames.collect::<Vec<_>>(), easing);
                animation.computed_for = Some(new.clone());
            }
            wanted.push(animation);
        }
        for b in &before {
            self.cancelled(target, b, now);
        }
        l.extend(wanted);
        if !l.is_empty() {
            self.running.insert(target, l);
        }
    }

    /// Collects the events up to this time and removes transitions that have ended.
    /// Returns the elements whose animations change their look now.
    pub fn tick(&mut self, now: f64) -> Vec<NodeId> {
        let mut out = Vec::new();
        let touched = std::mem::take(&mut self.touched);
        if self.ticked.replace(now) != Some(now) {
            let events = &mut self.events;
            self.running.retain(|target, l| {
                if tick_all(*target, l, now, events) {
                    out.push(target.node);
                }
                !l.is_empty()
            });
            return out;
        }
        // At the same time only those that have been changed can look different.
        for target in touched {
            let Some(l) = self.running.get_mut(&target) else { continue };
            if tick_all(target, l, now, &mut self.events) {
                out.push(target.node);
            }
            if l.is_empty() {
                self.running.remove(&target);
            }
        }
        out
    }

    /// When something happens next: now if anything is moving, later if it waits.
    pub fn next_change(&self, now: f64) -> Option<f64> {
        let times = self.running.values().flatten().filter(|a| a.paused.is_none()).filter_map(|a| {
            match a.phase(now) {
                Phase::Active => Some(now),
                Phase::Before if a.rate < 0.0 => Some(now + (a.time(now) - a.timing.end()) / -a.rate),
                Phase::Before => Some(now + (a.timing.delay - a.time(now)) / a.rate.max(1e-9)),
                // Its end is still to be told.
                Phase::After => a.seen.is_none_or(|s| s.0 != Phase::After).then_some(now),
            }
        });
        times.min_by(f64::total_cmp)
    }
}

impl Animation {
    pub fn name(&self) -> Rc<str> {
        match &self.source {
            Source::Transition(p) => p.name().into(),
            Source::CustomTransition(n) => n.as_str().into(),
            Source::Css(n) => n.clone(),
            Source::Script => "".into(),
        }
    }
}

impl What {
    fn name(&self) -> &'static str {
        match self {
            What::Property(p) => p.name(),
            What::Custom(n) => n.as_str(),
        }
    }
}

impl Track {
    /// The values around a time and how far it is between them.
    fn at(&self, t: f32) -> (&Option<Kept>, &Option<Kept>, f32) {
        let k = &self.keys;
        let i = k.partition_point(|k| k.0 <= t).clamp(1, k.len() - 1);
        let (a, b) = (&k[i - 1], &k[i]);
        let part = if b.0 > a.0 { (t - a.0) / (b.0 - a.0) } else { 1.0 };
        (&a.2, &b.2, a.1.at(part, false))
    }
}

/// Between two values. Those that cannot be mixed change half way.
fn mix(a: &Value, b: &Value, t: f32, style: &Style) -> Value {
    if let Some(v) = a.mix(b, t, style.color()) {
        return v;
    }
    // What is visible stays so until the end.
    let (first, second) = match (a, b) {
        (Value::Display(x), Value::Display(y)) => (*x == Display::None, *y == Display::None),
        (Value::Visibility(x), Value::Visibility(y)) => (*x != Visibility::Visible, *y != Visibility::Visible),
        (Value::ContentVisibility(x), Value::ContentVisibility(y)) => {
            (*x == ContentVisibility::Hidden, *y == ContentVisibility::Hidden)
        }
        _ => (false, false),
    };
    let half = match (first, second) {
        (true, false) => f32::MIN_POSITIVE,
        (false, true) => 1.0,
        _ => 0.5,
    };
    if t < half { a.clone() } else { b.clone() }
}

fn mix_kept(a: &Kept, b: &Kept, t: f32, style: &Style, set: &RuleSet, what: What) -> Kept {
    match (a, b, what) {
        (Kept::Value(a), Kept::Value(b), _) => Kept::Value(mix(a, b, t, style)),
        (Kept::Text(x), Kept::Text(y), What::Custom(n)) => {
            let mixed = set.properties.get(&n).and_then(|r| r.syntax.mix(x, y, t));
            mixed.map_or_else(|| if t < 0.5 { a.clone() } else { b.clone() }, |s| Kept::Text(s.into()))
        }
        _ => b.clone(),
    }
}

fn can_mix(a: &Kept, b: &Kept, style: &Style, set: &RuleSet, what: What) -> bool {
    match (a, b, what) {
        (Kept::Value(Value::Visibility(_)), ..) => true,
        (Kept::Value(a), Kept::Value(b), _) => a.mix(b, 0.5, style.color()).is_some(),
        (Kept::Text(a), Kept::Text(b), What::Custom(n)) => {
            set.properties.get(&n).is_some_and(|r| r.syntax.mix(a, b, 0.5).is_some())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing() {
        let t = |s: Timing| move |at: f64| s.progress(at).map(|p| (p.0, (p.1 * 100.0).round() / 100.0));
        let one = t(Timing { duration: 2.0, delay: 1.0, ..Default::default() });
        assert_eq!((one(0.5), one(2.0), one(3.0)), (None, Some((0.0, 0.5)), None));
        let both = t(Timing { duration: 2.0, delay: 1.0, fill: FillMode::Both, ..Default::default() });
        assert_eq!((both(0.0), both(9.0)), (Some((0.0, 0.0)), Some((0.0, 1.0))));
        let turns = Timing {
            duration: 1.0,
            iterations: 3.0,
            direction: AnimationDirection::Alternate,
            fill: FillMode::Forwards,
            ..Default::default()
        };
        assert_eq!(turns.end(), 3.0);
        let turns = t(turns);
        assert_eq!((turns(0.25), turns(1.25), turns(5.0)), (Some((0.0, 0.25)), Some((1.0, 0.75)), Some((2.0, 1.0))));
        let endless = t(Timing { duration: 1.0, iterations: f64::INFINITY, ..Default::default() });
        assert_eq!(endless(1000.5), Some((1000.0, 0.5)));
        let skipped = Timing { duration: 1.0, delay: -0.5, ..Default::default() };
        assert_eq!(skipped.progress(0.0), Some((0.0, 0.5)));
        let empty = Timing { fill: FillMode::Both, ..Default::default() };
        assert_eq!((empty.phase(0.0), empty.progress(0.0)), (Phase::After, Some((0.0, 1.0))));
    }
}
