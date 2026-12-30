//! Abstract syntax tree. Names are interned string handles.

use crate::value::StrId;

pub type Name = StrId;

#[derive(Debug)]
pub struct Expr {
    pub pos: u32,
    pub end: u32,
    pub kind: ExprKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Eq,
    Ne,
    SEq,
    SNe,
    Lt,
    Le,
    Gt,
    Ge,
    InstanceOf,
    In,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
    Nullish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Plus,
    Not,
    BitNot,
    TypeOf,
    Void,
    Delete,
}

#[derive(Debug)]
pub enum ExprKind {
    Null,
    Bool(bool),
    Num(f64),
    Str(StrId),
    /// Decimal digits of a BigInt literal.
    BigInt(Box<str>),
    Template(Box<TemplateLit>),
    TaggedTemplate(Box<(Expr, TemplateLit)>),
    RegExp(StrId, StrId),
    Ident(Name),
    This,
    NewTarget,
    ImportMeta,
    /// `None` is a hole.
    Array(Vec<Option<Expr>>),
    Object(Vec<Property>),
    Function(Box<Function>),
    Class(Box<Class>),
    Unary(UnaryOp, Box<Expr>),
    Update {
        inc: bool,
        prefix: bool,
        target: Box<Expr>,
    },
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Logical(LogicalOp, Box<Expr>, Box<Expr>),
    Assign(Box<Pattern>, Box<Expr>),
    AssignOp(BinOp, Box<Expr>, Box<Expr>),
    AssignLogical(LogicalOp, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        optional: bool,
    },
    New(Box<Expr>, Vec<Expr>),
    SuperCall(Vec<Expr>),
    Member {
        object: Box<Expr>,
        name: Name,
        optional: bool,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
        optional: bool,
    },
    Private {
        object: Box<Expr>,
        name: Name,
        optional: bool,
    },
    SuperMember(Name),
    SuperIndex(Box<Expr>),
    /// Delimits how far a `?.` short-circuits.
    Chain(Box<Expr>),
    PrivateIn(Name, Box<Expr>),
    Seq(Vec<Expr>),
    /// Only inside array literals and argument lists.
    Spread(Box<Expr>),
    Yield(Option<Box<Expr>>),
    YieldStar(Box<Expr>),
    Await(Box<Expr>),
    Import(Box<Expr>),
}

#[derive(Debug)]
pub struct TemplateLit {
    /// `(cooked, raw)`; cooked is `None` when it has an invalid escape.
    pub quasis: Vec<(Option<StrId>, StrId)>,
    pub exprs: Vec<Expr>,
}

#[derive(Debug)]
pub enum PropName {
    /// Identifier, string or non-index number.
    Name(Name),
    Index(u32),
    Computed(Expr),
    Private(Name),
}

#[derive(Debug)]
pub enum Property {
    /// `key: value` or shorthand.
    Value(PropName, Expr),
    Method(PropName, Box<Function>),
    Getter(PropName, Box<Function>),
    Setter(PropName, Box<Function>),
    Spread(Expr),
    /// `{a = 1}`: legal only if the literal turns out to be a pattern.
    CoverInit(Name, u32, Expr),
}

#[derive(Debug)]
pub enum Pattern {
    Ident(Name, u32),
    Object {
        props: Vec<(PropName, PatElem)>,
        rest: Option<Box<Pattern>>,
        pos: u32,
    },
    Array {
        items: Vec<Option<PatElem>>,
        rest: Option<Box<Pattern>>,
        pos: u32,
    },
    /// An assignment target such as `a.b`.
    Expr(Expr),
}

#[derive(Debug)]
pub struct PatElem {
    pub target: Pattern,
    pub default: Option<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FnKind {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    BaseCtor,
    DerivedCtor,
}

#[derive(Debug)]
pub struct Function {
    pub name: Option<Name>,
    pub kind: FnKind,
    pub is_async: bool,
    pub is_generator: bool,
    pub params: Vec<PatElem>,
    pub rest: Option<Pattern>,
    pub body: Vec<Stmt>,
    pub scope: Scope,
    /// Arrow functions inside need `this` in a box (derived constructors).
    pub this_box: bool,
    /// Named function expression that refers to itself.
    pub self_name: bool,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug)]
pub struct Class {
    pub name: Option<Name>,
    pub parent: Option<Expr>,
    pub ctor: Option<Box<Function>>,
    pub members: Vec<Member>,
    /// Holds the inner class-name binding and computed field keys.
    pub scope: Scope,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug)]
pub struct Member {
    pub key: PropName,
    pub is_static: bool,
    pub kind: MemberKind,
    pub pos: u32,
}

#[derive(Debug)]
pub enum MemberKind {
    Method(Box<Function>),
    Getter(Box<Function>),
    Setter(Box<Function>),
    /// Initialiser with its own function-level scope. `key_var` names the hidden
    /// class-scope variable holding a computed key.
    Field {
        init: Option<Expr>,
        scope: Scope,
        key_var: Option<Name>,
    },
    StaticBlock {
        body: Vec<Stmt>,
        scope: Scope,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Var,
    Let,
    Const,
    Class,
    Function,
    Param,
    Catch,
    /// `arguments`, `new.target`, home object, active constructor.
    Pseudo,
    Import,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    None,
    /// Never reassigned and initialised before any capturing closure is
    /// created, so closures can copy the value.
    ByValue,
    /// Shared mutable cell.
    Boxed,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub name: Name,
    pub kind: VarKind,
    pub capture: Capture,
    /// May be touched before initialisation: needs dead-zone checks.
    pub tdz: bool,
}

#[derive(Debug, Default)]
pub struct Scope {
    pub vars: Vec<Var>,
}

#[derive(Debug)]
pub struct Block {
    pub scope: Scope,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub struct Stmt {
    pub pos: u32,
    pub kind: StmtKind,
}

#[derive(Debug)]
pub struct Declarator {
    pub target: Pattern,
    pub init: Option<Expr>,
}

#[derive(Debug)]
pub enum ForInit {
    Decl(VarKind, Vec<Declarator>),
    Expr(Expr),
}

#[derive(Debug)]
pub enum ForTarget {
    Decl(VarKind, Pattern),
    Assign(Pattern),
}

#[derive(Debug)]
pub enum StmtKind {
    Empty,
    Expr(Expr),
    Decl(VarKind, Vec<Declarator>),
    /// Hoisted: the declaration itself is a no-op when reached.
    Function(Box<Function>),
    Class(Box<Class>),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For {
        scope: Scope,
        init: Option<ForInit>,
        test: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    ForIn {
        scope: Scope,
        target: ForTarget,
        object: Expr,
        body: Box<Stmt>,
    },
    ForOf {
        scope: Scope,
        target: ForTarget,
        object: Expr,
        body: Box<Stmt>,
        is_await: bool,
    },
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Break(Option<Name>),
    Continue(Option<Name>),
    Throw(Expr),
    Try {
        block: Block,
        catch: Option<Catch>,
        finally: Option<Block>,
    },
    Switch {
        on: Expr,
        scope: Scope,
        cases: Vec<Case>,
    },
    Labeled(Name, Box<Stmt>),
    Block(Block),
    Import(Import),
    Export(Export),
}

#[derive(Debug)]
pub struct Catch {
    /// Scope of the parameter; the body block nests inside.
    pub scope: Scope,
    pub param: Option<Pattern>,
    pub body: Block,
}

#[derive(Debug)]
pub struct Case {
    pub test: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub struct Import {
    pub from: Name,
    /// `(imported, local)`; `None` imports the namespace object.
    pub names: Vec<(Option<Name>, Name)>,
}

#[derive(Debug)]
pub enum Export {
    /// `export const x = …`, `export function f() {}`; pairs are `(local, exported)`.
    Decl(Box<Stmt>, Vec<(Name, Name)>),
    /// `export default expr` (functions and classes arrive as expressions when anonymous).
    Default(Expr),
    /// `export { local as exported }`.
    Names(Vec<(Name, Name)>),
    /// `export { imported as exported } from "…"`.
    From(Name, Vec<(Name, Name)>),
    /// `export * from "…"` or `export * as ns from "…"`.
    Star(Name, Option<Name>),
}

#[derive(Debug)]
pub struct Program {
    pub scope: Scope,
    pub body: Vec<Stmt>,
    /// The body contains top-level `await`.
    pub has_await: bool,
}
