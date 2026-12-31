//! Expressions.

use super::stmt::{small_int, small_num};
use super::*;
use crate::bigint::BigInt;
use crate::numconv;

/// Whether evaluating the expression can assign to a local variable directly
/// (closures cannot: variables they assign to live in boxes).
pub(super) fn assigns(mut e: &Expr) -> bool {
    use ExprKind::*;
    loop {
        // Goes on with the first part, of which there can be long chains.
        e = match &e.kind {
            Binary(_, a, b) | Logical(_, a, b) if !assigns(b) => a,
            Call { callee, args, .. } if !args.iter().any(assigns) => callee,
            Member { object, .. } | Private { object, .. } => object,
            Index { object, index, .. } if !assigns(index) => object,
            Chain(a) => a,
            _ => break,
        };
    }
    match &e.kind {
        Assign(..) | AssignOp(..) | AssignLogical(..) | Update { .. } => true,
        Null | Bool(_) | Num(_) | Str(_) | BigInt(_) | RegExp(..) | Ident(_) | This | NewTarget | ImportMeta
        | Function(_) | SuperMember(_) => false,
        // Computed keys and `extends` clauses run inline, but are too rare to analyse.
        Class(_) => true,
        Template(t) => t.exprs.iter().any(assigns),
        TaggedTemplate(t) => assigns(&t.0) || t.1.exprs.iter().any(assigns),
        Array(l) => l.iter().flatten().any(assigns),
        Object(l) => l.iter().any(|p| match p {
            Property::Value(PropName::Computed(k), v) => assigns(k) || assigns(v),
            Property::Value(_, v) | Property::Spread(v) => assigns(v),
            Property::Method(PropName::Computed(k), _)
            | Property::Getter(PropName::Computed(k), _)
            | Property::Setter(PropName::Computed(k), _) => assigns(k),
            _ => false,
        }),
        Unary(_, a) | Spread(a) | Await(a) | YieldStar(a) | Import(a) | PrivateIn(_, a) | SuperIndex(a) => assigns(a),
        Yield(a) => a.as_deref().is_some_and(assigns),
        Cond(a, b, c) => assigns(a) || assigns(b) || assigns(c),
        New(callee, args) => assigns(callee) || args.iter().any(assigns),
        // Something inside has been found above.
        Binary(..) | Logical(..) | Call { .. } | Index { .. } => true,
        SuperCall(args) | Seq(args) => args.iter().any(assigns),
        Member { .. } | Private { .. } | Chain(_) => unreachable!("these go on above"),
    }
}

fn is_comparison(op: BinOp) -> bool {
    matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
}

/// `a op b` equals `b mirror(op) a`.
fn mirror(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        o => o,
    }
}

fn fold(op: BinOp, a: f64, b: f64) -> Option<f64> {
    Some(match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        BinOp::Shl => (numconv::to_int32(a) << (numconv::to_uint32(b) & 31)) as f64,
        BinOp::BitOr => (numconv::to_int32(a) | numconv::to_int32(b)) as f64,
        _ => return None,
    })
}

/// `a + b * c - d` as `+ b * c` and `- d`, the last first, and the value of `a`. Operations at the
/// beginning that only have literals are done already, and are part of the value.
///
/// Programs can have long chains, so nothing here calls itself for each operator.
fn chain(e: &Expr) -> (Vec<Step<'_>>, Option<f64>) {
    let (mut all, mut e) = (Vec::new(), e);
    while let ExprKind::Binary(op, a, b) = &e.kind {
        all.push(Step { op: *op, a, b, pos: e.pos });
        e = a;
    }
    let mut value = const_num(e);
    while let (Some(v), Some(s)) = (value, all.last()) {
        let Some(n) = const_num(s.b).and_then(|b| fold(s.op, v, b)) else { break };
        value = Some(n);
        all.pop();
    }
    (all, value)
}

struct Step<'a> {
    op: BinOp,
    a: &'a Expr,
    b: &'a Expr,
    pos: u32,
}

/// The value of an expression made of numeric literals only.
fn const_num(e: &Expr) -> Option<f64> {
    match &e.kind {
        ExprKind::Num(n) => Some(*n),
        ExprKind::Binary(..) => {
            let (chain, n) = chain(e);
            n.filter(|_| chain.is_empty())
        }
        ExprKind::Unary(UnaryOp::Neg, a) => const_num(a).map(|n| -n),
        _ => None,
    }
}

impl Compiler<'_> {
    /// Evaluates for side effects only.
    pub(super) fn discard(&mut self, e: &Expr) -> CResult<()> {
        let mark = self.mark();
        match &e.kind {
            ExprKind::Assign(p, v) if !matches!(**p, Pattern::Ident(..) | Pattern::Expr(_)) => {
                self.destructure(p, v, false)?
            }
            ExprKind::Update { inc, target, .. } => {
                self.update(*inc, true, target, None)?;
            }
            ExprKind::Seq(list) => list.iter().try_for_each(|e| self.discard(e))?,
            ExprKind::Logical(op, a, b) => {
                let mut skip = Vec::new();
                match op {
                    LogicalOp::And => self.branch(a, false, &mut skip)?,
                    LogicalOp::Or => self.branch(a, true, &mut skip)?,
                    LogicalOp::Nullish => {
                        let r = self.expr(a, None)?;
                        skip.push(self.emit(Op::JNotNullish(r, 0)));
                    }
                }
                self.free_to(mark);
                self.discard(b)?;
                self.patch_here(skip);
            }
            ExprKind::Cond(c, a, b) => {
                let mut to_else = Vec::new();
                self.branch(c, false, &mut to_else)?;
                self.free_to(mark);
                self.discard(a)?;
                let end = self.emit(Op::Jmp(0));
                self.patch_here(to_else);
                self.discard(b)?;
                self.patch_here(vec![end]);
            }
            _ => {
                self.expr(e, None)?;
            }
        }
        self.free_to(mark);
        Ok(())
    }

    /// Evaluates an operand that must survive the evaluation of `later`.
    fn operand(&mut self, e: &Expr, later: &[&Expr]) -> CResult<R> {
        let r = self.expr(e, None)?;
        if self.is_var_reg(r) && later.iter().any(|l| assigns(l)) {
            let t = self.tmp();
            self.emit(Op::Move(t, r));
            return Ok(t);
        }
        Ok(r)
    }

    /// Like `expr`, naming anonymous functions and classes.
    pub(super) fn expr_hint(&mut self, e: &Expr, want: Option<R>, hint: Option<Name>) -> CResult<R> {
        match &e.kind {
            ExprKind::Function(f) if hint.is_some() => self.function_expr(f, want, hint),
            ExprKind::Class(c) if hint.is_some() => self.class(c, want, hint),
            _ => self.expr(e, want),
        }
    }

    /// Compiles an expression. The result is in the returned register, which is
    /// `want` if given; otherwise it may be a variable's own register.
    pub(super) fn expr(&mut self, e: &Expr, want: Option<R>) -> CResult<R> {
        self.check_stack(e.pos)?;
        let mark = self.mark();
        let r = self.expr_inner(e, want)?;
        if want.is_some() {
            // What comes next may count on getting the register after this one.
            self.free_to(mark);
        }
        Ok(r)
    }

    fn expr_inner(&mut self, e: &Expr, want: Option<R>) -> CResult<R> {
        self.at(e.pos);
        Ok(match &e.kind {
            ExprKind::Null => {
                let d = self.dst(want);
                self.emit(Op::Null(d));
                d
            }
            ExprKind::Bool(b) => {
                let d = self.dst(want);
                self.emit(if *b { Op::True(d) } else { Op::False(d) });
                d
            }
            ExprKind::Num(n) => {
                let d = self.dst(want);
                self.load_const(d, Value::num(*n));
                d
            }
            ExprKind::Str(s) => {
                let d = self.dst(want);
                let s = self.heap.intern(*s);
                self.load_const(d, Value::string(s));
                d
            }
            ExprKind::BigInt(digits) => {
                let d = self.dst(want);
                let Some(b) = BigInt::parse(digits) else { return self.fail("Invalid BigInt literal", e.pos) };
                let v = self.heap.new_bigint(b);
                self.load_const(d, v);
                d
            }
            ExprKind::Template(t) => self.template(t, want)?,
            ExprKind::TaggedTemplate(t) => {
                let d = self.dst(want);
                let mark = self.mark();
                let base = self.callee(&t.0, false)?;
                let index = self.f().templates.len() as u16;
                let undefined = Value::UNDEFINED;
                let parts = t.1.quasis.iter().map(|(c, r)| (c.map_or(undefined, Value::string), *r)).collect();
                self.f().templates.push(TemplateData { parts, object: Cell::new(undefined) });
                let r = self.tmp();
                self.emit(Op::Template(r, index));
                for a in &t.1.exprs {
                    let r = self.tmp();
                    self.expr(a, Some(r))?;
                }
                self.at(e.pos);
                let pc = self.emit(Op::CallThis(d, base, t.1.exprs.len() as u16 + 1));
                self.span(pc, &t.0);
                self.free_to(mark);
                d
            }
            ExprKind::RegExp(source, flags) => {
                let d = self.dst(want);
                let index = self.f().regexes.len() as u16;
                self.f().regexes.push(RegexLit { source: *source, flags: *flags, compiled: Default::default() });
                self.emit(Op::Regex(d, index));
                d
            }
            ExprKind::Ident(n) => {
                let special = matches!(*n, names::UNDEFINED | names::NAN | names::INFINITY);
                if special && self.resolve(*n).loc == Loc::Global {
                    let d = self.dst(want);
                    match *n {
                        names::UNDEFINED => {
                            self.emit(Op::Undef(d));
                        }
                        names::NAN => self.load_const(d, Value::NAN),
                        _ => self.load_const(d, Value::double(f64::INFINITY)),
                    }
                    return Ok(d);
                }
                self.load(*n, want)
            }
            ExprKind::This => {
                if self.f().derived_this {
                    self.emit(Op::CheckThis);
                }
                match want {
                    Some(w) => {
                        self.emit(Op::Move(w, 0));
                        w
                    }
                    None => 0,
                }
            }
            ExprKind::NewTarget => self.load(names::NEW_TARGET, want),
            ExprKind::ImportMeta => {
                let d = self.dst(want);
                self.emit(Op::ImportMeta(d));
                d
            }
            ExprKind::Array(list) => self.array(list, want)?,
            ExprKind::Object(props) => self.object(props, want)?,
            ExprKind::Function(f) => self.function_expr(f, want, None)?,
            ExprKind::Class(c) => self.class(c, want, None)?,
            ExprKind::Unary(op, a) => self.unary(*op, a, e, want)?,
            ExprKind::Update { inc, prefix, target } => self.update(*inc, *prefix, target, want)?,
            ExprKind::Binary(..) => self.binary(e, want)?,
            ExprKind::Logical(op, a, b) => {
                let d = self.scratch(want);
                self.expr(a, Some(d))?;
                let j = self.emit(match op {
                    LogicalOp::And => Op::JFalse(d, 0),
                    LogicalOp::Or => Op::JTrue(d, 0),
                    LogicalOp::Nullish => Op::JNotNullish(d, 0),
                });
                self.expr(b, Some(d))?;
                self.patch_here(vec![j]);
                self.finish(d, want)
            }
            ExprKind::Assign(p, v) => self.assign(p, v, want)?,
            ExprKind::AssignOp(op, target, v) => self.assign_op(*op, target, v, e, want)?,
            ExprKind::AssignLogical(op, target, v) => self.assign_logical(*op, target, v, want)?,
            ExprKind::Cond(c, a, b) => {
                let d = self.dst(want);
                let mark = self.mark();
                let mut to_else = Vec::new();
                self.branch(c, false, &mut to_else)?;
                self.free_to(mark);
                self.expr(a, Some(d))?;
                let end = self.emit(Op::Jmp(0));
                self.patch_here(to_else);
                self.expr(b, Some(d))?;
                self.patch_here(vec![end]);
                self.free_to(mark);
                d
            }
            ExprKind::Call { callee, args, optional } => self.call(callee, args, *optional, e, want)?,
            ExprKind::New(callee, args) => {
                let d = self.dst(want);
                let mark = self.mark();
                let base = self.tmp();
                self.expr(callee, Some(base))?;
                self.tmp();
                match self.arguments(args)? {
                    Some(n) => {
                        self.at(e.pos);
                        let pc = self.emit(Op::New(d, base, n));
                        self.span(pc, callee);
                    }
                    None => {
                        self.at(e.pos);
                        let pc = self.emit(Op::NewSpread(d, base, base + 2));
                        self.span(pc, callee);
                    }
                }
                self.free_to(mark);
                d
            }
            ExprKind::SuperCall(args) => {
                let d = self.dst(want);
                let mark = self.mark();
                let base = self.tmp();
                self.load(names::CALLEE, Some(base));
                let nt = self.tmp();
                self.load(names::NEW_TARGET, Some(nt));
                let t = self.tmp();
                self.free_to(t as u32);
                match self.arguments(args)? {
                    Some(n) => {
                        self.at(e.pos);
                        self.emit(Op::SuperCall(t, base, n));
                    }
                    None => {
                        self.at(e.pos);
                        self.emit(Op::SuperSpread(t, base, base + 2));
                    }
                }
                self.emit(Op::BindThis(t));
                let ctor = self.load(names::CALLEE, None);
                self.emit(Op::RunFields(ctor));
                self.emit(Op::Move(d, 0));
                self.free_to(mark);
                d
            }
            ExprKind::Member { object, name, optional } => {
                let d = self.dst(want);
                let mark = self.mark();
                let o = self.expr(object, None)?;
                self.short_circuit(*optional, o);
                self.at(e.pos);
                let pc = self.get_named(d, o, *name);
                self.span(pc, object);
                self.free_to(mark);
                d
            }
            ExprKind::Index { object, index, optional } => {
                let d = self.dst(want);
                let mark = self.mark();
                let o = self.operand(object, &[index])?;
                self.short_circuit(*optional, o);
                let k = self.expr(index, None)?;
                self.at(e.pos);
                let pc = self.emit(Op::GetElem(d, o, k));
                self.span(pc, object);
                self.free_to(mark);
                d
            }
            ExprKind::Private { object, name, optional } => {
                let d = self.dst(want);
                let mark = self.mark();
                let o = self.expr(object, None)?;
                self.short_circuit(*optional, o);
                let key = self.private_key(*name, e.pos)?;
                let c = self.cache(key);
                self.at(e.pos);
                self.emit(Op::GetPriv(d, o, c));
                self.free_to(mark);
                d
            }
            ExprKind::SuperMember(_) | ExprKind::SuperIndex(_) => {
                let d = self.scratch(want);
                let mark = self.mark();
                self.this_checked();
                let k = self.tmp();
                self.super_key(e, k)?;
                self.load(names::HOME, Some(d));
                self.at(e.pos);
                self.emit(Op::GetSuper(d, k));
                self.free_to(mark);
                self.finish(d, want)
            }
            ExprKind::Chain(inner) => {
                let d = self.dst(want);
                self.f().chains.push(Vec::new());
                self.expr(inner, Some(d))?;
                let jumps = self.f().chains.pop().unwrap_or_default();
                if !jumps.is_empty() {
                    let end = self.emit(Op::Jmp(0));
                    self.patch_here(jumps);
                    self.emit(Op::Undef(d));
                    self.patch_here(vec![end]);
                }
                d
            }
            ExprKind::PrivateIn(name, object) => {
                let d = self.dst(want);
                let mark = self.mark();
                let o = self.expr(object, None)?;
                let key = self.private_key(*name, e.pos)?;
                let c = self.cache(key);
                self.emit(Op::HasPriv(d, o, c));
                self.free_to(mark);
                d
            }
            ExprKind::Seq(list) => {
                let Some((last, init)) = list.split_last() else { return self.fail("Empty expression", e.pos) };
                for e in init {
                    self.discard(e)?;
                }
                self.expr(last, want)?
            }
            ExprKind::Spread(_) => return self.fail("Unexpected token '...'", e.pos),
            ExprKind::Yield(value) => {
                let d = self.dst(want);
                let mark = self.mark();
                let t = self.tmp();
                match value {
                    Some(v) => {
                        self.expr(v, Some(t))?;
                    }
                    None => {
                        self.emit(Op::Undef(t));
                    }
                }
                self.at(e.pos);
                let is_async = self.f().is_async;
                if is_async {
                    self.emit(Op::Await(t, t));
                }
                self.emit(Op::Yield(t, t));
                // Resumed by `return()`: unwind through enclosing `finally`s.
                let mode = self.f().mode_reg;
                let resumed = self.emit(Op::JSNeI(mode, 2, 0));
                if is_async {
                    self.emit(Op::Await(t, t));
                }
                self.emit_return(t);
                self.patch_here(vec![resumed]);
                self.emit(Op::Move(d, t));
                self.free_to(mark);
                d
            }
            ExprKind::YieldStar(value) => self.yield_star(value, e.pos, want)?,
            ExprKind::Await(value) => {
                let d = self.dst(want);
                let mark = self.mark();
                let r = self.expr(value, None)?;
                self.at(e.pos);
                self.emit(Op::Await(d, r));
                self.free_to(mark);
                d
            }
            ExprKind::Import(spec) => {
                let d = self.dst(want);
                let mark = self.mark();
                let r = self.expr(spec, None)?;
                self.at(e.pos);
                self.emit(Op::ImportCall(d, r));
                self.free_to(mark);
                d
            }
        })
    }

    fn yield_star(&mut self, value: &Expr, pos: u32, want: Option<R>) -> CResult<R> {
        let d = self.dst(want);
        let mark = self.mark();
        let base = self.tmp();
        self.tmp();
        let val = self.tmp();
        let src = self.expr(value, None)?;
        self.at(pos);
        let is_async = self.f().is_async;
        self.emit(if is_async { Op::GetAsyncIter(base, src) } else { Op::GetIter(base, src) });
        let mode = self.f().mode_reg;
        self.emit(Op::Undef(val));
        self.emit(Op::Int(mode, 0));
        let start = self.pc();
        self.emit(Op::Delegate(val, base, val));
        if is_async {
            self.emit(Op::Await(val, val));
        }
        let done = self.emit(Op::IterResult(val, val, 0));
        let y = self.pc();
        self.emit(Op::Yield(val, val));
        // `throw()` surfaces as an exception here; pass it on to the delegate.
        let end = self.pc();
        let back = self.emit(Op::Jmp(0));
        self.patch(back, start);
        self.f().handlers.push(Handler { start: y as u32, end: end as u32, target: end as u32, reg: val });
        self.patch_here(vec![done]);
        let finished = self.emit(Op::JSNeI(mode, 2, 0));
        self.emit_return(val);
        self.patch_here(vec![finished]);
        self.emit(Op::Move(d, val));
        self.free_to(mark);
        Ok(d)
    }

    /// Reads a named property. Returns the pc of the instruction.
    pub(super) fn get_named(&mut self, dst: R, obj: R, name: Name) -> usize {
        if name == names::LENGTH {
            return self.emit(Op::GetLen(dst, obj));
        }
        let c = self.name_cache(name);
        self.emit(Op::GetProp(dst, obj, c))
    }

    /// For `?.`: leaves the enclosing chain if the value is nullish.
    fn short_circuit(&mut self, optional: bool, r: R) {
        if optional {
            let j = self.emit(Op::JNullish(r, 0));
            if let Some(c) = self.f().chains.last_mut() {
                c.push(j);
            }
        }
    }

    fn this_checked(&mut self) {
        if self.f().derived_this {
            self.emit(Op::CheckThis);
        }
    }

    fn super_key(&mut self, e: &Expr, dst: R) -> CResult<()> {
        match &e.kind {
            ExprKind::SuperMember(n) => self.load_const(dst, Value::string(*n)),
            ExprKind::SuperIndex(k) => {
                self.expr(k, Some(dst))?;
            }
            _ => unreachable!("not a super reference"),
        }
        Ok(())
    }

    fn template(&mut self, t: &TemplateLit, want: Option<R>) -> CResult<R> {
        let d = self.dst(want);
        if t.exprs.is_empty() {
            let s = t.quasis.first().and_then(|q| q.0).unwrap_or(names::EMPTY);
            let s = self.heap.intern(s);
            self.load_const(d, Value::string(s));
            return Ok(d);
        }
        let mark = self.mark();
        let mut count = 0u16;
        let base = self.mark() as R;
        for (i, (cooked, _)) in t.quasis.iter().enumerate() {
            if let Some(s) = cooked.filter(|s| !self.heap[*s].is_empty()) {
                let r = self.tmp();
                let s = self.heap.intern(s);
                self.load_const(r, Value::string(s));
                count += 1;
            }
            if let Some(e) = t.exprs.get(i) {
                let r = self.tmp();
                self.expr(e, Some(r))?;
                count += 1;
            }
        }
        self.emit(Op::Concat(d, base, count));
        self.free_to(mark);
        Ok(d)
    }

    /// The value of a literal that can live in a constant array.
    fn literal_value(&mut self, e: &Expr) -> Option<Value> {
        Some(match &e.kind {
            ExprKind::Null => Value::NULL,
            ExprKind::Bool(b) => Value::bool(*b),
            ExprKind::Str(s) => Value::string(self.heap.intern(*s)),
            _ => Value::num(const_num(e)?),
        })
    }

    fn array(&mut self, list: &[Option<Expr>], want: Option<R>) -> CResult<R> {
        let d = self.scratch(want);
        if !list.is_empty() {
            let mut values = Vec::with_capacity(list.len());
            for e in list {
                match e.as_ref().map(|e| self.literal_value(e)) {
                    Some(Some(v)) => values.push(v),
                    _ => break,
                }
            }
            if values.len() == list.len() {
                let i = self.f().const_arrays.len() as u16;
                self.f().const_arrays.push(values);
                self.emit(Op::ArrConst(d, i));
                return Ok(self.finish(d, want));
            }
        }
        const CHUNK: usize = 64;
        let mark = self.mark();
        let mut created = false;
        let mut run = 0u16;
        let base = self.mark() as R;
        let flush = |c: &mut Self, created: &mut bool, run: &mut u16| {
            if !*created {
                c.emit(Op::NewArr(d, base, *run));
                *created = true;
            } else if *run == 1 {
                c.emit(Op::ArrPush(d, base));
            } else if *run > 1 {
                c.emit(Op::ArrAppend(d, base, *run));
            }
            *run = 0;
            c.free_to(mark);
        };
        for e in list {
            match e {
                None => {
                    flush(self, &mut created, &mut run);
                    self.emit(Op::ArrHole(d));
                }
                Some(Expr { kind: ExprKind::Spread(inner), .. }) => {
                    flush(self, &mut created, &mut run);
                    let r = self.expr(inner, None)?;
                    self.at(inner.pos);
                    let pc = self.emit(Op::ArrSpread(d, r));
                    self.span(pc, inner);
                    self.free_to(mark);
                }
                Some(e) => {
                    let r = self.tmp();
                    self.expr(e, Some(r))?;
                    run += 1;
                    if run as usize == CHUNK {
                        flush(self, &mut created, &mut run);
                    }
                }
            }
        }
        if run > 0 || !created {
            flush(self, &mut created, &mut run);
        }
        self.free_to(mark);
        Ok(self.finish(d, want))
    }

    fn uses_super(f: &Function) -> bool {
        f.scope.vars.iter().any(|v| v.name == names::HOME && v.kind == VarKind::Pseudo)
    }

    /// Compiles the method and, if it uses `super`, links it to `home`.
    pub(super) fn method(&mut self, f: &Function, name: Name, dst: R, home: Option<R>) -> CResult<()> {
        self.function_expr(f, Some(dst), Some(name))?;
        if let Some(h) = home.filter(|_| Self::uses_super(f)) {
            self.emit(Op::SetHome(dst, h));
        }
        Ok(())
    }

    fn object(&mut self, props: &[Property], want: Option<R>) -> CResult<R> {
        let d = self.scratch(want);
        let mark = self.mark();
        // The leading run of plain, distinct names becomes a single instruction.
        let mut keys: Vec<NameKey> = Vec::new();
        let mut supers = Vec::new();
        let base = self.mark() as R;
        let mut done = 0;
        for p in props.iter().take(64) {
            let name = match p {
                Property::Value(PropName::Name(n), v)
                    if *n != names::PROTO || matches!(v.kind, ExprKind::Ident(names::PROTO)) =>
                {
                    *n
                }
                Property::Method(PropName::Name(n), _) => *n,
                _ => break,
            };
            let key = NameKey::from_interned(self.heap.intern(name));
            if keys.contains(&key) {
                break;
            }
            keys.push(key);
            let r = self.tmp();
            match p {
                Property::Value(_, v) => {
                    self.expr_hint(v, Some(r), Some(name))?;
                }
                Property::Method(_, f) => {
                    self.method(f, name, r, None)?;
                    if Self::uses_super(f) {
                        supers.push(r);
                    }
                }
                _ => {}
            }
            done += 1;
        }
        if keys.is_empty() {
            self.emit(Op::NewObj(d));
        } else {
            let i = self.f().literals.len() as u16;
            let count = keys.len() as u16;
            self.f().literals.push(Literal { keys, shape: Cell::new(PropCache::EMPTY) });
            self.emit(Op::ObjLit(d, base, i));
            debug_assert!(count > 0);
            for r in supers {
                self.emit(Op::SetHome(r, d));
            }
        }
        self.free_to(mark);
        for p in &props[done..] {
            let mark = self.mark();
            match p {
                Property::Value(PropName::Name(names::PROTO), v)
                    if !matches!(v.kind, ExprKind::Ident(names::PROTO)) =>
                {
                    let r = self.expr(v, None)?;
                    self.emit(Op::SetLitProto(d, r));
                }
                Property::Value(PropName::Name(n), v) => {
                    let r = self.expr_hint(v, None, Some(*n))?;
                    let c = self.name_cache(*n);
                    self.emit(Op::DefProp(d, c, r));
                }
                Property::Value(k, v) => {
                    let kr = self.prop_key(k)?;
                    let r = self.tmp();
                    self.expr_hint(v, Some(r), Some(names::EMPTY))?;
                    self.name_from_key(v, r, kr);
                    self.emit(Op::DefElem(d, kr, r));
                }
                Property::Method(k, f) => {
                    let kr = self.prop_key(k)?;
                    let r = self.tmp();
                    self.method(f, Self::static_name(k), r, Some(d))?;
                    if matches!(k, PropName::Computed(_) | PropName::Index(_)) {
                        self.emit(Op::SetFnName(r, kr, 0));
                    }
                    self.emit(Op::DefElem(d, kr, r));
                }
                Property::Getter(k, f) | Property::Setter(k, f) => {
                    let getter = matches!(p, Property::Getter(..));
                    let kr = self.prop_key(k)?;
                    let r = self.tmp();
                    self.method(f, names::EMPTY, r, Some(d))?;
                    self.emit(Op::SetFnName(r, kr, if getter { 1 } else { 2 }));
                    self.emit(if getter { Op::DefGetE(d, kr, r) } else { Op::DefSetE(d, kr, r) });
                }
                Property::Spread(v) => {
                    let r = self.expr(v, None)?;
                    self.at(v.pos);
                    self.emit(Op::CopyProps(d, r));
                }
                Property::CoverInit(_, pos, _) => {
                    return self.fail("Invalid shorthand property initializer", *pos);
                }
            }
            self.free_to(mark);
        }
        Ok(self.finish(d, want))
    }

    pub(super) fn static_name(k: &PropName) -> Name {
        match k {
            PropName::Name(n) | PropName::Private(n) => *n,
            _ => names::EMPTY,
        }
    }

    /// Loads a property key into a temporary.
    pub(super) fn prop_key(&mut self, k: &PropName) -> CResult<R> {
        let r = self.tmp();
        match k {
            PropName::Name(n) => self.load_const(r, Value::string(*n)),
            PropName::Index(i) => self.load_const(r, Value::uint(*i)),
            PropName::Computed(e) => {
                self.expr(e, Some(r))?;
                self.emit(Op::ToKey(r, r));
            }
            PropName::Private(n) => {
                let pos = self.f().pos;
                let key = self.private_key(*n, pos)?;
                self.load_const(r, key.to_value());
            }
        }
        Ok(r)
    }

    /// Names an anonymous function after a key only known at run time.
    pub(super) fn name_from_key(&mut self, v: &Expr, func: R, key: R) {
        let anonymous = match &v.kind {
            ExprKind::Function(f) => f.name.is_none(),
            ExprKind::Class(c) => c.name.is_none(),
            _ => false,
        };
        if anonymous {
            self.emit(Op::SetFnName(func, key, 0));
        }
    }

    // ---- calls ---------------------------------------------------------

    /// Compiles arguments into consecutive registers. `None` means a spread was
    /// involved and a single register now holds an array of them all.
    fn arguments(&mut self, args: &[Expr]) -> CResult<Option<u16>> {
        if args.iter().any(|a| matches!(a.kind, ExprKind::Spread(_))) || args.len() > 200 {
            let r = self.tmp();
            let base = self.mark() as R;
            self.emit(Op::NewArr(r, base, 0));
            for a in args {
                let mark = self.mark();
                if let ExprKind::Spread(inner) = &a.kind {
                    let v = self.expr(inner, None)?;
                    self.at(inner.pos);
                    let pc = self.emit(Op::ArrSpread(r, v));
                    self.span(pc, inner);
                } else {
                    let v = self.expr(a, None)?;
                    self.emit(Op::ArrPush(r, v));
                }
                self.free_to(mark);
            }
            return Ok(None);
        }
        for a in args {
            let r = self.tmp();
            self.expr(a, Some(r))?;
        }
        Ok(Some(args.len() as u16))
    }

    /// Loads a callee and its `this` value into two fresh registers. `this` is
    /// written only if there is one, or if `plain_ok` is false.
    fn callee_pair(&mut self, e: &Expr, base: R) -> CResult<bool> {
        let this = base + 1;
        self.at(e.pos);
        match &e.kind {
            ExprKind::Member { object, name, optional } => {
                let mark = self.mark();
                let o = self.expr(object, None)?;
                self.short_circuit(*optional, o);
                // Point at the method name, which is what a reader looks for.
                self.at(e.end - (self.heap[*name].len() as u32).min(e.end - e.pos));
                let c = self.name_cache(*name);
                let pc = self.emit(Op::GetMethod(base, o, c));
                self.span(pc, object);
                self.free_to(mark);
            }
            ExprKind::Index { object, index, optional } => {
                self.expr(object, Some(this))?;
                self.short_circuit(*optional, this);
                let mark = self.mark();
                let k = self.expr(index, None)?;
                self.at(e.pos);
                let pc = self.emit(Op::GetElem(base, this, k));
                self.span(pc, object);
                self.free_to(mark);
            }
            ExprKind::Private { object, name, optional } => {
                self.expr(object, Some(this))?;
                self.short_circuit(*optional, this);
                let key = self.private_key(*name, e.pos)?;
                let c = self.cache(key);
                self.emit(Op::GetPriv(base, this, c));
            }
            ExprKind::SuperMember(_) | ExprKind::SuperIndex(_) => {
                self.this_checked();
                let mark = self.mark();
                let k = self.tmp();
                self.super_key(e, k)?;
                self.load(names::HOME, Some(base));
                self.at(e.pos);
                self.emit(Op::GetSuper(base, k));
                self.emit(Op::Move(this, 0));
                self.free_to(mark);
            }
            ExprKind::Chain(inner) => {
                self.f().chains.push(Vec::new());
                let has_this = self.callee_pair(inner, base)?;
                if !has_this {
                    self.emit(Op::Undef(this));
                }
                let jumps = self.f().chains.pop().unwrap_or_default();
                let end = self.emit(Op::Jmp(0));
                self.patch_here(jumps);
                self.emit(Op::Undef(base));
                self.emit(Op::Undef(this));
                self.patch_here(vec![end]);
            }
            _ => {
                self.expr(e, Some(base))?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Like [`Self::callee_pair`] with `this` always set; returns the base register.
    fn callee(&mut self, e: &Expr, optional: bool) -> CResult<R> {
        let base = self.tmp();
        let this = self.tmp();
        if !self.callee_pair(e, base)? {
            self.emit(Op::Undef(this));
        }
        self.short_circuit(optional, base);
        Ok(base)
    }

    fn call(&mut self, callee: &Expr, args: &[Expr], optional: bool, e: &Expr, want: Option<R>) -> CResult<R> {
        let d = self.dst(want);
        let mark = self.mark();
        let base = self.tmp();
        let this = self.tmp();
        let has_this = self.callee_pair(callee, base)?;
        self.short_circuit(optional, base);
        let pos = match &callee.kind {
            ExprKind::Member { name, .. } => callee.end - (self.heap[*name].len() as u32).min(callee.end - callee.pos),
            _ => e.pos,
        };
        let pc = match self.arguments(args)? {
            Some(n) => {
                self.at(pos);
                self.emit(if has_this { Op::CallThis(d, base, n) } else { Op::Call(d, base, n) })
            }
            None => {
                if !has_this {
                    self.emit(Op::Undef(this));
                }
                self.at(pos);
                self.emit(Op::CallSpread(d, base, base + 2))
            }
        };
        self.span(pc, callee);
        self.free_to(mark);
        Ok(d)
    }

    // ---- operators -----------------------------------------------------

    fn unary(&mut self, op: UnaryOp, a: &Expr, e: &Expr, want: Option<R>) -> CResult<R> {
        let d = self.dst(want);
        let mark = self.mark();
        match op {
            UnaryOp::Void => {
                self.discard(a)?;
                self.emit(Op::Undef(d));
            }
            UnaryOp::TypeOf => {
                if let ExprKind::Ident(n) = &a.kind {
                    if self.resolve(*n).loc == Loc::Global && *n != names::UNDEFINED {
                        let c = self.name_cache(*n);
                        self.emit(Op::TypeofGlobal(d, c));
                        return Ok(d);
                    }
                }
                let r = self.expr(a, None)?;
                self.emit(Op::TypeOf(d, r));
            }
            UnaryOp::Delete => self.delete(a, d)?,
            _ => {
                let r = self.expr(a, None)?;
                self.at(e.pos);
                self.emit(match op {
                    UnaryOp::Neg => Op::Neg(d, r),
                    UnaryOp::Plus => Op::ToNum(d, r),
                    UnaryOp::Not => Op::Not(d, r),
                    _ => Op::BitNot(d, r),
                });
            }
        }
        self.free_to(mark);
        Ok(d)
    }

    fn delete(&mut self, a: &Expr, d: R) -> CResult<()> {
        match &a.kind {
            ExprKind::Member { object, name, optional } => {
                let o = self.expr(object, None)?;
                self.short_circuit(*optional, o);
                let c = self.name_cache(*name);
                self.at(a.pos);
                self.emit(Op::DelProp(d, o, c));
            }
            ExprKind::Index { object, index, optional } => {
                let o = self.operand(object, &[index])?;
                self.short_circuit(*optional, o);
                let k = self.expr(index, None)?;
                self.at(a.pos);
                self.emit(Op::DelElem(d, o, k));
            }
            ExprKind::Chain(inner) => {
                self.f().chains.push(Vec::new());
                self.delete(inner, d)?;
                let jumps = self.f().chains.pop().unwrap_or_default();
                let end = self.emit(Op::Jmp(0));
                self.patch_here(jumps);
                self.emit(Op::True(d));
                self.patch_here(vec![end]);
            }
            ExprKind::SuperMember(_) | ExprKind::SuperIndex(_) => {
                return self.fail("Unsupported reference to 'super'", a.pos);
            }
            _ => {
                self.discard(a)?;
                self.emit(Op::True(d));
            }
        }
        Ok(())
    }

    fn binary(&mut self, e: &Expr, want: Option<R>) -> CResult<R> {
        let d = self.dst(want);
        let mark = self.mark();
        let (mut steps, value) = chain(e);
        let Some(first) = steps.pop() else {
            self.load_const(d, Value::num(value.unwrap_or(f64::NAN)));
            return Ok(d);
        };
        // The results on the way to the last one.
        let between = if steps.is_empty() { d } else { self.tmp() };
        let inner = self.mark();
        let commutes = matches!(first.op, BinOp::Mul | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor);
        match (value, value.filter(|_| commutes).and_then(small_num).and_then(|i| Self::immediate(first.op, i))) {
            (_, Some(f)) => {
                let l = self.operand(first.b, &[])?;
                self.at(first.pos);
                self.emit(f(between, l));
            }
            (Some(v), None) => {
                let l = self.tmp();
                self.load_const(l, Value::num(v));
                self.step(first.op, between, l, first.b, first.pos)?;
            }
            (None, None) => {
                let l = self.operand(first.a, &[first.b])?;
                self.step(first.op, between, l, first.b, first.pos)?;
            }
        }
        self.free_to(inner);
        while let Some(s) = steps.pop() {
            let to = if steps.is_empty() { d } else { between };
            self.step(s.op, to, between, s.b, s.pos)?;
            self.free_to(inner);
        }
        self.free_to(mark);
        Ok(d)
    }

    /// One operation, for which the left side is there already.
    fn step(&mut self, op: BinOp, d: R, l: R, right: &Expr, pos: u32) -> CResult<()> {
        if let Some(f) = small_int(right).and_then(|i| Self::immediate(op, i)) {
            self.at(pos);
            self.emit(f(d, l));
            return Ok(());
        }
        let r = self.expr(right, None)?;
        self.at(pos);
        let pc = self.emit_binary(op, d, l, r);
        if op == BinOp::InstanceOf || op == BinOp::In {
            self.span(pc, right);
        }
        Ok(())
    }

    fn emit_binary(&mut self, op: BinOp, d: R, a: R, b: R) -> usize {
        self.emit(match op {
            BinOp::Add => Op::Add(d, a, b),
            BinOp::Sub => Op::Sub(d, a, b),
            BinOp::Mul => Op::Mul(d, a, b),
            BinOp::Div => Op::Div(d, a, b),
            BinOp::Mod => Op::Mod(d, a, b),
            BinOp::Exp => Op::Exp(d, a, b),
            BinOp::BitAnd => Op::BitAnd(d, a, b),
            BinOp::BitOr => Op::BitOr(d, a, b),
            BinOp::BitXor => Op::BitXor(d, a, b),
            BinOp::Shl => Op::Shl(d, a, b),
            BinOp::Shr => Op::Shr(d, a, b),
            BinOp::UShr => Op::UShr(d, a, b),
            BinOp::Eq => Op::Eq(d, a, b),
            BinOp::Ne => Op::Ne(d, a, b),
            BinOp::SEq => Op::SEq(d, a, b),
            BinOp::SNe => Op::SNe(d, a, b),
            BinOp::Lt => Op::Lt(d, a, b),
            BinOp::Le => Op::Le(d, a, b),
            BinOp::Gt => Op::Gt(d, a, b),
            BinOp::Ge => Op::Ge(d, a, b),
            BinOp::InstanceOf => Op::InstanceOf(d, a, b),
            BinOp::In => Op::In(d, a, b),
        })
    }

    fn is_undefined(&mut self, e: &Expr) -> bool {
        matches!(e.kind, ExprKind::Ident(names::UNDEFINED)) && self.resolve(names::UNDEFINED).loc == Loc::Global
    }

    /// Jumps if the truthiness of `e` equals `when`, otherwise falls through.
    /// The jumps are added to `jumps` for the caller to patch.
    pub(super) fn branch(&mut self, e: &Expr, when: bool, jumps: &mut Vec<usize>) -> CResult<()> {
        self.check_stack(e.pos)?;
        let mark = self.mark();
        match &e.kind {
            ExprKind::Bool(b) => {
                if *b == when {
                    jumps.push(self.emit(Op::Jmp(0)));
                }
            }
            ExprKind::Unary(UnaryOp::Not, a) => self.branch(a, !when, jumps)?,
            ExprKind::Logical(op @ (LogicalOp::And | LogicalOp::Or), a, b) => {
                if (*op == LogicalOp::And) != when {
                    // Either side alone decides.
                    self.branch(a, when, jumps)?;
                    self.branch(b, when, jumps)?;
                } else {
                    let mut skip = Vec::new();
                    self.branch(a, !when, &mut skip)?;
                    self.branch(b, when, jumps)?;
                    self.patch_here(skip);
                }
            }
            ExprKind::Binary(op, a, b) if is_comparison(*op) => {
                let (op, a, b) = if small_int(a).is_some() { (mirror(*op), b, a) } else { (*op, a, b) };
                let l = self.operand(a, &[b])?;
                let j = if let Some(i) = small_int(b) {
                    match (op, when) {
                        (BinOp::Lt, true) => Op::JLtI(l, i, 0),
                        (BinOp::Lt, false) => Op::JNLtI(l, i, 0),
                        (BinOp::Le, true) => Op::JLeI(l, i, 0),
                        (BinOp::Le, false) => Op::JNLeI(l, i, 0),
                        (BinOp::Gt, true) => Op::JGtI(l, i, 0),
                        (BinOp::Gt, false) => Op::JNGtI(l, i, 0),
                        (_, true) => Op::JGeI(l, i, 0),
                        (_, false) => Op::JNGeI(l, i, 0),
                    }
                } else {
                    let r = self.expr(b, None)?;
                    match (op, when) {
                        (BinOp::Lt, true) => Op::JLt(l, r, 0),
                        (BinOp::Lt, false) => Op::JNLt(l, r, 0),
                        (BinOp::Le, true) => Op::JLe(l, r, 0),
                        (BinOp::Le, false) => Op::JNLe(l, r, 0),
                        (BinOp::Gt, true) => Op::JGt(l, r, 0),
                        (BinOp::Gt, false) => Op::JNGt(l, r, 0),
                        (_, true) => Op::JGe(l, r, 0),
                        (_, false) => Op::JNGe(l, r, 0),
                    }
                };
                self.at(e.pos);
                jumps.push(self.emit(j));
            }
            ExprKind::Binary(op @ (BinOp::SEq | BinOp::SNe), a, b) => {
                let equal = (*op == BinOp::SEq) == when;
                let (a, b) = if small_int(a).is_some() || self.is_undefined(a) { (b, a) } else { (a, b) };
                let l = self.operand(a, &[b])?;
                let j = if self.is_undefined(b) {
                    if equal { Op::JUndef(l, 0) } else { Op::JNotUndef(l, 0) }
                } else if let Some(i) = small_int(b) {
                    if equal { Op::JSEqI(l, i, 0) } else { Op::JSNeI(l, i, 0) }
                } else {
                    let r = self.expr(b, None)?;
                    if equal { Op::JSEq(l, r, 0) } else { Op::JSNe(l, r, 0) }
                };
                jumps.push(self.emit(j));
            }
            ExprKind::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b)
                if matches!(a.kind, ExprKind::Null) || matches!(b.kind, ExprKind::Null) || self.is_undefined(b) =>
            {
                let equal = (*op == BinOp::Eq) == when;
                let v = if matches!(a.kind, ExprKind::Null) { b } else { a };
                let r = self.expr(v, None)?;
                jumps.push(self.emit(if equal { Op::JNullish(r, 0) } else { Op::JNotNullish(r, 0) }));
            }
            _ => {
                let r = self.expr(e, None)?;
                jumps.push(self.emit(if when { Op::JTrue(r, 0) } else { Op::JFalse(r, 0) }));
            }
        }
        self.free_to(mark);
        Ok(())
    }

    // ---- assignment ----------------------------------------------------

    /// Stores a register to a property reference.
    pub(super) fn assign_to(&mut self, target: &Expr, val: R) -> CResult<()> {
        let mark = self.mark();
        match &target.kind {
            ExprKind::Ident(n) => {
                let b = self.resolve(*n);
                self.store(*n, b, val, false);
            }
            ExprKind::Member { object, name, .. } => {
                let o = self.expr(object, None)?;
                self.set_named(o, *name, val, target);
            }
            ExprKind::Index { object, index, .. } => {
                let o = self.operand(object, &[index])?;
                let k = self.expr(index, None)?;
                self.at(target.pos);
                let pc = self.emit(Op::SetElem(o, k, val));
                self.span(pc, object);
            }
            ExprKind::Private { object, name, .. } => {
                let o = self.expr(object, None)?;
                let key = self.private_key(*name, target.pos)?;
                let c = self.cache(key);
                self.at(target.pos);
                self.emit(Op::SetPriv(o, c, val));
            }
            ExprKind::SuperMember(_) | ExprKind::SuperIndex(_) => {
                self.this_checked();
                let base = self.tmp();
                self.load(names::HOME, Some(base));
                let k = self.tmp();
                self.super_key(target, k)?;
                let v = self.tmp();
                self.emit(Op::Move(v, val));
                self.at(target.pos);
                self.emit(Op::SetSuper(base));
            }
            _ => return self.fail("Invalid left-hand side in assignment", target.pos),
        }
        self.free_to(mark);
        Ok(())
    }

    fn set_named(&mut self, o: R, name: Name, val: R, target: &Expr) {
        let c = self.name_cache(name);
        self.at(target.pos);
        let pc = self.emit(Op::SetProp(o, c, val));
        if let ExprKind::Member { object, .. } = &target.kind {
            self.span(pc, object);
        }
    }

    fn assign(&mut self, p: &Pattern, value: &Expr, want: Option<R>) -> CResult<R> {
        match p {
            Pattern::Ident(n, pos) => {
                let b = self.resolve(*n);
                let assignable = !matches!(b.kind, VarKind::Const | VarKind::Import | VarKind::Pseudo);
                if let (Loc::Reg(r), false, true) = (b.loc, b.tdz, assignable) {
                    self.expr_hint(value, Some(r), Some(*n))?;
                    return Ok(match want {
                        Some(w) if w != r => {
                            self.emit(Op::Move(w, r));
                            w
                        }
                        _ => r,
                    });
                }
                // The value must not land in a variable before the store succeeds.
                let t = self.scratch(want);
                self.expr_hint(value, Some(t), Some(*n))?;
                self.at(*pos);
                self.store(*n, b, t, false);
                Ok(self.finish(t, want))
            }
            Pattern::Expr(target) => match &target.kind {
                ExprKind::Member { object, name, .. } => {
                    let d = self.scratch(want);
                    let mark = self.mark();
                    let o = self.operand(object, &[value])?;
                    let v = self.expr(value, if want.is_some() { Some(d) } else { None })?;
                    self.set_named(o, *name, v, target);
                    self.value_of(v, d, mark, want)
                }
                ExprKind::Index { object, index, .. } => {
                    let d = self.scratch(want);
                    let mark = self.mark();
                    let o = self.operand(object, &[index, value])?;
                    let k = self.operand(index, &[value])?;
                    let v = self.expr(value, if want.is_some() { Some(d) } else { None })?;
                    self.at(target.pos);
                    let pc = self.emit(Op::SetElem(o, k, v));
                    self.span(pc, object);
                    self.value_of(v, d, mark, want)
                }
                _ => {
                    let d = self.scratch(want);
                    let mark = self.mark();
                    self.expr(value, Some(d))?;
                    self.assign_to(target, d)?;
                    self.free_to(mark);
                    Ok(self.finish(d, want))
                }
            },
            _ => {
                let d = self.scratch(want);
                let mark = self.mark();
                self.expr(value, Some(d))?;
                self.bind_pattern(p, d, false)?;
                self.free_to(mark);
                Ok(self.finish(d, want))
            }
        }
    }

    /// The value `v` of an assignment expression, moved to `d` if it would
    /// otherwise die with the temporaries above `mark`.
    fn value_of(&mut self, v: R, d: R, mark: u32, want: Option<R>) -> CResult<R> {
        self.free_to(mark);
        if want.is_none() && (v as u32) < mark {
            return Ok(v);
        }
        if v != d {
            self.emit(Op::Move(d, v));
        }
        Ok(self.finish(d, want))
    }

    fn update(&mut self, inc: bool, prefix: bool, target: &Expr, want: Option<R>) -> CResult<R> {
        let step = |r| if inc { Op::Inc(r) } else { Op::Dec(r) };
        self.at(target.pos);
        if let ExprKind::Ident(n) = &target.kind {
            let b = self.resolve(*n);
            let assignable = !matches!(b.kind, VarKind::Const | VarKind::Import | VarKind::Pseudo);
            if let (Loc::Reg(r), false, true) = (b.loc, b.tdz, assignable) {
                if prefix {
                    self.emit(step(r));
                    return Ok(match want {
                        Some(w) if w != r => {
                            self.emit(Op::Move(w, r));
                            w
                        }
                        _ => r,
                    });
                }
                let t = self.scratch(want);
                self.emit(Op::ToNumeric(t, r));
                self.emit(step(r));
                return Ok(self.finish(t, want));
            }
        }
        let d = self.scratch(want);
        let mark = self.mark();
        let place = self.place(target)?;
        let t = if prefix { d } else { self.tmp() };
        self.read_place(&place, target, t)?;
        if !prefix {
            self.emit(Op::ToNumeric(d, t));
            self.emit(Op::Move(t, d));
        }
        self.emit(step(t));
        self.write_place(&place, target, t)?;
        self.free_to(mark);
        Ok(self.finish(d, want))
    }

    /// Evaluates the sub-expressions of an assignment target once.
    fn place(&mut self, target: &Expr) -> CResult<Place> {
        let copy = |c: &mut Self, e: &Expr| -> CResult<R> {
            // The operand may be a variable that the right side changes.
            let r = c.expr(e, None)?;
            if c.is_var_reg(r) && r != 0 {
                let t = c.tmp();
                c.emit(Op::Move(t, r));
                return Ok(t);
            }
            Ok(r)
        };
        Ok(match &target.kind {
            ExprKind::Ident(n) => Place::Var(*n),
            ExprKind::Member { object, name, .. } => Place::Named(copy(self, object)?, *name),
            ExprKind::Index { object, index, .. } => {
                let o = copy(self, object)?;
                let k = copy(self, index)?;
                Place::Elem(o, k)
            }
            ExprKind::Private { object, name, .. } => {
                let key = self.private_key(*name, target.pos)?;
                Place::Private(copy(self, object)?, key)
            }
            ExprKind::SuperMember(_) | ExprKind::SuperIndex(_) => {
                self.this_checked();
                let k = self.tmp();
                self.super_key(target, k)?;
                Place::Super(k)
            }
            _ => return self.fail("Invalid left-hand side in assignment", target.pos),
        })
    }

    fn read_place(&mut self, p: &Place, target: &Expr, d: R) -> CResult<()> {
        self.at(target.pos);
        match *p {
            Place::Var(n) => {
                self.load(n, Some(d));
            }
            Place::Named(o, n) => {
                let pc = self.get_named(d, o, n);
                if let ExprKind::Member { object, .. } = &target.kind {
                    self.span(pc, object);
                }
            }
            Place::Elem(o, k) => {
                let pc = self.emit(Op::GetElem(d, o, k));
                if let ExprKind::Index { object, .. } = &target.kind {
                    self.span(pc, object);
                }
            }
            Place::Private(o, key) => {
                let c = self.cache(key);
                self.emit(Op::GetPriv(d, o, c));
            }
            Place::Super(k) => {
                self.load(names::HOME, Some(d));
                self.emit(Op::GetSuper(d, k));
            }
        }
        Ok(())
    }

    fn write_place(&mut self, p: &Place, target: &Expr, v: R) -> CResult<()> {
        self.at(target.pos);
        match *p {
            Place::Var(n) => {
                let b = self.resolve(n);
                self.store(n, b, v, false);
            }
            Place::Named(o, n) => self.set_named(o, n, v, target),
            Place::Elem(o, k) => {
                self.emit(Op::SetElem(o, k, v));
            }
            Place::Private(o, key) => {
                let c = self.cache(key);
                self.emit(Op::SetPriv(o, c, v));
            }
            Place::Super(k) => {
                let mark = self.mark();
                let base = self.tmp();
                self.load(names::HOME, Some(base));
                let key = self.tmp();
                self.emit(Op::Move(key, k));
                let val = self.tmp();
                self.emit(Op::Move(val, v));
                self.emit(Op::SetSuper(base));
                self.free_to(mark);
            }
        }
        Ok(())
    }

    fn assign_op(&mut self, op: BinOp, target: &Expr, value: &Expr, e: &Expr, want: Option<R>) -> CResult<R> {
        if let ExprKind::Ident(n) = &target.kind {
            let b = self.resolve(*n);
            let assignable = !matches!(b.kind, VarKind::Const | VarKind::Import | VarKind::Pseudo);
            if let (Loc::Reg(r), false, true) = (b.loc, b.tdz, assignable) {
                let mark = self.mark();
                let l = self.operand(target, &[value])?;
                self.step(op, r, l, value, e.pos)?;
                self.free_to(mark);
                return Ok(match want {
                    Some(w) if w != r => {
                        self.emit(Op::Move(w, r));
                        w
                    }
                    _ => r,
                });
            }
        }
        let d = self.scratch(want);
        let mark = self.mark();
        let place = self.place(target)?;
        let old = self.tmp();
        self.read_place(&place, target, old)?;
        self.step(op, d, old, value, e.pos)?;
        self.write_place(&place, target, d)?;
        self.free_to(mark);
        Ok(self.finish(d, want))
    }

    /// The instruction for a small number on the right, if there is one.
    fn immediate(op: BinOp, i: i16) -> Option<impl Fn(R, R) -> Op> {
        let f: fn(R, R, i16) -> Op = match op {
            BinOp::Add => Op::AddI,
            BinOp::Sub => Op::SubI,
            BinOp::Mul => Op::MulI,
            BinOp::Div => Op::DivI,
            BinOp::Mod => Op::ModI,
            BinOp::BitAnd => Op::AndI,
            BinOp::BitOr => Op::OrI,
            BinOp::Shl => Op::ShlI,
            BinOp::Shr => Op::ShrI,
            BinOp::UShr => Op::UShrI,
            _ => return None,
        };
        Some(move |d, l| f(d, l, i))
    }

    fn assign_logical(&mut self, op: LogicalOp, target: &Expr, value: &Expr, want: Option<R>) -> CResult<R> {
        let d = self.scratch(want);
        let mark = self.mark();
        let place = self.place(target)?;
        self.read_place(&place, target, d)?;
        let skip = self.emit(match op {
            LogicalOp::And => Op::JFalse(d, 0),
            LogicalOp::Or => Op::JTrue(d, 0),
            LogicalOp::Nullish => Op::JNotNullish(d, 0),
        });
        let hint = if let ExprKind::Ident(n) = target.kind { Some(n) } else { None };
        self.expr_hint(value, Some(d), hint)?;
        self.write_place(&place, target, d)?;
        self.patch_here(vec![skip]);
        self.free_to(mark);
        Ok(self.finish(d, want))
    }
}

/// An assignment target whose sub-expressions have been evaluated.
enum Place {
    Var(Name),
    Named(R, Name),
    Elem(R, R),
    Private(R, NameKey),
    Super(R),
}
