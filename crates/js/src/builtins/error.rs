//! Error types.

use super::*;

pub(super) fn init(vm: &mut Vm) {
    let base = make(vm, ErrorType::Error);
    for ty in &ErrorType::ALL[1..] {
        let c = make(vm, *ty);
        vm.heap.set_proto(c, Some(base));
    }
    vm.methods(
        base,
        &[
            ("isError", 1, |vm, a| {
                let v = a.get(vm, 0);
                Ok(Value::bool(v.as_object().is_some_and(|o| matches!(vm.heap[o].kind, Kind::Error))))
            }),
            ("captureStackTrace", 1, |vm, a| {
                if let Some(o) = a.get(vm, 0).as_object() {
                    vm.capture_stack(o, "Error", "");
                }
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    let p = vm.realm.error_protos[0];
    vm.methods(
        p,
        &[("toString", 0, |vm, a| {
            let e = a.this(vm);
            if !e.is_object() {
                return vm.type_error("Error.prototype.toString requires that 'this' be a JSReceiver");
            }
            let name = vm.get(e, names::NAME.into())?;
            let name = if name.is_undefined() { "Error".to_owned() } else { vm.to_text(name)? };
            let msg = vm.get(e, names::MESSAGE.into())?;
            let msg = if msg.is_undefined() { String::new() } else { vm.to_text(msg)? };
            let text = match (name.is_empty(), msg.is_empty()) {
                (true, _) => msg,
                (_, true) => name,
                _ => format!("{name}: {msg}"),
            };
            Ok(vm.str(&text))
        })],
    );
}

fn make(vm: &mut Vm, ty: ErrorType) -> ObjId {
    // Each constructor needs to know its type, hence one function per type.
    let f: NativeFn = match ty {
        ErrorType::Error => |vm, a| construct(vm, a, ErrorType::Error),
        ErrorType::Type => |vm, a| construct(vm, a, ErrorType::Type),
        ErrorType::Range => |vm, a| construct(vm, a, ErrorType::Range),
        ErrorType::Reference => |vm, a| construct(vm, a, ErrorType::Reference),
        ErrorType::Syntax => |vm, a| construct(vm, a, ErrorType::Syntax),
        ErrorType::Uri => |vm, a| construct(vm, a, ErrorType::Uri),
        ErrorType::Eval => |vm, a| construct(vm, a, ErrorType::Eval),
        ErrorType::Aggregate => |vm, a| construct(vm, a, ErrorType::Aggregate),
    };
    let p = vm.realm.error_protos[ty as usize];
    let c = vm.constructor(ty.name(), if ty == ErrorType::Aggregate { 2 } else { 1 }, f, p);
    let name = vm.str(ty.name());
    vm.heap.define(p, names::NAME.into(), name, attr::HIDDEN);
    vm.heap.define(p, names::MESSAGE.into(), Value::string(names::EMPTY), attr::HIDDEN);
    c
}

fn construct(vm: &mut Vm, a: Args, ty: ErrorType) -> JsResult<Value> {
    let proto = vm.realm.error_protos[ty as usize];
    let proto = vm.proto_from(a.new_target(), proto)?;
    let e = vm.heap.new_object(Some(proto), Kind::Error);
    let first = (ty == ErrorType::Aggregate) as usize;
    let (msg, options) = (a.get(vm, first), a.get(vm, first + 1));
    let mut text = String::new();
    if !msg.is_undefined() {
        let s = vm.to_str(msg)?;
        text = vm.heap.str_to_rust(s);
        vm.heap.define(e, names::MESSAGE.into(), Value::string(s), attr::HIDDEN);
    }
    // Subclasses are usually known by their class name in traces.
    let name = match a.new_target().as_object() {
        Some(nt) => match vm.heap.get_own(nt, names::NAME.into()).and_then(|p| p.value.as_string()) {
            Some(n) if !vm.heap[n].is_empty() => vm.heap.str_to_rust(n),
            _ => ty.name().to_owned(),
        },
        None => ty.name().to_owned(),
    };
    vm.capture_stack(e, &name, &text);
    if let Some(o) = options.as_object() {
        if vm.has_property(o, names::CAUSE.into())? {
            let c = vm.get(options, names::CAUSE.into())?;
            vm.heap.define(e, names::CAUSE.into(), c, attr::HIDDEN);
        }
    }
    if ty == ErrorType::Aggregate {
        let list = a.get(vm, 0);
        let list = vm.without_gc(|vm| vm.iterate_to_vec(list))?;
        let list = vm.new_array(list);
        vm.heap.define(e, names::ERRORS.into(), list, attr::HIDDEN);
    }
    Ok(Value::object(e))
}
