//! Function prologues and closures.

use super::*;

impl Compiler<'_> {
    /// Compiles a function and creates a closure over it. `hint` names it if it
    /// is anonymous.
    pub(super) fn function_expr(&mut self, f: &Function, want: Option<R>, hint: Option<Name>) -> CResult<R> {
        let proto = self.function(f, f.name.or(hint).unwrap_or(names::EMPTY), false)?;
        let d = self.dst(want);
        self.closure(d, proto);
        Ok(d)
    }

    pub(super) fn closure(&mut self, dst: R, proto: Rc<FuncProto>) {
        let i = self.f().funcs.len().min(u16::MAX as usize) as u16;
        self.f().funcs.push(proto);
        self.emit(Op::Closure(dst, i));
    }

    /// `has_fields`: the class whose constructor this is has instance fields.
    pub(super) fn function(&mut self, f: &Function, name: Name, has_fields: bool) -> CResult<Rc<FuncProto>> {
        let kind = match f.kind {
            FnKind::Normal => FuncKind::Normal,
            FnKind::Arrow => FuncKind::Arrow,
            FnKind::Method | FnKind::Getter | FnKind::Setter => FuncKind::Method,
            FnKind::BaseCtor => FuncKind::Base,
            FnKind::DerivedCtor => FuncKind::Derived,
        };
        let outer_derived = self.fns.last().is_some_and(|p| p.derived_this);
        let mut st = FnState::new(kind);
        st.is_async = f.is_async;
        st.is_generator = f.is_generator;
        st.derived_this = kind == FuncKind::Derived || (kind == FuncKind::Arrow && outer_derived);
        st.pos = f.start;
        self.fns.push(st);
        self.open_scope();
        let nparams = f.params.len();
        for _ in 0..nparams {
            self.var_reg();
        }
        let find = |n: Name| f.scope.vars.iter().find(|v| v.name == n);

        // `arguments` and rest read the raw argument area, so they come first.
        let rest_reg = if f.rest.is_some() {
            let r = self.var_reg();
            self.emit(Op::Rest(r, nparams as u16));
            Some(r)
        } else {
            None
        };
        if let Some(v) = find(names::ARGUMENTS).filter(|v| v.kind == VarKind::Pseudo) {
            let r = self.var_reg();
            self.emit(match rest_reg {
                Some(rest) => Op::MakeArgsRest(r, rest),
                None => Op::MakeArgs(r),
            });
            // Never assigned, so closures capture it by value.
            self.bind(v.name, Loc::Reg(r), VarKind::Pseudo, false);
        }
        if self.source.dynamic && self.fns.len() == 2 && !self.source.text.contains("use strict") {
            self.emit(Op::DefaultThis);
        }
        if f.is_async && !f.is_generator {
            self.emit(Op::AsyncStart);
        }
        if f.is_generator {
            let r = self.var_reg();
            self.f().mode_reg = r;
        }
        if f.this_box {
            let r = self.var_reg();
            self.emit(Op::NewBoxUninit(r));
            self.f().this_box = Some(r);
        }
        for v in f.scope.vars.iter().filter(|v| v.kind == VarKind::Pseudo && v.name != names::ARGUMENTS) {
            let r = self.var_reg();
            self.emit(match v.name {
                names::NEW_TARGET => Op::NewTarget(r),
                names::HOME => Op::Home(r),
                names::ARG_COUNT => Op::ArgCount(r),
                // The active constructor, or a function expression's own name.
                _ => Op::Callee(r),
            });
            self.bind(v.name, Loc::Reg(r), VarKind::Pseudo, false);
        }

        // Plain parameters stay where the caller put them.
        let mut simple = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            if let Pattern::Ident(n, _) = p.target {
                simple.push((n, i as R + 1));
            }
        }
        for v in &f.scope.vars {
            if v.kind == VarKind::Pseudo {
                continue;
            }
            match simple.iter().rev().find(|s| s.0 == v.name) {
                Some(&(_, reg)) if v.capture != Capture::Boxed => self.bind(v.name, Loc::Reg(reg), v.kind, false),
                _ => self.declare_local(v),
            }
        }
        for (i, p) in f.params.iter().enumerate() {
            let reg = i as R + 1;
            if let Some(d) = &p.default {
                let j = self.emit(Op::JNotUndef(reg, 0));
                let hint = if let Pattern::Ident(n, _) = p.target { Some(n) } else { None };
                let mark = self.mark();
                let t = self.expr_hint(d, None, hint)?;
                self.emit(Op::Move(reg, t));
                self.free_to(mark);
                self.patch_here(vec![j]);
            }
            match &p.target {
                Pattern::Ident(n, _) => {
                    let b = self.resolve(*n);
                    self.store(*n, b, reg, true);
                }
                pat => self.bind_pattern(pat, reg, true)?,
            }
        }
        if let (Some(pat), Some(reg)) = (&f.rest, rest_reg) {
            self.bind_pattern(pat, reg, true)?;
        }
        if f.is_generator {
            self.emit(Op::GenStart);
        }
        if kind == FuncKind::Base && has_fields {
            let t = self.tmp();
            self.emit(Op::Callee(t));
            self.emit(Op::RunFields(t));
            self.free_to(t as u32);
        }
        self.hoist_functions(&f.body)?;
        self.statements(&f.body)?;
        self.at(f.end.saturating_sub(1));
        if kind == FuncKind::Derived {
            let t = self.tmp();
            self.emit(Op::Undef(t));
            self.emit(Op::ReturnDerived(t));
        } else {
            self.emit(Op::ReturnUndef);
        }
        // `length` counts parameters before the first default.
        let length = f.params.iter().position(|p| p.default.is_some()).unwrap_or(nparams);
        self.finish_function(name, nparams, length, (f.start, f.end))
    }
}
