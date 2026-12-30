//! `String`.

use super::*;
use crate::names::sym;
use crate::string::MAX_LEN;
use tb_unicode::NormalizationForm;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.string_proto;
    // `String.prototype` is itself a string object.
    vm.heap[p].kind = Kind::Primitive(Value::string(names::EMPTY));
    let c = vm.constructor(
        "String",
        1,
        |vm, a| {
            let v = a.get(vm, 0);
            let s = if a.is_empty() {
                names::EMPTY
            } else if let (Some(s), false) = (v.as_symbol(), a.is_construct()) {
                let t = vm.heap.key_to_string(s.into());
                return Ok(vm.str(&t));
            } else {
                vm.to_str(v)?
            };
            if !a.is_construct() {
                return Ok(Value::string(s));
            }
            let p = vm.realm.string_proto;
            let p = vm.proto_from(a.new_target(), p)?;
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::Primitive(Value::string(s)))))
        },
        p,
    );
    vm.methods(
        c,
        &[
            ("fromCharCode", 1, |vm, a| {
                if a.len() == 1 {
                    let u = a.get(vm, 0);
                    let u = vm.to_int32(u)? as u16;
                    return Ok(Value::string(vm.heap.str_from_unit(u)));
                }
                let mut buf = StrBuf::with_capacity(a.len());
                for i in 0..a.len() {
                    let u = a.get(vm, i);
                    buf.push_unit(vm.to_int32(u)? as u16);
                }
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
            ("fromCodePoint", 1, |vm, a| {
                let mut buf = StrBuf::with_capacity(a.len());
                for i in 0..a.len() {
                    let v = a.get(vm, i);
                    let n = vm.to_num(v)?;
                    if n.fract() != 0.0 || !(0.0..=1114111.0).contains(&n) {
                        let t = vm.brief(v);
                        return vm.range_error(format!("Invalid code point {t}"));
                    }
                    buf.push_code_point(n as u32);
                }
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
            ("raw", 1, |vm, a| {
                let t = a.get(vm, 0);
                let raw = vm.get(t, names::RAW.into())?;
                let n = vm.length_of(raw)? as usize;
                let mut buf = StrBuf::new();
                for i in 0..n {
                    let s = vm.get(raw, PropKey::Index(i as u32))?;
                    let s = vm.to_str(s)?;
                    buf.push_view(vm.heap.view(s));
                    if i + 1 < n && i + 1 < a.len() {
                        let v = a.get(vm, i + 1);
                        let s = vm.to_str(v)?;
                        buf.push_view(vm.heap.view(s));
                    }
                }
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("at", 1, |vm, a| {
                let s = this_str(vm, a)?;
                let i = a.get(vm, 0);
                let i = vm.to_integer(i)?;
                let n = vm.heap[s].len() as f64;
                let i = if i < 0.0 { i + n } else { i };
                if i < 0.0 || i >= n {
                    return Ok(Value::UNDEFINED);
                }
                let u = vm.heap.view(s).at(i as usize);
                Ok(Value::string(vm.heap.str_from_unit(u)))
            }),
            ("charAt", 1, |vm, a| {
                let (s, i) = (this_str(vm, a)?, a.get(vm, 0));
                let i = vm.to_integer(i)?;
                let u = if i < 0.0 { None } else { vm.heap.view(s).get(i as usize) };
                Ok(Value::string(u.map_or(names::EMPTY, |u| vm.heap.str_from_unit(u))))
            }),
            ("charCodeAt", 1, |vm, a| {
                let (s, i) = (this_str(vm, a)?, a.get(vm, 0));
                let i = vm.to_integer(i)?;
                let u = if i < 0.0 { None } else { vm.heap.view(s).get(i as usize) };
                Ok(u.map_or(Value::NAN, |u| Value::int(u as i32)))
            }),
            ("codePointAt", 1, |vm, a| {
                let (s, i) = (this_str(vm, a)?, a.get(vm, 0));
                let i = vm.to_integer(i)?;
                let v = vm.heap.view(s);
                if i < 0.0 || i >= v.len() as f64 {
                    return Ok(Value::UNDEFINED);
                }
                Ok(Value::int(v.code_point_at(i as usize).0 as i32))
            }),
            ("concat", 1, |vm, a| {
                let mut s = this_str(vm, a)?;
                for i in 0..a.len() {
                    let v = a.get(vm, i);
                    let t = vm.to_str(v)?;
                    s = vm.concat(s, t)?.as_string().unwrap_or(s);
                }
                Ok(Value::string(s))
            }),
            ("includes", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, plain_arg(vm, a, "includes")?);
                let from = start_arg(vm, a, s)?;
                Ok(Value::bool(find(vm, s, t, from).is_some()))
            }),
            ("startsWith", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, plain_arg(vm, a, "startsWith")?);
                let from = start_arg(vm, a, s)?;
                vm.heap.flatten(s);
                vm.heap.flatten(t);
                Ok(Value::bool(vm.heap[s].view().starts_with_at(vm.heap[t].view(), from)))
            }),
            ("endsWith", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, plain_arg(vm, a, "endsWith")?);
                let n = vm.heap[s].len() as f64;
                let end = a.get(vm, 1);
                let end = if end.is_undefined() { n } else { vm.to_integer(end)?.clamp(0.0, n) } as usize;
                vm.heap.flatten(s);
                vm.heap.flatten(t);
                let (s, t) = (vm.heap[s].view(), vm.heap[t].view());
                Ok(Value::bool(t.len() <= end && s.starts_with_at(t, end - t.len())))
            }),
            ("indexOf", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, a.get(vm, 0));
                let t = vm.to_str(t)?;
                let from = start_arg(vm, a, s)?;
                Ok(find(vm, s, t, from).map_or(Value::int(-1), Value::index))
            }),
            ("lastIndexOf", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, a.get(vm, 0));
                let t = vm.to_str(t)?;
                let from = a.get(vm, 1);
                let from = vm.to_num(from)?;
                let from = if from.is_nan() { usize::MAX } else { from.max(0.0) as usize };
                vm.heap.flatten(s);
                vm.heap.flatten(t);
                let r = vm.heap[s].view().rfind(vm.heap[t].view(), from);
                Ok(r.map_or(Value::int(-1), Value::index))
            }),
            ("isWellFormed", 0, |vm, a| {
                let s = this_str(vm, a)?;
                Ok(Value::bool(!vm.heap.view(s).code_points().any(|c| (0xd800..0xe000).contains(&c))))
            }),
            ("toWellFormed", 0, |vm, a| {
                let s = this_str(vm, a)?;
                let mut buf = StrBuf::with_capacity(vm.heap[s].len());
                for c in vm.heap.view(s).code_points() {
                    buf.push_code_point(if (0xd800..0xe000).contains(&c) { 0xfffd } else { c });
                }
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
            ("localeCompare", 1, |vm, a| {
                let (s, t) = (this_str(vm, a)?, a.get(vm, 0));
                let t = vm.to_str(t)?;
                let c = super::intl::CollatorOptions::from_args(vm, a.get(vm, 2))?;
                Ok(Value::int(super::intl::collate(vm, s, t, &c) as i32))
            }),
            ("match", 1, |vm, a| delegate(vm, a, sym::MATCH, "")),
            ("matchAll", 1, |vm, a| {
                let r = a.get(vm, 0);
                if is_regexp(vm, r)? {
                    let f = vm.get(r, names::FLAGS.into())?;
                    if !vm.to_text(f)?.contains('g') {
                        return vm.type_error("String.prototype.matchAll called with a non-global RegExp argument");
                    }
                }
                delegate(vm, a, sym::MATCH_ALL, "g")
            }),
            ("search", 1, |vm, a| delegate(vm, a, sym::SEARCH, "")),
            ("replace", 2, |vm, a| replace(vm, a, false)),
            ("replaceAll", 2, |vm, a| replace(vm, a, true)),
            ("split", 2, split),
            ("normalize", 0, |vm, a| {
                let (s, f) = (this_str(vm, a)?, a.get(vm, 0));
                let form = if f.is_undefined() { "NFC".to_owned() } else { vm.to_text(f)? };
                let form = match form.as_str() {
                    "NFC" => NormalizationForm::Nfc,
                    "NFD" => NormalizationForm::Nfd,
                    "NFKC" => NormalizationForm::Nfkc,
                    "NFKD" => NormalizationForm::Nfkd,
                    _ => {
                        return vm.range_error(
                            "The normalization form should be one of NFC, NFD, NFKC, NFKD.",
                        );
                    }
                };
                if vm.heap.view(s).is_ascii() {
                    return Ok(Value::string(s));
                }
                let out = tb_unicode::normalize(vm.heap.view(s).code_points(), form);
                let mut buf = StrBuf::with_capacity(out.len());
                out.into_iter().for_each(|c| buf.push_code_point(c));
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
            ("padEnd", 1, |vm, a| pad(vm, a, false)),
            ("padStart", 1, |vm, a| pad(vm, a, true)),
            ("repeat", 1, |vm, a| {
                let (s, n) = (this_str(vm, a)?, a.get(vm, 0));
                let count = vm.to_integer(n)?;
                if count < 0.0 || count.is_infinite() {
                    let t = vm.brief(n);
                    return vm.range_error(format!("Invalid count value: {t}"));
                }
                let len = vm.heap[s].len();
                if len == 0 || count == 0.0 {
                    return Ok(Value::string(names::EMPTY));
                }
                if len as f64 * count > MAX_LEN as f64 {
                    return vm.range_error("Invalid string length");
                }
                let mut buf = StrBuf::with_capacity(len * count as usize);
                let v = vm.heap.view(s);
                for _ in 0..count as usize {
                    buf.push_view(v);
                }
                Ok(Value::string(vm.heap.str_from_buf(buf)))
            }),
            ("slice", 2, |vm, a| {
                let s = this_str(vm, a)?;
                let n = vm.heap[s].len() as f64;
                let (from, to) = (a.get(vm, 0), a.get(vm, 1));
                let from = vm.relative_index(from, n, 0.0)?;
                let to = vm.relative_index(to, n, n)?.max(from);
                Ok(Value::string(vm.heap.substr(s, from as usize, to as usize)))
            }),
            ("substring", 2, |vm, a| {
                let s = this_str(vm, a)?;
                let n = vm.heap[s].len() as f64;
                let (from, to) = (a.get(vm, 0), a.get(vm, 1));
                let from = vm.to_integer(from)?.clamp(0.0, n);
                let to = if to.is_undefined() { n } else { vm.to_integer(to)?.clamp(0.0, n) };
                Ok(Value::string(vm.heap.substr(s, from.min(to) as usize, from.max(to) as usize)))
            }),
            // Old, but too common to leave out.
            ("substr", 2, |vm, a| {
                let s = this_str(vm, a)?;
                let n = vm.heap[s].len() as f64;
                let (from, count) = (a.get(vm, 0), a.get(vm, 1));
                let from = vm.relative_index(from, n, 0.0)?;
                let count = if count.is_undefined() { n } else { vm.to_integer(count)? };
                let to = (from + count.max(0.0)).min(n);
                Ok(Value::string(vm.heap.substr(s, from as usize, to as usize)))
            }),
            ("toLowerCase", 0, |vm, a| change_case(vm, a, false)),
            ("toLocaleLowerCase", 0, |vm, a| change_case(vm, a, false)),
            ("toUpperCase", 0, |vm, a| change_case(vm, a, true)),
            ("toLocaleUpperCase", 0, |vm, a| change_case(vm, a, true)),
            ("trim", 0, |vm, a| trim(vm, a, true, true)),
            ("trimStart", 0, |vm, a| trim(vm, a, true, false)),
            ("trimEnd", 0, |vm, a| trim(vm, a, false, true)),
            ("toString", 0, this_value),
            ("valueOf", 0, this_value),
        ],
    );
    vm.realm.string_iterator = symbol_method(vm, p, sym::ITERATOR, "[Symbol.iterator]", 0, |vm, a| {
        let string = this_str(vm, a)?;
        let p = vm.realm.string_iterator_proto;
        let state = IterState::String { string, pos: 0 };
        Ok(Value::object(vm.heap.new_object(Some(p), Kind::Iter(Box::new(state)))))
    });
}

fn this_value(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let v = a.this(vm);
    if v.is_string() {
        return Ok(v);
    }
    match v.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Primitive(p)) if p.is_string() => Ok(*p),
        _ => vm.type_error("String.prototype.valueOf requires that 'this' be a String"),
    }
}

#[inline]
fn this_str(vm: &mut Vm, a: Args) -> JsResult<StrId> {
    let v = a.this(vm);
    if let Some(s) = v.as_string() {
        return Ok(s);
    }
    if v.is_nullish() {
        return vm.type_error("String.prototype method called on null or undefined");
    }
    vm.to_str(v)
}

pub(super) fn is_regexp(vm: &mut Vm, v: Value) -> JsResult<bool> {
    let Some(o) = v.as_object() else { return Ok(false) };
    let m = vm.get(v, sym::MATCH.into())?;
    if !m.is_undefined() {
        return Ok(vm.truthy(m));
    }
    Ok(matches!(vm.heap[o].kind, Kind::RegExp(_)))
}

/// First argument as a string; regular expressions are rejected.
fn plain_arg(vm: &mut Vm, a: Args, method: &str) -> JsResult<StrId> {
    let v = a.get(vm, 0);
    if is_regexp(vm, v)? {
        return vm
            .type_error(format!("First argument to String.prototype.{method} must not be a regular expression"));
    }
    vm.to_str(v)
}

fn start_arg(vm: &mut Vm, a: Args, s: StrId) -> JsResult<usize> {
    let from = a.get(vm, 1);
    let from = vm.to_integer(from)?;
    Ok(from.clamp(0.0, vm.heap[s].len() as f64) as usize)
}

fn find(vm: &mut Vm, s: StrId, t: StrId, from: usize) -> Option<usize> {
    vm.heap.flatten(s);
    vm.heap.flatten(t);
    vm.heap[s].view().find(vm.heap[t].view(), from)
}

/// Hands the work to the argument's symbol-keyed method, converting it to a
/// regular expression if it has none.
fn delegate(vm: &mut Vm, a: Args, sym: SymId, flags: &str) -> JsResult<Value> {
    let (this, r) = (a.this(vm), a.get(vm, 0));
    if this.is_nullish() {
        return vm.type_error("String.prototype method called on null or undefined");
    }
    if r.is_object() {
        let f = vm.get(r, sym.into())?;
        if !f.is_nullish() {
            return vm.call_open(f, r, &[this]);
        }
    }
    let s = this_str(vm, a)?;
    vm.protect(Value::string(s));
    let source = if r.is_undefined() { names::EMPTY } else { vm.to_str(r)? };
    let flags = vm.heap.new_str(flags);
    let (f, program) = vm.compile_regexp(source, flags)?;
    let p = vm.realm.regexp_proto;
    let r = vm.new_regexp(p, source, f, program);
    vm.protect(r);
    let f = vm.get(r, sym.into())?;
    vm.call_open(f, r, &[Value::string(s)])
}

fn replace(vm: &mut Vm, a: Args, all: bool) -> JsResult<Value> {
    let (this, pat, with) = (a.this(vm), a.get(vm, 0), a.get(vm, 1));
    if this.is_nullish() {
        return vm.type_error("String.prototype.replace called on null or undefined");
    }
    if pat.is_object() {
        if all && is_regexp(vm, pat)? {
            let f = vm.get(pat, names::FLAGS.into())?;
            if !vm.to_text(f)?.contains('g') {
                return vm.type_error("replaceAll must be called with a global RegExp");
            }
        }
        let f = vm.get(pat, sym::REPLACE.into())?;
        if !f.is_nullish() {
            return vm.call_open(f, pat, &[this, with]);
        }
    }
    let s = this_str(vm, a)?;
    vm.protect(Value::string(s));
    let pat = vm.to_str(pat)?;
    vm.protect(Value::string(pat));
    let func = vm.is_callable(with);
    let template = if func { names::EMPTY } else { vm.to_str(with)? };
    vm.protect(Value::string(template));
    let plen = vm.heap[pat].len();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(i) = find(vm, s, pat, from) {
        found.push(i);
        from = i + plen.max(1);
        if !all || from > vm.heap[s].len() {
            break;
        }
    }
    if found.is_empty() {
        return Ok(Value::string(s));
    }
    let mut buf = StrBuf::with_capacity(vm.heap[s].len());
    let mut last = 0;
    for i in found {
        buf.push_view(vm.heap.view(s).slice(last, i));
        if func {
            let r = vm.call_open(with, Value::UNDEFINED, &[Value::string(pat), Value::index(i), Value::string(s)])?;
            let r = vm.to_str(r)?;
            buf.push_view(vm.heap.view(r));
        } else {
            vm.heap.flatten(template);
            vm.heap.flatten(s);
            let t = vm.heap[template].view();
            super::regexp::expand(&mut buf, t, vm.heap[s].view(), &[i as u32, (i + plen) as u32], &[]);
        }
        last = i + plen;
        if buf.len() > MAX_LEN {
            return vm.range_error("Invalid string length");
        }
    }
    let v = vm.heap.view(s);
    buf.push_view(v.slice(last, v.len()));
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}

fn split(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (this, sep, limit) = (a.this(vm), a.get(vm, 0), a.get(vm, 1));
    if this.is_nullish() {
        return vm.type_error("String.prototype.split called on null or undefined");
    }
    if sep.is_object() {
        let f = vm.get(sep, sym::SPLIT.into())?;
        if !f.is_nullish() {
            return vm.call_open(f, sep, &[this, limit]);
        }
    }
    let s = this_str(vm, a)?;
    let limit = if limit.is_undefined() { u32::MAX } else { vm.to_uint32(limit)? } as usize;
    let sep_str = vm.to_str(sep)?;
    if limit == 0 {
        return Ok(vm.new_array(Vec::new()));
    }
    if sep.is_undefined() {
        return Ok(vm.new_array(vec![Value::string(s)]));
    }
    let n = vm.heap[s].len();
    let m = vm.heap[sep_str].len();
    let mut out = Vec::new();
    if m == 0 {
        for i in 0..n.min(limit) {
            let u = vm.heap.view(s).at(i);
            out.push(Value::string(vm.heap.str_from_unit(u)));
        }
        return Ok(vm.new_array(out));
    }
    let mut last = 0;
    while let Some(i) = find(vm, s, sep_str, last) {
        out.push(Value::string(vm.heap.substr(s, last, i)));
        if out.len() >= limit {
            return Ok(vm.new_array(out));
        }
        last = i + m;
    }
    out.push(Value::string(vm.heap.substr(s, last, n)));
    Ok(vm.new_array(out))
}

fn pad(vm: &mut Vm, a: Args, start: bool) -> JsResult<Value> {
    let (s, target, fill) = (this_str(vm, a)?, a.get(vm, 0), a.get(vm, 1));
    let target = vm.to_length(target)?;
    let fill = if fill.is_undefined() { vm.heap.str_from_unit(b' ' as u16) } else { vm.to_str(fill)? };
    let (n, m) = (vm.heap[s].len(), vm.heap[fill].len());
    if target <= n as f64 || m == 0 {
        return Ok(Value::string(s));
    }
    if target > MAX_LEN as f64 {
        return vm.range_error("Invalid string length");
    }
    vm.heap.flatten(s);
    vm.heap.flatten(fill);
    let (sv, fv) = (vm.heap[s].view(), vm.heap[fill].view());
    let mut buf = StrBuf::with_capacity(target as usize);
    if !start {
        buf.push_view(sv);
    }
    let mut left = target as usize - n;
    while left > 0 {
        let k = left.min(m);
        buf.push_view(fv.slice(0, k));
        left -= k;
    }
    if start {
        buf.push_view(sv);
    }
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}

fn trim(vm: &mut Vm, a: Args, start: bool, end: bool) -> JsResult<Value> {
    let s = this_str(vm, a)?;
    let (from, to) = vm.heap.view(s).trim_range(start, end);
    Ok(Value::string(vm.heap.substr(s, from, to)))
}

fn change_case(vm: &mut Vm, a: Args, upper: bool) -> JsResult<Value> {
    let s = this_str(vm, a)?;
    let v = vm.heap.view(s);
    if let StrView::Latin1(b) = v {
        let changes = |c: &u8| if upper { c.is_ascii_lowercase() } else { c.is_ascii_uppercase() };
        if b.is_ascii() {
            if !b.iter().any(changes) {
                return Ok(Value::string(s));
            }
            let out = if upper { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() };
            return Ok(Value::string(vm.heap.str_from_view_owned(StrView::Latin1(&out))));
        }
    }
    // Lone surrogates pass through unchanged, so runs between them are converted.
    let mut buf = StrBuf::with_capacity(v.len());
    let mut run = String::new();
    let flush = |run: &mut String, buf: &mut StrBuf| {
        buf.push_str(&if upper { run.to_uppercase() } else { run.to_lowercase() });
        run.clear();
    };
    for cp in v.code_points() {
        match char::from_u32(cp) {
            Some(c) => run.push(c),
            None => {
                flush(&mut run, &mut buf);
                buf.push_unit(cp as u16);
            }
        }
    }
    flush(&mut run, &mut buf);
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}
