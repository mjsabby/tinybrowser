//! Functions that are to be called later.

use crate::js::{self, call_reporting};
use crate::page::page;
use std::collections::BTreeMap;
use tb_js::{Marker, Value, Vm};

pub(crate) enum What {
    Script {
        func: Value,
        args: Vec<Value>,
    },
    /// Something that the engine does itself.
    Own(fn(&mut Vm)),
}

pub(crate) struct Timer {
    pub id: u32,
    pub what: What,
    /// The interval if it is to be repeated.
    pub every: Option<f64>,
    /// How many timers have started each other, one after the other.
    level: u32,
}

/// Ordered by time and then by when they were set.
type Key = (u64, u64);

#[derive(Default)]
pub(crate) struct Timers {
    queue: BTreeMap<Key, Timer>,
    next: u32,
    order: u64,
    /// That of the timer whose function is running.
    level: u32,
    /// An interval that is running; it goes on unless it is stopped.
    running: Option<u32>,
    stopped: bool,
}

/// Timers wait at least this long when they start each other over and over.
const MIN_WAIT: f64 = 4.0;
/// After so much time others get their turn.
const SLICE: f64 = 12.0;

impl Timers {
    fn insert(&mut self, at: f64, t: Timer) {
        self.order += 1;
        self.queue.insert(((at.max(0.0) * 1000.0) as u64, self.order), t);
    }

    pub fn set(&mut self, now: f64, delay: f64, repeat: bool, what: What) -> u32 {
        self.next += 1;
        let id = self.next;
        let level = self.level + 1;
        let delay = delay.clamp(0.0, 2_147_483_647.0);
        let delay = if delay.is_nan() { 0.0 } else { delay };
        let delay = if level > 5 { delay.max(MIN_WAIT) } else { delay };
        let every = repeat.then_some(delay.max(1.0));
        self.insert(now + delay, Timer { id, what, every, level });
        id
    }

    /// Calls something as soon as nothing else is running.
    pub fn post(&mut self, now: f64, what: What) {
        self.next += 1;
        let id = self.next;
        self.insert(now, Timer { id, what, every: None, level: 0 });
    }

    pub fn clear(&mut self, id: u32) {
        self.queue.retain(|_, t| t.id != id);
        if self.running == Some(id) {
            self.stopped = true;
        }
    }

    /// When the next one is due.
    pub fn next(&self) -> Option<f64> {
        self.queue.keys().next().map(|k| k.0 as f64 / 1000.0)
    }

    pub fn trace(&self, m: &mut Marker) {
        for t in self.queue.values() {
            if let What::Script { func, args } = &t.what {
                m.mark(*func);
                m.mark_all(args);
            }
        }
    }
}

/// Calls all functions that are due.
pub(crate) fn run(vm: &mut Vm) {
    let start = page(vm).time();
    // Those that are added meanwhile have to wait for the next time.
    let limit = page(vm).timers.order;
    let mut count = 0;
    loop {
        let p = page(vm);
        let now = p.time();
        p.now = p.now.max(now);
        let due = p.timers.queue.iter().find(|(k, _)| k.1 <= limit).map(|(k, _)| *k);
        let Some(key) = due.filter(|k| k.0 as f64 / 1000.0 <= now) else { return };
        if now - start > SLICE && count > 0 {
            return;
        }
        count += 1;
        let Some(t) = p.timers.queue.remove(&key) else { return };
        p.timers.level = t.level;
        match &t.what {
            What::Own(f) => f(vm),
            What::Script { func, args } => {
                let (func, args) = (*func, args.clone());
                // Keeps the function alive while it is not in the queue.
                let slots = vm.protect(func);
                for a in &args {
                    vm.protect(*a);
                }
                page(vm).timers.running = Some(t.id);
                page(vm).timers.stopped = false;
                call_reporting(vm, func, Value::UNDEFINED, &args);
                let p = page(vm);
                p.timers.running = None;
                if let Some(every) = t.every.filter(|_| !p.timers.stopped) {
                    let next = (key.0 as f64 / 1000.0 + every).max(p.time());
                    let level = t.level + 1;
                    let next = if level > 5 { next.max(now + MIN_WAIT) } else { next };
                    p.timers.insert(next, Timer { level, ..t });
                }
                vm.unprotect(slots);
            }
        }
        page(vm).timers.level = 0;
        js::checkpoint(vm);
    }
}
