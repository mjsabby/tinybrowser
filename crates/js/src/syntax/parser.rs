//! Recursive-descent parser for strict-mode ECMAScript.
//!
//! Scope analysis happens on the fly. Every identifier reference is logged in
//! the scope it occurs in; closing a scope resolves what it can and hands the
//! rest to its parent, noting when a function boundary is crossed. That tells
//! the compiler which variables closures capture, whether they can be captured
//! by value, and which need dead-zone checks. Because references are a log,
//! parameters of arrow functions, which are first parsed as an expression, can
//! simply be moved into the new scope once `=>` shows up.

use super::SyntaxError;
use super::ast::*;
use super::lexer::{Lexer, Tok, Token};
use crate::heap::Heap;
use crate::names;
use crate::value::{NameKey, PropKey, StrId};
use std::collections::{HashMap, HashSet};

type PResult<T> = Result<T, SyntaxError>;

/// Nesting limit, chosen so deeply nested input fails cleanly on small stacks.
const MAX_DEPTH: u32 = 400;
/// How many operators or calls can follow one another, as in `a + b + c`. These make high trees
/// too.
const MAX_CHAIN: u32 = 2000;

/// Hidden name for the active constructor, used by `super()`.
pub const CTOR: StrId = names::CALLEE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ScopeKind {
    Function { arrow: bool, derived: bool },
    Block,
    Switch,
    Class,
}

struct VarB {
    name: Name,
    kind: VarKind,
    /// Source offset after which the binding is initialised.
    init_pos: u32,
    captured: bool,
    assigned: bool,
    /// Referenced before `init_pos`, directly or by a closure created earlier.
    early: bool,
    early_inner: bool,
}

#[derive(Clone, Copy)]
struct RefB {
    name: Name,
    /// Offset of the reference, or of the creation of the closure containing it.
    pos: u32,
    inner: bool,
    assign: bool,
}

struct ScopeB {
    kind: ScopeKind,
    vars: Vec<VarB>,
    index: HashMap<Name, usize>,
    refs: Vec<RefB>,
    /// Where hoisted function declarations are instantiated.
    hoist_pos: u32,
    /// `var` names declared inside this block but living in the function scope.
    through: HashSet<Name>,
    /// Scope of a destructured `catch` parameter, which `var` may not shadow.
    strict_catch: bool,
}

impl ScopeB {
    fn new(kind: ScopeKind, pos: u32) -> ScopeB {
        ScopeB {
            kind,
            vars: Vec::new(),
            index: HashMap::new(),
            refs: Vec::new(),
            hoist_pos: pos,
            through: HashSet::new(),
            strict_catch: false,
        }
    }
    fn find(&self, name: Name) -> Option<usize> {
        if self.vars.len() > 8 { self.index.get(&name).copied() } else { self.vars.iter().position(|v| v.name == name) }
    }
    fn add(&mut self, name: Name, kind: VarKind, init_pos: u32) -> usize {
        let i = self.vars.len();
        self.vars.push(VarB {
            name,
            kind,
            init_pos,
            captured: false,
            assigned: false,
            early: false,
            early_inner: false,
        });
        self.index.insert(name, i);
        i
    }
}

#[derive(Clone, Copy)]
struct Ctx {
    in_fn: bool,
    is_async: bool,
    is_gen: bool,
    is_arrow: bool,
    super_prop: bool,
    super_call: bool,
    new_target: bool,
    /// Class field initialiser or static block: no `arguments`.
    class_init: bool,
    /// Static block: `await` is reserved.
    static_block: bool,
}

/// Private names of a class body being parsed.
#[derive(Default)]
struct PrivateEnv {
    /// Name to (static, has getter, has setter); both flags off for the rest.
    declared: HashMap<Name, (bool, bool, bool)>,
    used: Vec<(Name, u32)>,
}

pub struct Options {
    pub module: bool,
    /// Accept top-level `await` even in scripts (used by embedder `eval`).
    pub allow_await: bool,
}

pub struct Parser<'s, 'h> {
    lx: Lexer<'s>,
    heap: &'h mut Heap,
    tok: Token,
    prev_end: u32,
    scopes: Vec<ScopeB>,
    ctx: Ctx,
    module: bool,
    allow_await: bool,
    has_await: bool,
    no_in: bool,
    /// A construct such as `{a = 1}` that must still become a pattern.
    cover_error: Option<CoverError>,
    /// Starts of expressions that cannot turn into patterns because they are
    /// parenthesised or have a comma after a rest element.
    fixed: HashSet<u32>,
    /// Where an arrow function may start: the beginning of an assignment
    /// expression.
    arrow_at: u32,
    /// Latest `yield` or `await` expression in the current function.
    suspends: Option<u32>,
    /// Latest use of `await` as an identifier.
    await_ident: Option<u32>,
    privates: Vec<PrivateEnv>,
    depth: u32,
    /// The longest chain in what has been parsed since this was set to 0.
    chain: u32,
    hidden: u32,
}

type CoverError = (u32, &'static str);

struct Saved {
    ctx: Ctx,
    no_in: bool,
    cover_error: Option<CoverError>,
    suspends: Option<u32>,
}

fn is_lexical(k: VarKind) -> bool {
    matches!(k, VarKind::Let | VarKind::Const | VarKind::Class | VarKind::Import)
}

pub fn parse_program(src: &str, heap: &mut Heap, opts: Options) -> PResult<Program> {
    let mut lx = Lexer::new(src);
    let tok = lx.next(heap)?;
    let ctx = Ctx {
        in_fn: false,
        is_async: false,
        is_gen: false,
        is_arrow: false,
        super_prop: false,
        super_call: false,
        new_target: false,
        class_init: false,
        static_block: false,
    };
    let mut p = Parser {
        lx,
        heap,
        tok,
        prev_end: 0,
        scopes: vec![ScopeB::new(ScopeKind::Function { arrow: false, derived: false }, 0)],
        ctx,
        module: opts.module,
        allow_await: opts.module || opts.allow_await,
        has_await: false,
        no_in: false,
        cover_error: None,
        fixed: HashSet::new(),
        arrow_at: u32::MAX,
        suspends: None,
        await_ident: None,
        privates: Vec::new(),
        depth: 0,
        chain: 0,
        hidden: 0,
    };
    let mut body = Vec::new();
    while p.tok.kind != Tok::Eof {
        body.push(p.statement(true)?);
    }
    let scope = p.close_scope(None);
    Ok(Program { scope, body, has_await: p.has_await })
}

/// Parses the pieces of `new Function(params, body)`.
pub fn parse_function_parts(src: &str, heap: &mut Heap) -> PResult<Program> {
    // The caller wraps the text as `(function anonymous(params\n) {\nbody\n})`.
    parse_program(src, heap, Options { module: false, allow_await: false })
}

impl Parser<'_, '_> {
    // ---- tokens --------------------------------------------------------

    fn advance(&mut self) -> PResult<Token> {
        let t = self.tok;
        self.prev_end = t.end;
        self.tok = self.lx.next(self.heap)?;
        Ok(t)
    }
    fn at(&self, k: Tok) -> bool {
        self.tok.kind == k
    }
    fn eat(&mut self, k: Tok) -> PResult<bool> {
        if self.tok.kind == k {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }
    fn expect(&mut self, k: Tok) -> PResult<Token> {
        if self.tok.kind == k { self.advance() } else { self.unexpected() }
    }
    fn fail<T>(&self, message: impl Into<String>, pos: u32) -> PResult<T> {
        Err(SyntaxError { message: message.into(), pos })
    }
    fn unexpected<T>(&self) -> PResult<T> {
        let t = &self.tok;
        let msg = match t.kind {
            Tok::Eof => "Unexpected end of input".to_owned(),
            Tok::Ident => format!("Unexpected identifier '{}'", self.text(t.name)),
            Tok::Num | Tok::BigInt => "Unexpected number".to_owned(),
            Tok::Str => "Unexpected string".to_owned(),
            Tok::TemplateFull | Tok::TemplateHead => "Unexpected template string".to_owned(),
            Tok::EscapedKeyword => "Keyword must not contain escaped characters".to_owned(),
            k => format!("Unexpected token '{}'", k.text()),
        };
        self.fail(msg, t.start)
    }
    fn text(&self, n: Name) -> String {
        self.heap[n].view().to_rust()
    }
    /// A contextual keyword (never when written with escapes).
    fn at_word(&self, w: Name) -> bool {
        self.tok.kind == Tok::Ident && self.tok.name == w && !self.tok.escaped
    }
    fn eat_word(&mut self, w: Name) -> PResult<bool> {
        if self.at_word(w) {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }
    fn peek(&mut self) -> PResult<Token> {
        let pos = self.lx.pos;
        let t = self.lx.next(self.heap);
        self.lx.pos = pos;
        t
    }
    fn semicolon(&mut self) -> PResult<()> {
        if self.at(Tok::Semi) {
            self.advance()?;
            return Ok(());
        }
        if self.at(Tok::RBrace) || self.at(Tok::Eof) || self.tok.nl {
            return Ok(());
        }
        self.unexpected()
    }
    fn enter(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH || crate::stack::is_low() {
            return self.fail("Code is nested too deeply", self.tok.start);
        }
        Ok(())
    }

    /// Puts something around an expression with a chain of the given length.
    fn grow(&mut self, before: u32) -> PResult<()> {
        self.chain = self.chain.max(before) + 1;
        if self.chain > MAX_CHAIN {
            return self.fail("Code is nested too deeply", self.tok.start);
        }
        Ok(())
    }

    // ---- scopes --------------------------------------------------------

    fn scope(&mut self) -> &mut ScopeB {
        self.scopes.last_mut().expect("scope stack is never empty while parsing")
    }
    fn open_block(&mut self, kind: ScopeKind) {
        let pos = self.tok.start;
        self.scopes.push(ScopeB::new(kind, pos));
    }
    fn reference(&mut self, name: Name, pos: u32, assign: bool) {
        self.scope().refs.push(RefB { name, pos, inner: false, assign });
    }
    fn hidden_name(&mut self, stem: &str) -> Name {
        self.hidden += 1;
        let n = self.hidden;
        self.heap.intern_str(&format!("%{stem}{n}"))
    }

    fn declare(&mut self, name: Name, kind: VarKind, pos: u32) -> PResult<()> {
        if name == names::ARGUMENTS || name == names::EVAL {
            return self.fail("Unexpected eval or arguments in strict mode", pos);
        }
        if is_lexical(kind) && name == names::LET {
            return self.fail("let is disallowed as a lexically bound name", pos);
        }
        let dup = |p: &Self| p.fail(format!("Identifier '{}' has already been declared", p.text(name)), pos);
        // Functions at the top of a module are lexical, unlike in scripts.
        let module_level = self.module && self.scopes.len() == 1;
        if kind == VarKind::Var {
            let mut i = self.scopes.len() - 1;
            loop {
                let s = &self.scopes[i];
                if let Some(v) = s.find(name) {
                    let v = &s.vars[v];
                    let is_fn_scope = matches!(s.kind, ScopeKind::Function { .. });
                    let lexical_fn = !is_fn_scope || (self.module && i == 0);
                    if is_lexical(v.kind)
                        || (v.kind == VarKind::Function && lexical_fn)
                        || (v.kind == VarKind::Catch && s.strict_catch)
                    {
                        return dup(self);
                    }
                    if is_fn_scope {
                        if v.kind == VarKind::Function || v.kind == VarKind::Param {
                            self.scopes[i].vars.iter_mut().filter(|v| v.name == name).for_each(|v| v.assigned = true);
                        }
                        return Ok(());
                    }
                }
                if matches!(s.kind, ScopeKind::Function { .. }) {
                    self.scopes[i].add(name, kind, 0);
                    return Ok(());
                }
                self.scopes[i].through.insert(name);
                i -= 1;
            }
        }
        let s = self.scope();
        if s.through.contains(&name) {
            return dup(self);
        }
        if let Some(i) = s.find(name) {
            let fn_level = matches!(s.kind, ScopeKind::Function { .. }) && !module_level;
            let old = &mut s.vars[i];
            // Functions may redeclare vars, params and functions at function level.
            let ok = kind == VarKind::Function
                && fn_level
                && matches!(old.kind, VarKind::Var | VarKind::Function | VarKind::Param);
            if !ok {
                return dup(self);
            }
            old.assigned = true;
            return Ok(());
        }
        let init = if kind == VarKind::Function { s.hoist_pos } else { u32::MAX };
        s.add(name, kind, init);
        Ok(())
    }

    /// Marks bindings of the innermost scope declared so far as initialised.
    fn mark_initialized(&mut self, from: usize) {
        let pos = self.prev_end;
        for v in &mut self.scope().vars[from..] {
            if v.init_pos == u32::MAX {
                v.init_pos = pos;
            }
        }
    }

    /// Closes the innermost scope. `closure` is the creation position when it is
    /// a function's scope.
    fn close_scope(&mut self, closure: Option<u32>) -> Scope {
        let mut s = self.scopes.pop().expect("scope stack is never empty while parsing");
        let mut free: Vec<RefB> = Vec::new();
        let mut free_index: HashMap<(Name, bool), usize> = HashMap::new();
        for r in std::mem::take(&mut s.refs) {
            if let Some(i) = s.find(r.name) {
                let v = &mut s.vars[i];
                v.assigned |= r.assign;
                v.captured |= r.inner;
                let hoisted_tie = v.kind == VarKind::Function && r.pos == v.init_pos;
                if r.pos < v.init_pos || hoisted_tie {
                    if r.inner {
                        v.early_inner = true;
                    } else {
                        v.early = true;
                    }
                }
                continue;
            }
            match free_index.get(&(r.name, r.inner)) {
                Some(&i) => {
                    let f: &mut RefB = &mut free[i];
                    f.assign |= r.assign;
                    f.pos = f.pos.min(r.pos);
                }
                None => {
                    free_index.insert((r.name, r.inner), free.len());
                    free.push(r);
                }
            }
        }
        if let Some(parent) = self.scopes.last_mut() {
            parent.refs.extend(free.into_iter().map(|r| match closure {
                Some(pos) => RefB { pos, inner: true, ..r },
                None => r,
            }));
        }
        let switch = s.kind == ScopeKind::Switch;
        let vars = s
            .vars
            .iter()
            .map(|v| {
                let boxed = v.kind == VarKind::Import
                    || (v.captured && (v.assigned || v.early_inner || v.kind == VarKind::Var || switch));
                Var {
                    name: v.name,
                    kind: v.kind,
                    capture: match (boxed, v.captured) {
                        (true, _) => Capture::Boxed,
                        (_, true) => Capture::ByValue,
                        _ => Capture::None,
                    },
                    tdz: is_lexical(v.kind) && (v.early || v.early_inner || switch || v.kind == VarKind::Import),
                }
            })
            .collect();
        Scope { vars }
    }

    /// Closes a function scope, declaring the implicit bindings it uses.
    fn close_function(&mut self, created: u32, self_name: Option<Name>) -> (Scope, bool, bool) {
        let s = self.scope();
        let ScopeKind::Function { arrow, derived } = s.kind else { unreachable!("not a function scope") };
        let (mut this_box, mut uses_self) = (false, false);
        if !arrow {
            for name in [names::ARGUMENTS, names::ARG_COUNT, names::NEW_TARGET, names::HOME, CTOR] {
                if s.refs.iter().any(|r| r.name == name) && s.find(name).is_none() {
                    s.add(name, VarKind::Pseudo, 0);
                }
            }
            this_box = derived && s.refs.iter().any(|r| r.name == names::THIS);
            s.refs.retain(|r| r.name != names::THIS);
        }
        if let Some(n) = self_name {
            if s.find(n).is_none() && s.refs.iter().any(|r| r.name == n) {
                s.add(n, VarKind::Pseudo, 0);
                uses_self = true;
            }
        }
        (self.close_scope(Some(created)), this_box, uses_self)
    }

    fn save(&mut self, ctx: Ctx) -> Saved {
        let s =
            Saved { ctx: self.ctx, no_in: self.no_in, cover_error: self.cover_error, suspends: self.suspends.take() };
        self.ctx = ctx;
        self.no_in = false;
        self.cover_error = None;
        s
    }
    fn restore(&mut self, s: Saved) {
        self.ctx = s.ctx;
        self.no_in = s.no_in;
        self.cover_error = s.cover_error;
        self.suspends = s.suspends;
    }

    // ---- statements ----------------------------------------------------

    fn block(&mut self) -> PResult<Block> {
        self.open_block(ScopeKind::Block);
        self.expect(Tok::LBrace)?;
        let mut body = Vec::new();
        while !self.at(Tok::RBrace) {
            body.push(self.statement(true)?);
        }
        self.advance()?;
        let scope = self.close_scope(None);
        Ok(Block { scope, body })
    }

    /// `decl`: declarations are allowed here (not directly under `if`, loops…).
    fn statement(&mut self, decl: bool) -> PResult<Stmt> {
        self.enter()?;
        let r = self.statement_inner(decl);
        self.depth -= 1;
        r
    }

    fn statement_inner(&mut self, decl: bool) -> PResult<Stmt> {
        let pos = self.tok.start;
        let stmt = |kind| Ok(Stmt { pos, kind });
        match self.tok.kind {
            Tok::LBrace => {
                let b = self.block()?;
                stmt(StmtKind::Block(b))
            }
            Tok::Semi => {
                self.advance()?;
                stmt(StmtKind::Empty)
            }
            Tok::Var => {
                let k = self.declaration(VarKind::Var)?;
                stmt(k)
            }
            Tok::Const if decl => {
                let k = self.declaration(VarKind::Const)?;
                stmt(k)
            }
            Tok::Function if decl => {
                let f = self.function_declaration(false, pos)?;
                stmt(StmtKind::Function(f))
            }
            Tok::Class if decl => {
                let c = self.class(true)?;
                stmt(StmtKind::Class(c))
            }
            Tok::Const | Tok::Class | Tok::Function => {
                self.fail("Declarations are only allowed at the top level of a block", pos)
            }
            Tok::If => {
                self.advance()?;
                self.expect(Tok::LParen)?;
                let test = self.expression()?;
                self.expect(Tok::RParen)?;
                let then = Box::new(self.statement(false)?);
                let other = if self.eat(Tok::Else)? { Some(Box::new(self.statement(false)?)) } else { None };
                stmt(StmtKind::If(test, then, other))
            }
            Tok::For => {
                let k = self.for_statement()?;
                stmt(k)
            }
            Tok::While => {
                self.advance()?;
                self.expect(Tok::LParen)?;
                let test = self.expression()?;
                self.expect(Tok::RParen)?;
                let body = Box::new(self.statement(false)?);
                stmt(StmtKind::While(test, body))
            }
            Tok::Do => {
                self.advance()?;
                let body = Box::new(self.statement(false)?);
                self.expect(Tok::While)?;
                self.expect(Tok::LParen)?;
                let test = self.expression()?;
                self.expect(Tok::RParen)?;
                self.eat(Tok::Semi)?;
                stmt(StmtKind::DoWhile(body, test))
            }
            Tok::Break | Tok::Continue => {
                let is_break = self.advance()?.kind == Tok::Break;
                let label = if self.at(Tok::Ident) && !self.tok.nl { Some(self.advance()?.name) } else { None };
                self.semicolon()?;
                stmt(if is_break { StmtKind::Break(label) } else { StmtKind::Continue(label) })
            }
            Tok::Return => {
                if !self.ctx.in_fn {
                    return self.fail("Illegal return statement", pos);
                }
                self.advance()?;
                let none = self.at(Tok::Semi) || self.at(Tok::RBrace) || self.at(Tok::Eof) || self.tok.nl;
                let value = if none { None } else { Some(self.expression()?) };
                self.semicolon()?;
                stmt(StmtKind::Return(value))
            }
            Tok::Throw => {
                self.advance()?;
                if self.tok.nl {
                    return self.fail("Illegal newline after throw", self.tok.start);
                }
                let e = self.expression()?;
                self.semicolon()?;
                stmt(StmtKind::Throw(e))
            }
            Tok::Try => {
                self.advance()?;
                let block = self.block()?;
                let catch = if self.eat(Tok::Catch)? {
                    self.open_block(ScopeKind::Block);
                    let param = if self.eat(Tok::LParen)? {
                        let p = self.binding(VarKind::Catch)?;
                        self.expect(Tok::RParen)?;
                        self.mark_initialized(0);
                        self.scope().strict_catch = !matches!(p, Pattern::Ident(..));
                        Some(p)
                    } else {
                        None
                    };
                    let at = self.tok.start;
                    let body = self.block()?;
                    if let Some(v) =
                        body.scope.vars.iter().find(|v| self.scopes.last().is_some_and(|s| s.find(v.name).is_some()))
                    {
                        return self.fail(format!("Identifier '{}' has already been declared", self.text(v.name)), at);
                    }
                    let scope = self.close_scope(None);
                    Some(Catch { scope, param, body })
                } else {
                    None
                };
                let finally = if self.eat(Tok::Finally)? { Some(self.block()?) } else { None };
                if catch.is_none() && finally.is_none() {
                    return self.fail("Missing catch or finally after try", self.tok.start);
                }
                stmt(StmtKind::Try { block, catch, finally })
            }
            Tok::Switch => {
                self.advance()?;
                self.expect(Tok::LParen)?;
                let on = self.expression()?;
                self.expect(Tok::RParen)?;
                self.open_block(ScopeKind::Switch);
                self.expect(Tok::LBrace)?;
                let mut cases: Vec<Case> = Vec::new();
                while !self.eat(Tok::RBrace)? {
                    let test = if self.eat(Tok::Case)? {
                        Some(self.expression()?)
                    } else {
                        if cases.iter().any(|c| c.test.is_none()) {
                            return self.fail("More than one default clause in switch statement", self.tok.start);
                        }
                        self.expect(Tok::Default)?;
                        None
                    };
                    self.expect(Tok::Colon)?;
                    let mut body = Vec::new();
                    while !matches!(self.tok.kind, Tok::Case | Tok::Default | Tok::RBrace) {
                        body.push(self.statement(true)?);
                    }
                    cases.push(Case { test, body });
                }
                let scope = self.close_scope(None);
                stmt(StmtKind::Switch { on, scope, cases })
            }
            Tok::Debugger => {
                self.advance()?;
                self.semicolon()?;
                stmt(StmtKind::Empty)
            }
            Tok::With => self.fail("'with' statements are not supported", pos),
            Tok::Import => {
                let next = self.peek()?.kind;
                if next == Tok::LParen || next == Tok::Dot {
                    return self.expression_statement(pos);
                }
                if !self.module || self.scopes.len() > 1 || !decl {
                    return self.fail("Cannot use import statement outside a module's top level", pos);
                }
                let i = self.import()?;
                stmt(StmtKind::Import(i))
            }
            Tok::Export => {
                if !self.module || self.scopes.len() > 1 || !decl {
                    return self.fail("Unexpected token 'export'", pos);
                }
                let e = self.export()?;
                stmt(StmtKind::Export(e))
            }
            Tok::Ident if !self.tok.escaped => {
                let name = self.tok.name;
                if name == names::LET {
                    if !decl {
                        return self.fail("Lexical declaration cannot appear in a single-statement context", pos);
                    }
                    let k = self.declaration(VarKind::Let)?;
                    return stmt(k);
                }
                if name == names::ASYNC {
                    let next = self.peek()?;
                    if next.kind == Tok::Function && !next.nl {
                        if !decl {
                            return self.fail("Async functions can only be declared at the top level of a block", pos);
                        }
                        self.advance()?;
                        let f = self.function_declaration(true, pos)?;
                        return stmt(StmtKind::Function(f));
                    }
                }
                self.labeled_or_expression(pos)
            }
            Tok::Ident => self.labeled_or_expression(pos),
            _ => self.expression_statement(pos),
        }
    }

    fn labeled_or_expression(&mut self, pos: u32) -> PResult<Stmt> {
        if matches!(self.lx.next_byte(), b':' | b'/' | b'\n' | b'\r') && self.peek()?.kind == Tok::Colon {
            let t = self.advance()?;
            self.check_binding_name(&t)?;
            self.advance()?;
            let body = self.statement(false)?;
            return Ok(Stmt { pos, kind: StmtKind::Labeled(t.name, Box::new(body)) });
        }
        self.expression_statement(pos)
    }

    fn expression_statement(&mut self, pos: u32) -> PResult<Stmt> {
        let e = self.expression()?;
        self.semicolon()?;
        Ok(Stmt { pos, kind: StmtKind::Expr(e) })
    }

    fn declaration(&mut self, kind: VarKind) -> PResult<StmtKind> {
        self.advance()?;
        let d = self.declarators(kind, None)?;
        self.semicolon()?;
        Ok(StmtKind::Decl(kind, d))
    }

    /// Declarator list after the keyword; `first` is an already parsed target.
    fn declarators(&mut self, kind: VarKind, mut first: Option<(Pattern, usize)>) -> PResult<Vec<Declarator>> {
        let mut out = Vec::new();
        loop {
            let (target, mark) = match first.take() {
                Some(f) => f,
                None => {
                    let mark = self.scope().vars.len();
                    (self.binding(kind)?, mark)
                }
            };
            let init = if self.eat(Tok::Assign)? {
                Some(self.assign_checked()?)
            } else {
                if kind == VarKind::Const || !matches!(target, Pattern::Ident(..)) {
                    return self.fail("Missing initializer in declaration", self.tok.start);
                }
                None
            };
            if kind != VarKind::Var {
                self.mark_initialized(mark);
            }
            out.push(Declarator { target, init });
            if !self.eat(Tok::Comma)? {
                return Ok(out);
            }
        }
    }

    fn for_statement(&mut self) -> PResult<StmtKind> {
        self.advance()?;
        let is_await = self.at_word(names::AWAIT);
        if is_await {
            if !self.ctx.is_async && !(self.allow_await && !self.ctx.in_fn) {
                return self.fail("for await is only valid in async functions and modules", self.tok.start);
            }
            self.has_await |= !self.ctx.in_fn;
            self.advance()?;
        }
        self.open_block(ScopeKind::Block);
        self.expect(Tok::LParen)?;
        let kind = match self.tok.kind {
            Tok::Var => Some(VarKind::Var),
            Tok::Const => Some(VarKind::Const),
            Tok::Ident if self.at_word(names::LET) => Some(VarKind::Let),
            _ => None,
        };
        let mut init = None;
        if let Some(kind) = kind {
            self.advance()?;
            let target = self.binding(kind)?;
            if self.at_word(names::OF) || self.at(Tok::In) {
                self.mark_initialized(0);
                return self.for_each(ForTarget::Decl(kind, target), is_await);
            }
            self.no_in = true;
            let d = self.declarators(kind, Some((target, 0)))?;
            self.no_in = false;
            init = Some(ForInit::Decl(kind, d));
        } else if !self.at(Tok::Semi) {
            let async_of = self.at_word(names::ASYNC) && {
                let next = self.peek()?;
                next.kind == Tok::Ident && next.name == names::OF
            };
            self.no_in = true;
            let e = self.expression_cover()?;
            self.no_in = false;
            if (self.at_word(names::OF) && (is_await || !async_of)) || self.at(Tok::In) {
                let target = self.to_pattern(e)?;
                return self.for_each(ForTarget::Assign(target), is_await);
            }
            self.check_cover()?;
            init = Some(ForInit::Expr(e));
        }
        if is_await {
            return self.unexpected();
        }
        self.expect(Tok::Semi)?;
        let test = if self.at(Tok::Semi) { None } else { Some(self.expression()?) };
        self.expect(Tok::Semi)?;
        let update = if self.at(Tok::RParen) { None } else { Some(self.expression()?) };
        self.expect(Tok::RParen)?;
        let body = Box::new(self.statement(false)?);
        let scope = self.close_scope(None);
        Ok(StmtKind::For { scope, init, test, update, body })
    }

    fn for_each(&mut self, target: ForTarget, is_await: bool) -> PResult<StmtKind> {
        let is_of = self.advance()?.kind == Tok::Ident;
        if is_await && !is_of {
            return self.unexpected();
        }
        let object = if is_of { self.assign_checked()? } else { self.expression()? };
        self.expect(Tok::RParen)?;
        let body = Box::new(self.statement(false)?);
        let scope = self.close_scope(None);
        Ok(if is_of {
            StmtKind::ForOf { scope, target, object, body, is_await }
        } else {
            StmtKind::ForIn { scope, target, object, body }
        })
    }

    fn import(&mut self) -> PResult<Import> {
        self.advance()?;
        let mut names = Vec::new();
        if self.at(Tok::Str) {
            let from = self.advance()?.name;
            self.skip_import_attributes()?;
            self.semicolon()?;
            return Ok(Import { from, names });
        }
        if self.at(Tok::Ident) {
            let local = self.binding_ident(VarKind::Import)?;
            names.push((Some(names::DEFAULT), local));
            if !self.eat(Tok::Comma)? {
                return self.import_from(names);
            }
        }
        if self.eat(Tok::Star)? {
            if !self.eat_word(names::AS)? {
                return self.unexpected();
            }
            let local = self.binding_ident(VarKind::Import)?;
            names.push((None, local));
        } else {
            self.expect(Tok::LBrace)?;
            while !self.eat(Tok::RBrace)? {
                let start = self.tok.start;
                let is_ident = self.at(Tok::Ident);
                let imported = self.module_export_name()?;
                if self.eat_word(names::AS)? {
                    let local = self.binding_ident(VarKind::Import)?;
                    names.push((Some(imported), local));
                } else if is_ident {
                    self.declare(imported, VarKind::Import, start)?;
                    names.push((Some(imported), imported));
                } else {
                    return self.unexpected();
                }
                if !self.at(Tok::RBrace) {
                    self.expect(Tok::Comma)?;
                }
            }
        }
        self.import_from(names)
    }
    fn import_from(&mut self, names: Vec<(Option<Name>, Name)>) -> PResult<Import> {
        let from = self.from_clause()?;
        self.semicolon()?;
        Ok(Import { from, names })
    }
    fn from_clause(&mut self) -> PResult<Name> {
        if !self.eat_word(names::FROM)? {
            return self.unexpected();
        }
        let n = self.expect(Tok::Str)?.name;
        self.skip_import_attributes()?;
        Ok(n)
    }
    /// `with { type: "json" }` is parsed and ignored; loaders decide by content.
    fn skip_import_attributes(&mut self) -> PResult<()> {
        if self.at(Tok::With) {
            self.advance()?;
            self.expect(Tok::LBrace)?;
            while !self.eat(Tok::RBrace)? {
                self.module_export_name()?;
                self.expect(Tok::Colon)?;
                self.expect(Tok::Str)?;
                if !self.at(Tok::RBrace) {
                    self.expect(Tok::Comma)?;
                }
            }
        }
        Ok(())
    }
    fn module_export_name(&mut self) -> PResult<Name> {
        if self.at(Tok::Str) {
            let t = self.advance()?;
            if self.heap[t.name].view().code_points().any(|c| (0xd800..0xe000).contains(&c)) {
                return self.fail("Invalid module export name: contains unpaired surrogate character", t.start);
            }
            return Ok(t.name);
        }
        if self.tok.name != names::EMPTY && self.tok.kind != Tok::PrivateName {
            return Ok(self.advance()?.name);
        }
        self.unexpected()
    }

    fn export(&mut self) -> PResult<Export> {
        self.advance()?;
        if self.eat(Tok::Default)? {
            let start = self.tok.start;
            let is_async_fn = self.at_word(names::ASYNC) && {
                let n = self.peek()?;
                n.kind == Tok::Function && !n.nl
            };
            if self.at(Tok::Function) || is_async_fn {
                if is_async_fn {
                    self.advance()?;
                }
                // Named defaults also create the local binding.
                let next = self.peek()?;
                let named = next.kind == Tok::Ident || (next.kind == Tok::Star && self.star_then_ident()?);
                if named {
                    let f = self.function_declaration(is_async_fn, start)?;
                    let name = f.name.unwrap_or(names::DEFAULT);
                    let s = Stmt { pos: start, kind: StmtKind::Function(f) };
                    return Ok(Export::Decl(Box::new(s), vec![(name, names::DEFAULT)]));
                }
                let f = self.function(is_async_fn, start, start, true)?;
                let e = Expr { pos: start, end: self.prev_end, kind: ExprKind::Function(f) };
                return Ok(Export::Default(e));
            }
            let next = if self.at(Tok::Class) { Some(self.peek()?.kind) } else { None };
            if next.is_some_and(|k| k != Tok::Ident) {
                let c = self.class(false)?;
                return Ok(Export::Default(Expr { pos: start, end: self.prev_end, kind: ExprKind::Class(c) }));
            }
            if next.is_some() {
                let c = self.class(true)?;
                let name = c.name.unwrap_or(names::DEFAULT);
                let s = Stmt { pos: start, kind: StmtKind::Class(c) };
                return Ok(Export::Decl(Box::new(s), vec![(name, names::DEFAULT)]));
            }
            let e = self.assign_checked()?;
            self.semicolon()?;
            return Ok(Export::Default(e));
        }
        if self.eat(Tok::Star)? {
            let alias = if self.eat_word(names::AS)? { Some(self.module_export_name()?) } else { None };
            let from = self.from_clause()?;
            self.semicolon()?;
            return Ok(Export::Star(from, alias));
        }
        if self.eat(Tok::LBrace)? {
            let mut list = Vec::new();
            let mut not_local = None;
            while !self.eat(Tok::RBrace)? {
                let t = self.tok;
                let pos = t.start;
                let local = self.module_export_name()?;
                if t.kind != Tok::Ident || self.check_binding_name(&t).is_err() {
                    not_local.get_or_insert(pos);
                }
                let exported = if self.eat_word(names::AS)? { self.module_export_name()? } else { local };
                list.push((local, exported, pos));
                if !self.at(Tok::RBrace) {
                    self.expect(Tok::Comma)?;
                }
            }
            let strip = |l: Vec<(Name, Name, u32)>| l.into_iter().map(|(a, b, _)| (a, b)).collect();
            if self.at_word(names::FROM) {
                let from = self.from_clause()?;
                self.semicolon()?;
                return Ok(Export::From(from, strip(list)));
            }
            self.semicolon()?;
            if let Some(pos) = not_local {
                return self.fail("Only declared names can be exported", pos);
            }
            for (local, _, pos) in &list {
                self.reference(*local, *pos, false);
            }
            return Ok(Export::Names(strip(list)));
        }
        let mark = self.scope().vars.len();
        let s = self.statement(true)?;
        if !matches!(s.kind, StmtKind::Decl(..) | StmtKind::Function(_) | StmtKind::Class(_)) {
            return self.fail("Unexpected token 'export'", s.pos);
        }
        let names = self.scope().vars[mark..].iter().map(|v| (v.name, v.name)).collect();
        Ok(Export::Decl(Box::new(s), names))
    }
    fn star_then_ident(&mut self) -> PResult<bool> {
        let pos = self.lx.pos;
        self.lx.next(self.heap)?;
        let t = self.lx.next(self.heap);
        self.lx.pos = pos;
        Ok(t?.kind == Tok::Ident)
    }

    // ---- bindings ------------------------------------------------------

    /// Rejects words that are reserved in strict code or the current context.
    fn check_binding_name(&mut self, t: &Token) -> PResult<()> {
        let n = t.name;
        const RESERVED: [Name; 9] = [
            names::LET,
            names::STATIC,
            names::YIELD,
            names::IMPLEMENTS,
            names::INTERFACE,
            names::PACKAGE,
            names::PRIVATE,
            names::PROTECTED,
            names::PUBLIC,
        ];
        if n == names::AWAIT {
            self.await_ident = Some(t.start);
        }
        if RESERVED.contains(&n) || (n == names::AWAIT && (self.module || self.ctx.is_async || self.ctx.static_block)) {
            return self.fail(format!("Unexpected strict mode reserved word '{}'", self.text(n)), t.start);
        }
        Ok(())
    }

    fn binding_ident(&mut self, kind: VarKind) -> PResult<Name> {
        let t = self.expect(Tok::Ident)?;
        self.check_binding_name(&t)?;
        self.declare(t.name, kind, t.start)?;
        Ok(t.name)
    }

    fn binding(&mut self, kind: VarKind) -> PResult<Pattern> {
        self.enter()?;
        let pos = self.tok.start;
        let p = match self.tok.kind {
            Tok::LBracket => {
                self.advance()?;
                let mut items = Vec::new();
                let mut rest = None;
                loop {
                    if self.eat(Tok::RBracket)? {
                        break;
                    }
                    if self.eat(Tok::Comma)? {
                        items.push(None);
                        continue;
                    }
                    if self.eat(Tok::Ellipsis)? {
                        rest = Some(Box::new(self.binding(kind)?));
                        self.expect(Tok::RBracket)?;
                        break;
                    }
                    items.push(Some(self.binding_elem(kind)?));
                    if !self.at(Tok::RBracket) {
                        self.expect(Tok::Comma)?;
                    }
                }
                Pattern::Array { items, rest, pos }
            }
            Tok::LBrace => {
                self.advance()?;
                let mut props = Vec::new();
                let mut rest = None;
                while !self.eat(Tok::RBrace)? {
                    if self.eat(Tok::Ellipsis)? {
                        let at = self.tok.start;
                        rest = Some(Box::new(Pattern::Ident(self.binding_ident(kind)?, at)));
                        self.expect(Tok::RBrace)?;
                        break;
                    }
                    let t = self.tok;
                    let key = self.prop_name()?;
                    if self.eat(Tok::Colon)? {
                        props.push((key, self.binding_elem(kind)?));
                    } else {
                        if t.kind != Tok::Ident {
                            return self.unexpected();
                        }
                        self.check_binding_name(&t)?;
                        self.declare(t.name, kind, t.start)?;
                        let default = if self.eat(Tok::Assign)? { Some(self.assign_checked()?) } else { None };
                        props.push((key, PatElem { target: Pattern::Ident(t.name, t.start), default }));
                    }
                    if !self.at(Tok::RBrace) {
                        self.expect(Tok::Comma)?;
                    }
                }
                Pattern::Object { props, rest, pos }
            }
            _ => Pattern::Ident(self.binding_ident(kind)?, pos),
        };
        self.depth -= 1;
        Ok(p)
    }

    fn binding_elem(&mut self, kind: VarKind) -> PResult<PatElem> {
        let target = self.binding(kind)?;
        let default = if self.eat(Tok::Assign)? { Some(self.assign_checked()?) } else { None };
        Ok(PatElem { target, default })
    }

    // ---- cover grammar -------------------------------------------------

    fn check_cover(&self) -> PResult<()> {
        match self.cover_error {
            Some((pos, message)) => self.fail(message, pos),
            None => Ok(()),
        }
    }

    /// Reinterprets an expression as an assignment target.
    fn to_pattern(&mut self, e: Expr) -> PResult<Pattern> {
        if self.cover_error.is_some_and(|c| c.0 >= e.pos && c.0 < e.end) {
            self.cover_error = None;
        }
        let invalid = |p: &Self, pos| p.fail("Invalid destructuring assignment target", pos);
        if matches!(e.kind, ExprKind::Array(_) | ExprKind::Object(_)) && self.fixed.contains(&e.pos) {
            return invalid(self, e.pos);
        }
        Ok(match e.kind {
            ExprKind::Ident(n) => {
                if n == names::ARGUMENTS || n == names::EVAL {
                    return self.fail("Unexpected eval or arguments in strict mode", e.pos);
                }
                self.reference(n, e.pos, true);
                Pattern::Ident(n, e.pos)
            }
            ExprKind::Member { optional: false, .. }
            | ExprKind::Index { optional: false, .. }
            | ExprKind::Private { optional: false, .. }
            | ExprKind::SuperMember(_)
            | ExprKind::SuperIndex(_) => Pattern::Expr(e),
            ExprKind::Array(list) => {
                let mut items = Vec::new();
                let mut rest = None;
                let n = list.len();
                for (i, item) in list.into_iter().enumerate() {
                    match item {
                        None => items.push(None),
                        Some(Expr { kind: ExprKind::Spread(inner), pos, .. }) => {
                            if i + 1 != n {
                                return self.fail("Rest element must be last element", pos);
                            }
                            rest = Some(Box::new(self.to_pattern(*inner)?));
                        }
                        Some(e) => items.push(Some(self.to_elem(e)?)),
                    }
                }
                Pattern::Array { items, rest, pos: e.pos }
            }
            ExprKind::Object(list) => {
                let mut props = Vec::new();
                let mut rest = None;
                let n = list.len();
                for (i, p) in list.into_iter().enumerate() {
                    match p {
                        Property::Value(k, v) => props.push((k, self.to_elem(v)?)),
                        Property::CoverInit(name, pos, default) => {
                            if name == names::ARGUMENTS || name == names::EVAL {
                                return self.fail("Unexpected eval or arguments in strict mode", pos);
                            }
                            self.reference(name, pos, true);
                            let elem = PatElem { target: Pattern::Ident(name, pos), default: Some(default) };
                            props.push((PropName::Name(name), elem));
                        }
                        Property::Spread(inner) if i + 1 == n => {
                            let target = self.to_pattern(inner)?;
                            if matches!(target, Pattern::Object { .. } | Pattern::Array { .. }) {
                                return self.fail("`...` must be followed by an assignable reference", e.pos);
                            }
                            rest = Some(Box::new(target));
                        }
                        _ => return invalid(self, e.pos),
                    }
                }
                Pattern::Object { props, rest, pos: e.pos }
            }
            _ => return invalid(self, e.pos),
        })
    }

    fn to_elem(&mut self, e: Expr) -> PResult<PatElem> {
        match e.kind {
            ExprKind::Assign(target, default) if !self.fixed.contains(&e.pos) => {
                Ok(PatElem { target: *target, default: Some(*default) })
            }
            _ => Ok(PatElem { target: self.to_pattern(e)?, default: None }),
        }
    }

    /// Declares the names of a converted arrow parameter and forgets that they
    /// were provisionally logged as assignments.
    fn declare_params(&mut self, p: &Pattern) -> PResult<()> {
        match p {
            Pattern::Ident(n, pos) => {
                if self.fixed.contains(pos) {
                    return self.fail("Invalid destructuring assignment target", *pos);
                }
                self.declare(*n, VarKind::Param, *pos)?;
                self.scope().refs.retain(|r| !(r.assign && r.pos == *pos && r.name == *n));
                Ok(())
            }
            Pattern::Object { props, rest, .. } => {
                for (_, e) in props {
                    self.declare_params(&e.target)?;
                }
                rest.iter().try_for_each(|r| self.declare_params(r))
            }
            Pattern::Array { items, rest, .. } => {
                for e in items.iter().flatten() {
                    self.declare_params(&e.target)?;
                }
                rest.iter().try_for_each(|r| self.declare_params(r))
            }
            Pattern::Expr(e) => self.fail("Invalid destructuring assignment target", e.pos),
        }
    }

    // ---- functions -----------------------------------------------------

    fn function_declaration(&mut self, is_async: bool, start: u32) -> PResult<Box<Function>> {
        // The name binds in the enclosing scope, and the closure is created when
        // that scope is entered.
        let after_star = self.peek()?.kind == Tok::Star;
        let created = self.scope().hoist_pos;
        let pos_before = (self.tok, self.lx.pos, self.prev_end);
        self.advance()?;
        if after_star {
            self.advance()?;
        }
        let name = self.tok;
        if name.kind != Tok::Ident {
            return self.unexpected();
        }
        self.check_binding_name(&name)?;
        self.declare(name.name, VarKind::Function, name.start)?;
        (self.tok, self.lx.pos, self.prev_end) = pos_before;
        self.function(is_async, start, created, false)
    }

    /// Parses from the `function` keyword. Expressions can refer to themselves
    /// by name; declarations do so through the enclosing scope.
    fn function(&mut self, is_async: bool, start: u32, created: u32, is_expr: bool) -> PResult<Box<Function>> {
        self.expect(Tok::Function)?;
        let is_generator = self.eat(Tok::Star)?;
        let name = if self.at(Tok::Ident) {
            let t = self.advance()?;
            if is_expr {
                // The name binds inside the function, where only its own kind counts.
                let ctx = self.ctx;
                (self.ctx.is_async, self.ctx.static_block) = (is_async, false);
                let ok = self.check_binding_name(&t);
                self.ctx = ctx;
                ok?;
                if t.name == names::EVAL || t.name == names::ARGUMENTS {
                    return self.fail("Unexpected eval or arguments in strict mode", t.start);
                }
            }
            Some(t.name)
        } else {
            None
        };
        self.function_rest(FnKind::Normal, is_async, is_generator, name, is_expr, start, created)
    }

    fn function_rest(
        &mut self,
        kind: FnKind,
        is_async: bool,
        is_generator: bool,
        name: Option<Name>,
        is_expr: bool,
        start: u32,
        created: u32,
    ) -> PResult<Box<Function>> {
        let method = kind != FnKind::Normal;
        let saved = self.save(Ctx {
            in_fn: true,
            is_async,
            is_gen: is_generator,
            is_arrow: false,
            super_prop: method,
            super_call: kind == FnKind::DerivedCtor,
            new_target: true,
            class_init: false,
            static_block: false,
        });
        let await_ident = self.await_ident;
        self.scopes
            .push(ScopeB::new(ScopeKind::Function { arrow: false, derived: kind == FnKind::DerivedCtor }, start));
        self.expect(Tok::LParen)?;
        let mut params = Vec::new();
        let mut rest = None;
        while !self.at(Tok::RParen) {
            let mark = self.scope().vars.len();
            if self.eat(Tok::Ellipsis)? {
                rest = Some(self.binding(VarKind::Param)?);
                self.mark_initialized(mark);
                break;
            }
            params.push(self.binding_elem(VarKind::Param)?);
            self.mark_initialized(mark);
            if !self.at(Tok::RParen) {
                self.expect(Tok::Comma)?;
            }
        }
        self.expect(Tok::RParen)?;
        let arity_ok = match kind {
            FnKind::Getter => params.is_empty() && rest.is_none(),
            FnKind::Setter => params.len() == 1 && rest.is_none(),
            _ => true,
        };
        if !arity_ok {
            return self.fail("Getter must have no parameters and setter exactly one", start);
        }
        if let Some(pos) = self.suspends {
            return self.fail("Yield and await expressions are not allowed in formal parameters", pos);
        }
        let simple =
            rest.is_none() && params.iter().all(|p| matches!(p.target, Pattern::Ident(..)) && p.default.is_none());
        let body = self.function_body(simple)?;
        self.await_ident = await_ident;
        let end = self.prev_end;
        let (scope, this_box, self_name) = self.close_function(created, if is_expr { name } else { None });
        self.restore(saved);
        Ok(Box::new(Function {
            name,
            kind,
            is_async,
            is_generator,
            params,
            rest,
            body,
            scope,
            this_box,
            self_name,
            start,
            end,
        }))
    }

    /// Statements between braces, directly in the current function scope. With
    /// `simple` unset, a "use strict" directive is an error.
    fn function_body(&mut self, simple: bool) -> PResult<Vec<Stmt>> {
        let pos = self.tok.start;
        self.scope().hoist_pos = pos;
        self.expect(Tok::LBrace)?;
        let mut body = Vec::new();
        while self.at(Tok::Str) {
            let t = self.tok;
            let s = self.statement(true)?;
            let directive = matches!(&s.kind, StmtKind::Expr(e) if e.end == t.end);
            body.push(s);
            if !directive {
                break;
            }
            if !simple && t.name == names::USE_STRICT && t.end - t.start == 12 {
                return self.fail("Illegal 'use strict' directive in function with non-simple parameter list", t.start);
            }
        }
        while !self.at(Tok::RBrace) {
            body.push(self.statement(true)?);
        }
        self.advance()?;
        Ok(body)
    }

    /// Finishes an arrow function whose parameters were parsed as expressions.
    /// `refs_from` marks where their references start in the current scope's log.
    fn arrow(
        &mut self,
        list: Vec<Expr>,
        rest: Option<Expr>,
        is_async: bool,
        start: u32,
        refs_from: usize,
    ) -> PResult<Expr> {
        if self.tok.nl {
            return self.unexpected();
        }
        if let Some(pos) = self.suspends.filter(|p| *p >= start) {
            return self.fail("Yield and await expressions are not allowed in formal parameters", pos);
        }
        if let Some(pos) = self.await_ident.filter(|p| is_async && *p >= start) {
            return self.fail("Unexpected strict mode reserved word 'await'", pos);
        }
        let simple = rest.is_none() && list.iter().all(|e| matches!(e.kind, ExprKind::Ident(_)));
        let mut params = Vec::new();
        for e in list {
            params.push(self.to_elem(e)?);
        }
        let rest = match rest {
            Some(e) => Some(self.to_pattern(e)?),
            None => None,
        };
        let refs = self.scope().refs.split_off(refs_from);
        let mut s = ScopeB::new(ScopeKind::Function { arrow: true, derived: false }, start);
        s.refs = refs;
        self.scopes.push(s);
        for p in &params {
            self.declare_params(&p.target)?;
        }
        if let Some(r) = &rest {
            self.declare_params(r)?;
        }
        self.mark_initialized(0);
        self.expect(Tok::Arrow)?;
        let outer = self.ctx;
        let no_in = self.no_in;
        let saved = self.save(Ctx { in_fn: true, is_async, is_gen: false, is_arrow: true, ..outer });
        let body = if self.at(Tok::LBrace) {
            self.function_body(simple)?
        } else {
            self.scope().hoist_pos = self.tok.start;
            self.no_in = no_in;
            let e = self.assign_checked()?;
            vec![Stmt { pos: e.pos, kind: StmtKind::Return(Some(e)) }]
        };
        let end = self.prev_end;
        let (scope, _, _) = self.close_function(start, None);
        self.restore(saved);
        let f = Function {
            name: None,
            kind: FnKind::Arrow,
            is_async,
            is_generator: false,
            params,
            rest,
            body,
            scope,
            this_box: false,
            self_name: false,
            start,
            end,
        };
        Ok(Expr { pos: start, end, kind: ExprKind::Function(Box::new(f)) })
    }

    // ---- classes -------------------------------------------------------

    fn class(&mut self, declaration: bool) -> PResult<Box<Class>> {
        let start = self.tok.start;
        self.advance()?;
        let mut name = None;
        if self.at(Tok::Ident) {
            let t = self.advance()?;
            self.check_binding_name(&t)?;
            name = Some(t.name);
            if declaration {
                self.declare(t.name, VarKind::Class, t.start)?;
            }
        } else if declaration {
            return self.unexpected();
        }
        let mark = self.scope().vars.len().saturating_sub(1);
        self.scopes.push(ScopeB::new(ScopeKind::Class, start));
        if let Some(n) = name {
            self.scope().add(n, VarKind::Class, u32::MAX);
        }
        let parent = if self.eat(Tok::Extends)? { Some(self.unary_postfix()?) } else { None };
        self.expect(Tok::LBrace)?;
        self.privates.push(PrivateEnv::default());
        let mut ctor = None;
        let mut members = Vec::new();
        while !self.eat(Tok::RBrace)? {
            if self.eat(Tok::Semi)? {
                continue;
            }
            self.class_member(parent.is_some(), &mut ctor, &mut members)?;
        }
        let env = self.privates.pop().unwrap_or_default();
        for (n, pos) in env.used {
            if !env.declared.contains_key(&n) {
                self.use_private(n, pos)?;
            }
        }
        let end = self.prev_end;
        self.mark_initialized(0);
        let scope = self.close_scope(None);
        if declaration {
            self.mark_initialized(mark);
        }
        Ok(Box::new(Class { name, parent, ctor, members, scope, start, end }))
    }

    /// Logs the use of a private name, to be checked once the class is complete.
    fn use_private(&mut self, name: Name, pos: u32) -> PResult<()> {
        match self.privates.last_mut() {
            Some(env) => {
                env.used.push((name, pos));
                Ok(())
            }
            None => {
                let n = self.text(name);
                self.fail(format!("Private field '{n}' must be declared in an enclosing class"), pos)
            }
        }
    }
    fn declare_private(&mut self, name: Name, is_static: bool, accessor: Option<bool>, pos: u32) -> PResult<()> {
        let text = self.text(name);
        if text == "#constructor" {
            return self.fail("Classes may not have a private field named '#constructor'", pos);
        }
        let (getter, setter) = (accessor == Some(true), accessor == Some(false));
        let Some(env) = self.privates.last_mut() else { return self.unexpected() };
        match env.declared.get_mut(&name) {
            None => {
                env.declared.insert(name, (is_static, getter, setter));
                Ok(())
            }
            // A getter and a setter may share a name.
            Some((s, g, t)) if *s == is_static && ((getter && !*g && *t) || (setter && *g && !*t)) => {
                (*g, *t) = (true, true);
                Ok(())
            }
            Some(_) => self.fail(format!("Identifier '{text}' has already been declared"), pos),
        }
    }

    fn class_member(&mut self, derived: bool, ctor: &mut Option<Box<Function>>, out: &mut Vec<Member>) -> PResult<()> {
        let mut pos = self.tok.start;
        // `static`, `async`, `get`, `set` are modifiers only if a name follows.
        let is_modifier = |k: Tok| !matches!(k, Tok::LParen | Tok::Assign | Tok::Semi | Tok::RBrace);
        let mut is_static = false;
        if self.at_word(names::STATIC) {
            let next = self.peek()?;
            if next.kind == Tok::LBrace {
                self.advance()?;
                let (body, scope) = self.static_block(pos)?;
                let key = PropName::Name(names::EMPTY);
                out.push(Member { key, is_static: true, kind: MemberKind::StaticBlock { body, scope }, pos });
                return Ok(());
            }
            if is_modifier(next.kind) {
                self.advance()?;
                is_static = true;
                pos = self.tok.start;
            }
        }
        let (mut is_async, mut is_gen, mut accessor) = (false, false, None);
        if self.at_word(names::ASYNC) {
            let next = self.peek()?;
            if is_modifier(next.kind) && !next.nl {
                self.advance()?;
                is_async = true;
            }
        } else if self.at_word(names::GET) || self.at_word(names::SET) {
            if is_modifier(self.peek()?.kind) {
                accessor = Some(self.advance()?.name == names::GET);
            }
        }
        if self.eat(Tok::Star)? {
            is_gen = true;
        }
        let start = self.tok.start;
        let key = if self.at(Tok::PrivateName) {
            let name = self.advance()?.name;
            self.declare_private(name, is_static, accessor, start)?;
            PropName::Private(name)
        } else {
            self.prop_name()?
        };
        let named = |n: Name| matches!(key, PropName::Name(k) if k == n);
        let is_field = accessor.is_none() && !self.at(Tok::LParen);
        if is_static && named(names::PROTOTYPE) {
            return self.fail("Classes may not have a static property named 'prototype'", start);
        }
        if named(names::CONSTRUCTOR) {
            if is_field {
                return self.fail("Classes may not have a field named 'constructor'", start);
            }
            if accessor.is_some() && !is_static {
                return self.fail("Class constructor may not be an accessor", start);
            }
        }
        if let Some(getter) = accessor {
            let kind = if getter { FnKind::Getter } else { FnKind::Setter };
            let f = self.function_rest(kind, false, false, None, false, pos, start)?;
            let kind = if getter { MemberKind::Getter(f) } else { MemberKind::Setter(f) };
            out.push(Member { key, is_static, kind, pos });
            return Ok(());
        }
        if self.at(Tok::LParen) {
            if !is_static && named(names::CONSTRUCTOR) {
                if ctor.is_some() {
                    return self.fail("A class may only have one constructor", start);
                }
                if is_async || is_gen {
                    return self.fail("Class constructor may not be async or a generator", start);
                }
                let kind = if derived { FnKind::DerivedCtor } else { FnKind::BaseCtor };
                *ctor = Some(self.function_rest(kind, false, false, None, false, pos, start)?);
                return Ok(());
            }
            let f = self.function_rest(FnKind::Method, is_async, is_gen, None, false, pos, start)?;
            out.push(Member { key, is_static, kind: MemberKind::Method(f), pos });
            return Ok(());
        }
        if is_async || is_gen {
            return self.unexpected();
        }
        let key_var = if let PropName::Computed(_) = key {
            let n = self.hidden_name("key");
            let s = self.scope();
            let i = s.add(n, VarKind::Const, 0);
            s.vars[i].captured = true;
            Some(n)
        } else {
            None
        };
        let class_start = self.scope().hoist_pos;
        let saved = self.save(Ctx {
            in_fn: true,
            is_async: false,
            is_gen: false,
            is_arrow: false,
            super_prop: true,
            super_call: false,
            new_target: true,
            class_init: true,
            static_block: false,
        });
        self.scopes.push(ScopeB::new(ScopeKind::Function { arrow: false, derived: false }, start));
        let init = if self.eat(Tok::Assign)? { Some(self.assign_checked()?) } else { None };
        let (scope, _, _) = self.close_function(class_start, None);
        self.restore(saved);
        self.semicolon()?;
        out.push(Member { key, is_static, kind: MemberKind::Field { init, scope, key_var }, pos });
        Ok(())
    }

    fn static_block(&mut self, pos: u32) -> PResult<(Vec<Stmt>, Scope)> {
        let class_start = self.scope().hoist_pos;
        let saved = self.save(Ctx {
            in_fn: false,
            is_async: false,
            is_gen: false,
            is_arrow: false,
            super_prop: true,
            super_call: false,
            new_target: true,
            class_init: true,
            static_block: true,
        });
        let allow = std::mem::replace(&mut self.allow_await, false);
        self.scopes.push(ScopeB::new(ScopeKind::Function { arrow: false, derived: false }, pos));
        let body = self.function_body(true)?;
        let (scope, _, _) = self.close_function(class_start, None);
        self.allow_await = allow;
        self.restore(saved);
        Ok((body, scope))
    }

    /// Property name in object literals, classes and patterns.
    fn prop_name(&mut self) -> PResult<PropName> {
        let t = self.tok;
        Ok(match t.kind {
            Tok::Str => {
                self.advance()?;
                match self.heap.key_from_str(t.name) {
                    PropKey::Index(i) => PropName::Index(i),
                    PropKey::Name(n) => PropName::Name(StrId(n.0)),
                }
            }
            Tok::Num => {
                self.advance()?;
                let s = crate::numconv::number_to_string(t.num);
                match self.heap.key(&s) {
                    PropKey::Index(i) => PropName::Index(i),
                    PropKey::Name(n) => PropName::Name(StrId(n.0)),
                }
            }
            Tok::BigInt => {
                self.advance()?;
                match self.heap.key_from_str(t.name) {
                    PropKey::Index(i) => PropName::Index(i),
                    PropKey::Name(NameKey(n)) => PropName::Name(StrId(n)),
                }
            }
            Tok::LBracket => {
                self.advance()?;
                let no_in = std::mem::replace(&mut self.no_in, false);
                let e = self.assign_checked()?;
                self.no_in = no_in;
                self.expect(Tok::RBracket)?;
                PropName::Computed(e)
            }
            _ if t.name != names::EMPTY && t.kind != Tok::PrivateName => {
                self.advance()?;
                PropName::Name(t.name)
            }
            _ => return self.unexpected(),
        })
    }

    // ---- expressions ---------------------------------------------------

    fn expression(&mut self) -> PResult<Expr> {
        let outer = self.cover_error.take();
        let e = self.expression_cover()?;
        self.check_cover()?;
        self.cover_error = outer;
        Ok(e)
    }

    fn expression_cover(&mut self) -> PResult<Expr> {
        let first = self.assign()?;
        if !self.at(Tok::Comma) {
            return Ok(first);
        }
        let pos = first.pos;
        let mut list = vec![first];
        while self.eat(Tok::Comma)? {
            list.push(self.assign()?);
        }
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Seq(list) })
    }

    fn assign_checked(&mut self) -> PResult<Expr> {
        let outer = self.cover_error.take();
        let e = self.assign()?;
        self.check_cover()?;
        self.cover_error = outer;
        Ok(e)
    }

    fn assign(&mut self) -> PResult<Expr> {
        self.enter()?;
        let r = self.assign_inner();
        self.depth -= 1;
        r
    }

    fn assign_inner(&mut self) -> PResult<Expr> {
        let start = self.tok.start;
        if self.ctx.is_gen && self.at_word(names::YIELD) {
            return self.yield_expr();
        }
        let refs_from = self.scope().refs.len();
        let simple_ident = self.at(Tok::Ident);
        self.arrow_at = start;
        let left = self.conditional()?;
        if self.at(Tok::Arrow) && simple_ident {
            // `x => …`: a bare identifier directly followed by the arrow.
            if let ExprKind::Ident(_) = left.kind {
                return self.arrow(vec![left], None, false, start, refs_from);
            }
        }
        let k = self.tok.kind;
        if k == Tok::Assign {
            let target = self.to_pattern(left)?;
            self.advance()?;
            let value = self.assign()?;
            let end = self.prev_end;
            return Ok(Expr { pos: start, end, kind: ExprKind::Assign(Box::new(target), Box::new(value)) });
        }
        let op = match k {
            Tok::PlusAssign => Ok(BinOp::Add),
            Tok::MinusAssign => Ok(BinOp::Sub),
            Tok::StarAssign => Ok(BinOp::Mul),
            Tok::SlashAssign => Ok(BinOp::Div),
            Tok::PercentAssign => Ok(BinOp::Mod),
            Tok::StarStarAssign => Ok(BinOp::Exp),
            Tok::ShlAssign => Ok(BinOp::Shl),
            Tok::ShrAssign => Ok(BinOp::Shr),
            Tok::UShrAssign => Ok(BinOp::UShr),
            Tok::AmpAssign => Ok(BinOp::BitAnd),
            Tok::PipeAssign => Ok(BinOp::BitOr),
            Tok::CaretAssign => Ok(BinOp::BitXor),
            Tok::AmpAmpAssign => Err(LogicalOp::And),
            Tok::PipePipeAssign => Err(LogicalOp::Or),
            Tok::QuestionQuestionAssign => Err(LogicalOp::Nullish),
            _ => return Ok(left),
        };
        self.check_simple_target(&left)?;
        self.advance()?;
        let value = Box::new(self.assign_checked()?);
        let left = Box::new(left);
        let kind = match op {
            Ok(op) => ExprKind::AssignOp(op, left, value),
            Err(op) => ExprKind::AssignLogical(op, left, value),
        };
        Ok(Expr { pos: start, end: self.prev_end, kind })
    }

    fn check_simple_target(&mut self, e: &Expr) -> PResult<()> {
        match &e.kind {
            ExprKind::Ident(n) if *n != names::ARGUMENTS && *n != names::EVAL => {
                self.reference(*n, e.pos, true);
                Ok(())
            }
            ExprKind::Member { optional: false, .. }
            | ExprKind::Index { optional: false, .. }
            | ExprKind::Private { optional: false, .. }
            | ExprKind::SuperMember(_)
            | ExprKind::SuperIndex(_) => Ok(()),
            _ => self.fail("Invalid left-hand side in assignment", e.pos),
        }
    }

    fn yield_expr(&mut self) -> PResult<Expr> {
        let pos = self.advance()?.start;
        self.suspends = Some(pos);
        let none = self.tok.nl
            || matches!(
                self.tok.kind,
                Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Comma | Tok::Semi | Tok::Colon | Tok::Eof | Tok::In
            );
        let kind = if none {
            ExprKind::Yield(None)
        } else if self.eat(Tok::Star)? {
            ExprKind::YieldStar(Box::new(self.assign_checked()?))
        } else {
            ExprKind::Yield(Some(Box::new(self.assign_checked()?)))
        };
        Ok(Expr { pos, end: self.prev_end, kind })
    }

    /// Whether `e` is an arrow function that was only just parsed: no operator
    /// can apply to it without parentheses.
    fn bare_arrow(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Function(f) if f.kind == FnKind::Arrow && f.end == self.prev_end)
    }

    fn conditional(&mut self) -> PResult<Expr> {
        let test = self.binary(0)?;
        if !self.at(Tok::Question) || self.bare_arrow(&test) {
            return Ok(test);
        }
        self.check_cover()?;
        self.advance()?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let a = self.assign_checked()?;
        self.no_in = no_in;
        self.expect(Tok::Colon)?;
        let b = self.assign_checked()?;
        let pos = test.pos;
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Cond(Box::new(test), Box::new(a), Box::new(b)) })
    }

    fn binary(&mut self, min: u8) -> PResult<Expr> {
        let before = std::mem::take(&mut self.chain);
        let e = self.binary_chain(min);
        self.chain = self.chain.max(before);
        e
    }

    fn binary_chain(&mut self, min: u8) -> PResult<Expr> {
        let paren = self.at(Tok::LParen);
        // Whether the left operand starts with a unary operator; constants such
        // as `-1` lose theirs to folding.
        let mut unary = matches!(
            self.tok.kind,
            Tok::Minus | Tok::Plus | Tok::Bang | Tok::Tilde | Tok::TypeOf | Tok::Void | Tok::Delete
        );
        let mut left = if self.at(Tok::PrivateName) {
            // `#x in obj`
            let t = self.advance()?;
            self.use_private(t.name, t.start)?;
            if !self.at(Tok::In) || min > 7 {
                return self.unexpected();
            }
            self.advance()?;
            let right = self.binary(8)?;
            let kind = ExprKind::PrivateIn(t.name, Box::new(right));
            Expr { pos: t.start, end: self.prev_end, kind }
        } else {
            self.unary()?
        };
        if self.bare_arrow(&left) {
            return Ok(left);
        }
        let mut left_paren = paren;
        loop {
            use BinOp::*;
            let k = self.tok.kind;
            let (prec, op) = match k {
                Tok::QuestionQuestion => (1, Err(LogicalOp::Nullish)),
                Tok::PipePipe => (2, Err(LogicalOp::Or)),
                Tok::AmpAmp => (3, Err(LogicalOp::And)),
                Tok::Pipe => (4, Ok(BitOr)),
                Tok::Caret => (5, Ok(BitXor)),
                Tok::Amp => (6, Ok(BitAnd)),
                Tok::EqEq => (7, Ok(Eq)),
                Tok::NotEq => (7, Ok(Ne)),
                Tok::EqEqEq => (7, Ok(SEq)),
                Tok::NotEqEq => (7, Ok(SNe)),
                Tok::Lt => (8, Ok(Lt)),
                Tok::Le => (8, Ok(Le)),
                Tok::Gt => (8, Ok(Gt)),
                Tok::Ge => (8, Ok(Ge)),
                Tok::InstanceOf => (8, Ok(InstanceOf)),
                Tok::In if !self.no_in => (8, Ok(In)),
                Tok::Shl => (9, Ok(Shl)),
                Tok::Shr => (9, Ok(Shr)),
                Tok::UShr => (9, Ok(UShr)),
                Tok::Plus => (10, Ok(Add)),
                Tok::Minus => (10, Ok(Sub)),
                Tok::Star => (11, Ok(Mul)),
                Tok::Slash => (11, Ok(Div)),
                Tok::Percent => (11, Ok(Mod)),
                Tok::StarStar => (12, Ok(Exp)),
                _ => return Ok(left),
            };
            if prec < min || (prec == min && min != 0 && op != Ok(Exp)) {
                return Ok(left);
            }
            self.check_cover()?;
            if op == Ok(Exp) && !left_paren && (unary || matches!(left.kind, ExprKind::Await(_))) {
                return self.fail(
                    "Unary operator used immediately before exponentiation expression; use parentheses",
                    left.pos,
                );
            }
            self.advance()?;
            let chain = self.chain;
            let right_paren = self.at(Tok::LParen);
            // Exponentiation is right associative.
            let right = if op == Ok(Exp) {
                self.enter()?;
                let right = self.binary(prec - 1)?;
                self.depth -= 1;
                right
            } else {
                self.binary(prec)?
            };
            self.check_cover()?;
            self.grow(chain)?;
            if let Err(l) = op {
                let mixes = |e: &Expr, paren: bool| {
                    !paren
                        && match &e.kind {
                            ExprKind::Logical(o, ..) => (*o == LogicalOp::Nullish) != (l == LogicalOp::Nullish),
                            _ => false,
                        }
                };
                if mixes(&left, left_paren) || mixes(&right, right_paren) {
                    return self.fail("Cannot mix ?? with || or && without parentheses", self.tok.start);
                }
            }
            let pos = left.pos;
            let kind = match op {
                Ok(op) => ExprKind::Binary(op, Box::new(left), Box::new(right)),
                Err(op) => ExprKind::Logical(op, Box::new(left), Box::new(right)),
            };
            left = Expr { pos, end: self.prev_end, kind };
            left_paren = false;
            unary = false;
        }
    }

    fn unary(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        let op = match self.tok.kind {
            Tok::Bang => UnaryOp::Not,
            Tok::Minus => UnaryOp::Neg,
            Tok::Plus => UnaryOp::Plus,
            Tok::Tilde => UnaryOp::BitNot,
            Tok::TypeOf => UnaryOp::TypeOf,
            Tok::Void => UnaryOp::Void,
            Tok::Delete => UnaryOp::Delete,
            Tok::PlusPlus | Tok::MinusMinus => {
                let inc = self.advance()?.kind == Tok::PlusPlus;
                let target = self.unary()?;
                self.check_simple_target(&target)?;
                let kind = ExprKind::Update { inc, prefix: true, target: Box::new(target) };
                return Ok(Expr { pos, end: self.prev_end, kind });
            }
            Tok::Ident if self.at_word(names::AWAIT) => {
                let top_level = self.allow_await && !self.ctx.in_fn;
                if !self.ctx.is_async && !top_level {
                    // `await` is an ordinary name here; point out the likely
                    // mistake when an operand follows.
                    let next = self.peek()?;
                    let operand = matches!(
                        next.kind,
                        Tok::Ident | Tok::Num | Tok::Str | Tok::New | Tok::This | Tok::LBracket | Tok::Function
                    );
                    if self.module || self.ctx.static_block || (operand && !next.nl) {
                        return self
                            .fail("await is only valid in async functions and the top level bodies of modules", pos);
                    }
                    return self.postfix();
                }
                self.has_await |= !self.ctx.in_fn;
                self.suspends = Some(pos);
                self.advance()?;
                self.enter()?;
                let e = self.unary()?;
                self.depth -= 1;
                return Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Await(Box::new(e)) });
            }
            _ => return self.postfix(),
        };
        self.advance()?;
        self.enter()?;
        let e = self.unary()?;
        self.depth -= 1;
        self.check_cover()?;
        if op == UnaryOp::Delete {
            let mut target = &e.kind;
            while let ExprKind::Chain(inner) = target {
                target = &inner.kind;
            }
            match target {
                ExprKind::Ident(_) => return self.fail("Delete of an unqualified identifier in strict mode", pos),
                ExprKind::Private { .. } => return self.fail("Private fields can not be deleted", pos),
                _ => {}
            }
        }
        // Fold negative literals so `-1` is a constant.
        if let (UnaryOp::Neg, ExprKind::Num(n)) = (op, &e.kind) {
            return Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Num(-n) });
        }
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Unary(op, Box::new(e)) })
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let e = self.unary_postfix()?;
        if (self.at(Tok::PlusPlus) || self.at(Tok::MinusMinus)) && !self.tok.nl {
            self.check_simple_target(&e)?;
            let inc = self.advance()?.kind == Tok::PlusPlus;
            let pos = e.pos;
            let kind = ExprKind::Update { inc, prefix: false, target: Box::new(e) };
            return Ok(Expr { pos, end: self.prev_end, kind });
        }
        Ok(e)
    }

    fn arguments(&mut self) -> PResult<Vec<Expr>> {
        self.expect(Tok::LParen)?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut args = Vec::new();
        while !self.at(Tok::RParen) {
            let pos = self.tok.start;
            if self.eat(Tok::Ellipsis)? {
                let e = self.assign_checked()?;
                args.push(Expr { pos, end: self.prev_end, kind: ExprKind::Spread(Box::new(e)) });
            } else {
                args.push(self.assign_checked()?);
            }
            if !self.at(Tok::RParen) {
                self.expect(Tok::Comma)?;
            }
        }
        self.no_in = no_in;
        self.advance()?;
        Ok(args)
    }

    /// LeftHandSideExpression: primary followed by calls and member accesses.
    fn unary_postfix(&mut self) -> PResult<Expr> {
        let before = std::mem::take(&mut self.chain);
        let e = self.postfix_chain();
        self.chain = self.chain.max(before);
        e
    }

    fn postfix_chain(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        let mut e = if self.at(Tok::New) { self.new_expr()? } else { self.primary()? };
        // An arrow function is not a member expression.
        if self.bare_arrow(&e) {
            return Ok(e);
        }
        let mut chained = false;
        loop {
            let chain = self.chain;
            let kind = match self.tok.kind {
                Tok::Dot | Tok::QuestionDot => {
                    self.check_cover()?;
                    let optional = self.advance()?.kind == Tok::QuestionDot;
                    chained |= optional;
                    match self.tok.kind {
                        Tok::LParen if optional => {
                            let args = self.arguments()?;
                            ExprKind::Call { callee: Box::new(e), args, optional }
                        }
                        Tok::LBracket if optional => self.index(e, optional)?,
                        Tok::PrivateName => {
                            let t = self.advance()?;
                            self.use_private(t.name, t.start)?;
                            ExprKind::Private { object: Box::new(e), name: t.name, optional }
                        }
                        _ if self.tok.name != names::EMPTY && self.tok.kind != Tok::Str => {
                            let name = self.advance()?.name;
                            if name == names::LENGTH && self.swap_arguments_ref(&e) {
                                // `arguments.length` needs no arguments object.
                                ExprKind::Ident(names::ARG_COUNT)
                            } else {
                                ExprKind::Member { object: Box::new(e), name, optional }
                            }
                        }
                        _ => return self.unexpected(),
                    }
                }
                Tok::LBracket => {
                    self.check_cover()?;
                    self.index(e, false)?
                }
                Tok::LParen => {
                    self.check_cover()?;
                    let args = self.arguments()?;
                    ExprKind::Call { callee: Box::new(e), args, optional: false }
                }
                Tok::TemplateFull | Tok::TemplateHead => {
                    if chained {
                        return self.fail("Invalid tagged template on optional chain", self.tok.start);
                    }
                    let t = self.template()?;
                    ExprKind::TaggedTemplate(Box::new((e, t)))
                }
                _ => break,
            };
            self.grow(chain)?;
            e = Expr { pos, end: self.prev_end, kind };
        }
        if chained {
            let end = e.end;
            e = Expr { pos, end, kind: ExprKind::Chain(Box::new(e)) };
        }
        Ok(e)
    }

    /// Turns a just logged reference to `arguments` into one to its length.
    fn swap_arguments_ref(&mut self, e: &Expr) -> bool {
        if !matches!(e.kind, ExprKind::Ident(names::ARGUMENTS)) || !self.ctx.in_fn {
            return false;
        }
        match self.scope().refs.last_mut() {
            Some(r) if r.name == names::ARGUMENTS && r.pos == e.pos => {
                r.name = names::ARG_COUNT;
                true
            }
            _ => false,
        }
    }

    fn index(&mut self, object: Expr, optional: bool) -> PResult<ExprKind> {
        self.advance()?;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let index = self.expression()?;
        self.no_in = no_in;
        self.expect(Tok::RBracket)?;
        // `a["b"]` is `a.b`.
        if let ExprKind::Str(s) = index.kind {
            if let PropKey::Name(n) = self.heap.key_from_str(s) {
                return Ok(ExprKind::Member { object: Box::new(object), name: StrId(n.0), optional });
            }
        }
        Ok(ExprKind::Index { object: Box::new(object), index: Box::new(index), optional })
    }

    fn new_expr(&mut self) -> PResult<Expr> {
        let pos = self.advance()?.start;
        if self.at(Tok::Dot) {
            self.advance()?;
            if !self.at_word(names::TARGET) || !self.ctx.new_target {
                return self.fail("new.target expression is not allowed here", pos);
            }
            self.advance()?;
            self.reference(names::NEW_TARGET, pos, false);
            return Ok(Expr { pos, end: self.prev_end, kind: ExprKind::NewTarget });
        }
        if self.at(Tok::Import) && self.peek()?.kind != Tok::Dot {
            return self.fail("Cannot use new with import", pos);
        }
        self.enter()?;
        let cpos = self.tok.start;
        let mut callee = if self.at(Tok::New) { self.new_expr()? } else { self.primary()? };
        loop {
            let chain = self.chain;
            let kind = match self.tok.kind {
                Tok::Dot => {
                    self.advance()?;
                    if self.at(Tok::PrivateName) {
                        let t = self.advance()?;
                        self.use_private(t.name, t.start)?;
                        ExprKind::Private { object: Box::new(callee), name: t.name, optional: false }
                    } else if self.tok.name != names::EMPTY && self.tok.kind != Tok::Str {
                        let name = self.advance()?.name;
                        ExprKind::Member { object: Box::new(callee), name, optional: false }
                    } else {
                        return self.unexpected();
                    }
                }
                Tok::LBracket => self.index(callee, false)?,
                Tok::TemplateFull | Tok::TemplateHead => {
                    let t = self.template()?;
                    ExprKind::TaggedTemplate(Box::new((callee, t)))
                }
                _ => break,
            };
            self.grow(chain)?;
            callee = Expr { pos: cpos, end: self.prev_end, kind };
        }
        self.depth -= 1;
        let args = if self.at(Tok::LParen) { self.arguments()? } else { Vec::new() };
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::New(Box::new(callee), args) })
    }

    fn template(&mut self) -> PResult<TemplateLit> {
        let mut quasis = Vec::new();
        let mut exprs = Vec::new();
        let (cooked, raw, mut last) = self.lx.template;
        quasis.push((cooked, raw));
        while !last {
            // The current token is the template head (or the closing brace of the
            // previous substitution); the lexer sits right after `${`.
            self.tok = self.lx.next(self.heap)?;
            let no_in = std::mem::replace(&mut self.no_in, false);
            exprs.push(self.expression()?);
            self.no_in = no_in;
            if !self.at(Tok::RBrace) {
                return self.unexpected();
            }
            self.lx.pos = self.tok.end as usize;
            self.lx.template_part(self.heap)?;
            let (cooked, raw, l) = self.lx.template;
            quasis.push((cooked, raw));
            last = l;
        }
        self.prev_end = self.lx.pos as u32;
        self.tok = self.lx.next(self.heap)?;
        Ok(TemplateLit { quasis, exprs })
    }

    fn use_this(&mut self, pos: u32) {
        if self.ctx.is_arrow {
            self.reference(names::THIS, pos, false);
        }
    }

    fn primary(&mut self) -> PResult<Expr> {
        let t = self.tok;
        let pos = t.start;
        let simple = |p: &mut Self, kind| {
            p.advance()?;
            Ok(Expr { pos, end: p.prev_end, kind })
        };
        match t.kind {
            Tok::Num => simple(self, ExprKind::Num(t.num)),
            Tok::Str => simple(self, ExprKind::Str(t.name)),
            Tok::BigInt => {
                let digits = self.text(t.name).into_boxed_str();
                simple(self, ExprKind::BigInt(digits))
            }
            Tok::Null => simple(self, ExprKind::Null),
            Tok::True => simple(self, ExprKind::Bool(true)),
            Tok::False => simple(self, ExprKind::Bool(false)),
            Tok::This => {
                self.use_this(pos);
                simple(self, ExprKind::This)
            }
            Tok::Ident => self.identifier(),
            Tok::LParen => self.paren(false, pos),
            Tok::LBracket => self.array_literal(),
            Tok::LBrace => self.object_literal(),
            Tok::Function => {
                let f = self.function(false, pos, pos, true)?;
                Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Function(f) })
            }
            Tok::Class => {
                let c = self.class(false)?;
                Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Class(c) })
            }
            Tok::TemplateFull | Tok::TemplateHead => {
                let t = self.template()?;
                if t.quasis.iter().any(|q| q.0.is_none()) {
                    return self.fail("Invalid escape sequence in template", pos);
                }
                Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Template(Box::new(t)) })
            }
            Tok::Slash | Tok::SlashAssign => {
                let (source, flags) = self.lx.regexp(t.start, self.heap)?;
                if let Err(e) = crate::regexp::check(self.heap[source].view(), self.heap[flags].view()) {
                    let text = self.text(source);
                    return self.fail(format!("Invalid regular expression: /{text}/{}: {e}", self.text(flags)), pos);
                }
                self.prev_end = self.lx.pos as u32;
                self.tok = self.lx.next(self.heap)?;
                Ok(Expr { pos, end: self.prev_end, kind: ExprKind::RegExp(source, flags) })
            }
            Tok::Super => {
                self.advance()?;
                self.use_this(pos);
                match self.tok.kind {
                    Tok::LParen => {
                        if !self.ctx.super_call {
                            return self.fail("'super' keyword unexpected here", pos);
                        }
                        self.reference(CTOR, pos, false);
                        self.reference(names::NEW_TARGET, pos, false);
                        let args = self.arguments()?;
                        return Ok(Expr { pos, end: self.prev_end, kind: ExprKind::SuperCall(args) });
                    }
                    Tok::Dot | Tok::LBracket if self.ctx.super_prop => {}
                    _ => return self.fail("'super' keyword unexpected here", pos),
                }
                self.reference(names::HOME, pos, false);
                let kind = if self.eat(Tok::Dot)? {
                    if self.tok.name == names::EMPTY || matches!(self.tok.kind, Tok::Str | Tok::PrivateName) {
                        return self.unexpected();
                    }
                    ExprKind::SuperMember(self.advance()?.name)
                } else {
                    self.advance()?;
                    let e = self.expression()?;
                    self.expect(Tok::RBracket)?;
                    ExprKind::SuperIndex(Box::new(e))
                };
                Ok(Expr { pos, end: self.prev_end, kind })
            }
            Tok::Import => {
                self.advance()?;
                if self.eat(Tok::Dot)? {
                    if !self.at_word(names::META) || !self.module {
                        return self.fail("Cannot use 'import.meta' outside a module", pos);
                    }
                    return simple(self, ExprKind::ImportMeta);
                }
                self.expect(Tok::LParen)?;
                let e = self.assign_checked()?;
                if self.eat(Tok::Comma)? && !self.at(Tok::RParen) {
                    self.assign_checked()?;
                    self.eat(Tok::Comma)?;
                }
                self.expect(Tok::RParen)?;
                Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Import(Box::new(e)) })
            }
            _ => self.unexpected(),
        }
    }

    fn identifier(&mut self) -> PResult<Expr> {
        let t = self.tok;
        let pos = t.start;
        if t.name == names::ASYNC && !t.escaped {
            let next = self.peek()?;
            if !next.nl {
                match next.kind {
                    Tok::Function => {
                        self.advance()?;
                        let f = self.function(true, pos, pos, true)?;
                        return Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Function(f) });
                    }
                    Tok::Ident if self.arrow_at == pos => {
                        // `async x => …`
                        let before = (self.tok, self.lx.pos, self.prev_end);
                        self.advance()?;
                        let refs_from = self.scope().refs.len();
                        let id = self.advance()?;
                        if !self.at(Tok::Arrow) {
                            if id.name != names::OF {
                                return self.unexpected();
                            }
                            // `for (async of …)`
                            (self.tok, self.lx.pos, self.prev_end) = before;
                            self.advance()?;
                            self.reference(names::ASYNC, pos, false);
                            return Ok(Expr { pos, end: t.end, kind: ExprKind::Ident(names::ASYNC) });
                        }
                        self.check_binding_name(&id)?;
                        self.reference(id.name, id.start, false);
                        let e = Expr { pos: id.start, end: id.end, kind: ExprKind::Ident(id.name) };
                        return self.arrow(vec![e], None, true, pos, refs_from);
                    }
                    Tok::LParen => {
                        self.advance()?;
                        return self.paren(true, pos);
                    }
                    _ => {}
                }
            }
        }
        self.check_binding_name(&t)?;
        self.check_arguments(&t)?;
        self.advance()?;
        self.reference(t.name, pos, false);
        Ok(Expr { pos, end: t.end, kind: ExprKind::Ident(t.name) })
    }

    fn check_arguments(&self, t: &Token) -> PResult<()> {
        if self.ctx.class_init && t.name == names::ARGUMENTS {
            return self
                .fail("'arguments' is not allowed in class field initializer or static initialization block", t.start);
        }
        Ok(())
    }

    /// `( … )`: a parenthesised expression, arrow parameters, or (after `async`)
    /// possibly call arguments.
    fn paren(&mut self, is_async: bool, start: u32) -> PResult<Expr> {
        let refs_from = self.scope().refs.len();
        let may_be_arrow = self.arrow_at == start;
        let open = self.expect(Tok::LParen)?.start;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let outer_cover = self.cover_error.take();
        let mut list = Vec::new();
        let mut rest = None;
        let mut trailing_comma = false;
        while !self.at(Tok::RParen) {
            trailing_comma = false;
            let pos = self.tok.start;
            if self.eat(Tok::Ellipsis)? {
                let e = self.assign()?;
                if is_async && !self.at(Tok::RParen) {
                    // `async(...args, more)` is a call.
                    list.push(Expr { pos, end: self.prev_end, kind: ExprKind::Spread(Box::new(e)) });
                    self.expect(Tok::Comma)?;
                    continue;
                }
                rest = Some(e);
                break;
            }
            list.push(self.assign()?);
            if !self.at(Tok::RParen) {
                self.expect(Tok::Comma)?;
                trailing_comma = true;
            }
        }
        self.expect(Tok::RParen)?;
        self.no_in = no_in;
        if self.at(Tok::Arrow) && !self.tok.nl && may_be_arrow {
            let e = self.arrow(list, rest, is_async, start, refs_from)?;
            self.cover_error = outer_cover;
            return Ok(e);
        }
        self.check_cover()?;
        self.cover_error = outer_cover;
        if is_async {
            // It was a call to a function named `async` after all.
            self.reference(names::ASYNC, start, false);
            if let Some(r) = rest {
                list.push(Expr { pos: r.pos, end: r.end, kind: ExprKind::Spread(Box::new(r)) });
            }
            let callee = Expr { pos: start, end: start + 5, kind: ExprKind::Ident(names::ASYNC) };
            let kind = ExprKind::Call { callee: Box::new(callee), args: list, optional: false };
            return Ok(Expr { pos: start, end: self.prev_end, kind });
        }
        if list.is_empty() || rest.is_some() || trailing_comma {
            return self.unexpected();
        }
        if list.len() == 1 {
            let e = list.remove(0);
            // `({a}) = 1` and `[(a = 1)] = b` are not assignment patterns.
            if matches!(e.kind, ExprKind::Ident(_) | ExprKind::Object(_) | ExprKind::Array(_) | ExprKind::Assign(..)) {
                self.fixed.insert(e.pos);
            }
            // Keep the inner span for error messages but let the parentheses
            // delimit optional chains and function names.
            return Ok(e);
        }
        Ok(Expr { pos: open, end: self.prev_end, kind: ExprKind::Seq(list) })
    }

    fn array_literal(&mut self) -> PResult<Expr> {
        let pos = self.advance()?.start;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut list = Vec::new();
        while !self.at(Tok::RBracket) {
            if self.eat(Tok::Comma)? {
                list.push(None);
                continue;
            }
            let at = self.tok.start;
            if self.eat(Tok::Ellipsis)? {
                let e = self.assign()?;
                list.push(Some(Expr { pos: at, end: self.prev_end, kind: ExprKind::Spread(Box::new(e)) }));
                if self.at(Tok::Comma) {
                    self.fixed.insert(pos);
                }
            } else {
                list.push(Some(self.assign()?));
            }
            if !self.at(Tok::RBracket) {
                self.expect(Tok::Comma)?;
            }
        }
        self.no_in = no_in;
        self.advance()?;
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Array(list) })
    }

    fn object_literal(&mut self) -> PResult<Expr> {
        let pos = self.advance()?.start;
        let no_in = std::mem::replace(&mut self.no_in, false);
        let mut props = Vec::new();
        let mut has_proto = false;
        while !self.at(Tok::RBrace) {
            let at = self.tok.start;
            let shorthand = self.lx.next_byte() != b':';
            let p = self.property()?;
            match &p {
                Property::Value(PropName::Name(names::PROTO), _) if !shorthand => {
                    if has_proto {
                        let error = (at, "Duplicate __proto__ fields are not allowed in object literals");
                        self.cover_error.get_or_insert(error);
                    }
                    has_proto = true;
                }
                Property::Spread(_) if self.at(Tok::Comma) => {
                    self.fixed.insert(pos);
                }
                _ => {}
            }
            props.push(p);
            if !self.at(Tok::RBrace) {
                self.expect(Tok::Comma)?;
            }
        }
        self.no_in = no_in;
        self.advance()?;
        Ok(Expr { pos, end: self.prev_end, kind: ExprKind::Object(props) })
    }

    fn property(&mut self) -> PResult<Property> {
        if self.eat(Tok::Ellipsis)? {
            return Ok(Property::Spread(self.assign()?));
        }
        let first = self.tok;
        let pos = first.start;
        let is_modifier = |k: Tok| !matches!(k, Tok::LParen | Tok::Comma | Tok::Colon | Tok::RBrace | Tok::Assign);
        let (mut is_async, mut is_gen) = (false, false);
        if self.at_word(names::ASYNC) {
            let next = self.peek()?;
            if is_modifier(next.kind) && !next.nl {
                self.advance()?;
                is_async = true;
            }
        } else if (self.at_word(names::GET) || self.at_word(names::SET)) && is_modifier(self.peek()?.kind) {
            let getter = self.advance()?.name == names::GET;
            let key = self.prop_name()?;
            let kind = if getter { FnKind::Getter } else { FnKind::Setter };
            let f = self.function_rest(kind, false, false, None, false, pos, pos)?;
            return Ok(if getter { Property::Getter(key, f) } else { Property::Setter(key, f) });
        }
        if self.eat(Tok::Star)? {
            is_gen = true;
        }
        let key_tok = self.tok;
        let key = self.prop_name()?;
        if self.at(Tok::LParen) {
            let f = self.function_rest(FnKind::Method, is_async, is_gen, None, false, pos, pos)?;
            return Ok(Property::Method(key, f));
        }
        if is_async || is_gen {
            return self.unexpected();
        }
        if self.eat(Tok::Colon)? {
            return Ok(Property::Value(key, self.assign()?));
        }
        // Shorthand.
        if key_tok.kind != Tok::Ident {
            return self.unexpected();
        }
        self.check_binding_name(&key_tok)?;
        self.check_arguments(&key_tok)?;
        self.reference(key_tok.name, key_tok.start, false);
        if self.at(Tok::Assign) {
            let at = self.advance()?.start;
            let default = self.assign_checked()?;
            self.cover_error.get_or_insert((at, "Invalid shorthand property initializer"));
            return Ok(Property::CoverInit(key_tok.name, key_tok.start, default));
        }
        let e = Expr { pos: key_tok.start, end: key_tok.end, kind: ExprKind::Ident(key_tok.name) };
        Ok(Property::Value(key, e))
    }
}
