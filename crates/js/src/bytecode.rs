//! Bytecode: a register machine with 8-byte instructions.
//!
//! Register 0 of every frame is `this`, registers `1..=nparams` are the
//! parameters, and locals and temporaries follow. `R` operands are frame
//! relative. Jump offsets are relative to the *next* instruction.

use crate::heap::Marker;
use crate::object::PropCache;
use crate::regexp;
use crate::value::{NameKey, StrId, Value};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

pub type R = u16;

#[derive(Clone, Copy, Debug)]
pub enum Op {
    // ---- loads ----
    Const(R, u32),
    Int(R, i32),
    Undef(R),
    Null(R),
    True(R),
    False(R),
    Uninit(R),
    Move(R, R),
    /// The running function object.
    Callee(R),
    NewTarget(R),
    /// The home object `super` lookups start above.
    Home(R),
    /// Number of arguments actually passed.
    ArgCount(R),
    /// Materialises `arguments`. Like `Rest`, must precede anything that could
    /// clobber the registers above the parameters.
    MakeArgs(R),
    /// `arguments` for functions that also have a rest parameter (in the second
    /// register).
    MakeArgsRest(R, R),
    /// Collects arguments from the given index on into an array.
    Rest(R, u16),

    // ---- variables ----
    GetUp(R, u16),
    GetUpBox(R, u16),
    /// Checked variants throw on a dead-zone binding.
    GetUpBoxCk(R, u16),
    SetUpBox(u16, R),
    SetUpBoxCk(u16, R),
    /// `dst = box(src)`.
    NewBox(R, R),
    NewBoxUninit(R),
    /// `dst = *box`.
    GetBox(R, R),
    GetBoxCk(R, R),
    /// `*box = src`.
    SetBox(R, R),
    SetBoxCk(R, R),
    /// Replaces the box in a register with a fresh copy (per-iteration bindings).
    CloneBox(R),
    CheckInit(R),
    GetGlobal(R, u16),
    SetGlobal(u16, R),
    TypeofGlobal(R, u16),
    /// Declares a script-level `let`/`const`/`class` binding in its dead zone.
    DeclLex(u16, bool),
    InitLex(u16, R),
    /// Declares a script-level `var`.
    DeclVar(u16),
    DeclFunc(u16, R),
    ThrowConst(u16),

    // ---- arithmetic and logic ----
    Add(R, R, R),
    Sub(R, R, R),
    Mul(R, R, R),
    Div(R, R, R),
    Mod(R, R, R),
    Exp(R, R, R),
    BitAnd(R, R, R),
    BitOr(R, R, R),
    BitXor(R, R, R),
    Shl(R, R, R),
    Shr(R, R, R),
    UShr(R, R, R),
    AddI(R, R, i16),
    SubI(R, R, i16),
    MulI(R, R, i16),
    DivI(R, R, i16),
    ModI(R, R, i16),
    AndI(R, R, i16),
    OrI(R, R, i16),
    ShlI(R, R, i16),
    ShrI(R, R, i16),
    UShrI(R, R, i16),
    Eq(R, R, R),
    Ne(R, R, R),
    SEq(R, R, R),
    SNe(R, R, R),
    Lt(R, R, R),
    Le(R, R, R),
    Gt(R, R, R),
    Ge(R, R, R),
    InstanceOf(R, R, R),
    In(R, R, R),
    Not(R, R),
    Neg(R, R),
    ToNum(R, R),
    ToNumeric(R, R),
    BitNot(R, R),
    Inc(R),
    Dec(R),
    TypeOf(R, R),
    ToKey(R, R),
    /// Concatenates `count` registers as a template literal does.
    Concat(R, R, u16),

    // ---- control flow ----
    Jmp(i32),
    JTrue(R, i32),
    JFalse(R, i32),
    JNullish(R, i32),
    JNotNullish(R, i32),
    JUndef(R, i32),
    JNotUndef(R, i32),
    JLt(R, R, i16),
    JNLt(R, R, i16),
    JLe(R, R, i16),
    JNLe(R, R, i16),
    JGt(R, R, i16),
    JNGt(R, R, i16),
    JGe(R, R, i16),
    JNGe(R, R, i16),
    JSEq(R, R, i16),
    JSNe(R, R, i16),
    JLtI(R, i16, i16),
    JNLtI(R, i16, i16),
    JLeI(R, i16, i16),
    JNLeI(R, i16, i16),
    JGtI(R, i16, i16),
    JNGtI(R, i16, i16),
    JGeI(R, i16, i16),
    JNGeI(R, i16, i16),
    JSEqI(R, i16, i16),
    JSNeI(R, i16, i16),
    Throw(R),
    Return(R),
    ReturnUndef,
    /// Return from a derived constructor: checks the value and `this`.
    ReturnDerived(R),

    // ---- objects ----
    NewObj(R),
    /// Object literal with static keys: values in consecutive registers.
    ObjLit(R, R, u16),
    NewArr(R, R, u16),
    /// Clones an all-constant array literal.
    ArrConst(R, u16),
    ArrPush(R, R),
    ArrHole(R),
    ArrAppend(R, R, u16),
    ArrSpread(R, R),
    Regex(R, u16),
    Template(R, u16),
    GetProp(R, R, u16),
    SetProp(R, u16, R),
    GetLen(R, R),
    GetElem(R, R, R),
    SetElem(R, R, R),
    /// `dst = obj.name; dst+1 = obj`, ready for a call.
    GetMethod(R, R, u16),
    DelProp(R, R, u16),
    DelElem(R, R, R),
    /// `dst = super[key]`; the home object is in `dst`.
    GetSuper(R, R),
    /// `super[key] = val`; operands `home, key, val` in consecutive registers.
    SetSuper(R),
    GetPriv(R, R, u16),
    SetPriv(R, u16, R),
    HasPriv(R, R, u16),
    /// Defines an own data property (literals and class fields).
    DefProp(R, u16, R),
    DefElem(R, R, R),
    /// Like `DefElem`, non-enumerable (class methods).
    DefMethod(R, R, R),
    DefGet(R, R, R),
    DefSet(R, R, R),
    /// Enumerable accessors, for object literals.
    DefGetE(R, R, R),
    DefSetE(R, R, R),
    SetHome(R, R),
    /// Gives an anonymous function the name of the computed key in a register.
    /// The last operand selects a prefix: 0 none, 1 `get `, 2 `set `.
    SetFnName(R, R, u16),
    SetLitProto(R, R),
    CopyProps(R, R),
    /// Object rest: source at `base`, excluded keys in the `count` registers after.
    ObjRest(R, R, u16),
    CheckObj(R),

    // ---- functions ----
    Closure(R, u16),
    /// `base`: superclass in, constructor out; `base+1`: prototype out.
    /// The flag says whether there is an `extends` clause.
    Class(R, u16, bool),
    SetFields(R, R),
    /// Runs the instance field initialisers of the constructor in the register.
    RunFields(R),
    /// Calls with `this` = undefined; callee at `base`, arguments from `base+2`.
    Call(R, R, u16),
    /// Calls with `this` already in `base+1`.
    CallThis(R, R, u16),
    CallSpread(R, R, R),
    New(R, R, u16),
    NewSpread(R, R, R),
    /// `base` = active constructor, `base+1` = new.target, then arguments.
    SuperCall(R, R, u16),
    SuperSpread(R, R, R),
    /// Binds `this` after `super()` returned.
    BindThis(R),
    CheckThis,

    // ---- iteration ----
    /// Sets up registers `base` and `base+1` to iterate over `src`.
    GetIter(R, R),
    /// Fetches the next value and jumps, or falls through once exhausted.
    IterNext(R, R, i16),
    /// Next value, or undefined once exhausted (array destructuring).
    IterStep(R, R),
    IterRest(R, R),
    IterClose(R),
    /// Closes while an exception is propagating; errors from it are dropped.
    IterCloseQuiet(R),
    /// Sets up registers `base..base+3` to enumerate the keys of `src`.
    ForIn(R, R),
    /// Fetches the next key and jumps, or falls through once exhausted.
    ForInNext(R, R, i16),
    GetAsyncIter(R, R),
    AsyncNext(R, R),
    AsyncClose(R, R),
    /// Unpacks an iterator result: jumps if done, value in `dst` either way.
    IterResult(R, R, i16),

    // ---- coroutines ----
    AsyncStart,
    /// Replaces a missing `this` by the global object; only in functions made
    /// by the `Function` constructor.
    DefaultThis,
    GenStart,
    Yield(R, R),
    Await(R, R),
    /// `yield*`: resumes the inner iterator (`base`) according to the resume mode.
    Delegate(R, R, R),

    // ---- modules ----
    ImportCall(R, R),
    ImportMeta(R),
    Nop,
}

/// Exception handler covering instructions `start..end`.
#[derive(Clone, Copy, Debug)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    /// Register that receives the exception.
    pub reg: R,
}

/// Where a closure finds a captured variable when it is created.
#[derive(Clone, Copy, Debug)]
pub enum UpvalSrc {
    Reg(R),
    Up(u16),
}

/// Source text shared by all functions compiled from it.
pub struct Source {
    pub name: String,
    pub text: String,
    /// Holds a single function built by the `Function` constructor.
    pub dynamic: bool,
    line_starts: OnceCell<Vec<u32>>,
}

impl Source {
    pub fn new(name: &str, text: &str) -> Source {
        Source { name: name.to_owned(), text: text.to_owned(), dynamic: false, line_starts: OnceCell::new() }
    }
    /// One-based line and column of a byte offset.
    pub fn line_col(&self, pos: u32) -> (u32, u32) {
        let starts = self.line_starts.get_or_init(|| {
            std::iter::once(0)
                .chain(self.text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1))
                .collect()
        });
        let line = starts.partition_point(|&s| s <= pos).max(1);
        (line as u32, pos - starts[line - 1] + 1)
    }
    pub fn slice(&self, span: (u32, u32)) -> &str {
        self.text.get(span.0 as usize..span.1 as usize).unwrap_or("")
    }
}

/// Keys of an object literal; the resulting shape is cached after first use.
pub struct Literal {
    pub keys: Vec<NameKey>,
    pub shape: Cell<u32>,
}

pub struct TemplateData {
    /// `(cooked, raw)`; cooked is undefined for invalid escapes.
    pub parts: Vec<(Value, StrId)>,
    /// The frozen strings array, created on first evaluation.
    pub object: Cell<Value>,
}

pub struct RegexLit {
    pub source: StrId,
    pub flags: StrId,
    pub compiled: OnceCell<(regexp::Flags, Rc<regexp::Program>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FuncKind {
    Normal,
    Arrow,
    Method,
    /// Class constructor without `extends`.
    Base,
    /// Class constructor with `extends`.
    Derived,
}

pub struct FuncProto {
    pub name: StrId,
    pub kind: FuncKind,
    pub is_async: bool,
    pub is_generator: bool,
    pub nparams: u16,
    pub nregs: u16,
    /// The `length` property.
    pub length: u16,
    /// Register holding a box for `this` when arrows in a derived constructor need it.
    pub this_box: Option<R>,
    /// Register the resume mode is delivered in (generators).
    pub mode_reg: R,
    pub code: Vec<Op>,
    pub consts: Vec<Value>,
    pub caches: Vec<PropCache>,
    pub funcs: Vec<Rc<FuncProto>>,
    pub handlers: Vec<Handler>,
    pub upvals: Vec<UpvalSrc>,
    pub literals: Vec<Literal>,
    pub const_arrays: Vec<Vec<Value>>,
    pub templates: Vec<TemplateData>,
    pub regexes: Vec<RegexLit>,
    /// `(pc, source offset)` for instructions that can throw, ascending.
    pub lines: Vec<(u32, u32)>,
    /// Source spans naming the operand at a pc, for error messages.
    pub spans: Vec<(u32, u32, u32)>,
    /// Offsets of jumps too far for their inline operand.
    pub long_jumps: Vec<(u32, i32)>,
    pub source: Rc<Source>,
    pub span: (u32, u32),
    pub gc_epoch: Cell<u32>,
}

/// Inline offset value meaning "see `long_jumps`".
pub const LONG_JUMP: i16 = i16::MIN;

impl FuncProto {
    pub fn is_arrow(&self) -> bool {
        self.kind == FuncKind::Arrow
    }
    pub fn is_class_ctor(&self) -> bool {
        matches!(self.kind, FuncKind::Base | FuncKind::Derived)
    }
    /// Can be invoked with `new`.
    pub fn is_ctor(&self) -> bool {
        self.is_class_ctor() || (self.kind == FuncKind::Normal && !self.is_async && !self.is_generator)
    }
    pub fn has_prototype(&self) -> bool {
        self.is_ctor() || self.is_generator
    }
    pub fn source_pos(&self, pc: usize) -> u32 {
        let i = self.lines.partition_point(|l| l.0 as usize <= pc);
        if i == 0 { self.span.0 } else { self.lines[i - 1].1 }
    }
    /// Source text of the operand recorded for a pc.
    pub fn operand_text(&self, pc: usize) -> Option<&str> {
        let i = self.spans.binary_search_by_key(&(pc as u32), |s| s.0).ok()?;
        let (_, a, b) = self.spans[i];
        Some(self.source.slice((a, b)))
    }
    #[cold]
    pub fn long_jump(&self, pc: usize) -> i32 {
        self.long_jumps.iter().find(|j| j.0 as usize == pc).map_or(0, |j| j.1)
    }

    pub(crate) fn trace(&self, m: &mut Marker<'_>) {
        m.mark_str(self.name);
        m.mark_all(&self.consts);
        for c in &self.caches {
            m.mark_key(c.key);
        }
        for l in &self.literals {
            for &k in &l.keys {
                m.mark_key(k);
            }
        }
        for a in &self.const_arrays {
            m.mark_all(a);
        }
        for t in &self.templates {
            for (cooked, raw) in &t.parts {
                m.mark(*cooked);
                m.mark_str(*raw);
            }
            m.mark(t.object.get());
        }
        for r in &self.regexes {
            m.mark_str(r.source);
            m.mark_str(r.flags);
        }
        for f in &self.funcs {
            m.mark_func(f);
        }
    }

    /// Clears inline caches that refer to shapes or objects about to be freed.
    pub(crate) fn drop_dead_caches(&self, shape_alive: &dyn Fn(u32) -> bool, obj_alive: &dyn Fn(u32) -> bool) {
        for c in &self.caches {
            let stale = |id: u32, alive: &dyn Fn(u32) -> bool| id != PropCache::EMPTY && !alive(id);
            if stale(c.shape.get(), shape_alive)
                || stale(c.next_shape.get(), shape_alive)
                || stale(c.holder.get(), obj_alive)
            {
                c.reset();
            }
        }
        for l in &self.literals {
            if l.shape.get() != PropCache::EMPTY && !shape_alive(l.shape.get()) {
                l.shape.set(PropCache::EMPTY);
            }
        }
    }

    /// Human-readable listing, for debugging the compiler.
    pub fn disassemble(&self) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "function #{} {:?} params={} regs={} upvals={:?}",
            self.name.0, self.kind, self.nparams, self.nregs, self.upvals
        );
        for (i, op) in self.code.iter().enumerate() {
            let (line, _) = self.source.line_col(self.source_pos(i));
            let _ = writeln!(out, "  {i:4} [{line:4}] {op:?}");
        }
        for h in &self.handlers {
            let _ = writeln!(out, "  handler {h:?}");
        }
        for f in &self.funcs {
            out.push_str(&f.disassemble());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_stay_small() {
        assert_eq!(std::mem::size_of::<Op>(), 8);
    }
}
