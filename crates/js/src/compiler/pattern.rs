//! Destructuring.

use super::expr::assigns;
use super::*;

/// Whether binding this pattern can run arbitrary code besides the iterator.
fn can_throw(items: &[Option<PatElem>], rest: Option<&Pattern>) -> bool {
    let simple = |p: &Pattern| matches!(p, Pattern::Ident(..));
    items.iter().flatten().any(|e| e.default.is_some() || !simple(&e.target)) || rest.is_some_and(|r| !simple(r))
}

impl Compiler<'_> {
    /// Destructures `value` in statement position.
    pub(super) fn destructure(&mut self, p: &Pattern, value: &Expr, init: bool) -> CResult<()> {
        // `[a, b] = [b, a]` needs neither the array nor an iterator.
        if let (Pattern::Array { items, rest: None, .. }, ExprKind::Array(values)) = (p, &value.kind) {
            let plain = items.len() == values.len()
                && items.iter().all(|i| matches!(i, Some(PatElem { default: None, .. })))
                && values.iter().flatten().filter(|v| !matches!(v.kind, ExprKind::Spread(_))).count() == values.len();
            if plain {
                let mut regs = Vec::new();
                for v in values.iter().flatten() {
                    let t = self.tmp();
                    self.expr(v, Some(t))?;
                    regs.push(t);
                }
                for (item, r) in items.iter().flatten().zip(regs) {
                    self.bind_pattern(&item.target, r, init)?;
                }
                return Ok(());
            }
        }
        let src = self.expr(value, None)?;
        let src = if self.is_var_reg(src) && !matches!(p, Pattern::Ident(..)) {
            // The pattern may assign to the very variable being taken apart.
            let t = self.tmp();
            self.emit(Op::Move(t, src));
            t
        } else {
            src
        };
        self.at(value.pos);
        self.bind_pattern(p, src, init)
    }

    /// Takes the value in `src` apart. With `init`, targets are declarations
    /// being initialised rather than assigned.
    pub(super) fn bind_pattern(&mut self, p: &Pattern, src: R, init: bool) -> CResult<()> {
        let mark = self.mark();
        match p {
            Pattern::Ident(n, pos) => {
                self.at(*pos);
                let b = self.resolve(*n);
                self.store(*n, b, src, init);
            }
            Pattern::Expr(e) => self.assign_to(e, src)?,
            Pattern::Object { props, rest, pos } => self.object_pattern(props, rest.as_deref(), *pos, src, init)?,
            Pattern::Array { items, rest, pos } => {
                let base = self.tmp();
                self.tmp();
                self.at(*pos);
                self.emit(Op::GetIter(base, src));
                let body = |c: &mut Self| {
                    for item in items {
                        let mark = c.mark();
                        let t = c.tmp();
                        c.at(*pos);
                        match item {
                            None => {
                                c.emit(Op::IterStep(t, base));
                            }
                            Some(e) => {
                                if let Some(r) = c.direct(e, init) {
                                    c.emit(Op::IterStep(r, base));
                                } else {
                                    c.emit(Op::IterStep(t, base));
                                    c.bind_elem(e, t, init)?;
                                }
                            }
                        }
                        c.free_to(mark);
                    }
                    if let Some(r) = rest {
                        let t = c.tmp();
                        c.emit(Op::IterRest(t, base));
                        c.bind_pattern(r, t, init)?;
                    }
                    Ok(())
                };
                if can_throw(items, rest.as_deref()) {
                    self.with_iterator(base, body)?;
                } else {
                    body(self)?;
                    self.emit(Op::IterClose(base));
                }
            }
        }
        self.free_to(mark);
        Ok(())
    }

    /// The register of an element that can be delivered straight into a variable.
    fn direct(&mut self, e: &PatElem, init: bool) -> Option<R> {
        match (&e.target, &e.default) {
            (Pattern::Ident(n, _), None) if init => match self.resolve(*n) {
                Binding { loc: Loc::Reg(r), .. } => Some(r),
                _ => None,
            },
            _ => None,
        }
    }

    /// Applies the default if the value in `t` (a temporary) is undefined, then binds.
    fn bind_elem(&mut self, e: &PatElem, t: R, init: bool) -> CResult<()> {
        if let Some(d) = &e.default {
            let j = self.emit(Op::JNotUndef(t, 0));
            let hint = if let Pattern::Ident(n, _) = e.target { Some(n) } else { None };
            self.expr_hint(d, Some(t), hint)?;
            self.patch_here(vec![j]);
        }
        self.bind_pattern(&e.target, t, init)
    }

    fn object_pattern(
        &mut self,
        props: &[(PropName, PatElem)],
        rest: Option<&Pattern>,
        pos: u32,
        src: R,
        init: bool,
    ) -> CResult<()> {
        self.at(pos);
        // For a rest element, keys must end up in consecutive registers.
        let base = self.tmp();
        self.emit(Op::CheckObj(src));
        let clobbers = props
            .iter()
            .any(|(k, e)| matches!(k, PropName::Computed(k) if assigns(k)) || e.default.as_ref().is_some_and(assigns));
        let src = if rest.is_some() || (self.is_var_reg(src) && (clobbers || !init)) {
            self.emit(Op::Move(base, src));
            base
        } else {
            src
        };
        let first_key = self.mark();
        if rest.is_some() {
            for _ in props {
                self.tmp();
            }
        }
        for (i, (key, elem)) in props.iter().enumerate() {
            let mark = self.mark();
            let key_reg = (first_key + i as u32) as R;
            let t = self.tmp();
            if let Pattern::Ident(_, p) = elem.target {
                self.at(p);
            }
            let direct = self.direct(elem, init);
            let d = direct.unwrap_or(t);
            match key {
                PropName::Name(n) => {
                    if rest.is_some() {
                        let k = self.constant(Value::string(*n));
                        self.emit(Op::Const(key_reg, k));
                    }
                    self.get_named(d, src, *n);
                }
                PropName::Index(i) => {
                    let k = if rest.is_some() { key_reg } else { self.tmp() };
                    self.load_const(k, Value::uint(*i));
                    self.emit(Op::GetElem(d, src, k));
                }
                PropName::Computed(e) => {
                    let k = if rest.is_some() { key_reg } else { self.tmp() };
                    self.expr(e, Some(k))?;
                    self.emit(Op::ToKey(k, k));
                    self.emit(Op::GetElem(d, src, k));
                }
                PropName::Private(n) => {
                    let key = self.private_key(*n, pos)?;
                    let c = self.cache(key);
                    self.emit(Op::GetPriv(d, src, c));
                }
            }
            if direct.is_none() {
                self.bind_elem(elem, t, init)?;
            }
            self.free_to(mark);
        }
        if let Some(r) = rest {
            let t = self.tmp();
            self.emit(Op::ObjRest(t, base, props.len() as u16));
            self.bind_pattern(r, t, init)?;
        }
        Ok(())
    }
}
