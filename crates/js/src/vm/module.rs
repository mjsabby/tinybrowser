//! Modules: linking, evaluation and dynamic import.
//!
//! The host loads source text; the engine keeps the module graph. Exported
//! variables live in boxes that importing modules share.

use super::promise::PromiseState;
use super::*;
use crate::compiler::ModuleInfo;
use crate::names;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ModuleId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Compiled,
    Linked,
    /// Evaluation has begun; `promise` tells how it went.
    Evaluated,
}

pub(crate) struct ModuleRecord {
    name: String,
    main: Rc<FuncProto>,
    info: Rc<ModuleInfo>,
    /// Absolute names of the requested modules.
    requests: Vec<String>,
    upvals: Vec<Value>,
    stage: Stage,
    promise: Option<ObjId>,
    namespace: Value,
}

impl ModuleRecord {
    pub(super) fn trace(&self, m: &mut Marker<'_>) {
        m.mark_func(&self.main);
        m.mark_all(&self.upvals);
        if let Some(p) = self.promise {
            m.mark(Value::object(p));
        }
        m.mark(self.namespace);
        let i = &self.info;
        let names = i.requests.iter().chain(i.locals.iter().map(|l| &l.0)).chain(i.indirect.iter().map(|l| &l.0));
        for n in names {
            m.mark_str(*n);
        }
        for n in i.imports.iter().filter_map(|x| x.1).chain(i.indirect.iter().filter_map(|x| x.2)) {
            m.mark_str(n);
        }
    }
}

/// An `import()` waiting for the host to provide a module.
pub struct ImportRequest {
    /// Absolute name of the wanted module.
    pub name: String,
    pub(crate) promise: ObjId,
    pub id: u32,
}

/// What an export name refers to.
#[derive(Clone, Copy, PartialEq)]
enum Resolution {
    Cell(Value),
    Namespace(ModuleId),
    Ambiguous,
}

impl Vm {
    /// Compiles a module and adds it to the graph under an absolute name.
    pub fn add_module(&mut self, name: &str, text: &str) -> JsResult<ModuleId> {
        if let Some(id) = self.find_module(name) {
            return Ok(id);
        }
        let src = Rc::new(Source::new(name, text));
        let m = match compiler::compile_module(src.clone(), &mut self.heap) {
            Ok(m) => m,
            Err(e) => return Err(self.syntax_error(e, &src)),
        };
        let mut requests = Vec::new();
        for r in &m.info.requests {
            let spec = self.heap.str_to_rust(*r);
            match self.host.resolve_module(&spec, name) {
                Ok(n) => requests.push(n),
                Err(e) => return self.type_error(e),
            }
        }
        self.modules.push(ModuleRecord {
            name: name.to_owned(),
            main: m.main,
            info: Rc::new(m.info),
            requests,
            upvals: Vec::new(),
            stage: Stage::Compiled,
            promise: None,
            namespace: Value::UNDEFINED,
        });
        Ok(ModuleId(self.modules.len() as u32 - 1))
    }

    pub fn find_module(&self, name: &str) -> Option<ModuleId> {
        self.modules.iter().position(|m| m.name == name).map(|i| ModuleId(i as u32))
    }

    /// Modules reachable from `id`, dependencies first. Names not loaded yet go
    /// to `missing`.
    fn walk(&self, id: ModuleId, seen: &mut Vec<ModuleId>, order: &mut Vec<ModuleId>, missing: &mut Vec<String>) {
        if seen.contains(&id) {
            return;
        }
        seen.push(id);
        for r in &self.modules[id.0 as usize].requests {
            match self.find_module(r) {
                Some(m) => self.walk(m, seen, order, missing),
                None if missing.contains(r) => {}
                None => missing.push(r.clone()),
            }
        }
        order.push(id);
    }

    /// Absolute names of modules that must be added before `id` can run.
    pub fn missing_modules(&self, id: ModuleId) -> Vec<String> {
        let mut missing = Vec::new();
        self.walk(id, &mut Vec::new(), &mut Vec::new(), &mut missing);
        missing
    }

    fn resolve_export(&mut self, id: ModuleId, name: StrId, seen: &mut Vec<(ModuleId, StrId)>) -> Option<Resolution> {
        if seen.contains(&(id, name)) {
            return None;
        }
        seen.push((id, name));
        let m = &self.modules[id.0 as usize];
        let info = m.info.clone();
        if let Some(l) = info.locals.iter().find(|l| l.0 == name) {
            return m.upvals.get(l.1 as usize).map(|&v| Resolution::Cell(v));
        }
        if let Some(&(_, req, imported)) = info.indirect.iter().find(|l| l.0 == name) {
            let target = self.find_module(&m.requests[req])?;
            return match imported {
                None => Some(Resolution::Namespace(target)),
                Some(n) => self.resolve_export(target, n, seen),
            };
        }
        if name == names::DEFAULT {
            return None;
        }
        let mut found = None;
        for &req in &info.stars {
            let Some(target) = self.find_module(&self.modules[id.0 as usize].requests[req]) else { continue };
            match (self.resolve_export(target, name, seen), found) {
                (Some(Resolution::Ambiguous), _) => return Some(Resolution::Ambiguous),
                (Some(r), None) => found = Some(r),
                (Some(r), Some(f)) if r != f => return Some(Resolution::Ambiguous),
                _ => {}
            }
        }
        found
    }

    fn export_names(&self, id: ModuleId, seen: &mut Vec<ModuleId>, out: &mut Vec<StrId>) {
        if seen.contains(&id) {
            return;
        }
        let top = seen.is_empty();
        seen.push(id);
        let m = &self.modules[id.0 as usize];
        for n in m.info.locals.iter().map(|l| l.0).chain(m.info.indirect.iter().map(|l| l.0)) {
            if !out.contains(&n) && (top || n != names::DEFAULT) {
                out.push(n);
            }
        }
        for &req in &m.info.stars {
            if let Some(t) = self.find_module(&m.requests[req]) {
                self.export_names(t, seen, out);
            }
        }
    }

    fn namespace(&mut self, id: ModuleId) -> Value {
        let known = self.modules[id.0 as usize].namespace;
        if known.is_object() {
            return known;
        }
        let shape = self.heap.exotic_shape(None);
        let ns = self.heap.alloc(Object::new(shape, Kind::Namespace(Box::new(Namespace { exports: Vec::new() }))));
        self.heap[ns].flags = 0;
        self.modules[id.0 as usize].namespace = Value::object(ns);
        let mut list = Vec::new();
        self.export_names(id, &mut Vec::new(), &mut list);
        let mut exports = Vec::new();
        for n in list {
            let cell = match self.resolve_export(id, n, &mut Vec::new()) {
                Some(Resolution::Cell(c)) => c,
                Some(Resolution::Namespace(m)) => {
                    let v = self.namespace(m);
                    self.heap.new_box(v)
                }
                _ => continue,
            };
            if let Some(b) = cell.as_box() {
                exports.push((n, b));
            }
        }
        for e in &exports {
            self.heap.flatten(e.0);
        }
        exports.sort_by(|a, b| self.heap[a.0].view().cmp(&self.heap[b.0].view()));
        let tag = self.str("Module");
        self.heap.define(ns, names::sym::TO_STRING_TAG.into(), tag, 0);
        if let Kind::Namespace(n) = &mut self.heap[ns].kind {
            n.exports = exports;
        }
        Value::object(ns)
    }

    fn unresolved(&mut self, from: &str, name: Option<StrId>, r: Option<Resolution>) -> Throw {
        let n = name.map(|n| self.heap.str_to_rust(n)).unwrap_or_default();
        let msg = if r.is_some() {
            format!("The requested module '{from}' contains conflicting star exports for name '{n}'")
        } else {
            format!("The requested module '{from}' does not provide an export named '{n}'")
        };
        self.throw(ErrorType::Syntax, &msg)
    }

    fn link(&mut self, order: &[ModuleId]) -> JsResult<()> {
        // First every module's own variables, then the references between them.
        for &id in order {
            let i = id.0 as usize;
            if self.modules[i].stage != Stage::Compiled || !self.modules[i].upvals.is_empty() {
                continue;
            }
            let info = self.modules[i].info.clone();
            let mut upvals = Vec::with_capacity(info.upval_count);
            for u in 0..info.upval_count {
                let init = if info.vars.contains(&(u as u16)) { Value::UNDEFINED } else { Value::UNINIT };
                upvals.push(self.heap.new_box(init));
            }
            self.modules[i].upvals = upvals;
        }
        for &id in order {
            let i = id.0 as usize;
            if self.modules[i].stage != Stage::Compiled {
                continue;
            }
            let info = self.modules[i].info.clone();
            for &(req, imported, upval) in &info.imports {
                let from = self.modules[i].requests[req].clone();
                let Some(target) = self.find_module(&from) else {
                    return self.type_error(format!("Module '{from}' is not loaded"));
                };
                let r = match imported {
                    None => Some(Resolution::Namespace(target)),
                    Some(n) => self.resolve_export(target, n, &mut Vec::new()),
                };
                let cell = match r {
                    Some(Resolution::Cell(c)) => c,
                    Some(Resolution::Namespace(m)) => {
                        let v = self.namespace(m);
                        self.heap.new_box(v)
                    }
                    other => return Err(self.unresolved(&from, imported, other)),
                };
                self.modules[i].upvals[upval as usize] = cell;
            }
            for &(exported, req, imported) in &info.indirect {
                let r = self.resolve_export(id, exported, &mut Vec::new());
                if !matches!(r, Some(Resolution::Cell(_) | Resolution::Namespace(_))) {
                    let from = self.modules[i].requests[req].clone();
                    return Err(self.unresolved(&from, imported, r));
                }
            }
            self.modules[i].stage = Stage::Linked;
        }
        Ok(())
    }

    /// Links and evaluates a module whose dependencies have all been added.
    /// The returned promise settles when evaluation is complete.
    pub fn run_module(&mut self, id: ModuleId) -> JsResult<ObjId> {
        let mut order = Vec::new();
        self.walk(id, &mut Vec::new(), &mut order, &mut Vec::new());
        self.link(&order)?;
        if let Some(p) = self.modules[id.0 as usize].promise {
            return Ok(p);
        }
        let done = self.new_promise();
        self.modules[id.0 as usize].promise = Some(done);
        let steps = order.iter().map(|m| Value::int(m.0 as i32)).collect();
        let steps = self.new_array(steps);
        self.evaluate_from(steps, 0, done)?;
        Ok(done)
    }

    /// Evaluates modules in order from `next` on. When one of them waits for a
    /// promise, the rest follows once that has settled.
    fn evaluate_from(&mut self, steps: Value, mut next: u32, done: ObjId) -> JsResult<()> {
        let root = self.root(steps);
        let count = self.length_of(root.get())? as u32;
        while next < count {
            let id = self.get(root.get(), PropKey::Index(next))?.as_int() as usize;
            let last = next + 1 == count;
            next += 1;
            let waiting = match (self.modules[id].stage, self.modules[id].promise) {
                (Stage::Evaluated, Some(p)) => p,
                _ => {
                    self.modules[id].stage = Stage::Evaluated;
                    let (main, upvals) = (self.modules[id].main.clone(), self.modules[id].upvals.clone());
                    let f = self.make_closure(main, upvals, Value::UNDEFINED);
                    let p = match self.call_open(Value::object(f), Value::UNDEFINED, &[]) {
                        Ok(v) => self.promise_resolve(v)?,
                        Err(t) if Self::is_interrupt(t) => return Err(t),
                        Err(t) => {
                            let p = self.new_promise();
                            self.reject_promise(p, t.0);
                            p
                        }
                    };
                    // The root module's own promise is the overall one.
                    if !last {
                        self.modules[id].promise = Some(p);
                    }
                    p
                }
            };
            match self.promise_state(Value::object(waiting)) {
                Some((PromiseState::Fulfilled, _)) => {}
                Some((PromiseState::Pending, _)) if waiting == done => {}
                _ => {
                    let captures = vec![root.get(), Value::uint(next), Value::object(done)];
                    let ok = self.native_closure("", 0, resume_evaluation, captures);
                    let err = self.native_closure("", 1, fail_evaluation, vec![Value::object(done)]);
                    self.add_reaction(waiting, promise::Reaction::Then { on_ok: ok, on_err: err, target: None });
                    return Ok(());
                }
            }
        }
        self.resolve_promise(done, Value::UNDEFINED);
        Ok(())
    }

    /// The namespace object of an evaluated module.
    pub fn module_namespace(&mut self, id: ModuleId) -> Value {
        self.namespace(id)
    }

    // ---- dynamic import ------------------------------------------------

    pub(super) fn import_call(&mut self, spec: Value, referrer: &str) -> Value {
        let promise = self.new_promise();
        self.protect(Value::object(promise));
        let name = match self.to_text(spec) {
            Ok(s) => self.host.resolve_module(&s, referrer),
            Err(t) => {
                self.reject_promise(promise, t.0);
                return Value::object(promise);
            }
        };
        match name {
            Ok(name) => {
                self.next_import += 1;
                let id = self.next_import;
                self.imports.push(ImportRequest { name, promise, id });
            }
            Err(e) => {
                let t = self.throw(ErrorType::Type, &e);
                self.reject_promise(promise, t.0);
            }
        }
        Value::object(promise)
    }

    /// Dynamic imports the host has to serve: load the named module and what it
    /// depends on, then call [`Self::finish_import`].
    pub fn pending_imports(&self) -> Vec<(u32, String)> {
        self.imports.iter().map(|i| (i.id, i.name.clone())).collect()
    }

    pub fn finish_import(&mut self, id: u32, result: Result<ModuleId, String>) -> JsResult<()> {
        let Some(at) = self.imports.iter().position(|i| i.id == id) else { return Ok(()) };
        let request = self.imports.remove(at);
        let promise = self.root(Value::object(request.promise));
        let outcome = match result {
            Ok(m) => self.run_module(m).map(|p| (m, p)),
            Err(e) => Err(self.throw(ErrorType::Type, &e)),
        };
        match outcome {
            Ok((m, done)) => {
                let ns = self.namespace(m);
                let ok = self.native_closure("", 0, |vm, args| Ok(vm.captured(args, 0)), vec![ns]);
                let target = promise.get().as_object();
                self.add_reaction(done, promise::Reaction::Then { on_ok: ok, on_err: Value::UNDEFINED, target });
            }
            Err(t) if Self::is_interrupt(t) => return Err(t),
            Err(t) => {
                if let Some(p) = promise.get().as_object() {
                    self.reject_promise(p, t.0);
                }
            }
        }
        Ok(())
    }

    pub(super) fn import_meta(&mut self, name: &str) -> Value {
        if let Some(&(_, v)) = self.metas.iter().find(|m| m.0 == name) {
            return v;
        }
        let o = self.heap.new_object(None, Kind::Ordinary);
        let url = self.str(name);
        self.heap.define(o, names::URL.into(), url, attr::ALL);
        self.metas.push((name.to_owned(), Value::object(o)));
        Value::object(o)
    }
}

fn resume_evaluation(vm: &mut Vm, args: Args) -> JsResult<Value> {
    let (steps, next, done) = (vm.captured(args, 0), vm.captured(args, 1), vm.captured(args, 2));
    if let Some(done) = done.as_object() {
        vm.evaluate_from(steps, next.as_int() as u32, done)?;
    }
    Ok(Value::UNDEFINED)
}

fn fail_evaluation(vm: &mut Vm, args: Args) -> JsResult<Value> {
    let reason = args.get(vm, 0);
    if let Some(done) = vm.captured(args, 0).as_object() {
        vm.reject_promise(done, reason);
    }
    Ok(Value::UNDEFINED)
}
