//! NaN-boxed values.
//!
//! A [`Value`] is 8 bytes. Doubles are stored as themselves; everything else
//! lives in the negative quiet-NaN space with a 16-bit tag and a 32-bit payload.
//! Heap references are *indices* into arenas rather than pointers, which is what
//! lets the whole engine, collector included, stay in safe Rust: a stale handle
//! can at worst name the wrong object, never invalid memory.

use std::fmt;

macro_rules! id_types {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);
        impl $name {
            #[inline(always)]
            pub fn idx(self) -> usize { self.0 as usize }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "#{}"), self.0)
            }
        }
    )*};
}

id_types! {
    /// Handle to an object.
    ObjId,
    /// Handle to a string.
    StrId,
    /// Handle to a symbol.
    SymId,
    /// Handle to a BigInt.
    BigId,
    /// Handle to a variable box: a mutable cell shared by closures.
    BoxId,
    /// Handle to a shape (hidden class).
    ShapeId,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Value(u64);

const SHIFT: u32 = 48;
const TAG_INT: u64 = 0xfff9;
const TAG_SPECIAL: u64 = 0xfffa;
const TAG_OBJECT: u64 = 0xfffb;
const TAG_STRING: u64 = 0xfffc;
const TAG_SYMBOL: u64 = 0xfffd;
const TAG_BIGINT: u64 = 0xfffe;
const TAG_BOX: u64 = 0xffff;

const INT_BASE: u64 = TAG_INT << SHIFT;
const SPECIAL_BASE: u64 = TAG_SPECIAL << SHIFT;
const CANONICAL_NAN: u64 = 0x7ff8_0000_0000_0000;

impl Value {
    pub const UNDEFINED: Value = Value(SPECIAL_BASE);
    pub const NULL: Value = Value(SPECIAL_BASE | 1);
    pub const FALSE: Value = Value(SPECIAL_BASE | 2);
    pub const TRUE: Value = Value(SPECIAL_BASE | 3);
    /// An array hole / absent value. Never visible to scripts.
    pub const HOLE: Value = Value(SPECIAL_BASE | 4);
    /// A binding in its temporal dead zone. Never visible to scripts.
    pub const UNINIT: Value = Value(SPECIAL_BASE | 5);
    pub const NAN: Value = Value(CANONICAL_NAN);
    pub const ZERO: Value = Value(INT_BASE);

    #[inline(always)]
    pub fn from_bits(bits: u64) -> Value {
        Value(bits)
    }
    #[inline(always)]
    pub fn bits(self) -> u64 {
        self.0
    }
    #[inline(always)]
    fn tag(self) -> u64 {
        self.0 >> SHIFT
    }
    #[inline(always)]
    fn tagged(tag: u64, payload: u32) -> Value {
        Value(tag << SHIFT | payload as u64)
    }

    #[inline(always)]
    pub fn int(i: i32) -> Value {
        Value(INT_BASE | i as u32 as u64)
    }
    /// Wraps a double as-is (NaNs are canonicalised so they cannot forge tags).
    #[inline(always)]
    pub fn double(d: f64) -> Value {
        if d.is_nan() { Value(CANONICAL_NAN) } else { Value(d.to_bits()) }
    }
    /// Wraps a number, using the integer representation when it is exact.
    #[inline(always)]
    pub fn num(d: f64) -> Value {
        let i = d as i32;
        if i as f64 == d && (i != 0 || d.to_bits() == 0) { Value::int(i) } else { Value::double(d) }
    }
    #[inline(always)]
    pub fn uint(u: u32) -> Value {
        if u <= i32::MAX as u32 { Value::int(u as i32) } else { Value(f64::from(u).to_bits()) }
    }
    #[inline(always)]
    pub fn index(u: usize) -> Value {
        if u <= i32::MAX as usize { Value::int(u as i32) } else { Value((u as f64).to_bits()) }
    }
    #[inline(always)]
    pub fn bool(b: bool) -> Value {
        Value(SPECIAL_BASE | 2 | b as u64)
    }
    #[inline(always)]
    pub fn object(id: ObjId) -> Value {
        Value::tagged(TAG_OBJECT, id.0)
    }
    #[inline(always)]
    pub fn string(id: StrId) -> Value {
        Value::tagged(TAG_STRING, id.0)
    }
    #[inline(always)]
    pub fn symbol(id: SymId) -> Value {
        Value::tagged(TAG_SYMBOL, id.0)
    }
    #[inline(always)]
    pub fn bigint(id: BigId) -> Value {
        Value::tagged(TAG_BIGINT, id.0)
    }
    #[inline(always)]
    pub(crate) fn boxed(id: BoxId) -> Value {
        Value::tagged(TAG_BOX, id.0)
    }

    #[inline(always)]
    pub fn is_int(self) -> bool {
        self.tag() == TAG_INT
    }
    #[inline(always)]
    pub fn is_double(self) -> bool {
        self.0 < INT_BASE
    }
    #[inline(always)]
    pub fn is_number(self) -> bool {
        self.0 < SPECIAL_BASE
    }
    #[inline(always)]
    pub fn is_undefined(self) -> bool {
        self.0 == Value::UNDEFINED.0
    }
    #[inline(always)]
    pub fn is_null(self) -> bool {
        self.0 == Value::NULL.0
    }
    #[inline(always)]
    pub fn is_nullish(self) -> bool {
        self.0 | 1 == Value::NULL.0
    }
    #[inline(always)]
    pub fn is_bool(self) -> bool {
        self.0 | 1 == Value::TRUE.0
    }
    #[inline(always)]
    pub fn is_true(self) -> bool {
        self.0 == Value::TRUE.0
    }
    #[inline(always)]
    pub fn is_hole(self) -> bool {
        self.0 == Value::HOLE.0
    }
    #[inline(always)]
    pub fn is_uninit(self) -> bool {
        self.0 == Value::UNINIT.0
    }
    #[inline(always)]
    pub fn is_object(self) -> bool {
        self.tag() == TAG_OBJECT
    }
    #[inline(always)]
    pub fn is_string(self) -> bool {
        self.tag() == TAG_STRING
    }
    #[inline(always)]
    pub fn is_symbol(self) -> bool {
        self.tag() == TAG_SYMBOL
    }
    #[inline(always)]
    pub fn is_bigint(self) -> bool {
        self.tag() == TAG_BIGINT
    }

    /// Integer payload; only meaningful when `is_int()`.
    #[inline(always)]
    pub fn as_int(self) -> i32 {
        self.0 as u32 as i32
    }
    /// Numeric payload; only meaningful when `is_number()`.
    #[inline(always)]
    pub fn as_num(self) -> f64 {
        if self.is_int() { self.as_int() as f64 } else { f64::from_bits(self.0) }
    }
    #[inline(always)]
    pub fn as_object(self) -> Option<ObjId> {
        if self.is_object() { Some(ObjId(self.0 as u32)) } else { None }
    }
    #[inline(always)]
    pub fn as_string(self) -> Option<StrId> {
        if self.is_string() { Some(StrId(self.0 as u32)) } else { None }
    }
    #[inline(always)]
    pub fn as_symbol(self) -> Option<SymId> {
        if self.is_symbol() { Some(SymId(self.0 as u32)) } else { None }
    }
    #[inline(always)]
    pub fn as_bigint(self) -> Option<BigId> {
        if self.is_bigint() { Some(BigId(self.0 as u32)) } else { None }
    }
    #[inline(always)]
    pub(crate) fn as_box(self) -> Option<BoxId> {
        if self.tag() == TAG_BOX { Some(BoxId(self.0 as u32)) } else { None }
    }

    /// The value as an array index, if it is a non-negative integer below 2³²-1.
    #[inline(always)]
    pub fn as_index(self) -> Option<u32> {
        if self.is_int() {
            let i = self.as_int();
            if i >= 0 { Some(i as u32) } else { None }
        } else if self.is_double() {
            let d = f64::from_bits(self.0);
            let u = d as u32;
            if u as f64 == d && u != u32::MAX { Some(u) } else { None }
        } else {
            None
        }
    }

    /// Internal holes and dead-zone markers become `undefined`.
    #[inline(always)]
    pub fn or_undefined(self) -> Value {
        if self.is_hole() || self.is_uninit() { Value::UNDEFINED } else { self }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_int() {
            return write!(f, "{}", self.as_int());
        }
        if self.is_double() {
            return write!(f, "{:?}f", self.as_num());
        }
        match (self.tag(), self.0 as u32) {
            (TAG_SPECIAL, 0) => f.write_str("undefined"),
            (TAG_SPECIAL, 1) => f.write_str("null"),
            (TAG_SPECIAL, 2) => f.write_str("false"),
            (TAG_SPECIAL, 3) => f.write_str("true"),
            (TAG_SPECIAL, 4) => f.write_str("<hole>"),
            (TAG_SPECIAL, 5) => f.write_str("<uninit>"),
            (TAG_OBJECT, i) => write!(f, "obj#{i}"),
            (TAG_STRING, i) => write!(f, "str#{i}"),
            (TAG_SYMBOL, i) => write!(f, "sym#{i}"),
            (TAG_BIGINT, i) => write!(f, "big#{i}"),
            (TAG_BOX, i) => write!(f, "box#{i}"),
            _ => write!(f, "<{:x}>", self.0),
        }
    }
}

/// A script-level exception in flight. The payload is the thrown value.
#[derive(Clone, Copy, Debug)]
pub struct Throw(pub Value);

pub type JsResult<T> = Result<T, Throw>;

/// A property name that is not an array index: an interned string or a symbol.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NameKey(pub u32);

const SYMBOL_BIT: u32 = 1 << 31;

impl NameKey {
    #[inline(always)]
    pub fn from_symbol(s: SymId) -> NameKey {
        NameKey(s.0 | SYMBOL_BIT)
    }
    /// `s` must already be interned.
    #[inline(always)]
    pub fn from_interned(s: StrId) -> NameKey {
        NameKey(s.0)
    }
    #[inline(always)]
    pub fn is_symbol(self) -> bool {
        self.0 & SYMBOL_BIT != 0
    }
    pub fn as_symbol(self) -> Option<SymId> {
        if self.is_symbol() { Some(SymId(self.0 & !SYMBOL_BIT)) } else { None }
    }
    pub fn as_string(self) -> Option<StrId> {
        if self.is_symbol() { None } else { Some(StrId(self.0)) }
    }
    pub fn to_value(self) -> Value {
        if self.is_symbol() { Value::symbol(SymId(self.0 & !SYMBOL_BIT)) } else { Value::string(StrId(self.0)) }
    }
}

impl fmt::Debug for NameKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", if self.is_symbol() { "sym" } else { "str" }, self.0 & !SYMBOL_BIT)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PropKey {
    Name(NameKey),
    Index(u32),
}

impl From<StrId> for PropKey {
    /// `s` must already be interned and not index-like.
    fn from(s: StrId) -> PropKey {
        PropKey::Name(NameKey::from_interned(s))
    }
}

impl From<SymId> for PropKey {
    fn from(s: SymId) -> PropKey {
        PropKey::Name(NameKey::from_symbol(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxing() {
        assert_eq!(std::mem::size_of::<Value>(), 8);
        for d in [0.5, -1.25, f64::INFINITY, f64::NEG_INFINITY, 1e300, -0.0] {
            let v = Value::double(d);
            assert!(v.is_double() && v.is_number() && !v.is_int());
            assert_eq!(v.as_num().to_bits(), d.to_bits());
        }
        assert!(Value::num(3.0).is_int());
        assert!(Value::num(-0.0).is_double());
        assert!(Value::num(2147483648.0).is_double());
        assert!(Value::double(f64::from_bits(0xffff_ffff_ffff_ffff)).as_num().is_nan());
        assert_eq!(Value::int(-5).as_int(), -5);
        assert_eq!(Value::object(ObjId(7)).as_object(), Some(ObjId(7)));
        assert_eq!(Value::object(ObjId(7)).as_string(), None);
        assert!(Value::NULL.is_nullish() && Value::UNDEFINED.is_nullish() && !Value::FALSE.is_nullish());
        assert!(Value::bool(true).is_bool() && Value::bool(false).is_bool() && !Value::NULL.is_bool());
        assert_eq!(Value::double(5.0).as_index(), Some(5));
        assert_eq!(Value::int(-1).as_index(), None);
        assert_eq!(Value::double(1.5).as_index(), None);
        assert_eq!(Value::double(4294967295.0).as_index(), None);
    }
}
