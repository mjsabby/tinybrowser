//! Strings and symbols the engine refers to by name.
//!
//! The heap interns these first, in order, so each has a fixed handle that can
//! be used as a compile-time constant.

use crate::value::{StrId, SymId};

macro_rules! strings {
    ($($id:ident = $text:literal),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u32)]
        enum Index { $($id),* }
        $(pub const $id: StrId = StrId(Index::$id as u32);)*
        pub(crate) const STRINGS: &[&str] = &[$($text),*];
    };
}

strings! {
    EMPTY = "", LENGTH = "length", PROTOTYPE = "prototype", CONSTRUCTOR = "constructor", NAME = "name",
    MESSAGE = "message", STACK = "stack", CAUSE = "cause", ERRORS = "errors", TO_STRING = "toString",
    VALUE_OF = "valueOf", TO_JSON = "toJSON", NEXT = "next", DONE = "done", VALUE = "value", RETURN = "return",
    THROW = "throw", THEN = "then", GET = "get", SET = "set", HAS = "has", ADD = "add", DELETE = "delete",
    KEYS = "keys", SIZE = "size", ENUMERABLE = "enumerable", CONFIGURABLE = "configurable", WRITABLE = "writable",
    DEFAULT = "default", STAR_DEFAULT = "*default*", ARGUMENTS = "arguments", THIS = "this", NEW_TARGET = "new.target",
    HOME = "%home", ARG_COUNT = "%argc", UNDEFINED = "undefined", NULL = "null", TRUE = "true", FALSE = "false", NAN = "NaN",
    INFINITY = "Infinity", NEG_INFINITY = "-Infinity", ZERO = "0", NUMBER = "number", STRING = "string",
    BOOLEAN = "boolean", OBJECT = "object", FUNCTION = "function", SYMBOL = "symbol", BIGINT = "bigint",
    ANONYMOUS = "anonymous", PROTO = "__proto__", RAW = "raw", INDEX = "index", INPUT = "input", GROUPS = "groups",
    INDICES = "indices", LAST_INDEX = "lastIndex", SOURCE = "source", FLAGS = "flags", COMMA = ",",
    GLOBAL_THIS = "globalThis", ASYNC = "async", AWAIT = "await", OF = "of", LET = "let", STATIC = "static",
    YIELD = "yield", FROM = "from", AS = "as", TARGET = "target", META = "meta", ACCESSOR = "accessor", EVAL = "eval",
    INVALID_DATE = "Invalid Date", OBJECT_OBJECT = "[object Object]", STATUS = "status", REASON = "reason",
    FULFILLED = "fulfilled", REJECTED = "rejected", PROMISE = "promise", RESOLVE = "resolve", REJECT = "reject",
    APPLY = "apply", CONSTRUCT = "construct", DEFINE_PROPERTY = "defineProperty", DELETE_PROPERTY = "deleteProperty",
    GET_OWN_PROPERTY_DESCRIPTOR = "getOwnPropertyDescriptor", GET_PROTOTYPE_OF = "getPrototypeOf",
    IS_EXTENSIBLE = "isExtensible", OWN_KEYS = "ownKeys", PREVENT_EXTENSIONS = "preventExtensions",
    SET_PROTOTYPE_OF = "setPrototypeOf", PROXY = "proxy", REVOKE = "revoke", CALLEE = "callee", URL = "url",
    USE_STRICT = "use strict", BUFFER = "buffer", BYTE_LENGTH = "byteLength", BYTE_OFFSET = "byteOffset",
    IMPLEMENTS = "implements", INTERFACE = "interface", PACKAGE = "package", PRIVATE = "private",
    PROTECTED = "protected", PUBLIC = "public", MAX_BYTE_LENGTH = "maxByteLength", FIELDS = "%fields", LOCALE = "locale", STYLE = "style", JOIN = "join",
}

macro_rules! symbols {
    ($($id:ident = $text:literal),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[repr(u32)]
        enum SymIndex { $($id),* }
        /// Well-known symbols.
        pub mod sym {
            use super::{SymId, SymIndex};
            $(pub const $id: SymId = SymId(SymIndex::$id as u32);)*
        }
        pub(crate) const SYMBOLS: &[&str] = &[$($text),*];
    };
}

symbols! {
    ITERATOR = "Symbol.iterator", ASYNC_ITERATOR = "Symbol.asyncIterator", HAS_INSTANCE = "Symbol.hasInstance",
    TO_PRIMITIVE = "Symbol.toPrimitive", TO_STRING_TAG = "Symbol.toStringTag", SPECIES = "Symbol.species",
    IS_CONCAT_SPREADABLE = "Symbol.isConcatSpreadable", UNSCOPABLES = "Symbol.unscopables", MATCH = "Symbol.match",
    MATCH_ALL = "Symbol.matchAll", REPLACE = "Symbol.replace", SEARCH = "Symbol.search", SPLIT = "Symbol.split",
    DISPOSE = "Symbol.dispose", ASYNC_DISPOSE = "Symbol.asyncDispose",
}
