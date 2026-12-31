//! AST to bytecode.
//!
//! One invariant matters everywhere: when an expression is compiled into a
//! wanted register, that register is written only as the very last step. This
//! is what allows `x = f(x)` to target `x` directly.

mod class;
mod expr;
mod func;
mod pattern;
mod stmt;

use crate::bytecode::*;
use crate::heap::Heap;
use crate::names;
use crate::object::PropCache;
use crate::syntax::SyntaxError;
use crate::syntax::ast::*;
use crate::syntax::parser::{self, Options};
use crate::value::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) type CResult<T> = Result<T, SyntaxError>;

/// Where a variable lives, seen from the function being compiled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Loc {
    Reg(R),
    /// The register holds a box.
    Box(R),
    /// Captured by value.
    Up(u16),
    /// Captured box.
    UpBox(u16),
    Global,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Binding {
    pub loc: Loc,
    pub kind: VarKind,
    pub tdz: bool,
}

struct LocalVar {
    name: Name,
    binding: Binding,
}

struct OpenScope {
    vars: Vec<LocalVar>,
    index: HashMap<Name, usize>,
    first_reg: R,
}

/// Deferred control transfer out of a `finally`-protected region.
#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Return,
    Break(Option<Name>),
    Continue(Option<Name>),
}

/// Instructions guarded by one exception handler. Code that closes iterators on
/// the way out of the region is cut out of it.
struct Region {
    start: usize,
    ranges: Vec<(usize, usize)>,
}

enum Ctl {
    /// `iter`: the entry below is the iterator this loop consumes.
    Loop {
        labels: Vec<Name>,
        breaks: Vec<usize>,
        continues: Vec<usize>,
        iter: bool,
    },
    /// `switch` accepts plain `break`; labelled blocks only labelled ones.
    Block {
        labels: Vec<Name>,
        breaks: Vec<usize>,
        is_switch: bool,
    },
    /// An iterator that must be closed when control leaves the loop.
    Iter {
        base: R,
        is_async: bool,
        region: Region,
    },
    Catch {
        region: Region,
    },
    /// `jumps` lead to the `finally` block with the reason for coming in `kind`.
    Finally {
        region: Region,
        kind: R,
        val: R,
        jumps: Vec<usize>,
        exits: Vec<Exit>,
    },
}

/// State for one function under construction.
struct FnState {
    code: Vec<Op>,
    consts: Vec<Value>,
    const_map: HashMap<u64, u32>,
    caches: Vec<PropCache>,
    shared_caches: HashMap<NameKey, u16>,
    funcs: Vec<Rc<FuncProto>>,
    handlers: Vec<Handler>,
    upvals: Vec<UpvalSrc>,
    up_bindings: Vec<Binding>,
    up_map: HashMap<Name, u16>,
    literals: Vec<Literal>,
    const_arrays: Vec<Vec<Value>>,
    templates: Vec<TemplateData>,
    regexes: Vec<RegexLit>,
    lines: Vec<(u32, u32)>,
    spans: Vec<(u32, u32, u32)>,
    long_jumps: Vec<(u32, i32)>,
    scopes: Vec<OpenScope>,
    ctl: Vec<Ctl>,
    /// Labels of the statement about to be compiled.
    labels: Vec<Name>,
    /// Pending short-circuit jumps of the optional chains being compiled.
    chains: Vec<Vec<usize>>,
    is_var: Vec<bool>,
    next: u32,
    max: u32,
    pos: u32,
    kind: FuncKind,
    is_async: bool,
    is_generator: bool,
    /// Enclosing non-arrow function is a derived constructor.
    derived_this: bool,
    this_box: Option<R>,
    mode_reg: R,
    /// Receives the completion value of top-level expression statements.
    completion: Option<R>,
}

impl FnState {
    fn new(kind: FuncKind) -> FnState {
        FnState {
            code: Vec::new(),
            consts: Vec::new(),
            const_map: HashMap::new(),
            caches: Vec::new(),
            shared_caches: HashMap::new(),
            funcs: Vec::new(),
            handlers: Vec::new(),
            upvals: Vec::new(),
            up_bindings: Vec::new(),
            up_map: HashMap::new(),
            literals: Vec::new(),
            const_arrays: Vec::new(),
            templates: Vec::new(),
            regexes: Vec::new(),
            lines: Vec::new(),
            spans: Vec::new(),
            long_jumps: Vec::new(),
            scopes: Vec::new(),
            ctl: Vec::new(),
            labels: Vec::new(),
            chains: Vec::new(),
            is_var: Vec::new(),
            next: 1,
            max: 1,
            pos: 0,
            kind,
            is_async: false,
            is_generator: false,
            derived_this: false,
            this_box: None,
            mode_reg: 0,
            completion: None,
        }
    }
}

/// Linking information of a compiled module.
#[derive(Default)]
pub struct ModuleInfo {
    pub requests: Vec<Name>,
    /// `(request, imported name or None for the namespace, upvalue)`.
    pub imports: Vec<(usize, Option<Name>, u16)>,
    /// `(exported name, upvalue)`.
    pub locals: Vec<(Name, u16)>,
    /// `(exported name, request, imported name or None for the namespace)`.
    pub indirect: Vec<(Name, usize, Option<Name>)>,
    pub stars: Vec<usize>,
    /// Upvalues that start out `undefined` rather than in the dead zone.
    pub vars: Vec<u16>,
    pub upval_count: usize,
}

pub(crate) struct Compiler<'h> {
    heap: &'h mut Heap,
    source: Rc<Source>,
    fns: Vec<FnState>,
    privates: Vec<HashMap<Name, SymId>>,
    module: ModuleInfo,
}

pub struct CompiledModule {
    pub main: Rc<FuncProto>,
    pub info: ModuleInfo,
}

/// Compiles a classic script. With `eval`, the function returns the script's
/// completion value and top-level `await` is accepted.
pub fn compile_script(source: Rc<Source>, heap: &mut Heap, eval: bool) -> CResult<Rc<FuncProto>> {
    let ast = parser::parse_program(&source.text, heap, Options { module: false, allow_await: eval })?;
    let mut c = Compiler::new(source, heap);
    c.script(&ast, eval)
}

pub fn compile_module(source: Rc<Source>, heap: &mut Heap) -> CResult<CompiledModule> {
    let ast = parser::parse_program(&source.text, heap, Options { module: true, allow_await: true })?;
    let mut c = Compiler::new(source, heap);
    let main = c.module(&ast)?;
    Ok(CompiledModule { main, info: c.module })
}

impl<'h> Compiler<'h> {
    fn new(source: Rc<Source>, heap: &'h mut Heap) -> Self {
        Compiler { heap, source, fns: Vec::new(), privates: Vec::new(), module: ModuleInfo::default() }
    }

    fn f(&mut self) -> &mut FnState {
        self.fns.last_mut().expect("a function is always being compiled")
    }
    fn fail<T>(&self, message: impl Into<String>, pos: u32) -> CResult<T> {
        Err(SyntaxError { message: message.into(), pos })
    }

    fn check_stack(&self, pos: u32) -> CResult<()> {
        if crate::stack::is_low() { self.fail("Code is nested too deeply", pos) } else { Ok(()) }
    }

    // ---- registers -----------------------------------------------------

    fn tmp(&mut self) -> R {
        let f = self.f();
        let r = f.next;
        f.next += 1;
        f.max = f.max.max(f.next);
        // Overflow is reported once compilation of the function finishes.
        r.min(u16::MAX as u32) as R
    }
    fn mark(&mut self) -> u32 {
        self.f().next
    }
    fn free_to(&mut self, mark: u32) {
        self.f().next = mark;
    }
    fn dst(&mut self, want: Option<R>) -> R {
        want.unwrap_or_else(|| self.tmp())
    }
    fn var_reg(&mut self) -> R {
        let r = self.tmp();
        self.set_var_reg(r, true);
        r
    }
    fn set_var_reg(&mut self, r: R, v: bool) {
        let f = self.f();
        if f.is_var.len() <= r as usize {
            f.is_var.resize(r as usize + 1, false);
        }
        f.is_var[r as usize] = v;
    }
    fn is_var_reg(&mut self, r: R) -> bool {
        r == 0 || self.f().is_var.get(r as usize).copied().unwrap_or(false)
    }
    /// A register that may be written early. If `want` names a variable a fresh
    /// temporary is used, to be moved with [`Self::finish`].
    fn scratch(&mut self, want: Option<R>) -> R {
        match want {
            Some(w) if !self.is_var_reg(w) => w,
            _ => self.tmp(),
        }
    }
    fn finish(&mut self, t: R, want: Option<R>) -> R {
        match want {
            Some(w) if w != t => {
                self.emit(Op::Move(w, t));
                w
            }
            _ => t,
        }
    }

    // ---- code emission -------------------------------------------------

    fn emit(&mut self, op: Op) -> usize {
        let f = self.f();
        let pc = f.code.len();
        if f.lines.last().is_none_or(|l| l.1 != f.pos) {
            f.lines.push((pc as u32, f.pos));
        }
        f.code.push(op);
        pc
    }
    fn at(&mut self, pos: u32) {
        self.f().pos = pos;
    }
    fn pc(&mut self) -> usize {
        self.f().code.len()
    }
    /// Records the source text of an operand for "x is not a function" errors.
    fn span(&mut self, pc: usize, e: &Expr) {
        self.f().spans.push((pc as u32, e.pos, e.end));
    }

    /// Points the jump at `at` to `target`.
    fn patch(&mut self, at: usize, target: usize) {
        use Op::*;
        let off = target as i64 - at as i64 - 1;
        let f = self.f();
        let op = &mut f.code[at];
        match op {
            Jmp(o) => *o = off as i32,
            JTrue(_, o) | JFalse(_, o) | JNullish(_, o) | JNotNullish(_, o) | JUndef(_, o) | JNotUndef(_, o) => {
                *o = off as i32
            }
            JLt(_, _, o)
            | JNLt(_, _, o)
            | JLe(_, _, o)
            | JNLe(_, _, o)
            | JGt(_, _, o)
            | JNGt(_, _, o)
            | JGe(_, _, o)
            | JNGe(_, _, o)
            | JSEq(_, _, o)
            | JSNe(_, _, o)
            | JLtI(_, _, o)
            | JNLtI(_, _, o)
            | JLeI(_, _, o)
            | JNLeI(_, _, o)
            | JGtI(_, _, o)
            | JNGtI(_, _, o)
            | JGeI(_, _, o)
            | JNGeI(_, _, o)
            | JSEqI(_, _, o)
            | JSNeI(_, _, o)
            | IterNext(_, _, o)
            | ForInNext(_, _, o)
            | IterResult(_, _, o) => {
                if off > i16::MIN as i64 && off <= i16::MAX as i64 {
                    *o = off as i16;
                } else {
                    *o = LONG_JUMP;
                    f.long_jumps.push((at as u32, off as i32));
                }
            }
            other => unreachable!("patching a non-jump {other:?}"),
        }
    }
    fn patch_here(&mut self, jumps: Vec<usize>) {
        let here = self.pc();
        for j in jumps {
            self.patch(j, here);
        }
    }
    fn patch_all(&mut self, jumps: Vec<usize>, target: usize) {
        for j in jumps {
            self.patch(j, target);
        }
    }

    // ---- constants and caches ------------------------------------------

    fn constant(&mut self, v: Value) -> u32 {
        let f = self.f();
        if let Some(&i) = f.const_map.get(&v.bits()) {
            return i;
        }
        let i = f.consts.len() as u32;
        f.consts.push(v);
        f.const_map.insert(v.bits(), i);
        i
    }
    fn load_const(&mut self, dst: R, v: Value) {
        if v.is_int() {
            self.emit(Op::Int(dst, v.as_int()));
        } else {
            let k = self.constant(v);
            self.emit(Op::Const(dst, k));
        }
    }
    fn cache(&mut self, key: NameKey) -> u16 {
        let f = self.f();
        if f.caches.len() >= 60_000 {
            // Enormous function: let sites with the same name share a cache.
            if let Some(&i) = f.shared_caches.get(&key) {
                return i;
            }
            if let Some(i) = f.caches.iter().position(|c| c.key == key) {
                f.shared_caches.insert(key, i as u16);
                return i as u16;
            }
        }
        f.caches.push(PropCache::new(key));
        (f.caches.len() - 1).min(u16::MAX as usize) as u16
    }
    fn name_cache(&mut self, n: Name) -> u16 {
        self.cache(NameKey::from_interned(n))
    }

    // ---- scopes and variables ------------------------------------------

    fn open_scope(&mut self) {
        let first_reg = self.mark() as R;
        self.f().scopes.push(OpenScope { vars: Vec::new(), index: HashMap::new(), first_reg });
    }
    fn close_scope(&mut self) {
        if let Some(s) = self.f().scopes.pop() {
            for r in s.first_reg as usize..self.f().is_var.len() {
                self.f().is_var[r] = false;
            }
            self.free_to(s.first_reg as u32);
        }
    }
    fn bind(&mut self, name: Name, loc: Loc, kind: VarKind, tdz: bool) {
        if let Some(s) = self.f().scopes.last_mut() {
            s.index.insert(name, s.vars.len());
            s.vars.push(LocalVar { name, binding: Binding { loc, kind, tdz } });
        }
    }

    /// Allocates storage for the variables of a block and creates its hoisted
    /// functions.
    fn enter_scope(&mut self, scope: &Scope, body: &[Stmt]) -> CResult<()> {
        self.open_scope();
        for v in &scope.vars {
            self.declare_local(v);
        }
        self.hoist_functions(body)
    }

    fn declare_local(&mut self, v: &Var) {
        let r = self.var_reg();
        let boxed = v.capture == Capture::Boxed;
        let lexical = matches!(v.kind, VarKind::Let | VarKind::Const | VarKind::Class);
        if boxed {
            if lexical || v.kind == VarKind::Function || v.kind == VarKind::Catch {
                self.emit(Op::NewBoxUninit(r));
            } else {
                self.emit(Op::Undef(r));
                self.emit(Op::NewBox(r, r));
            }
        } else if v.kind == VarKind::Var {
            self.emit(Op::Undef(r));
        } else if v.tdz {
            self.emit(Op::Uninit(r));
        }
        self.bind(v.name, if boxed { Loc::Box(r) } else { Loc::Reg(r) }, v.kind, v.tdz);
    }

    fn hoist_functions(&mut self, body: &[Stmt]) -> CResult<()> {
        for s in body {
            let f = match &s.kind {
                StmtKind::Function(f) => f,
                StmtKind::Export(Export::Decl(d, _)) => match &d.kind {
                    StmtKind::Function(f) => f,
                    _ => continue,
                },
                _ => continue,
            };
            let mark = self.mark();
            let r = self.function_expr(f, None, f.name)?;
            if let Some(n) = f.name {
                let b = self.resolve(n);
                if b.loc == Loc::Global {
                    let c = self.name_cache(n);
                    self.emit(Op::DeclFunc(c, r));
                } else {
                    self.store(n, b, r, true);
                }
            }
            self.free_to(mark);
        }
        Ok(())
    }

    fn find_local(&self, fi: usize, name: Name) -> Option<Binding> {
        for s in self.fns[fi].scopes.iter().rev() {
            if s.vars.len() > 12 {
                if let Some(&i) = s.index.get(&name) {
                    return Some(s.vars[i].binding);
                }
            } else if let Some(v) = s.vars.iter().rev().find(|v| v.name == name) {
                return Some(v.binding);
            }
        }
        None
    }

    fn resolve_up(&mut self, fi: usize, name: Name) -> Option<u16> {
        if let Some(&i) = self.fns[fi].up_map.get(&name) {
            return Some(i);
        }
        if fi == 0 {
            return None;
        }
        let (src, outer) = match self.find_local(fi - 1, name) {
            Some(b) => match b.loc {
                Loc::Reg(r) => (UpvalSrc::Reg(r), Binding { loc: Loc::Up(0), ..b }),
                Loc::Box(r) => (UpvalSrc::Reg(r), Binding { loc: Loc::UpBox(0), ..b }),
                Loc::Up(i) => (UpvalSrc::Up(i), b),
                Loc::UpBox(i) => (UpvalSrc::Up(i), b),
                Loc::Global => return None,
            },
            None => {
                let i = self.resolve_up(fi - 1, name)?;
                (UpvalSrc::Up(i), self.fns[fi - 1].up_bindings[i as usize])
            }
        };
        let f = &mut self.fns[fi];
        let i = f.upvals.len() as u16;
        f.upvals.push(src);
        let loc = if matches!(outer.loc, Loc::UpBox(_)) { Loc::UpBox(i) } else { Loc::Up(i) };
        f.up_bindings.push(Binding { loc, ..outer });
        f.up_map.insert(name, i);
        Some(i)
    }

    fn resolve(&mut self, name: Name) -> Binding {
        let top = self.fns.len() - 1;
        if let Some(b) = self.find_local(top, name) {
            return b;
        }
        match self.resolve_up(top, name) {
            Some(i) => self.fns[top].up_bindings[i as usize],
            None => Binding { loc: Loc::Global, kind: VarKind::Var, tdz: false },
        }
    }

    /// Loads a variable. Without a wanted register, a variable that lives in a
    /// register is returned in place.
    fn load(&mut self, name: Name, want: Option<R>) -> R {
        let b = self.resolve(name);
        match b.loc {
            Loc::Reg(r) => {
                if b.tdz {
                    self.emit(Op::CheckInit(r));
                }
                match want {
                    Some(w) if w != r => {
                        self.emit(Op::Move(w, r));
                        w
                    }
                    _ => r,
                }
            }
            Loc::Box(r) => {
                let d = self.dst(want);
                self.emit(if b.tdz { Op::GetBoxCk(d, r) } else { Op::GetBox(d, r) });
                d
            }
            Loc::Up(i) => {
                let d = self.dst(want);
                self.emit(Op::GetUp(d, i));
                d
            }
            Loc::UpBox(i) => {
                let d = self.dst(want);
                self.emit(if b.tdz { Op::GetUpBoxCk(d, i) } else { Op::GetUpBox(d, i) });
                d
            }
            Loc::Global => {
                let d = self.dst(want);
                let c = self.name_cache(name);
                self.emit(Op::GetGlobal(d, c));
                d
            }
        }
    }

    /// Stores to a variable; `init` for the initialising store of a declaration.
    fn store(&mut self, name: Name, b: Binding, src: R, init: bool) {
        if !init && matches!(b.kind, VarKind::Const | VarKind::Import | VarKind::Pseudo) {
            let c = self.name_cache(name);
            self.emit(Op::ThrowConst(c));
            return;
        }
        let checked = b.tdz && !init;
        match b.loc {
            Loc::Reg(r) => {
                if checked {
                    self.emit(Op::CheckInit(r));
                }
                if r != src {
                    self.emit(Op::Move(r, src));
                }
            }
            Loc::Box(r) => {
                self.emit(if checked { Op::SetBoxCk(r, src) } else { Op::SetBox(r, src) });
            }
            Loc::UpBox(i) => {
                self.emit(if checked { Op::SetUpBoxCk(i, src) } else { Op::SetUpBox(i, src) });
            }
            // By-value captures are never reassigned, so this cannot be reached
            // by valid analysis; treat it like a constant.
            Loc::Up(_) => {
                let c = self.name_cache(name);
                self.emit(Op::ThrowConst(c));
            }
            Loc::Global => {
                let c = self.name_cache(name);
                let lexical = matches!(b.kind, VarKind::Let | VarKind::Const | VarKind::Class);
                self.emit(if init && lexical { Op::InitLex(c, src) } else { Op::SetGlobal(c, src) });
            }
        }
    }

    fn private_key(&mut self, name: Name, pos: u32) -> CResult<NameKey> {
        for env in self.privates.iter().rev() {
            if let Some(&s) = env.get(&name) {
                return Ok(NameKey::from_symbol(s));
            }
        }
        let n = self.heap.str_to_rust(name);
        self.fail(format!("Private field '{n}' must be declared in an enclosing class"), pos)
    }

    // ---- program level -------------------------------------------------

    fn begin_program(&mut self, ast: &Program) {
        let mut f = FnState::new(FuncKind::Normal);
        f.is_async = ast.has_await;
        self.fns.push(f);
        if ast.has_await {
            self.emit(Op::AsyncStart);
        }
    }

    fn script(&mut self, ast: &Program, eval: bool) -> CResult<Rc<FuncProto>> {
        self.begin_program(ast);
        for v in &ast.scope.vars {
            let c = self.name_cache(v.name);
            match v.kind {
                VarKind::Let | VarKind::Class => self.emit(Op::DeclLex(c, false)),
                VarKind::Const => self.emit(Op::DeclLex(c, true)),
                VarKind::Var => self.emit(Op::DeclVar(c)),
                _ => continue,
            };
        }
        // Script-level bindings are global; this scope only remembers their kind
        // so that initialising stores pick the right instruction.
        self.open_scope();
        for v in &ast.scope.vars {
            self.bind(v.name, Loc::Global, v.kind, false);
        }
        if eval {
            let r = self.var_reg();
            self.emit(Op::Undef(r));
            self.f().completion = Some(r);
        }
        self.hoist_functions(&ast.body)?;
        self.statements(&ast.body)?;
        match self.f().completion {
            Some(r) => self.emit(Op::Return(r)),
            None => self.emit(Op::ReturnUndef),
        };
        self.finish_function(names::EMPTY, 0, 0, (0, self.source.text.len() as u32))
    }

    fn request(&mut self, from: Name) -> usize {
        match self.module.requests.iter().position(|&r| r == from) {
            Some(i) => i,
            None => {
                self.module.requests.push(from);
                self.module.requests.len() - 1
            }
        }
    }

    /// Reserves a boxed module-level variable, visible to other modules.
    fn module_box(&mut self, name: Name, kind: VarKind, tdz: bool) -> u16 {
        if let Some(&i) = self.f().up_map.get(&name) {
            return i;
        }
        let f = self.f();
        let i = f.upvals.len() as u16;
        f.upvals.push(UpvalSrc::Up(i));
        f.up_bindings.push(Binding { loc: Loc::UpBox(i), kind, tdz });
        f.up_map.insert(name, i);
        i
    }

    fn module(&mut self, ast: &Program) -> CResult<Rc<FuncProto>> {
        self.begin_program(ast);
        let find = |n: Name| ast.scope.vars.iter().find(|v| v.name == n);
        // Bindings shared with other modules live in boxes the linker provides.
        for s in &ast.body {
            match &s.kind {
                StmtKind::Import(im) => {
                    let req = self.request(im.from);
                    for (imported, local) in &im.names {
                        let i = self.module_box(*local, VarKind::Import, true);
                        self.module.imports.push((req, *imported, i));
                    }
                }
                StmtKind::Export(ex) => match ex {
                    Export::Decl(_, list) | Export::Names(list) => {
                        for (local, exported) in list {
                            let Some(v) = find(*local) else {
                                let n = self.heap.str_to_rust(*local);
                                return self.fail(format!("Export '{n}' is not defined in module"), s.pos);
                            };
                            let i = self.module_box(*local, v.kind, v.tdz);
                            if v.kind == VarKind::Var {
                                self.module.vars.push(i);
                            }
                            self.module.locals.push((*exported, i));
                        }
                    }
                    Export::Default(_) => {
                        let i = self.module_box(names::STAR_DEFAULT, VarKind::Let, false);
                        self.module.locals.push((names::DEFAULT, i));
                    }
                    Export::From(from, list) => {
                        let req = self.request(*from);
                        for (imported, exported) in list {
                            self.module.indirect.push((*exported, req, Some(*imported)));
                        }
                    }
                    Export::Star(from, alias) => {
                        let req = self.request(*from);
                        match alias {
                            Some(a) => self.module.indirect.push((*a, req, None)),
                            None => self.module.stars.push(req),
                        }
                    }
                },
                _ => {}
            }
        }
        self.module.upval_count = self.f().upvals.len();
        let mut seen = std::collections::HashSet::new();
        let exported = self.module.locals.iter().map(|l| l.0).chain(self.module.indirect.iter().map(|l| l.0));
        if let Some(twice) = exported.into_iter().find(|n| !seen.insert(*n)) {
            let n = self.heap.str_to_rust(twice);
            return self.fail(format!("Duplicate export of '{n}'"), 0);
        }
        // `import {a} from…; export {a}` re-exports the original binding.
        let imports = self.module.imports.clone();
        let mut reexported = Vec::new();
        self.module.locals.retain(|(exported, up)| match imports.iter().find(|i| i.2 == *up) {
            Some(&(req, name, _)) => {
                reexported.push((*exported, req, name));
                false
            }
            None => true,
        });
        self.module.indirect.extend(reexported);

        self.open_scope();
        for v in &ast.scope.vars {
            if !self.f().up_map.contains_key(&v.name) {
                self.declare_local(v);
            }
        }
        self.hoist_functions(&ast.body)?;
        self.statements(&ast.body)?;
        self.emit(Op::ReturnUndef);
        self.finish_function(names::EMPTY, 0, 0, (0, self.source.text.len() as u32))
    }

    /// Pops the function under construction and seals it.
    fn finish_function(
        &mut self,
        name: Name,
        nparams: usize,
        length: usize,
        span: (u32, u32),
    ) -> CResult<Rc<FuncProto>> {
        let f = self.fns.pop().expect("a function is always being compiled");
        if f.max >= u16::MAX as u32 || f.caches.len() >= u16::MAX as usize || f.funcs.len() >= u16::MAX as usize {
            return self.fail("Function is too large", span.0);
        }
        Ok(Rc::new(FuncProto {
            name,
            kind: f.kind,
            is_async: f.is_async,
            is_generator: f.is_generator,
            nparams: nparams as u16,
            nregs: f.max as u16,
            length: length as u16,
            this_box: f.this_box,
            mode_reg: f.mode_reg,
            code: f.code,
            consts: f.consts,
            caches: f.caches,
            funcs: f.funcs,
            handlers: f.handlers,
            upvals: f.upvals,
            literals: f.literals,
            const_arrays: f.const_arrays,
            templates: f.templates,
            regexes: f.regexes,
            lines: f.lines,
            spans: f.spans,
            long_jumps: f.long_jumps,
            source: self.source.clone(),
            span,
            gc_epoch: Cell::new(0),
        }))
    }
}
