//! Classes.
//!
//! Instance fields of a class compile to one synthetic method that runs on each
//! new instance; static fields and blocks compile to another that runs once with
//! the class as `this`.

use super::*;
use crate::heap::SymbolData;

/// One step of a synthetic initialiser.
enum Init<'a> {
    Field { member: &'a Member, init: Option<&'a Expr>, scope: &'a Scope, key_var: Option<Name> },
    Block { body: &'a [Stmt], scope: &'a Scope },
}

impl Compiler<'_> {
    pub(super) fn class(&mut self, c: &Class, want: Option<R>, hint: Option<Name>) -> CResult<R> {
        let d = self.dst(want);
        let name = c.name.or(hint).unwrap_or(names::EMPTY);
        self.declare_privates(c)?;
        self.enter_scope(&c.scope, &[])?;
        let base = self.tmp();
        let proto = self.tmp();
        if let Some(p) = &c.parent {
            self.expr(p, Some(base))?;
            self.at(p.pos);
        }

        let has_fields = c.members.iter().any(|m| !m.is_static && matches!(m.kind, MemberKind::Field { .. }));
        let ctor = match &c.ctor {
            Some(f) => {
                // `toString` of a class shows all of it.
                let p = self.function(f, name, has_fields)?;
                match Rc::try_unwrap(p) {
                    Ok(mut p) => {
                        p.span = (c.start, c.end);
                        Rc::new(p)
                    }
                    Err(p) => p,
                }
            }
            None => self.default_ctor(name, c.parent.is_some(), has_fields, (c.start, c.end))?,
        };
        let index = self.f().funcs.len() as u16;
        self.f().funcs.push(ctor);
        let pc = self.emit(Op::Class(base, index, c.parent.is_some()));
        if let Some(p) = &c.parent {
            self.span(pc, p);
        }
        if c.ctor.as_ref().is_some_and(|f| f.scope.vars.iter().any(|v| v.name == names::HOME)) {
            self.emit(Op::SetHome(base, proto));
        }

        let mut instance = Vec::new();
        let mut statics = Vec::new();
        for m in &c.members {
            let mark = self.mark();
            self.at(m.pos);
            let target = if m.is_static { base } else { proto };
            let list = if m.is_static { &mut statics } else { &mut instance };
            match &m.kind {
                MemberKind::Method(f) => {
                    let k = self.prop_key(&m.key)?;
                    let r = self.tmp();
                    self.method(f, Self::static_name(&m.key), r, Some(target))?;
                    if matches!(m.key, PropName::Computed(_) | PropName::Index(_)) {
                        self.emit(Op::SetFnName(r, k, 0));
                    }
                    self.emit(Op::DefMethod(target, k, r));
                }
                MemberKind::Getter(f) | MemberKind::Setter(f) => {
                    let getter = matches!(m.kind, MemberKind::Getter(_));
                    let k = self.prop_key(&m.key)?;
                    let r = self.tmp();
                    self.method(f, names::EMPTY, r, Some(target))?;
                    self.emit(Op::SetFnName(r, k, if getter { 1 } else { 2 }));
                    self.emit(if getter { Op::DefGet(target, k, r) } else { Op::DefSet(target, k, r) });
                }
                MemberKind::Field { init, scope, key_var } => {
                    if let (PropName::Computed(_), Some(var)) = (&m.key, key_var) {
                        let k = self.prop_key(&m.key)?;
                        let b = self.resolve(*var);
                        self.store(*var, b, k, true);
                    }
                    list.push(Init::Field { member: m, init: init.as_ref(), scope, key_var: *key_var });
                }
                MemberKind::StaticBlock { body, scope } => list.push(Init::Block { body, scope }),
            }
            self.free_to(mark);
        }

        if let Some(n) = c.name {
            let b = self.resolve(n);
            self.store(n, b, base, true);
        }
        if !instance.is_empty() {
            let t = self.tmp();
            let f = self.initialiser(&instance, (c.start, c.end))?;
            self.closure(t, f);
            self.emit(Op::SetHome(t, proto));
            self.emit(Op::SetFields(base, t));
            self.free_to(t as u32);
        }
        if !statics.is_empty() {
            let t = self.tmp();
            let this = self.tmp();
            let f = self.initialiser(&statics, (c.start, c.end))?;
            self.closure(t, f);
            self.emit(Op::SetHome(t, base));
            self.emit(Op::Move(this, base));
            self.emit(Op::CallThis(t, t, 0));
            self.free_to(t as u32);
        }
        self.emit(Op::Move(d, base));
        self.close_scope();
        self.privates.pop();
        Ok(d)
    }

    /// Creates one private symbol per `#name` declared in the class body.
    fn declare_privates(&mut self, c: &Class) -> CResult<()> {
        let mut env: HashMap<Name, SymId> = HashMap::new();
        let mut accessors: HashMap<Name, (bool, bool)> = HashMap::new();
        for m in &c.members {
            let PropName::Private(n) = m.key else { continue };
            let half = match m.kind {
                MemberKind::Getter(_) => Some(true),
                MemberKind::Setter(_) => Some(false),
                _ => None,
            };
            let text = self.heap.str_to_rust(n);
            if text == "#constructor" {
                return self.fail("Classes may not have a private field named '#constructor'", m.pos);
            }
            if env.contains_key(&n) {
                let pairs = match (half, accessors.get(&n)) {
                    (Some(true), Some((false, true))) | (Some(false), Some((true, false))) => true,
                    _ => false,
                };
                if !pairs {
                    return self.fail(format!("Identifier '{text}' has already been declared"), m.pos);
                }
                accessors.insert(n, (true, true));
                continue;
            }
            if let Some(getter) = half {
                accessors.insert(n, (getter, !getter));
            }
            let s = self.heap.alloc_symbol(SymbolData { description: Some(n), private: true, registered: false });
            env.insert(n, s);
        }
        self.privates.push(env);
        Ok(())
    }

    fn default_ctor(
        &mut self,
        name: Name,
        derived: bool,
        has_fields: bool,
        span: (u32, u32),
    ) -> CResult<Rc<FuncProto>> {
        let mut st = FnState::new(if derived { FuncKind::Derived } else { FuncKind::Base });
        st.pos = span.0;
        self.fns.push(st);
        let base = self.tmp();
        if derived {
            let nt = self.tmp();
            let args = self.tmp();
            self.emit(Op::Rest(args, 0));
            self.emit(Op::Callee(base));
            self.emit(Op::NewTarget(nt));
            self.emit(Op::SuperSpread(args, base, args));
            self.emit(Op::BindThis(args));
            self.emit(Op::RunFields(base));
            self.emit(Op::Undef(args));
            self.emit(Op::ReturnDerived(args));
        } else {
            if has_fields {
                self.emit(Op::Callee(base));
                self.emit(Op::RunFields(base));
            }
            self.emit(Op::ReturnUndef);
        }
        self.finish_function(name, 0, 0, span)
    }

    fn initialiser(&mut self, list: &[Init<'_>], span: (u32, u32)) -> CResult<Rc<FuncProto>> {
        let mut st = FnState::new(FuncKind::Method);
        st.pos = span.0;
        self.fns.push(st);
        for item in list {
            let (scope, body) = match item {
                Init::Field { scope, .. } => (scope, &[][..]),
                Init::Block { body, scope } => (scope, *body),
            };
            self.open_scope();
            for v in &scope.vars {
                if v.kind == VarKind::Pseudo {
                    let r = self.var_reg();
                    self.emit(if v.name == names::HOME { Op::Home(r) } else { Op::Undef(r) });
                    self.bind(v.name, Loc::Reg(r), VarKind::Pseudo, false);
                } else {
                    self.declare_local(v);
                }
            }
            match item {
                Init::Block { .. } => {
                    self.hoist_functions(body)?;
                    self.statements(body)?;
                }
                Init::Field { member, init, key_var, .. } => {
                    self.at(member.pos);
                    let r = self.tmp();
                    let hint = Self::static_name(&member.key);
                    match init {
                        Some(e) => {
                            self.expr_hint(e, Some(r), Some(hint))?;
                        }
                        None => {
                            self.emit(Op::Undef(r));
                        }
                    }
                    match (&member.key, key_var) {
                        (PropName::Computed(_), Some(var)) => {
                            let k = self.load(*var, None);
                            if let Some(e) = init {
                                self.name_from_key(e, r, k);
                            }
                            self.emit(Op::DefElem(0, k, r));
                        }
                        (PropName::Private(n), _) => {
                            let key = self.private_key(*n, member.pos)?;
                            let c = self.cache(key);
                            self.emit(Op::DefProp(0, c, r));
                        }
                        (PropName::Name(n), _) => {
                            let c = self.name_cache(*n);
                            self.emit(Op::DefProp(0, c, r));
                        }
                        (k, _) => {
                            let k = self.prop_key(k)?;
                            self.emit(Op::DefElem(0, k, r));
                        }
                    }
                }
            }
            self.close_scope();
        }
        self.emit(Op::ReturnUndef);
        self.finish_function(names::EMPTY, 0, 0, span)
    }
}
