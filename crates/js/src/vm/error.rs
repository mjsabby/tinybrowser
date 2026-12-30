//! Creating errors and capturing stack traces.

use super::*;
use crate::names;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorType {
    Error,
    Type,
    Range,
    Reference,
    Syntax,
    Uri,
    Eval,
    Aggregate,
}

impl ErrorType {
    pub const COUNT: usize = 8;
    pub const ALL: [ErrorType; 8] = [
        ErrorType::Error,
        ErrorType::Type,
        ErrorType::Range,
        ErrorType::Reference,
        ErrorType::Syntax,
        ErrorType::Uri,
        ErrorType::Eval,
        ErrorType::Aggregate,
    ];
    pub fn name(self) -> &'static str {
        match self {
            ErrorType::Error => "Error",
            ErrorType::Type => "TypeError",
            ErrorType::Range => "RangeError",
            ErrorType::Reference => "ReferenceError",
            ErrorType::Syntax => "SyntaxError",
            ErrorType::Uri => "URIError",
            ErrorType::Eval => "EvalError",
            ErrorType::Aggregate => "AggregateError",
        }
    }
}

const TRACE_LIMIT: usize = 12;

impl Vm {
    /// Creates an exception of a built-in type.
    #[cold]
    pub fn throw(&mut self, ty: ErrorType, message: &str) -> Throw {
        let proto = self.realm.error_protos[ty as usize];
        let e = self.heap.new_object(Some(proto), Kind::Error);
        let m = self.str(message);
        self.capture_stack(e, ty.name(), message);
        self.heap.define(e, names::MESSAGE.into(), m, attr::HIDDEN);
        Throw(Value::object(e))
    }
    #[cold]
    pub fn type_error<T>(&mut self, message: impl AsRef<str>) -> JsResult<T> {
        Err(self.throw(ErrorType::Type, message.as_ref()))
    }
    #[cold]
    pub fn range_error<T>(&mut self, message: impl AsRef<str>) -> JsResult<T> {
        Err(self.throw(ErrorType::Range, message.as_ref()))
    }
    #[cold]
    pub fn reference_error<T>(&mut self, message: impl AsRef<str>) -> JsResult<T> {
        Err(self.throw(ErrorType::Reference, message.as_ref()))
    }

    /// Records the call stack in the `stack` property.
    pub(crate) fn capture_stack(&mut self, e: ObjId, name: &str, message: &str) {
        let mut out = String::from(name);
        if !message.is_empty() {
            let _ = write!(out, ": {message}");
        }
        out.push_str(&self.stack_trace(0));
        let s = self.str(&out);
        self.heap.define(e, names::STACK.into(), s, attr::HIDDEN);
    }

    pub(crate) fn stack_trace(&mut self, skip: usize) -> String {
        let mut out = String::new();
        for i in (0..self.frames.len()).rev().skip(skip).take(TRACE_LIMIT) {
            let f = &self.frames[i];
            let func = f.closure.func.clone();
            let pos = func.source_pos((f.pc as usize).saturating_sub(1));
            let (line, col) = func.source.line_col(pos);
            let name = self.heap.str_to_rust(func.name);
            let place = format!("{}:{line}:{col}", func.source.name);
            let _ = if name.is_empty() {
                write!(out, "\n    at {place}")
            } else {
                let is_async = if func.is_async { "async " } else { "" };
                write!(out, "\n    at {is_async}{name} ({place})")
            };
        }
        out
    }

    /// Source location of the innermost script frame.
    pub fn current_location(&self) -> Option<(String, u32, u32)> {
        let f = self.frames.last()?;
        let func = &f.closure.func;
        let (line, col) = func.source.line_col(func.source_pos((f.pc as usize).saturating_sub(1)));
        Some((func.source.name.clone(), line, col))
    }

    /// The text an uncaught exception is reported with.
    pub fn describe_error(&mut self, v: Value) -> String {
        if v.is_uninit() {
            return "Script execution was interrupted".into();
        }
        if let Some(o) = v.as_object() {
            if let Some(p) = self.heap.get_own(o, names::STACK.into()) {
                if let Some(s) = p.value.as_string() {
                    let mut out = self.heap.str_to_rust(s);
                    let mut cause = self.heap.get_own(o, names::CAUSE.into()).map(|p| p.value);
                    let mut depth = 0;
                    while let Some(c) = cause.filter(|_| depth < 4) {
                        let text = crate::builtins::inspect::inspect(self, c);
                        let _ = write!(out, "\n  [cause]: {}", text.replace('\n', "\n  "));
                        cause = None;
                        depth += 1;
                    }
                    return out;
                }
            }
        }
        crate::builtins::inspect::inspect(self, v)
    }

    /// How a value is called in error messages: source text if it is short.
    #[cold]
    pub(crate) fn operand_name(&mut self, v: Value) -> String {
        let text = self.frames.last().and_then(|f| {
            let pc = (f.pc as usize).checked_sub(1)?;
            f.closure.func.operand_text(pc).map(|s| s.to_owned())
        });
        match text {
            Some(t) if t.len() <= 60 && !t.contains('\n') => t,
            Some(t) => {
                // Method chains: the last link is what matters.
                let tail = t.rsplit(['.', '\n']).next().unwrap_or("").trim().to_owned();
                if tail.is_empty() || tail.len() > 60 || t.ends_with([')', '}']) {
                    "(intermediate value)".to_owned()
                } else {
                    format!("(intermediate value).{tail}")
                }
            }
            None => self.brief(v),
        }
    }

    /// Short rendering of a value for messages.
    pub(crate) fn brief(&mut self, v: Value) -> String {
        if let Some(s) = v.as_string() {
            let mut s = self.heap.str_to_rust(s);
            if s.chars().count() > 40 {
                s = s.chars().take(40).collect::<String>() + "…";
            }
            return format!("\"{s}\"");
        }
        if let Some(o) = v.as_object() {
            return if self.heap[o].is_callable() { "function".into() } else { "#<Object>".into() };
        }
        if v.is_symbol() {
            return "Symbol()".into();
        }
        match self.to_str(v) {
            Ok(s) => self.heap.str_to_rust(s),
            Err(_) => String::new(),
        }
    }

    #[cold]
    pub(crate) fn not_callable<T>(&mut self, v: Value) -> JsResult<T> {
        let name = self.operand_name(v);
        self.type_error(format!("{name} is not a function"))
    }
}
