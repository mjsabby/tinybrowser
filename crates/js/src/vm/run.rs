//! The interpreter loop.
//!
//! Hot operations are handled inline for the common operand types and defer to
//! out-of-line methods otherwise. A script function calling another one does not
//! recurse natively: the loop just switches frames.

use super::coroutine::Suspended;
use super::ops::{Arith, js_pow};
use super::*;
use crate::bytecode::{LONG_JUMP, Op, UpvalSrc};
use crate::names;
use std::cmp::Ordering::{Greater, Less};

enum Unwound {
    /// A handler in the top frame took the exception.
    Caught,
    /// Frames were popped; continue with the one on top.
    Continue,
    Exit(JsResult<Value>),
}

impl Vm {
    /// Finds the handler for an exception thrown in the top frame.
    #[cold]
    fn unwind(&mut self, t: Throw) -> Unwound {
        loop {
            let n = self.frames.len() - 1;
            let f = &mut self.frames[n];
            let pc = f.pc.saturating_sub(1);
            if !Self::is_interrupt(t) {
                if let Some(h) = f.closure.func.handlers.iter().find(|h| h.start <= pc && pc < h.end) {
                    f.pc = h.target;
                    self.stack[f.base as usize + h.reg as usize] = t.0.bits();
                    return Unwound::Caught;
                }
            }
            let f = self.frames.pop().expect("an exception is thrown inside a frame");
            let func = &f.closure.func;
            // Errors in the prologue of a generator belong to its caller.
            let settles = func.is_async && !func.is_generator || f.coroutine.is_some();
            let r = if settles { self.finish_coroutine(&f, Err(t)) } else { Err(t) };
            if f.flags & ENTRY != 0 {
                return Unwound::Exit(r);
            }
            if let Ok(v) = r {
                self.stack[f.dst as usize] = v.bits();
                return Unwound::Continue;
            }
        }
    }

    /// Runs the top frame until the frame flagged as entry returns.
    pub(crate) fn run(&mut self, mut pending: Option<Throw>) -> JsResult<Value> {
        'frame: loop {
            if let Some(t) = pending.take() {
                match self.unwind(t) {
                    Unwound::Caught | Unwound::Continue => {}
                    Unwound::Exit(r) => return r,
                }
            }
            let top = self.frames.len() - 1;
            let frame = &self.frames[top];
            let closure = frame.closure.clone();
            let base = frame.base as usize;
            let mut pc = frame.pc as usize;
            let argc = frame.argc as usize;
            let func: &FuncProto = &closure.func;
            let code: &[Op] = &func.code;
            let caches: &[PropCache] = &func.caches;
            self.sp = base + (func.nregs as usize).max(argc + 1);

            macro_rules! get {
                ($r:expr) => {
                    Value::from_bits(self.stack[base + $r as usize])
                };
            }
            macro_rules! set {
                ($r:expr, $v:expr) => {{
                    let v: Value = $v;
                    self.stack[base + $r as usize] = v.bits();
                }};
            }
            // Makes the position visible to everything outside this loop.
            macro_rules! sync {
                () => {
                    self.frames[top].pc = pc as u32
                };
            }
            macro_rules! throw {
                ($t:expr) => {{
                    let t = $t;
                    sync!();
                    pending = Some(t);
                    continue 'frame;
                }};
            }
            macro_rules! tri {
                ($e:expr) => {
                    match $e {
                        Ok(v) => v,
                        Err(t) => throw!(t),
                    }
                };
            }
            // For operations that can throw or call out.
            macro_rules! slow {
                ($e:expr) => {{
                    sync!();
                    tri!($e)
                }};
            }
            macro_rules! safepoint {
                () => {
                    self.heap.budget -= 1;
                    if self.heap.budget == 0 {
                        slow!(self.poll());
                    }
                };
            }
            macro_rules! jump {
                ($o:expr) => {{
                    let off = $o as isize;
                    pc = (pc as isize + off) as usize;
                    if off < 0 {
                        safepoint!();
                    }
                }};
            }
            macro_rules! jump16 {
                ($o:expr) => {{
                    let off = if $o == LONG_JUMP { func.long_jump(pc - 1) } else { $o as i32 };
                    jump!(off)
                }};
            }
            macro_rules! arith {
                ($d:expr, $x:expr, $y:expr, $int:ident, $f:tt, $slow:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() {
                        match x.as_int().$int(y.as_int()) {
                            Some(i) => set!($d, Value::int(i)),
                            None => set!($d, Value::double(x.as_int() as f64 $f y.as_int() as f64)),
                        }
                    } else if x.is_number() && y.is_number() {
                        set!($d, Value::double(x.as_num() $f y.as_num()));
                    } else {
                        let v = slow!($slow(self, x, y));
                        set!($d, v);
                    }
                }};
            }
            macro_rules! mul {
                ($d:expr, $x:expr, $y:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() {
                        let (a, b) = (x.as_int(), y.as_int());
                        match a.checked_mul(b) {
                            // A zero may have to be negative.
                            Some(i) if i != 0 || (a | b) >= 0 => set!($d, Value::int(i)),
                            _ => set!($d, Value::double(a as f64 * b as f64)),
                        }
                    } else if x.is_number() && y.is_number() {
                        set!($d, Value::double(x.as_num() * y.as_num()));
                    } else {
                        let v = slow!(self.arith_slow(Arith::Mul, x, y));
                        set!($d, v);
                    }
                }};
            }
            macro_rules! div {
                ($d:expr, $x:expr, $y:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_number() && y.is_number() {
                        set!($d, Value::double(x.as_num() / y.as_num()));
                    } else {
                        let v = slow!(self.arith_slow(Arith::Div, x, y));
                        set!($d, v);
                    }
                }};
            }
            macro_rules! modulo {
                ($d:expr, $x:expr, $y:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() && x.as_int() >= 0 && y.as_int() > 0 {
                        set!($d, Value::int(x.as_int() % y.as_int()));
                    } else if x.is_number() && y.is_number() {
                        set!($d, Value::double(x.as_num() % y.as_num()));
                    } else {
                        let v = slow!(self.arith_slow(Arith::Mod, x, y));
                        set!($d, v);
                    }
                }};
            }
            macro_rules! bits {
                ($d:expr, $x:expr, $y:expr, $op:expr, |$a:ident, $b:ident| $e:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() {
                        let ($a, $b) = (x.as_int(), y.as_int());
                        set!($d, $e);
                    } else if x.is_number() && y.is_number() {
                        let $a = crate::numconv::to_int32(x.as_num());
                        let $b = crate::numconv::to_int32(y.as_num());
                        set!($d, $e);
                    } else {
                        let v = slow!(self.arith_slow($op, x, y));
                        set!($d, v);
                    }
                }};
            }
            macro_rules! compare {
                ($x:expr, $y:expr, $op:tt, $p:pat) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() {
                        x.as_int() $op y.as_int()
                    } else if x.is_number() && y.is_number() {
                        x.as_num() $op y.as_num()
                    } else {
                        matches!(slow!(self.compare(x, y)), Some($p))
                    }
                }};
            }
            macro_rules! lt { ($x:expr, $y:expr) => { compare!($x, $y, <, Less) }; }
            macro_rules! le { ($x:expr, $y:expr) => { compare!($x, $y, <=, Less | std::cmp::Ordering::Equal) }; }
            macro_rules! gt { ($x:expr, $y:expr) => { compare!($x, $y, >, Greater) }; }
            macro_rules! ge { ($x:expr, $y:expr) => { compare!($x, $y, >=, Greater | std::cmp::Ordering::Equal) }; }
            macro_rules! strict_eq {
                ($x:expr, $y:expr) => {{
                    let (x, y) = ($x, $y);
                    if x.is_int() && y.is_int() { x == y } else { self.strict_eq(x, y) }
                }};
            }
            macro_rules! truthy {
                ($x:expr) => {{
                    let x = $x;
                    if x.is_bool() { x.is_true() } else { self.truthy(x) }
                }};
            }
            // Hands control to whoever sees the result of a finished frame.
            macro_rules! suspended {
                ($s:expr) => {
                    match $s {
                        Suspended::Exit(v) => return Ok(v),
                        Suspended::Caller => continue 'frame,
                    }
                };
            }
            macro_rules! ret {
                ($v:expr) => {{
                    let mut v: Value = $v;
                    let f = self.frames.pop().expect("a frame is running");
                    if f.flags & CONSTRUCT != 0 && !v.is_object() {
                        v = Value::from_bits(self.stack[base]);
                    }
                    if func.is_async || f.coroutine.is_some() {
                        v = match self.finish_coroutine(&f, Ok(v)) {
                            Ok(v) => v,
                            Err(t) => return Err(t),
                        };
                    }
                    if f.flags & ENTRY != 0 {
                        return Ok(v);
                    }
                    self.stack[f.dst as usize] = v.bits();
                    continue 'frame;
                }};
            }
            // Calls the function at absolute stack index `at`, `this` just above.
            macro_rules! call {
                ($d:expr, $at:expr, $n:expr) => {{
                    let at: usize = $at;
                    let n: usize = $n;
                    sync!();
                    let callee = Value::from_bits(self.stack[at]);
                    let native = match callee.as_object().map(|id| &self.heap[id].kind) {
                        Some(Kind::Closure(c)) if !c.func.is_class_ctor() => {
                            let c = c.clone();
                            safepoint!();
                            tri!(self.push_frame(c, at + 1, n, base + $d as usize, 0, Value::UNDEFINED));
                            continue 'frame;
                        }
                        Some(Kind::Native(f)) => Some(f.func),
                        _ => None,
                    };
                    let saved = self.sp;
                    let r = match native {
                        Some(f) => f(self, Args { base: at as u32 + 1, argc: n as u32, new_target: Value::UNDEFINED }),
                        None => self.call_at(at + 1, n),
                    };
                    self.sp = saved;
                    let v = tri!(r);
                    set!($d, v);
                }};
            }
            macro_rules! construct {
                ($d:expr, $at:expr, $n:expr, $nt:expr) => {{
                    let at: usize = $at;
                    let n: usize = $n;
                    let nt: Value = $nt;
                    sync!();
                    let callee = Value::from_bits(self.stack[at]);
                    let target = match callee.as_object().map(|id| &self.heap[id].kind) {
                        Some(Kind::Closure(c)) if c.func.is_ctor() => Some(c.clone()),
                        _ => None,
                    };
                    if let Some(c) = target {
                        safepoint!();
                        tri!(self.prepare_this(&c, at + 1, nt));
                        tri!(self.push_frame(c, at + 1, n, base + $d as usize, CONSTRUCT, nt));
                        continue 'frame;
                    }
                    let saved = self.sp;
                    let r = self.construct_at(at + 1, n, nt);
                    self.sp = saved;
                    let v = tri!(r);
                    set!($d, v);
                }};
            }

            loop {
                let op = code[pc];
                pc += 1;
                match op {
                    // ---- loads ----
                    Op::Const(d, i) => set!(d, func.consts[i as usize]),
                    Op::Int(d, i) => set!(d, Value::int(i)),
                    Op::Undef(d) => set!(d, Value::UNDEFINED),
                    Op::Null(d) => set!(d, Value::NULL),
                    Op::True(d) => set!(d, Value::TRUE),
                    Op::False(d) => set!(d, Value::FALSE),
                    Op::Uninit(d) => set!(d, Value::UNINIT),
                    Op::Move(d, s) => set!(d, get!(s)),
                    Op::Callee(d) => set!(d, Value::from_bits(self.stack[base - 1])),
                    Op::NewTarget(d) => set!(d, self.frames[top].new_target),
                    Op::Home(d) => set!(d, closure.home.get()),
                    Op::ArgCount(d) => set!(d, Value::index(argc)),
                    Op::MakeArgs(d) => {
                        let list = (0..argc).map(|i| get!(i + 1)).collect();
                        let v = self.make_arguments(list);
                        set!(d, v);
                    }
                    Op::MakeArgsRest(d, rest) => {
                        let mut list: Vec<Value> = (0..argc.min(func.nparams as usize)).map(|i| get!(i + 1)).collect();
                        list.extend(self.array_items(get!(rest)));
                        let v = self.make_arguments(list);
                        set!(d, v);
                    }
                    Op::Rest(d, from) => {
                        let list = (from as usize..argc).map(|i| get!(i + 1)).collect();
                        let v = self.new_array(list);
                        set!(d, v);
                    }

                    // ---- variables ----
                    Op::GetUp(d, i) => set!(d, closure.upvals[i as usize]),
                    Op::GetUpBox(d, i) => set!(d, self.unbox(closure.upvals[i as usize])),
                    Op::GetUpBoxCk(d, i) => {
                        let v = self.unbox(closure.upvals[i as usize]);
                        if v.is_uninit() {
                            slow!(self.dead_zone());
                        }
                        set!(d, v);
                    }
                    Op::SetUpBox(i, s) => self.set_box(closure.upvals[i as usize], get!(s)),
                    Op::SetUpBoxCk(i, s) => {
                        let b = closure.upvals[i as usize];
                        if self.unbox(b).is_uninit() {
                            slow!(self.dead_zone());
                        }
                        self.set_box(b, get!(s));
                    }
                    Op::NewBox(d, s) => {
                        let b = self.heap.new_box(get!(s));
                        set!(d, b);
                    }
                    Op::NewBoxUninit(d) => {
                        let b = self.heap.new_box(Value::UNINIT);
                        set!(d, b);
                    }
                    Op::GetBox(d, b) => set!(d, self.unbox(get!(b))),
                    Op::GetBoxCk(d, b) => {
                        let v = self.unbox(get!(b));
                        if v.is_uninit() {
                            slow!(self.dead_zone());
                        }
                        set!(d, v);
                    }
                    Op::SetBox(b, s) => self.set_box(get!(b), get!(s)),
                    Op::SetBoxCk(b, s) => {
                        if self.unbox(get!(b)).is_uninit() {
                            slow!(self.dead_zone());
                        }
                        self.set_box(get!(b), get!(s));
                    }
                    Op::CloneBox(r) => {
                        let v = self.unbox(get!(r));
                        let b = self.heap.new_box(v);
                        set!(r, b);
                    }
                    Op::CheckInit(r) => {
                        if get!(r).is_uninit() {
                            slow!(self.dead_zone());
                        }
                    }
                    Op::GetGlobal(d, c) => {
                        let cache = &caches[c as usize];
                        let v = match self.cached_global(cache) {
                            Some(v) => v,
                            None => slow!(self.get_global(cache)),
                        };
                        set!(d, v);
                    }
                    Op::SetGlobal(c, s) => slow!(self.set_global_var(&caches[c as usize], get!(s))),
                    Op::TypeofGlobal(d, c) => {
                        let v = slow!(self.typeof_global(caches[c as usize].key));
                        set!(d, v);
                    }
                    Op::DeclLex(c, is_const) => slow!(self.declare_lexical(caches[c as usize].key, is_const)),
                    Op::InitLex(c, s) => {
                        if let Some(l) = self.lexicals.get(&caches[c as usize].key) {
                            self.heap[l.cell] = get!(s);
                        }
                    }
                    Op::DeclVar(c) => slow!(self.declare_var(caches[c as usize].key, None)),
                    Op::DeclFunc(c, s) => slow!(self.declare_var(caches[c as usize].key, Some(get!(s)))),
                    Op::ThrowConst(c) => {
                        let _ = c;
                        slow!(self.type_error::<()>("Assignment to constant variable."));
                    }

                    // ---- arithmetic ----
                    Op::Add(d, a, b) => arith!(d, get!(a), get!(b), checked_add, +, Vm::add_slow),
                    Op::AddI(d, a, i) => arith!(d, get!(a), Value::int(i as i32), checked_add, +, Vm::add_slow),
                    Op::Sub(d, a, b) => {
                        arith!(d, get!(a), get!(b), checked_sub, -, |vm: &mut Vm, x, y| vm.arith_slow(Arith::Sub, x, y))
                    }
                    Op::SubI(d, a, i) => arith!(d, get!(a), Value::int(i as i32), checked_sub, -, |vm: &mut Vm, x, y| {
                        vm.arith_slow(Arith::Sub, x, y)
                    }),
                    Op::Mul(d, a, b) => mul!(d, get!(a), get!(b)),
                    Op::MulI(d, a, i) => mul!(d, get!(a), Value::int(i as i32)),
                    Op::Div(d, a, b) => div!(d, get!(a), get!(b)),
                    Op::DivI(d, a, i) => div!(d, get!(a), Value::int(i as i32)),
                    Op::Mod(d, a, b) => modulo!(d, get!(a), get!(b)),
                    Op::ModI(d, a, i) => modulo!(d, get!(a), Value::int(i as i32)),
                    Op::Exp(d, a, b) => {
                        let (x, y) = (get!(a), get!(b));
                        if x.is_number() && y.is_number() {
                            set!(d, Value::num(js_pow(x.as_num(), y.as_num())));
                        } else {
                            let v = slow!(self.arith_slow(Arith::Exp, x, y));
                            set!(d, v);
                        }
                    }
                    Op::BitAnd(d, a, b) => bits!(d, get!(a), get!(b), Arith::BitAnd, |x, y| Value::int(x & y)),
                    Op::AndI(d, a, i) => {
                        bits!(d, get!(a), Value::int(i as i32), Arith::BitAnd, |x, y| Value::int(x & y))
                    }
                    Op::BitOr(d, a, b) => bits!(d, get!(a), get!(b), Arith::BitOr, |x, y| Value::int(x | y)),
                    Op::OrI(d, a, i) => {
                        bits!(d, get!(a), Value::int(i as i32), Arith::BitOr, |x, y| Value::int(x | y))
                    }
                    Op::BitXor(d, a, b) => bits!(d, get!(a), get!(b), Arith::BitXor, |x, y| Value::int(x ^ y)),
                    Op::Shl(d, a, b) => {
                        bits!(d, get!(a), get!(b), Arith::Shl, |x, y| Value::int(x.wrapping_shl(y as u32 & 31)))
                    }
                    Op::ShlI(d, a, i) => {
                        bits!(d, get!(a), Value::int(i as i32), Arith::Shl, |x, y| {
                            Value::int(x.wrapping_shl(y as u32 & 31))
                        })
                    }
                    Op::Shr(d, a, b) => {
                        bits!(d, get!(a), get!(b), Arith::Shr, |x, y| Value::int(x >> (y as u32 & 31)))
                    }
                    Op::ShrI(d, a, i) => {
                        bits!(d, get!(a), Value::int(i as i32), Arith::Shr, |x, y| Value::int(x >> (y as u32 & 31)))
                    }
                    Op::UShr(d, a, b) => {
                        bits!(d, get!(a), get!(b), Arith::UShr, |x, y| Value::uint(x as u32 >> (y as u32 & 31)))
                    }
                    Op::UShrI(d, a, i) => {
                        bits!(d, get!(a), Value::int(i as i32), Arith::UShr, |x, y| {
                            Value::uint(x as u32 >> (y as u32 & 31))
                        })
                    }
                    Op::Eq(d, a, b) => {
                        let v = slow!(self.loose_eq(get!(a), get!(b)));
                        set!(d, Value::bool(v));
                    }
                    Op::Ne(d, a, b) => {
                        let v = slow!(self.loose_eq(get!(a), get!(b)));
                        set!(d, Value::bool(!v));
                    }
                    Op::SEq(d, a, b) => {
                        let v = strict_eq!(get!(a), get!(b));
                        set!(d, Value::bool(v));
                    }
                    Op::SNe(d, a, b) => {
                        let v = strict_eq!(get!(a), get!(b));
                        set!(d, Value::bool(!v));
                    }
                    Op::Lt(d, a, b) => {
                        let v = lt!(get!(a), get!(b));
                        set!(d, Value::bool(v));
                    }
                    Op::Le(d, a, b) => {
                        let v = le!(get!(a), get!(b));
                        set!(d, Value::bool(v));
                    }
                    Op::Gt(d, a, b) => {
                        let v = gt!(get!(a), get!(b));
                        set!(d, Value::bool(v));
                    }
                    Op::Ge(d, a, b) => {
                        let v = ge!(get!(a), get!(b));
                        set!(d, Value::bool(v));
                    }
                    Op::InstanceOf(d, a, b) => {
                        let v = slow!(self.instance_of(get!(a), get!(b)));
                        set!(d, Value::bool(v));
                    }
                    Op::In(d, a, b) => {
                        let v = slow!(self.has_in(get!(a), get!(b)));
                        set!(d, Value::bool(v));
                    }
                    Op::Not(d, a) => {
                        let v = truthy!(get!(a));
                        set!(d, Value::bool(!v));
                    }
                    Op::Neg(d, a) => {
                        let x = get!(a);
                        if x.is_int() && x.as_int() != 0 && x.as_int() != i32::MIN {
                            set!(d, Value::int(-x.as_int()));
                        } else if x.is_number() {
                            set!(d, Value::double(-x.as_num()));
                        } else {
                            let v = slow!(self.negate(x));
                            set!(d, v);
                        }
                    }
                    Op::ToNum(d, a) => {
                        let x = get!(a);
                        if x.is_number() {
                            set!(d, x);
                        } else {
                            let v = slow!(self.to_num(x));
                            set!(d, Value::num(v));
                        }
                    }
                    Op::ToNumeric(d, a) => {
                        let x = get!(a);
                        if x.is_number() {
                            set!(d, x);
                        } else {
                            let v = slow!(self.to_numeric(x));
                            set!(d, v);
                        }
                    }
                    Op::BitNot(d, a) => {
                        let x = get!(a);
                        if x.is_int() {
                            set!(d, Value::int(!x.as_int()));
                        } else {
                            let v = slow!(self.bit_not(x));
                            set!(d, v);
                        }
                    }
                    Op::Inc(r) => {
                        let x = get!(r);
                        if x.is_int() && x.as_int() != i32::MAX {
                            set!(r, Value::int(x.as_int() + 1));
                        } else if x.is_number() {
                            set!(r, Value::double(x.as_num() + 1.0));
                        } else {
                            let v = slow!(self.step(x, 1));
                            set!(r, v);
                        }
                    }
                    Op::Dec(r) => {
                        let x = get!(r);
                        if x.is_int() && x.as_int() != i32::MIN {
                            set!(r, Value::int(x.as_int() - 1));
                        } else if x.is_number() {
                            set!(r, Value::double(x.as_num() - 1.0));
                        } else {
                            let v = slow!(self.step(x, -1));
                            set!(r, v);
                        }
                    }
                    Op::TypeOf(d, a) => set!(d, Value::string(self.type_of(get!(a)))),
                    Op::ToKey(d, a) => {
                        let x = get!(a);
                        if x.is_int() || x.is_string() || x.is_symbol() {
                            set!(d, x);
                        } else {
                            let k = slow!(self.to_key(x));
                            let v = self.heap.key_to_value(k);
                            set!(d, v);
                        }
                    }
                    Op::Concat(d, b, n) => {
                        let v = slow!(self.concat_slots(base + b as usize, n as usize));
                        set!(d, v);
                    }

                    // ---- control flow ----
                    Op::Jmp(o) => jump!(o),
                    Op::JTrue(r, o) => {
                        if truthy!(get!(r)) {
                            jump!(o);
                        }
                    }
                    Op::JFalse(r, o) => {
                        if !truthy!(get!(r)) {
                            jump!(o);
                        }
                    }
                    Op::JNullish(r, o) => {
                        if get!(r).is_nullish() {
                            jump!(o);
                        }
                    }
                    Op::JNotNullish(r, o) => {
                        if !get!(r).is_nullish() {
                            jump!(o);
                        }
                    }
                    Op::JUndef(r, o) => {
                        if get!(r).is_undefined() {
                            jump!(o);
                        }
                    }
                    Op::JNotUndef(r, o) => {
                        if !get!(r).is_undefined() {
                            jump!(o);
                        }
                    }
                    Op::JLt(a, b, o) => {
                        if lt!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JNLt(a, b, o) => {
                        if !lt!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JLe(a, b, o) => {
                        if le!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JNLe(a, b, o) => {
                        if !le!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JGt(a, b, o) => {
                        if gt!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JNGt(a, b, o) => {
                        if !gt!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JGe(a, b, o) => {
                        if ge!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JNGe(a, b, o) => {
                        if !ge!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JSEq(a, b, o) => {
                        if strict_eq!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JSNe(a, b, o) => {
                        if !strict_eq!(get!(a), get!(b)) {
                            jump16!(o);
                        }
                    }
                    Op::JLtI(a, i, o) => {
                        if lt!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JNLtI(a, i, o) => {
                        if !lt!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JLeI(a, i, o) => {
                        if le!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JNLeI(a, i, o) => {
                        if !le!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JGtI(a, i, o) => {
                        if gt!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JNGtI(a, i, o) => {
                        if !gt!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JGeI(a, i, o) => {
                        if ge!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JNGeI(a, i, o) => {
                        if !ge!(get!(a), Value::int(i as i32)) {
                            jump16!(o);
                        }
                    }
                    Op::JSEqI(a, i, o) => {
                        let x = get!(a);
                        let eq =
                            if x.is_int() { x.as_int() == i as i32 } else { x.is_number() && x.as_num() == i as f64 };
                        if eq {
                            jump16!(o);
                        }
                    }
                    Op::JSNeI(a, i, o) => {
                        let x = get!(a);
                        let eq =
                            if x.is_int() { x.as_int() == i as i32 } else { x.is_number() && x.as_num() == i as f64 };
                        if !eq {
                            jump16!(o);
                        }
                    }
                    Op::Throw(r) => throw!(Throw(get!(r))),
                    Op::Return(r) => ret!(get!(r)),
                    Op::ReturnUndef => ret!(Value::UNDEFINED),
                    Op::ReturnDerived(r) => {
                        let v = get!(r);
                        if !v.is_object() {
                            if !v.is_undefined() {
                                slow!(
                                    self.type_error::<()>("Derived constructors may only return object or undefined")
                                );
                            }
                            slow!(self.check_this(&closure, base));
                        }
                        ret!(v)
                    }

                    // ---- objects ----
                    Op::NewObj(d) => {
                        let o = self.heap.alloc(Object::new(self.object_shape, Kind::Ordinary));
                        set!(d, Value::object(o));
                    }
                    Op::ObjLit(d, b, i) => {
                        let lit = &func.literals[i as usize];
                        let from = base + b as usize;
                        let slots =
                            self.stack[from..from + lit.keys.len()].iter().map(|&v| Value::from_bits(v)).collect();
                        let v = self.object_literal(lit, slots);
                        set!(d, v);
                    }
                    Op::NewArr(d, b, n) => {
                        let from = base + b as usize;
                        let list = self.stack[from..from + n as usize].iter().map(|&v| Value::from_bits(v)).collect();
                        let v = self.new_array(list);
                        set!(d, v);
                    }
                    Op::ArrConst(d, i) => {
                        let v = self.new_array(func.const_arrays[i as usize].clone());
                        set!(d, v);
                    }
                    Op::ArrPush(a, s) => self.literal_push(get!(a), &[get!(s)]),
                    Op::ArrHole(a) => self.literal_push(get!(a), &[Value::HOLE]),
                    Op::ArrAppend(a, b, n) => {
                        let list: Vec<Value> = (0..n).map(|i| get!(b + i)).collect();
                        self.literal_push(get!(a), &list);
                    }
                    Op::ArrSpread(a, s) => {
                        let list = slow!(self.iterate_to_vec(get!(s)));
                        self.literal_push(get!(a), &list);
                    }
                    Op::Regex(d, i) => {
                        let v = slow!(self.regex_literal(&func.regexes[i as usize]));
                        set!(d, v);
                    }
                    Op::Template(d, i) => {
                        let v = self.template_object(&func.templates[i as usize]);
                        set!(d, v);
                    }
                    Op::GetProp(d, o, c) => {
                        let v = get!(o);
                        let cache = &caches[c as usize];
                        let r = match self.cached_get(v, cache) {
                            Some(r) => r,
                            None => slow!(self.get_named(v, cache)),
                        };
                        set!(d, r);
                    }
                    Op::GetMethod(d, o, c) => {
                        let v = get!(o);
                        let cache = &caches[c as usize];
                        let r = match self.cached_get(v, cache) {
                            Some(r) => r,
                            None => slow!(self.get_named(v, cache)),
                        };
                        set!(d, r);
                        set!(d + 1, v);
                    }
                    Op::SetProp(o, c, s) => {
                        let (t, v) = (get!(o), get!(s));
                        let cache = &caches[c as usize];
                        if !self.cached_set(t, cache, v) {
                            slow!(self.set_named(t, cache, v));
                        }
                    }
                    Op::GetLen(d, o) => {
                        let v = get!(o);
                        let len = match v.as_object() {
                            Some(id) => match &self.heap[id].kind {
                                Kind::Array(a) => Some(a.len()),
                                Kind::TypedArray(t) => Some(t.length as usize),
                                _ => None,
                            },
                            None => v.as_string().map(|s| self.heap[s].len()),
                        };
                        let r = match len {
                            Some(n) => Value::index(n),
                            None => slow!(self.get(v, names::LENGTH.into())),
                        };
                        set!(d, r);
                    }
                    Op::GetElem(d, o, k) => {
                        let (v, key) = (get!(o), get!(k));
                        let r = match self.fast_elem(v, key) {
                            Some(r) => r,
                            None => slow!(self.get_elem(v, key)),
                        };
                        set!(d, r);
                    }
                    Op::SetElem(o, k, s) => {
                        let (t, key, v) = (get!(o), get!(k), get!(s));
                        if !self.fast_set_elem(t, key, v) {
                            slow!(self.set_elem(t, key, v));
                        }
                    }
                    Op::DelProp(d, o, c) => {
                        slow!(self.delete(get!(o), PropKey::Name(caches[c as usize].key)));
                        set!(d, Value::TRUE);
                    }
                    Op::DelElem(d, o, k) => {
                        let key = slow!(self.to_key(get!(k)));
                        slow!(self.delete(get!(o), key));
                        set!(d, Value::TRUE);
                    }
                    Op::GetSuper(d, k) => {
                        let v = slow!(self.get_super(get!(d), get!(k), get!(0)));
                        set!(d, v);
                    }
                    Op::SetSuper(b) => slow!(self.set_super(get!(b), get!(b + 1), get!(b + 2), get!(0))),
                    Op::GetPriv(d, o, c) => {
                        let v = get!(o);
                        let cache = &caches[c as usize];
                        let r = match self.cached_get(v, cache) {
                            Some(r) => r,
                            None => slow!(self.get_private_cached(v, cache)),
                        };
                        set!(d, r);
                    }
                    Op::SetPriv(o, c, s) => {
                        let (t, v) = (get!(o), get!(s));
                        let cache = &caches[c as usize];
                        if !self.cached_set(t, cache, v) {
                            slow!(self.set_private_cached(t, cache, v));
                        }
                    }
                    Op::HasPriv(d, o, c) => {
                        let v = slow!(self.has_private(get!(o), caches[c as usize].key));
                        set!(d, Value::bool(v));
                    }
                    Op::DefProp(o, c, s) => {
                        let (t, v) = (get!(o), get!(s));
                        let cache = &caches[c as usize];
                        if !self.cached_set(t, cache, v) {
                            slow!(self.define_field(t, cache, v));
                        }
                    }
                    Op::DefElem(o, k, s) => {
                        let key = slow!(self.to_key(get!(k)));
                        if let Some(o) = get!(o).as_object() {
                            slow!(self.create_data(o, key, get!(s)));
                        }
                    }
                    Op::DefMethod(o, k, f) => slow!(self.define_method(get!(o), get!(k), get!(f))),
                    Op::DefGet(o, k, f) => slow!(self.define_half(get!(o), get!(k), get!(f), true, attr::C)),
                    Op::DefSet(o, k, f) => slow!(self.define_half(get!(o), get!(k), get!(f), false, attr::C)),
                    Op::DefGetE(o, k, f) => {
                        slow!(self.define_half(get!(o), get!(k), get!(f), true, attr::C | attr::E))
                    }
                    Op::DefSetE(o, k, f) => {
                        slow!(self.define_half(get!(o), get!(k), get!(f), false, attr::C | attr::E))
                    }
                    Op::SetHome(f, h) => {
                        if let Some(Kind::Closure(c)) = get!(f).as_object().map(|o| &self.heap[o].kind) {
                            c.home.set(get!(h));
                        }
                    }
                    Op::SetFnName(f, k, prefix) => slow!(self.name_function(get!(f), get!(k), prefix)),
                    Op::SetLitProto(o, p) => {
                        let p = get!(p);
                        if let (Some(o), true) = (get!(o).as_object(), p.is_object() || p.is_null()) {
                            self.heap.set_proto(o, p.as_object());
                        }
                    }
                    Op::CopyProps(d, s) => slow!(self.copy_props(get!(d), get!(s), &[])),
                    Op::ObjRest(d, b, n) => {
                        let from = base + b as usize;
                        let v = slow!(self.object_rest(from, n as usize));
                        set!(d, v);
                    }
                    Op::CheckObj(r) => {
                        let v = get!(r);
                        if v.is_nullish() {
                            slow!(self.not_destructurable(v));
                        }
                    }

                    // ---- functions ----
                    Op::Closure(d, i) => {
                        let f = &func.funcs[i as usize];
                        let upvals = f
                            .upvals
                            .iter()
                            .map(|u| match u {
                                UpvalSrc::Reg(r) => get!(*r),
                                UpvalSrc::Up(i) => closure.upvals[*i as usize],
                            })
                            .collect();
                        let this_val = if !f.is_arrow() {
                            Value::UNDEFINED
                        } else if func.is_arrow() {
                            closure.this_val
                        } else if let Some(b) = func.this_box {
                            get!(b)
                        } else {
                            get!(0)
                        };
                        let o = self.make_closure(f.clone(), upvals, this_val);
                        set!(d, Value::object(o));
                    }
                    Op::Class(b, i, has_super) => {
                        let f = &func.funcs[i as usize];
                        let upvals = f
                            .upvals
                            .iter()
                            .map(|u| match u {
                                UpvalSrc::Reg(r) => get!(*r),
                                UpvalSrc::Up(i) => closure.upvals[*i as usize],
                            })
                            .collect();
                        let parent = if has_super { Some(get!(b)) } else { None };
                        let (ctor, proto) = slow!(self.make_class(f.clone(), upvals, parent));
                        set!(b, ctor);
                        set!(b + 1, proto);
                    }
                    Op::SetFields(c, f) => {
                        if let Some(Kind::Closure(c)) = get!(c).as_object().map(|o| &self.heap[o].kind) {
                            c.fields.set(get!(f));
                        }
                    }
                    Op::RunFields(c) => {
                        let fields = match get!(c).as_object().map(|o| &self.heap[o].kind) {
                            Some(Kind::Closure(c)) => c.fields.get(),
                            _ => Value::UNDEFINED,
                        };
                        if let Some(Kind::Closure(f)) = fields.as_object().map(|o| &self.heap[o].kind) {
                            let f = f.clone();
                            let at = self.sp;
                            sync!();
                            self.stack[at] = fields.bits();
                            self.stack[at + 1] = get!(0).bits();
                            tri!(self.push_frame(f, at + 1, 0, at, 0, Value::UNDEFINED));
                            continue 'frame;
                        }
                    }
                    Op::Call(d, b, n) => {
                        set!(b + 1, Value::UNDEFINED);
                        call!(d, base + b as usize, n as usize)
                    }
                    Op::CallThis(d, b, n) => call!(d, base + b as usize, n as usize),
                    Op::CallSpread(d, b, a) => {
                        let list = self.array_items(get!(a));
                        let (f, this) = (get!(b), get!(b + 1));
                        let at = slow!(self.push_args(f, this, &list));
                        call!(d, at - 1, list.len());
                        self.sp = base + (func.nregs as usize).max(argc + 1);
                    }
                    Op::New(d, b, n) => construct!(d, base + b as usize, n as usize, get!(b)),
                    Op::NewSpread(d, b, a) => {
                        let list = self.array_items(get!(a));
                        let f = get!(b);
                        let at = slow!(self.push_args(f, Value::UNDEFINED, &list));
                        construct!(d, at - 1, list.len(), f);
                        self.sp = base + (func.nregs as usize).max(argc + 1);
                    }
                    Op::SuperCall(d, b, n) => {
                        let nt = get!(b + 1);
                        let parent = slow!(self.super_constructor(get!(b)));
                        set!(b, parent);
                        construct!(d, base + b as usize, n as usize, nt);
                    }
                    Op::SuperSpread(d, b, a) => {
                        let list = self.array_items(get!(a));
                        let nt = get!(b + 1);
                        let parent = slow!(self.super_constructor(get!(b)));
                        let at = slow!(self.push_args(parent, Value::UNDEFINED, &list));
                        construct!(d, at - 1, list.len(), nt);
                        self.sp = base + (func.nregs as usize).max(argc + 1);
                    }
                    Op::BindThis(r) => {
                        let cell = match func.this_box {
                            Some(b) => get!(b),
                            None => closure.this_val,
                        };
                        let bound = match cell.as_box() {
                            Some(b) => self.heap[b],
                            None => get!(0),
                        };
                        if !bound.is_uninit() {
                            slow!(self.reference_error::<()>("Super constructor may only be called once"));
                        }
                        set!(0, get!(r));
                        self.set_box(cell, get!(r));
                    }
                    Op::CheckThis => {
                        if get!(0).is_uninit() {
                            slow!(self.check_this(&closure, base));
                        }
                    }

                    // ---- iteration ----
                    Op::GetIter(b, s) => {
                        let (it, state) = slow!(self.get_iterator(get!(s)));
                        set!(b, it);
                        set!(b + 1, state);
                    }
                    Op::IterNext(d, b, o) => {
                        let (it, state) = (get!(b), get!(b + 1));
                        let mut item = None;
                        if state.is_int() {
                            if let Some(Kind::Array(v)) = it.as_object().map(|o| &self.heap[o].kind) {
                                item = v.get(state.as_int() as usize).copied().filter(|v| !v.is_hole());
                            }
                        }
                        if let Some(v) = item {
                            set!(d, v);
                            set!(b + 1, Value::int(state.as_int() + 1));
                            jump16!(o);
                        } else if let Some(v) = slow!(self.iter_next(base + b as usize)) {
                            set!(d, v);
                            jump16!(o);
                        }
                    }
                    Op::IterStep(d, b) => {
                        let v = slow!(self.iter_next(base + b as usize));
                        set!(d, v.unwrap_or(Value::UNDEFINED));
                    }
                    Op::IterRest(d, b) => {
                        let list = slow!(self.iter_collect(base + b as usize));
                        self.sp = base + (func.nregs as usize).max(argc + 1);
                        let v = self.new_array(list);
                        set!(d, v);
                    }
                    Op::IterClose(b) => {
                        if !get!(b + 1).is_int() {
                            slow!(self.iter_close(base + b as usize));
                        }
                    }
                    Op::IterCloseQuiet(b) => {
                        sync!();
                        if let Err(t) = self.iter_close(base + b as usize) {
                            if Self::is_interrupt(t) {
                                throw!(t);
                            }
                        }
                    }
                    Op::ForIn(b, s) => {
                        let v = get!(s);
                        let keys = slow!(self.for_in_keys(v));
                        let keys = self.new_array(keys);
                        set!(b, keys);
                        set!(b + 1, Value::ZERO);
                        set!(b + 2, v);
                    }
                    Op::ForInNext(d, b, o) => {
                        let key = slow!(self.for_in_next(base + b as usize));
                        if let Some(k) = key {
                            set!(d, k);
                            jump16!(o);
                        }
                    }
                    Op::GetAsyncIter(b, s) => {
                        let (it, next) = slow!(self.get_async_iterator(get!(s)));
                        set!(b, it);
                        set!(b + 1, next);
                    }
                    Op::AsyncNext(d, b) => {
                        let v = slow!(self.call(get!(b + 1), get!(b), &[]));
                        set!(d, v);
                    }
                    Op::AsyncClose(d, b) => {
                        let v = slow!(self.async_close(get!(b)));
                        set!(d, v);
                    }
                    Op::IterResult(d, s, o) => {
                        let (v, done) = slow!(self.unpack_result(get!(s)));
                        set!(d, v);
                        if done {
                            jump16!(o);
                        }
                    }

                    // ---- coroutines ----
                    Op::AsyncStart => {}
                    Op::DefaultThis => {
                        if get!(0).is_nullish() {
                            set!(0, Value::object(self.realm.global));
                        }
                    }
                    Op::GenStart => {
                        sync!();
                        suspended!(tri!(self.start_generator()))
                    }
                    Op::Yield(_, s) => {
                        sync!();
                        suspended!(self.suspend_yield(get!(s)))
                    }
                    Op::Await(_, s) => {
                        sync!();
                        suspended!(tri!(self.suspend_await(get!(s))))
                    }
                    Op::Delegate(d, b, s) => {
                        let mode = get!(func.mode_reg).as_int() as u8;
                        let v = slow!(self.delegate(base + b as usize, mode, get!(s), func.is_async));
                        set!(d, v);
                    }

                    // ---- modules ----
                    Op::ImportCall(d, s) => {
                        sync!();
                        let v = self.import_call(get!(s), &func.source.name);
                        set!(d, v);
                    }
                    Op::ImportMeta(d) => {
                        let v = self.import_meta(&func.source.name);
                        set!(d, v);
                    }
                    Op::Nop => {}
                }
            }
        }
    }

    /// Makes sure `this` is bound in a derived constructor or an arrow in one.
    #[cold]
    fn check_this(&mut self, closure: &Closure, base: usize) -> JsResult<()> {
        if !self.stack_at(base).is_uninit() {
            return Ok(());
        }
        let cell = match closure.func.this_box {
            Some(r) => self.stack_at(base + r as usize),
            None => closure.this_val,
        };
        let this = cell.as_box().map_or(Value::UNINIT, |b| self.heap[b]);
        if this.is_uninit() {
            return self.reference_error(
                "Must call super constructor in derived class before accessing 'this' or returning from derived constructor",
            );
        }
        self.stack_set(base, this);
        Ok(())
    }

    fn super_constructor(&mut self, active: Value) -> JsResult<Value> {
        let parent = match active.as_object() {
            Some(o) => self.proto_of(o)?.map_or(Value::NULL, Value::object),
            None => Value::NULL,
        };
        if !self.is_constructor(parent) {
            let bare = parent.as_object() == Some(self.realm.function_proto);
            let t = if bare { "null".to_owned() } else { self.brief(parent) };
            return self.type_error(format!("Super constructor {t} of anonymous class is not a constructor"));
        }
        Ok(parent)
    }

    #[inline(always)]
    fn unbox(&self, v: Value) -> Value {
        match v.as_box() {
            Some(b) => self.heap[b],
            None => v,
        }
    }
    #[inline(always)]
    fn set_box(&mut self, cell: Value, v: Value) {
        if let Some(b) = cell.as_box() {
            self.heap[b] = v;
        }
    }

    /// Reports access to a `let`, `const` or `class` binding before its declaration.
    #[cold]
    fn dead_zone(&mut self) -> JsResult<()> {
        let name = self.frames.last().map(|f| {
            let func = &f.closure.func;
            let at = func.source_pos(f.pc as usize - 1) as usize;
            let text = func.source.text.get(at..).unwrap_or("");
            text.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect::<String>()
        });
        match name.filter(|n| !n.is_empty()) {
            Some(n) => self.reference_error(format!("Cannot access '{n}' before initialization")),
            None => self.reference_error("Cannot access a variable before initialization"),
        }
    }

    #[cold]
    fn not_destructurable(&mut self, v: Value) -> JsResult<()> {
        let what = if v.is_null() { "null" } else { "undefined" };
        let name = self.operand_name(v);
        if name == what {
            return self.type_error(format!("Cannot destructure '{what}' as it is {what}."));
        }
        self.type_error(format!("Cannot destructure '{name}' as it is {what}."))
    }
}
