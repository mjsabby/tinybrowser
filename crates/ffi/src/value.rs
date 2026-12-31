//! Values as C sees them.

use crate::guard;
use crate::text::{give, items, sized, terminated, text};
use engine::Value;
use std::ffi::{CString, c_char, c_void};
use std::ptr::{null, null_mut};

/// A value whose texts all end with a zero.
#[derive(Clone)]
pub enum tb_value {
    Null,
    Bool(bool),
    Number(f64),
    /// With the zero at its end. There can be more of them inside.
    Text(Vec<u8>),
    Bytes(Vec<u8>),
    Doubles(Vec<f64>),
    Floats(Vec<f32>),
    Ints(Vec<i32>),
    List(Vec<tb_value>),
    Map(Vec<(CString, tb_value)>),
}

impl From<Value> for tb_value {
    fn from(v: Value) -> tb_value {
        match v {
            Value::Null => tb_value::Null,
            Value::Bool(b) => tb_value::Bool(b),
            Value::Number(n) => tb_value::Number(n),
            Value::Text(s) => {
                let mut s = s.into_bytes();
                s.push(0);
                tb_value::Text(s)
            }
            Value::Bytes(l) => tb_value::Bytes(l),
            Value::Floats(l) => tb_value::Doubles(l),
            Value::Singles(l) => tb_value::Floats(l),
            Value::Ints(l) => tb_value::Ints(l),
            Value::List(l) => tb_value::List(l.into_iter().map(tb_value::from).collect()),
            Value::Map(m) => tb_value::Map(m.into_iter().map(|(k, v)| (terminated(k), v.into())).collect()),
        }
    }
}

impl From<tb_value> for Value {
    fn from(v: tb_value) -> Value {
        match v {
            tb_value::Null => Value::Null,
            tb_value::Bool(b) => Value::Bool(b),
            tb_value::Number(n) => Value::Number(n),
            tb_value::Text(mut s) => {
                s.pop();
                Value::Text(String::from_utf8(s).unwrap_or_default())
            }
            tb_value::Bytes(l) => Value::Bytes(l),
            tb_value::Doubles(l) => Value::Floats(l),
            tb_value::Floats(l) => Value::Singles(l),
            tb_value::Ints(l) => Value::Ints(l),
            tb_value::List(l) => Value::List(l.into_iter().map(Value::from).collect()),
            tb_value::Map(m) => {
                Value::Map(m.into_iter().map(|(k, v)| (k.to_string_lossy().into_owned(), v.into())).collect())
            }
        }
    }
}

/// Hands a value over to C.
pub fn give_value(v: impl Into<tb_value>) -> *mut tb_value {
    Box::into_raw(Box::new(v.into()))
}

/// Takes a value back from C; null stands for `null`.
///
/// # Safety
/// `v` is null or comes from [`give_value`] and is not used any more.
pub unsafe fn take_value(v: *mut tb_value) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    // SAFETY: Promised by the caller.
    (*unsafe { Box::from_raw(v) }).into()
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_value_null() -> *mut tb_value {
    give_value(tb_value::Null)
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_value_bool(value: bool) -> *mut tb_value {
    give_value(tb_value::Bool(value))
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_value_number(value: f64) -> *mut tb_value {
    give_value(tb_value::Number(value))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_text(text: *const c_char, length: usize) -> *mut tb_value {
    // SAFETY: As described in the header.
    give_value(Value::Text(unsafe { sized(text, length) }.into_owned()))
}

macro_rules! arrays {
    ($($name:ident $kind:ident $item:ty)*) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(data: *const $item, count: usize) -> *mut tb_value {
            // SAFETY: As described in the header.
            give_value(tb_value::$kind(unsafe { items(data, count) }.to_vec()))
        }
    )*};
}
arrays! {
    tb_value_bytes Bytes u8
    tb_value_doubles Doubles f64
    tb_value_floats Floats f32
    tb_value_ints Ints i32
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_value_list() -> *mut tb_value {
    give_value(tb_value::List(Vec::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn tb_value_map() -> *mut tb_value {
    give_value(tb_value::Map(Vec::new()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_from_json(text: *const c_char, length: usize) -> *mut tb_value {
    // SAFETY: As described in the header.
    let text = unsafe { sized(text, length) };
    guard(null_mut(), || Value::from_json(&text).map_or(null_mut(), give_value))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_copy(value: *const tb_value) -> *mut tb_value {
    // SAFETY: As described in the header.
    unsafe { value.as_ref() }.map_or(null_mut(), |v| give_value(v.clone()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_free(value: *mut tb_value) {
    // SAFETY: As described in the header.
    drop(unsafe { take_value(value) });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_list_add(list: *mut tb_value, item: *mut tb_value) {
    // SAFETY: As described in the header.
    let (list, item) = unsafe { (list.as_mut(), take_value(item)) };
    if let Some(tb_value::List(l)) = list {
        l.push(item.into());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_map_set(map: *mut tb_value, name: *const c_char, item: *mut tb_value) {
    // SAFETY: As described in the header.
    let (map, name, item) = unsafe { (map.as_mut(), text(name).unwrap_or_default(), take_value(item)) };
    if let Some(tb_value::Map(m)) = map {
        let name = terminated(name.into_owned());
        match m.iter_mut().find(|p| p.0 == name) {
            Some(p) => p.1 = item.into(),
            None => m.push((name, item.into())),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_type(value: *const tb_value) -> i32 {
    // SAFETY: As described in the header.
    match unsafe { value.as_ref() } {
        None | Some(tb_value::Null) => 0,
        Some(tb_value::Bool(_)) => 1,
        Some(tb_value::Number(_)) => 2,
        Some(tb_value::Text(_)) => 3,
        Some(tb_value::Bytes(_)) => 4,
        Some(tb_value::Doubles(_)) => 5,
        Some(tb_value::Floats(_)) => 6,
        Some(tb_value::Ints(_)) => 7,
        Some(tb_value::List(_)) => 8,
        Some(tb_value::Map(_)) => 9,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_as_bool(value: *const tb_value) -> bool {
    // SAFETY: As described in the header.
    matches!(unsafe { value.as_ref() }, Some(tb_value::Bool(true)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_as_number(value: *const tb_value) -> f64 {
    // SAFETY: As described in the header.
    match unsafe { value.as_ref() } {
        Some(tb_value::Number(n)) => *n,
        _ => 0.0,
    }
}

/// Writes a number to where C wants to have it, if it does.
///
/// # Safety
/// `to` is null or can be written to.
unsafe fn tell(to: *mut usize, n: usize) {
    if !to.is_null() {
        // SAFETY: Promised by the caller.
        unsafe { to.write(n) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_as_text(value: *const tb_value, length: *mut usize) -> *const c_char {
    // SAFETY: As described in the header.
    unsafe {
        let Some(tb_value::Text(s)) = value.as_ref() else {
            tell(length, 0);
            return null();
        };
        tell(length, s.len() - 1);
        s.as_ptr().cast()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_as_array(value: *const tb_value, count: *mut usize) -> *const c_void {
    // SAFETY: As described in the header.
    unsafe {
        let (data, n): (*const c_void, usize) = match value.as_ref() {
            Some(tb_value::Bytes(l)) => (l.as_ptr().cast(), l.len()),
            Some(tb_value::Doubles(l)) => (l.as_ptr().cast(), l.len()),
            Some(tb_value::Floats(l)) => (l.as_ptr().cast(), l.len()),
            Some(tb_value::Ints(l)) => (l.as_ptr().cast(), l.len()),
            _ => (null(), 0),
        };
        tell(count, n);
        data
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_count(value: *const tb_value) -> usize {
    // SAFETY: As described in the header.
    match unsafe { value.as_ref() } {
        Some(tb_value::Bytes(l)) => l.len(),
        Some(tb_value::Doubles(l)) => l.len(),
        Some(tb_value::Floats(l)) => l.len(),
        Some(tb_value::Ints(l)) => l.len(),
        Some(tb_value::List(l)) => l.len(),
        Some(tb_value::Map(m)) => m.len(),
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_at(value: *const tb_value, index: usize) -> *const tb_value {
    // SAFETY: As described in the header.
    let item = match unsafe { value.as_ref() } {
        Some(tb_value::List(l)) => l.get(index),
        Some(tb_value::Map(m)) => m.get(index).map(|p| &p.1),
        _ => None,
    };
    item.map_or(null(), |v| v as *const tb_value)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_name_at(map: *const tb_value, index: usize) -> *const c_char {
    // SAFETY: As described in the header.
    match unsafe { map.as_ref() } {
        Some(tb_value::Map(m)) => m.get(index).map_or(null(), |p| p.0.as_ptr()),
        _ => null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_get(map: *const tb_value, name: *const c_char) -> *const tb_value {
    // SAFETY: As described in the header.
    let (map, name) = unsafe { (map.as_ref(), text(name).unwrap_or_default()) };
    match map {
        Some(tb_value::Map(m)) => {
            m.iter().find(|p| p.0.as_bytes() == name.as_bytes()).map_or(null(), |p| &p.1 as *const tb_value)
        }
        _ => null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_value_to_json(value: *const tb_value) -> *mut c_char {
    // SAFETY: As described in the header.
    let v = unsafe { value.as_ref() }.cloned().unwrap_or(tb_value::Null);
    guard(null_mut(), || give(Value::from(v).to_json()))
}
