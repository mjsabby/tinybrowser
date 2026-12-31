//! The object `host` with the functions of the application.

use super::{R, events, interface, new_thing, page, proto, put};
use crate::value::Value as Data;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use tb_js::{Args, Root, Value, Vm};

type Sync = Rc<dyn Fn(&[Data]) -> Result<Data, String>>;
type Async = Rc<dyn Fn(Vec<Data>, Answer)>;

#[derive(Clone)]
pub(crate) enum Function {
    Now(Sync),
    Later(Async),
}

/// The functions that an application has given to its pages.
#[derive(Default)]
pub(crate) struct Bound(Vec<(String, Function)>);

impl Bound {
    pub fn add(&mut self, name: &str, f: Function) {
        self.0.retain(|b| b.0 != name);
        self.0.push((name.to_string(), f));
    }
}

/// The way to answer a call that takes a while. Can be sent to another thread.
pub struct Answer {
    id: u64,
    to: Sender<(u64, Result<Data, String>)>,
    wake: Arc<dyn Fn() + Send + std::marker::Sync>,
    is_given: bool,
}

impl Answer {
    pub fn give(mut self, result: Result<Data, String>) {
        self.send(result);
    }
    fn send(&mut self, result: Result<Data, String>) {
        if !std::mem::replace(&mut self.is_given, true) && self.to.send((self.id, result)).is_ok() {
            (self.wake)();
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.send(Err("The application has not answered".into()));
    }
}

/// Calls that have not been answered.
pub(crate) struct Calls {
    next: u64,
    open: Vec<(u64, Root)>,
    to: Sender<(u64, Result<Data, String>)>,
    from: Receiver<(u64, Result<Data, String>)>,
}

impl Default for Calls {
    fn default() -> Calls {
        let (to, from) = channel();
        Calls { next: 0, open: Vec::new(), to, from }
    }
}

fn arguments(vm: &mut Vm, args: Args) -> tb_js::JsResult<Vec<Data>> {
    (0..args.len()).map(|i| args.get(vm, i)).collect::<Vec<_>>().into_iter().map(|v| Data::from_js(vm, v)).collect()
}

/// Puts the functions into the object.
pub(crate) fn define(vm: &mut Vm, bound: &Bound) {
    let Some(host) = page(vm).js.own.get("host").copied().and_then(|h| h.as_object()) else { return };
    for (name, f) in &bound.0 {
        let f = match f.clone() {
            Function::Now(f) => vm.host_fn(name, move |vm, args| {
                let list = arguments(vm, args)?;
                match f(&list) {
                    Ok(v) => Ok(v.to_js(vm)),
                    Err(e) => Err(vm.throw(tb_js::ErrorType::Error, &e)),
                }
            }),
            Function::Later(f) => vm.host_fn(name, move |vm, args| {
                let list = arguments(vm, args)?;
                let promise = Value::object(vm.new_promise());
                let root = vm.root(promise);
                let p = page(vm);
                let calls = &mut p.js.calls;
                calls.next += 1;
                calls.open.push((calls.next, root));
                let answer =
                    Answer { id: calls.next, to: calls.to.clone(), wake: p.shared.wake.clone(), is_given: false };
                f(list, answer);
                Ok(promise)
            }),
        };
        put(vm, host, name, f);
    }
}

impl Calls {
    /// Whether the application still owes answers.
    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }
}

/// Settles the promises for calls that have been answered.
pub(crate) fn take_answers(vm: &mut Vm) {
    while let Ok((id, result)) = page(vm).js.calls.from.try_recv() {
        let open = &mut page(vm).js.calls.open;
        let Some(i) = open.iter().position(|c| c.0 == id) else { continue };
        let root = open.swap_remove(i).1;
        let Some(promise) = root.get().as_object() else { continue };
        match result {
            Ok(v) => {
                let v = v.to_js(vm);
                vm.resolve_promise(promise, v);
            }
            Err(e) => {
                let t = vm.throw(tb_js::ErrorType::Error, &e);
                vm.reject_promise(promise, t.0);
            }
        }
        super::checkpoint(vm);
    }
}

/// Sends a message from the application to the page.
pub(crate) fn message(vm: &mut Vm, data: &Data) {
    let Some(host) = page(vm).js.own.get("host").copied() else { return };
    let v = data.to_js(vm);
    if let Some(owner) = events::owner_of(vm, host) {
        events::fire(vm, owner, events::Init::new(&events::MESSAGE, "message").with("data", v));
    }
}

fn post_message(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let data = Data::from_js(vm, v)?;
    page(vm).out.push_back(crate::Event::Message(data));
    Ok(Value::UNDEFINED)
}

pub(crate) fn install(vm: &mut Vm) {
    let p = interface(vm, "Host", Some("EventTarget"), None);
    vm.methods(p, &[("postMessage", 1, post_message)]);
    events::handlers(vm, p, "message");
    let p = proto(vm, "Host");
    let host = new_thing(vm, p, events::Target);
    page(vm).js.own.insert("host", host);
    vm.set_global("host", host);
}
