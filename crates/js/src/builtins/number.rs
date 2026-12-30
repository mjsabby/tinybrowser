//! `Number`, `Boolean` and `BigInt`.

use super::*;
use crate::bigint::BigInt;
use crate::numconv;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.number_proto;
    vm.heap[p].kind = Kind::Primitive(Value::ZERO);
    let c = vm.constructor(
        "Number",
        1,
        |vm, a| {
            let v = if a.is_empty() { Value::ZERO } else { a.get(vm, 0) };
            let v = vm.to_numeric(v)?;
            let v = match v.as_bigint() {
                Some(b) => Value::num(vm.heap[b].to_f64()),
                None => v,
            };
            let p = vm.realm.number_proto;
            wrap(vm, a, v, p)
        },
        p,
    );
    constants(
        vm,
        c,
        &[
            ("EPSILON", f64::EPSILON),
            ("MAX_SAFE_INTEGER", 9007199254740991.0),
            ("MIN_SAFE_INTEGER", -9007199254740991.0),
            ("MAX_VALUE", f64::MAX),
            ("MIN_VALUE", 5e-324),
            ("NaN", f64::NAN),
            ("POSITIVE_INFINITY", f64::INFINITY),
            ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
        ],
    );
    fn test(vm: &Vm, a: Args, f: fn(f64) -> bool) -> JsResult<Value> {
        let v = a.get(vm, 0);
        Ok(Value::bool(v.is_number() && f(v.as_num())))
    }
    vm.methods(
        c,
        &[
            ("isFinite", 1, |vm, a| test(vm, a, f64::is_finite)),
            ("isNaN", 1, |vm, a| test(vm, a, f64::is_nan)),
            ("isInteger", 1, |vm, a| test(vm, a, |d| d.is_finite() && d.fract() == 0.0)),
            ("isSafeInteger", 1, |vm, a| test(vm, a, |d| d.fract() == 0.0 && d.abs() <= 9007199254740991.0)),
        ],
    );
    let g = vm.realm.global;
    vm.methods(
        g,
        &[
            ("parseFloat", 1, |vm, a| {
                let v = a.get(vm, 0);
                if v.is_int() {
                    return Ok(v);
                }
                let s = vm.to_str(v)?;
                Ok(Value::num(numconv::parse_float(vm.heap.view(s))))
            }),
            ("parseInt", 2, |vm, a| {
                let (v, radix) = (a.get(vm, 0), a.get(vm, 1));
                if v.is_int() && radix.is_undefined() {
                    return Ok(v);
                }
                let s = vm.to_str(v)?;
                let radix = vm.to_int32(radix)?;
                Ok(Value::num(numconv::parse_int(vm.heap.view(s), radix)))
            }),
            ("isFinite", 1, |vm, a| {
                let v = a.get(vm, 0);
                Ok(Value::bool(vm.to_num(v)?.is_finite()))
            }),
            ("isNaN", 1, |vm, a| {
                let v = a.get(vm, 0);
                Ok(Value::bool(vm.to_num(v)?.is_nan()))
            }),
        ],
    );
    for name in ["parseFloat", "parseInt"] {
        let key = vm.heap.key(name);
        let f = vm.heap.get_own(g, key).map_or(Value::UNDEFINED, |p| p.value);
        let key = vm.heap.key(name);
        vm.heap.define(c, key, f, attr::HIDDEN);
    }
    vm.methods(
        p,
        &[
            ("toString", 1, |vm, a| {
                let v = this_number(vm, a)?;
                let radix = a.get(vm, 0);
                let radix = if radix.is_undefined() { 10.0 } else { vm.to_integer(radix)? };
                if !(2.0..=36.0).contains(&radix) {
                    return vm.range_error("toString() radix argument must be between 2 and 36");
                }
                if radix == 10.0 {
                    return Ok(Value::string(vm.num_to_str(Value::num(v))));
                }
                Ok(vm.str(&numconv::to_radix(v, radix as u32)))
            }),
            ("toLocaleString", 0, |vm, a| {
                let v = this_number(vm, a)?;
                super::intl::format_number_value(vm, Value::num(v), a.get(vm, 0), a.get(vm, 1))
            }),
            ("toFixed", 1, |vm, a| {
                let v = this_number(vm, a)?;
                let n = digits(vm, a, 0.0, "toFixed() digits")?;
                Ok(vm.str(&numconv::to_fixed(v, n)))
            }),
            ("toPrecision", 1, |vm, a| {
                let v = this_number(vm, a)?;
                if a.get(vm, 0).is_undefined() || !v.is_finite() {
                    return Ok(Value::string(vm.num_to_str(Value::num(v))));
                }
                let n = digits(vm, a, 1.0, "toPrecision() argument")?;
                Ok(vm.str(&numconv::to_precision(v, n)))
            }),
            ("toExponential", 1, |vm, a| {
                let v = this_number(vm, a)?;
                let d = a.get(vm, 0);
                let n = if d.is_undefined() || !v.is_finite() {
                    None
                } else {
                    Some(digits(vm, a, 0.0, "toExponential() argument")?)
                };
                Ok(vm.str(&numconv::to_exponential(v, n)))
            }),
            ("valueOf", 0, |vm, a| Ok(Value::num(this_number(vm, a)?))),
        ],
    );

    let p = vm.realm.boolean_proto;
    vm.heap[p].kind = Kind::Primitive(Value::FALSE);
    vm.constructor(
        "Boolean",
        1,
        |vm, a| {
            let v = Value::bool(vm.truthy(a.get(vm, 0)));
            let p = vm.realm.boolean_proto;
            wrap(vm, a, v, p)
        },
        p,
    );
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| {
                let b = this_bool(vm, a)?;
                Ok(Value::string(if b { names::TRUE } else { names::FALSE }))
            }),
            ("valueOf", 0, |vm, a| Ok(Value::bool(this_bool(vm, a)?))),
        ],
    );

    let p = vm.realm.bigint_proto;
    let c = vm.constructor(
        "BigInt",
        1,
        |vm, a| {
            if a.is_construct() {
                return vm.type_error("BigInt is not a constructor");
            }
            let v = a.get(vm, 0);
            let v = vm.to_primitive(v, crate::vm::Hint::Number)?;
            if v.is_number() {
                return match BigInt::from_f64(v.as_num()) {
                    Some(b) => Ok(vm.heap.new_bigint(b)),
                    None => {
                        let t = vm.brief(v);
                        vm.range_error(format!(
                            "The number {t} cannot be converted to a BigInt because it is not an integer"
                        ))
                    }
                };
            }
            Ok(Value::bigint(vm.to_bigint(v)?))
        },
        p,
    );
    vm.methods(c, &[("asIntN", 2, |vm, a| wrap_bits(vm, a, true)), ("asUintN", 2, |vm, a| wrap_bits(vm, a, false))]);
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| {
                let b = this_bigint(vm, a)?;
                let radix = a.get(vm, 0);
                let radix = if radix.is_undefined() { 10.0 } else { vm.to_integer(radix)? };
                if !(2.0..=36.0).contains(&radix) {
                    return vm.range_error("toString() radix argument must be between 2 and 36");
                }
                let s = vm.heap[b].to_string_radix(radix as u32);
                Ok(vm.str(&s))
            }),
            ("toLocaleString", 0, |vm, a| {
                let b = this_bigint(vm, a)?;
                super::intl::format_number_value(vm, Value::bigint(b), a.get(vm, 0), a.get(vm, 1))
            }),
            ("valueOf", 0, |vm, a| Ok(Value::bigint(this_bigint(vm, a)?))),
        ],
    );
    vm.tag(p, "BigInt");
}

/// Result of calling a primitive's constructor: the value, or an object for `new`.
fn wrap(vm: &mut Vm, a: Args, v: Value, proto: ObjId) -> JsResult<Value> {
    if !a.is_construct() {
        return Ok(v);
    }
    let p = vm.proto_from(a.new_target(), proto)?;
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Primitive(v))))
}

fn unwrap(vm: &Vm, v: Value) -> Value {
    match v.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Primitive(p)) => *p,
        _ => v,
    }
}

fn this_number(vm: &mut Vm, a: Args) -> JsResult<f64> {
    let v = unwrap(vm, a.this(vm));
    if v.is_number() {
        Ok(v.as_num())
    } else {
        vm.type_error("Number.prototype method requires that 'this' be a Number")
    }
}
fn this_bool(vm: &mut Vm, a: Args) -> JsResult<bool> {
    let v = unwrap(vm, a.this(vm));
    if v.is_bool() {
        Ok(v.is_true())
    } else {
        vm.type_error("Boolean.prototype method requires that 'this' be a Boolean")
    }
}
fn this_bigint(vm: &mut Vm, a: Args) -> JsResult<BigId> {
    match unwrap(vm, a.this(vm)).as_bigint() {
        Some(b) => Ok(b),
        None => vm.type_error("BigInt.prototype method requires that 'this' be a BigInt"),
    }
}

fn digits(vm: &mut Vm, a: Args, min: f64, what: &str) -> JsResult<usize> {
    let n = a.get(vm, 0);
    let n = vm.to_integer(n)?;
    if !(min..=100.0).contains(&n) {
        return vm.range_error(format!("{what} argument must be between {min} and 100"));
    }
    Ok(n as usize)
}

fn wrap_bits(vm: &mut Vm, a: Args, signed: bool) -> JsResult<Value> {
    let (bits, v) = (a.get(vm, 0), a.get(vm, 1));
    let bits = vm.to_integer(bits)?;
    if !(0.0..=9007199254740991.0).contains(&bits) {
        return vm.range_error("Invalid value: not (convertible to) a safe integer");
    }
    let b = vm.to_bigint(v)?;
    let limit = vm.heap[b].byte_size() * 8 + 64;
    if bits as usize > limit && (signed || !vm.heap[b].is_negative()) {
        return Ok(Value::bigint(b));
    }
    if bits > 1e6 {
        return vm.range_error("Maximum BigInt size exceeded");
    }
    let r = vm.heap[b].wrap(bits as usize, signed);
    Ok(vm.heap.new_bigint(r))
}
