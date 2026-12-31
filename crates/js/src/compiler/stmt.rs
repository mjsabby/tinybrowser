//! Statements and non-local control flow.

use super::*;

impl Region {
    fn new(start: usize) -> Region {
        Region { start, ranges: Vec::new() }
    }
}

impl Ctl {
    fn region(&mut self) -> Option<&mut Region> {
        match self {
            Ctl::Iter { region, .. } | Ctl::Catch { region } | Ctl::Finally { region, .. } => Some(region),
            _ => None,
        }
    }
}

impl Compiler<'_> {
    pub(super) fn statements(&mut self, list: &[Stmt]) -> CResult<()> {
        list.iter().try_for_each(|s| self.statement(s))
    }

    fn block(&mut self, b: &Block) -> CResult<()> {
        self.enter_scope(&b.scope, &b.body)?;
        self.statements(&b.body)?;
        self.close_scope();
        Ok(())
    }

    pub(super) fn statement(&mut self, s: &Stmt) -> CResult<()> {
        self.check_stack(s.pos)?;
        self.at(s.pos);
        let labels = std::mem::take(&mut self.f().labels);
        let mark = self.mark();
        match &s.kind {
            StmtKind::Empty | StmtKind::Function(_) | StmtKind::Import(_) => {}
            StmtKind::Expr(e) => match self.f().completion {
                Some(r) => {
                    self.expr(e, Some(r))?;
                }
                None => self.discard(e)?,
            },
            StmtKind::Decl(kind, list) => self.declarators(*kind, list)?,
            StmtKind::Class(c) => {
                let r = self.class(c, None, None)?;
                if let Some(n) = c.name {
                    let b = self.resolve(n);
                    self.store(n, b, r, true);
                }
            }
            StmtKind::Return(e) => {
                let r = match e {
                    Some(e) => self.expr(e, None)?,
                    None => {
                        let t = self.tmp();
                        self.emit(Op::Undef(t));
                        t
                    }
                };
                let r = if self.f().is_async && self.f().is_generator {
                    let t = self.tmp();
                    self.emit(Op::Await(t, r));
                    t
                } else {
                    r
                };
                self.at(s.pos);
                self.emit_return(r);
            }
            StmtKind::If(test, then, other) => {
                let mut to_else = Vec::new();
                self.branch(test, false, &mut to_else)?;
                self.free_to(mark);
                self.statement(then)?;
                match other {
                    Some(other) => {
                        let end = self.emit(Op::Jmp(0));
                        self.patch_here(to_else);
                        self.statement(other)?;
                        self.patch_here(vec![end]);
                    }
                    None => self.patch_here(to_else),
                }
            }
            StmtKind::For { scope, init, test, update, body } => {
                self.for_loop(labels, scope, init.as_ref(), test.as_ref(), update.as_ref(), body)?
            }
            StmtKind::While(test, body) => {
                let empty = Scope::default();
                self.for_loop(labels, &empty, None, Some(test), None, body)?
            }
            StmtKind::DoWhile(body, test) => {
                let start = self.pc();
                self.push_loop(labels, false);
                self.statement(body)?;
                self.patch_continues();
                let mut back = Vec::new();
                self.branch(test, true, &mut back)?;
                self.patch_all(back, start);
                self.pop_breaks();
            }
            StmtKind::ForIn { scope, target, object, body } => self.for_in(labels, scope, target, object, body)?,
            StmtKind::ForOf { scope, target, object, body, is_await } => {
                if *is_await {
                    self.for_await(labels, scope, target, object, body)?
                } else {
                    self.for_of(labels, scope, target, object, body)?
                }
            }
            StmtKind::Break(l) => self.emit_exit(Exit::Break(*l), s.pos)?,
            StmtKind::Continue(l) => self.emit_exit(Exit::Continue(*l), s.pos)?,
            StmtKind::Throw(e) => {
                let r = self.expr(e, None)?;
                self.at(s.pos);
                self.emit(Op::Throw(r));
            }
            StmtKind::Try { block, catch, finally } => self.try_statement(block, catch.as_ref(), finally.as_ref())?,
            StmtKind::Switch { on, scope, cases } => self.switch(labels, on, scope, cases)?,
            StmtKind::Labeled(name, body) => {
                let mut labels = labels;
                if labels.contains(name) || self.has_label(*name) {
                    let n = self.heap.str_to_rust(*name);
                    return self.fail(format!("Label '{n}' has already been declared"), s.pos);
                }
                labels.push(*name);
                let mut inner = &**body;
                while let StmtKind::Labeled(n, b) = &inner.kind {
                    labels.push(*n);
                    inner = b;
                }
                let is_loop = matches!(
                    inner.kind,
                    StmtKind::For { .. }
                        | StmtKind::ForIn { .. }
                        | StmtKind::ForOf { .. }
                        | StmtKind::While(..)
                        | StmtKind::DoWhile(..)
                );
                if is_loop {
                    self.f().labels = labels;
                    self.statement(inner)?;
                } else {
                    self.f().ctl.push(Ctl::Block { labels, breaks: Vec::new(), is_switch: false });
                    self.statement(inner)?;
                    self.pop_breaks();
                }
            }
            StmtKind::Block(b) => self.block(b)?,
            StmtKind::Export(e) => match e {
                Export::Decl(d, _) => self.statement(d)?,
                Export::Default(e) => {
                    let r = self.expr_hint(e, None, Some(names::DEFAULT))?;
                    let b = self.resolve(names::STAR_DEFAULT);
                    self.store(names::STAR_DEFAULT, b, r, true);
                }
                _ => {}
            },
        }
        self.free_to(mark);
        Ok(())
    }

    fn declarators(&mut self, kind: VarKind, list: &[Declarator]) -> CResult<()> {
        for d in list {
            let mark = self.mark();
            match (&d.target, &d.init) {
                (Pattern::Ident(n, _), None) => {
                    if kind != VarKind::Var {
                        let b = self.resolve(*n);
                        if let Loc::Reg(r) = b.loc {
                            self.emit(Op::Undef(r));
                        } else {
                            let t = self.tmp();
                            self.emit(Op::Undef(t));
                            self.store(*n, b, t, true);
                        }
                    }
                }
                (Pattern::Ident(n, pos), Some(e)) => {
                    let b = self.resolve(*n);
                    let init = kind != VarKind::Var;
                    match b.loc {
                        Loc::Reg(r) => {
                            self.expr_hint(e, Some(r), Some(*n))?;
                        }
                        _ => {
                            let r = self.expr_hint(e, None, Some(*n))?;
                            self.at(*pos);
                            self.store(*n, b, r, init);
                        }
                    }
                }
                (p, Some(e)) => self.destructure(p, e, kind != VarKind::Var)?,
                (_, None) => {}
            }
            self.free_to(mark);
        }
        Ok(())
    }

    // ---- loops ---------------------------------------------------------

    fn push_loop(&mut self, labels: Vec<Name>, iter: bool) {
        self.f().ctl.push(Ctl::Loop { labels, breaks: Vec::new(), continues: Vec::new(), iter });
    }
    /// Lands `continue` jumps of the innermost loop here.
    fn patch_continues(&mut self) {
        if let Some(Ctl::Loop { continues, .. }) = self.f().ctl.last_mut() {
            let list = std::mem::take(continues);
            self.patch_here(list);
        }
    }
    /// Pops a loop or block and lands its `break` jumps here.
    fn pop_breaks(&mut self) {
        if let Some(Ctl::Loop { breaks, .. } | Ctl::Block { breaks, .. }) = self.f().ctl.pop() {
            self.patch_here(breaks);
        }
    }

    fn for_loop(
        &mut self,
        labels: Vec<Name>,
        scope: &Scope,
        init: Option<&ForInit>,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> CResult<()> {
        self.enter_scope(scope, &[])?;
        match init {
            Some(ForInit::Decl(kind, list)) => self.declarators(*kind, list)?,
            Some(ForInit::Expr(e)) => self.discard(e)?,
            None => {}
        }
        // The test sits at the bottom; enter there.
        let always = matches!(test, None | Some(Expr { kind: ExprKind::Bool(true), .. }));
        let enter = if always { None } else { Some(self.emit(Op::Jmp(0))) };
        let start = self.pc();
        self.push_loop(labels, false);
        self.statement(body)?;
        self.patch_continues();
        for v in scope.vars.iter().filter(|v| v.capture == Capture::Boxed && v.kind == VarKind::Let) {
            if let Loc::Box(r) = self.resolve(v.name).loc {
                self.emit(Op::CloneBox(r));
            }
        }
        if let Some(u) = update {
            self.at(u.pos);
            self.discard(u)?;
        }
        if let Some(j) = enter {
            self.patch_here(vec![j]);
        }
        let mark = self.mark();
        match test {
            Some(t) if !always => {
                self.at(t.pos);
                let mut back = Vec::new();
                self.branch(t, true, &mut back)?;
                self.patch_all(back, start);
            }
            _ => {
                let j = self.emit(Op::Jmp(0));
                self.patch(j, start);
            }
        }
        self.free_to(mark);
        self.pop_breaks();
        self.close_scope();
        Ok(())
    }

    /// Assigns the current item of a `for`-`in`/`of` loop to its target.
    fn loop_target(&mut self, target: &ForTarget, val: R) -> CResult<()> {
        match target {
            ForTarget::Decl(kind, p) => self.bind_pattern(p, val, *kind != VarKind::Var),
            ForTarget::Assign(p) => self.bind_pattern(p, val, false),
        }
    }

    /// If the loop variable lives in a register of its own, items can be
    /// delivered there directly.
    fn direct_target(target: &ForTarget, scope: &Scope) -> Option<Name> {
        match target {
            ForTarget::Decl(VarKind::Let | VarKind::Const, Pattern::Ident(n, _)) => {
                scope.vars.iter().find(|v| v.name == *n && v.capture != Capture::Boxed && !v.tdz).map(|v| v.name)
            }
            _ => None,
        }
    }

    fn for_of(
        &mut self,
        labels: Vec<Name>,
        scope: &Scope,
        target: &ForTarget,
        object: &Expr,
        body: &Stmt,
    ) -> CResult<()> {
        let base = self.tmp();
        self.tmp();
        let mark = self.mark();
        let src = self.expr(object, None)?;
        self.at(object.pos);
        let pc = self.emit(Op::GetIter(base, src));
        self.span(pc, object);
        self.free_to(mark);
        let val = self.tmp();
        let enter = self.emit(Op::Jmp(0));
        let start = self.pc();
        self.f().ctl.push(Ctl::Iter { base, is_async: false, region: Region::new(start) });
        self.push_loop(labels, true);
        self.loop_body(scope, target, val, body)?;
        self.patch_continues();
        let loop_ctl = self.f().ctl.pop();
        self.end_iter_region();
        self.patch_here(vec![enter]);
        self.at(object.pos);
        let next = self.emit(Op::IterNext(val, base, 0));
        self.patch(next, start);
        if let Some(Ctl::Loop { breaks, .. }) = loop_ctl {
            self.finish_iter_loop(base, false, breaks);
        }
        Ok(())
    }

    fn loop_body(&mut self, scope: &Scope, target: &ForTarget, val: R, body: &Stmt) -> CResult<()> {
        match Self::direct_target(target, scope) {
            Some(n) => {
                // Bind the variable to the item register itself.
                self.open_scope();
                self.set_var_reg(val, true);
                self.bind(n, Loc::Reg(val), VarKind::Let, false);
                if let ForTarget::Decl(VarKind::Const, _) = target {
                    self.f().scopes.last_mut().expect("scope was just opened").vars[0].binding.kind = VarKind::Const;
                }
                self.statement(body)?;
                self.close_scope();
                self.set_var_reg(val, false);
            }
            None => {
                self.enter_scope(scope, &[])?;
                self.loop_target(target, val)?;
                self.statement(body)?;
                self.close_scope();
            }
        }
        Ok(())
    }

    /// Ends the protected part of an iterator loop.
    fn end_iter_region(&mut self) {
        let here = self.pc();
        if let Some(Ctl::Iter { region, .. }) = self.f().ctl.last_mut() {
            if here > region.start {
                region.ranges.push((region.start, here));
            }
        }
    }

    /// Emits the exception path of an iterator loop, then lands its breaks.
    fn finish_iter_loop(&mut self, base: R, is_async: bool, breaks: Vec<usize>) {
        let Some(Ctl::Iter { region, .. }) = self.f().ctl.pop() else { return };
        let skip = self.emit(Op::Jmp(0));
        self.close_on_throw(base, is_async, region.ranges);
        self.patch_here(vec![skip]);
        self.patch_here(breaks);
    }

    /// Handler that closes an iterator and rethrows.
    pub(super) fn close_on_throw(&mut self, base: R, is_async: bool, ranges: Vec<(usize, usize)>) {
        let mark = self.mark();
        let exc = self.tmp();
        let target = self.pc();
        self.guard(ranges, target, exc);
        if is_async {
            let t = self.tmp();
            let from = self.pc();
            self.emit(Op::AsyncClose(t, base));
            self.emit(Op::Await(t, t));
            let to = self.pc();
            self.guard(vec![(from, to)], to, t);
        } else {
            self.emit(Op::IterCloseQuiet(base));
        }
        self.emit(Op::Throw(exc));
        self.free_to(mark);
    }

    fn guard(&mut self, ranges: Vec<(usize, usize)>, target: usize, reg: R) {
        for (start, end) in ranges {
            self.f().handlers.push(Handler { start: start as u32, end: end as u32, target: target as u32, reg });
        }
    }

    fn for_await(
        &mut self,
        labels: Vec<Name>,
        scope: &Scope,
        target: &ForTarget,
        object: &Expr,
        body: &Stmt,
    ) -> CResult<()> {
        let base = self.tmp();
        self.tmp();
        let mark = self.mark();
        let src = self.expr(object, None)?;
        self.at(object.pos);
        let pc = self.emit(Op::GetAsyncIter(base, src));
        self.span(pc, object);
        self.free_to(mark);
        let val = self.tmp();
        let next = self.pc();
        self.emit(Op::AsyncNext(val, base));
        self.emit(Op::Await(val, val));
        let done = self.emit(Op::IterResult(val, val, 0));
        let start = self.pc();
        self.f().ctl.push(Ctl::Iter { base, is_async: true, region: Region::new(start) });
        self.push_loop(labels, true);
        self.loop_body(scope, target, val, body)?;
        self.patch_continues();
        let loop_ctl = self.f().ctl.pop();
        self.end_iter_region();
        let back = self.emit(Op::Jmp(0));
        self.patch(back, next);
        let Some(Ctl::Iter { region, .. }) = self.f().ctl.pop() else { return Ok(()) };
        self.close_on_throw(base, true, region.ranges);
        self.patch_here(vec![done]);
        if let Some(Ctl::Loop { breaks, .. }) = loop_ctl {
            self.patch_here(breaks);
        }
        Ok(())
    }

    fn for_in(
        &mut self,
        labels: Vec<Name>,
        scope: &Scope,
        target: &ForTarget,
        object: &Expr,
        body: &Stmt,
    ) -> CResult<()> {
        let base = self.tmp();
        self.tmp();
        self.tmp();
        let mark = self.mark();
        let src = self.expr(object, None)?;
        self.at(object.pos);
        self.emit(Op::ForIn(base, src));
        self.free_to(mark);
        let val = self.tmp();
        let enter = self.emit(Op::Jmp(0));
        let start = self.pc();
        self.push_loop(labels, false);
        self.loop_body(scope, target, val, body)?;
        self.patch_continues();
        self.patch_here(vec![enter]);
        self.at(object.pos);
        let next = self.emit(Op::ForInNext(val, base, 0));
        self.patch(next, start);
        self.pop_breaks();
        Ok(())
    }

    // ---- switch --------------------------------------------------------

    fn switch(&mut self, labels: Vec<Name>, on: &Expr, scope: &Scope, cases: &[Case]) -> CResult<()> {
        let d = self.tmp();
        self.expr(on, Some(d))?;
        self.open_scope();
        for v in &scope.vars {
            self.declare_local(v);
        }
        for c in cases {
            self.hoist_functions(&c.body)?;
        }
        let mut entries = Vec::new();
        for c in cases {
            entries.push(match &c.test {
                Some(t) => {
                    let mark = self.mark();
                    self.at(t.pos);
                    let j = match small_int(t) {
                        Some(i) => self.emit(Op::JSEqI(d, i, 0)),
                        None => {
                            let r = self.expr(t, None)?;
                            self.emit(Op::JSEq(d, r, 0))
                        }
                    };
                    self.free_to(mark);
                    Some(j)
                }
                None => None,
            });
        }
        let fallback = self.emit(Op::Jmp(0));
        self.f().ctl.push(Ctl::Block { labels, breaks: Vec::new(), is_switch: true });
        let mut has_default = false;
        for (c, entry) in cases.iter().zip(entries) {
            match entry {
                Some(j) => self.patch_here(vec![j]),
                None => {
                    has_default = true;
                    self.patch_here(vec![fallback]);
                }
            }
            self.statements(&c.body)?;
        }
        if !has_default {
            self.patch_here(vec![fallback]);
        }
        self.pop_breaks();
        self.close_scope();
        Ok(())
    }

    // ---- exceptions ----------------------------------------------------

    fn try_statement(&mut self, block: &Block, catch: Option<&Catch>, finally: Option<&Block>) -> CResult<()> {
        let Some(finally) = finally else {
            return match catch {
                Some(c) => self.try_catch(block, c),
                None => self.block(block),
            };
        };
        let kind = self.tmp();
        let val = self.tmp();
        let start = self.pc();
        self.f().ctl.push(Ctl::Finally { region: Region::new(start), kind, val, jumps: Vec::new(), exits: Vec::new() });
        match catch {
            Some(c) => self.try_catch(block, c)?,
            None => self.block(block)?,
        }
        let end = self.pc();
        self.emit(Op::Int(kind, 0));
        let normal = self.emit(Op::Jmp(0));
        let Some(Ctl::Finally { mut region, jumps, exits, .. }) = self.f().ctl.pop() else { return Ok(()) };
        if end > region.start {
            region.ranges.push((region.start, end));
        }
        let target = self.pc();
        self.guard(region.ranges, target, val);
        self.emit(Op::Int(kind, 1));
        self.patch_here(vec![normal]);
        self.patch_here(jumps);
        // The completion value of a script is not affected by `finally`.
        let completion = self.f().completion.take();
        self.block(finally)?;
        self.f().completion = completion;
        let next = self.emit(Op::JSNeI(kind, 1, 0));
        self.emit(Op::Throw(val));
        self.patch_here(vec![next]);
        for (i, exit) in exits.into_iter().enumerate() {
            let next = self.emit(Op::JSNeI(kind, i as i16 + 2, 0));
            match exit {
                Exit::Return => self.emit_return(val),
                other => self.emit_exit(other, block.body.first().map_or(0, |s| s.pos))?,
            }
            self.patch_here(vec![next]);
        }
        Ok(())
    }

    fn try_catch(&mut self, block: &Block, c: &Catch) -> CResult<()> {
        let start = self.pc();
        self.f().ctl.push(Ctl::Catch { region: Region::new(start) });
        self.block(block)?;
        let end = self.pc();
        let skip = self.emit(Op::Jmp(0));
        let Some(Ctl::Catch { mut region }) = self.f().ctl.pop() else { return Ok(()) };
        if end > region.start {
            region.ranges.push((region.start, end));
        }
        let mark = self.mark();
        let exc = self.tmp();
        let target = self.pc();
        self.guard(region.ranges, target, exc);
        self.enter_scope(&c.scope, &[])?;
        if let Some(p) = &c.param {
            self.bind_pattern(p, exc, true)?;
        }
        self.block(&c.body)?;
        self.close_scope();
        self.free_to(mark);
        self.patch_here(vec![skip]);
        Ok(())
    }

    // ---- leaving nested constructs -------------------------------------

    fn has_label(&mut self, name: Name) -> bool {
        self.f().ctl.iter().any(|c| match c {
            Ctl::Loop { labels, .. } | Ctl::Block { labels, .. } => labels.contains(&name),
            _ => false,
        })
    }

    /// `return` with the value in `r`, honouring enclosing loops and `finally`s.
    pub(super) fn emit_return(&mut self, r: R) {
        let n = self.f().ctl.len();
        for i in (0..n).rev() {
            if self.leave(i, Exit::Return, Some(r)) {
                self.reenter(i);
                return;
            }
        }
        let derived = self.f().kind == FuncKind::Derived;
        self.emit(if derived { Op::ReturnDerived(r) } else { Op::Return(r) });
        self.reenter(0);
    }

    fn emit_exit(&mut self, exit: Exit, pos: u32) -> CResult<()> {
        let n = self.f().ctl.len();
        let target = self.f().ctl.iter().rposition(|c| match (c, exit) {
            (Ctl::Loop { .. }, Exit::Break(None) | Exit::Continue(None)) => true,
            (Ctl::Loop { labels, .. }, Exit::Break(Some(l)) | Exit::Continue(Some(l))) => labels.contains(&l),
            (Ctl::Block { is_switch, .. }, Exit::Break(None)) => *is_switch,
            (Ctl::Block { labels, .. }, Exit::Break(Some(l))) => labels.contains(&l),
            _ => false,
        });
        let is_break = matches!(exit, Exit::Break(_));
        let Some(target) = target else {
            let msg = match exit {
                Exit::Break(Some(l)) | Exit::Continue(Some(l)) => {
                    format!("Undefined label '{}'", self.heap.str_to_rust(l))
                }
                Exit::Break(None) => "Illegal break statement".to_owned(),
                _ => "Illegal continue statement: no surrounding iteration statement".to_owned(),
            };
            return self.fail(msg, pos);
        };
        for i in (target + 1..n).rev() {
            if self.leave(i, exit, None) {
                self.reenter(i);
                return Ok(());
            }
        }
        // Breaking out of a loop also abandons the iterator that drives it.
        let from = match &self.f().ctl[target] {
            Ctl::Loop { iter: true, .. } if is_break => {
                self.leave(target - 1, exit, None);
                target - 1
            }
            _ => target,
        };
        let j = self.emit(Op::Jmp(0));
        match &mut self.f().ctl[target] {
            Ctl::Loop { breaks, .. } | Ctl::Block { breaks, .. } if is_break => breaks.push(j),
            Ctl::Loop { continues, .. } => continues.push(j),
            _ => {}
        }
        self.reenter(from);
        Ok(())
    }

    /// Emits what is needed to transfer control out of control entry `i` and
    /// ends its protected range. Returns true when a `finally` block takes over.
    fn leave(&mut self, i: usize, exit: Exit, ret: Option<R>) -> bool {
        let here = self.pc();
        let ctl = &mut self.f().ctl[i];
        let is_finally = matches!(ctl, Ctl::Finally { .. });
        if let Some(region) = ctl.region().filter(|_| !is_finally) {
            if here > region.start {
                region.ranges.push((region.start, here));
            }
            region.start = usize::MAX;
        }
        match &mut self.f().ctl[i] {
            Ctl::Iter { base, is_async, .. } => {
                let (base, is_async) = (*base, *is_async);
                if is_async {
                    let t = self.tmp();
                    self.emit(Op::AsyncClose(t, base));
                    self.emit(Op::Await(t, t));
                    self.free_to(t as u32);
                } else {
                    self.emit(Op::IterClose(base));
                }
                false
            }
            Ctl::Finally { kind, val, exits, .. } => {
                let (kind, val) = (*kind, *val);
                let id = match exits.iter().position(|e| *e == exit) {
                    Some(k) => k,
                    None => {
                        exits.push(exit);
                        exits.len() - 1
                    }
                };
                if let Some(r) = ret.filter(|&r| r != val) {
                    self.emit(Op::Move(val, r));
                }
                self.emit(Op::Int(kind, id as i32 + 2));
                let j = self.emit(Op::Jmp(0));
                if let Ctl::Finally { jumps, .. } = &mut self.f().ctl[i] {
                    jumps.push(j);
                }
                true
            }
            _ => false,
        }
    }

    /// Resumes the protected ranges that [`Self::leave`] ended.
    fn reenter(&mut self, from: usize) {
        let here = self.pc();
        for c in &mut self.f().ctl[from..] {
            if let Some(region) = c.region().filter(|r| r.start == usize::MAX) {
                region.start = here;
            }
        }
    }

    /// Runs `body` with an iterator registered for closing, as destructuring needs.
    pub(super) fn with_iterator(&mut self, base: R, body: impl FnOnce(&mut Self) -> CResult<()>) -> CResult<()> {
        let start = self.pc();
        self.f().ctl.push(Ctl::Iter { base, is_async: false, region: Region::new(start) });
        body(self)?;
        self.end_iter_region();
        let Some(Ctl::Iter { region, .. }) = self.f().ctl.pop() else { return Ok(()) };
        self.emit(Op::IterClose(base));
        let skip = self.emit(Op::Jmp(0));
        self.close_on_throw(base, false, region.ranges);
        self.patch_here(vec![skip]);
        Ok(())
    }
}

/// An integer literal that fits an immediate operand.
pub(super) fn small_int(e: &Expr) -> Option<i16> {
    if let ExprKind::Num(n) = e.kind { small_num(n) } else { None }
}

pub(super) fn small_num(n: f64) -> Option<i16> {
    let fits = n.fract() == 0.0 && n.abs() < 32767.0 && (n != 0.0 || n.is_sign_positive());
    fits.then_some(n as i16)
}
