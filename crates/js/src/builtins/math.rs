//! `Math`.

use super::*;
use crate::vm::js_pow;

fn unary(vm: &mut Vm, a: Args, f: fn(f64) -> f64) -> JsResult<Value> {
    let v = a.get(vm, 0);
    Ok(Value::num(f(vm.to_num(v)?)))
}

pub(super) fn init(vm: &mut Vm) {
    let m = vm.new_object();
    vm.tag(m, "Math");
    vm.set_global("Math", Value::object(m));
    use std::f64::consts::*;
    constants(
        vm,
        m,
        &[
            ("E", E),
            ("LN10", LN_10),
            ("LN2", LN_2),
            ("LOG10E", LOG10_E),
            ("LOG2E", LOG2_E),
            ("PI", PI),
            ("SQRT1_2", FRAC_1_SQRT_2),
            ("SQRT2", SQRT_2),
        ],
    );
    vm.methods(
        m,
        &[
            ("abs", 1, |vm, a| {
                let v = a.get(vm, 0);
                if v.is_int() && v.as_int() != i32::MIN {
                    return Ok(Value::int(v.as_int().abs()));
                }
                Ok(Value::num(vm.to_num(v)?.abs()))
            }),
            ("acos", 1, |vm, a| unary(vm, a, f64::acos)),
            ("acosh", 1, |vm, a| unary(vm, a, f64::acosh)),
            ("asin", 1, |vm, a| unary(vm, a, f64::asin)),
            ("asinh", 1, |vm, a| unary(vm, a, |x| if x == 0.0 { x } else { x.asinh() })),
            ("atan", 1, |vm, a| unary(vm, a, f64::atan)),
            ("atanh", 1, |vm, a| unary(vm, a, |x| if x == 0.0 { x } else { x.atanh() })),
            ("cbrt", 1, |vm, a| unary(vm, a, f64::cbrt)),
            ("ceil", 1, |vm, a| {
                let v = a.get(vm, 0);
                if v.is_int() { Ok(v) } else { unary(vm, a, f64::ceil) }
            }),
            ("clz32", 1, |vm, a| {
                let v = a.get(vm, 0);
                Ok(Value::int(vm.to_uint32(v)?.leading_zeros() as i32))
            }),
            ("cos", 1, |vm, a| unary(vm, a, f64::cos)),
            ("cosh", 1, |vm, a| unary(vm, a, f64::cosh)),
            ("exp", 1, |vm, a| unary(vm, a, f64::exp)),
            ("expm1", 1, |vm, a| unary(vm, a, f64::exp_m1)),
            ("floor", 1, |vm, a| {
                let v = a.get(vm, 0);
                if v.is_int() { Ok(v) } else { unary(vm, a, f64::floor) }
            }),
            ("fround", 1, |vm, a| unary(vm, a, |x| x as f32 as f64)),
            ("f16round", 1, |vm, a| unary(vm, a, |x| crate::numconv::f16_to_f64(crate::numconv::f64_to_f16(x)))),
            ("log", 1, |vm, a| unary(vm, a, f64::ln)),
            ("log10", 1, |vm, a| unary(vm, a, f64::log10)),
            ("log1p", 1, |vm, a| unary(vm, a, f64::ln_1p)),
            ("log2", 1, |vm, a| unary(vm, a, f64::log2)),
            ("round", 1, |vm, a| {
                let v = a.get(vm, 0);
                if v.is_int() {
                    return Ok(v);
                }
                // Halves round towards positive infinity.
                unary(vm, a, |x| if x.fract() == 0.0 || !x.is_finite() { x } else { round_half_up(x) })
            }),
            ("sign", 1, |vm, a| unary(vm, a, |x| if x == 0.0 || x.is_nan() { x } else { x.signum() })),
            ("sin", 1, |vm, a| unary(vm, a, f64::sin)),
            ("sinh", 1, |vm, a| unary(vm, a, f64::sinh)),
            ("sqrt", 1, |vm, a| unary(vm, a, f64::sqrt)),
            ("tan", 1, |vm, a| unary(vm, a, f64::tan)),
            ("tanh", 1, |vm, a| unary(vm, a, f64::tanh)),
            ("trunc", 1, |vm, a| unary(vm, a, f64::trunc)),
            ("atan2", 2, |vm, a| {
                let (y, x) = (a.get(vm, 0), a.get(vm, 1));
                let y = vm.to_num(y)?;
                Ok(Value::num(y.atan2(vm.to_num(x)?)))
            }),
            ("pow", 2, |vm, a| {
                let (x, y) = (a.get(vm, 0), a.get(vm, 1));
                let x = vm.to_num(x)?;
                Ok(Value::num(js_pow(x, vm.to_num(y)?)))
            }),
            ("imul", 2, |vm, a| {
                let (x, y) = (a.get(vm, 0), a.get(vm, 1));
                let x = vm.to_int32(x)?;
                Ok(Value::int(x.wrapping_mul(vm.to_int32(y)?)))
            }),
            ("hypot", 2, |vm, a| {
                let mut list = Vec::with_capacity(a.len());
                for i in 0..a.len() {
                    let v = a.get(vm, i);
                    list.push(vm.to_num(v)?);
                }
                if list.iter().any(|x| x.is_infinite()) {
                    return Ok(Value::double(f64::INFINITY));
                }
                if let [x, y] = list[..] {
                    return Ok(Value::num(x.hypot(y)));
                }
                let max = list.iter().fold(0.0f64, |m, x| if x.is_nan() { *x } else { m.max(x.abs()) });
                if max == 0.0 || list.iter().any(|x| x.is_nan()) {
                    return Ok(Value::num(if list.iter().any(|x| x.is_nan()) { f64::NAN } else { 0.0 }));
                }
                Ok(Value::num(max * exact_sum(list.iter().map(|x| (x / max) * (x / max))).sqrt()))
            }),
            ("max", 2, |vm, a| {
                extreme(vm, a, f64::NEG_INFINITY, |x, m| x > m || (x == 0.0 && m == 0.0 && m.is_sign_negative()))
            }),
            ("min", 2, |vm, a| {
                extreme(vm, a, f64::INFINITY, |x, m| x < m || (x == 0.0 && m == 0.0 && x.is_sign_negative()))
            }),
            ("random", 0, |vm, _| {
                // xorshift128+
                let [mut x, y] = vm.rng;
                x ^= x << 23;
                x ^= x >> 17;
                x ^= y ^ (y >> 26);
                vm.rng = [y, x];
                Ok(Value::double((x.wrapping_add(y) >> 11) as f64 / (1u64 << 53) as f64))
            }),
            ("sumPrecise", 1, |vm, a| {
                let v = a.get(vm, 0);
                let at = vm.open_iter(v)?;
                let mut list = Vec::new();
                while let Some(v) = vm.iter_next(at)? {
                    if !v.is_number() {
                        let t = vm.brief(v);
                        let e = vm.throw(ErrorType::Type, &format!("Math.sumPrecise: {t} is not a number"));
                        return Err(vm.iter_abort(at, e));
                    }
                    list.push(v);
                    vm.heap.charge(8);
                    vm.tick()?;
                }
                if list.is_empty() {
                    return Ok(Value::double(-0.0));
                }
                let plain: f64 = list.iter().map(|v| v.as_num()).sum();
                if !plain.is_finite() && list.iter().any(|v| !v.as_num().is_finite()) {
                    return Ok(Value::num(list.iter().map(|v| v.as_num()).filter(|x| !x.is_finite()).sum()));
                }
                if list.iter().all(|v| v.as_num() == 0.0) {
                    return Ok(Value::num(plain));
                }
                Ok(Value::num(exact_sum(list.iter().map(|v| v.as_num()))))
            }),
        ],
    );
}

fn round_half_up(x: f64) -> f64 {
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    if r == 0.0 && x < 0.0 { -0.0 } else { r }
}

fn extreme(vm: &mut Vm, a: Args, start: f64, better: fn(f64, f64) -> bool) -> JsResult<Value> {
    if a.len() == 2 {
        let (x, y) = (a.get(vm, 0), a.get(vm, 1));
        if x.is_int() && y.is_int() {
            return Ok(if better(x.as_num(), y.as_num()) { x } else { y });
        }
    }
    let mut m = start;
    for i in 0..a.len() {
        let v = a.get(vm, i);
        let x = vm.to_num(v)?;
        if m.is_nan() {
            continue;
        }
        if x.is_nan() || better(x, m) {
            m = x;
        }
    }
    Ok(Value::num(m))
}

/// Correctly rounded sum of finite numbers (Shewchuk's algorithm).
pub(super) fn exact_sum(list: impl Iterator<Item = f64>) -> f64 {
    let mut partials: Vec<f64> = Vec::new();
    // Scaling keeps intermediate sums of huge numbers from overflowing.
    let mut overflow = 0.0f64;
    const TWO_1023: f64 = 8.98846567431158e307;
    for mut x in list {
        let mut kept = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let mut hi = x + y;
            let mut lo = y - (hi - x);
            if hi.is_infinite() {
                let s = hi.signum();
                overflow += s;
                x = (x - s * TWO_1023) - s * TWO_1023;
                if x.abs() < y.abs() {
                    std::mem::swap(&mut x, &mut y);
                }
                hi = x + y;
                lo = y - (hi - x);
            }
            if lo != 0.0 {
                partials[kept] = lo;
                kept += 1;
            }
            x = hi;
        }
        partials.truncate(kept);
        partials.push(x);
    }
    if overflow != 0.0 {
        let top = partials.last().copied().unwrap_or(0.0);
        if overflow.abs() > 1.0 || (overflow > 0.0) == (top > 0.0) || top == 0.0 {
            return overflow * f64::INFINITY;
        }
        // The sum lies just below the overflow threshold.
        let n = partials.len();
        let rest: f64 = partials[..n - 1].iter().sum();
        return (overflow * TWO_1023 + top / 2.0 + rest / 2.0) * 2.0;
    }
    let Some(mut hi) = partials.pop() else { return 0.0 };
    let mut lo = 0.0;
    while let Some(y) = partials.pop() {
        let x = hi;
        hi = x + y;
        lo = y - (hi - x);
        if lo != 0.0 {
            break;
        }
    }
    // Round half to even across the remaining partials.
    if let Some(&next) = partials.last() {
        if (lo < 0.0 && next < 0.0) || (lo > 0.0 && next > 0.0) {
            let y = lo * 2.0;
            let x = hi + y;
            if y == x - hi {
                hi = x;
            }
        }
    }
    hi
}

#[cfg(test)]
mod tests {
    use super::exact_sum;

    #[test]
    fn sums_exactly() {
        assert_eq!(exact_sum([0.1; 10].into_iter()), 1.0);
        assert_eq!(exact_sum([1e100, 1.0, -1e100].into_iter()), 1.0);
        assert_eq!(exact_sum([1e308, 1e308, -1e308].into_iter()), 1e308);
        assert_eq!(exact_sum([0.1, 0.2, 0.3].into_iter()), 0.6);
        assert_eq!(exact_sum([1e308, 1e308].into_iter()), f64::INFINITY);
    }
}
