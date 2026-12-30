//! `console`.

use super::inspect::{display, inspect, inspect_depth};
use super::*;
use crate::heap::Marker;
use crate::vm::LogLevel;
use std::collections::HashMap;

#[derive(Default)]
pub struct ConsoleState {
    indent: usize,
    counts: HashMap<String, u32>,
    timers: HashMap<String, f64>,
}

impl ConsoleState {
    pub(crate) fn trace(&self, _m: &mut Marker<'_>) {}
}

pub(super) fn init(vm: &mut Vm) {
    let c = vm.new_object();
    vm.tag(c, "console");
    vm.set_global("console", Value::object(c));
    vm.methods(
        c,
        &[
            ("log", 0, |vm, a| log(vm, a, LogLevel::Log)),
            ("info", 0, |vm, a| log(vm, a, LogLevel::Info)),
            ("debug", 0, |vm, a| log(vm, a, LogLevel::Debug)),
            ("warn", 0, |vm, a| log(vm, a, LogLevel::Warn)),
            ("error", 0, |vm, a| log(vm, a, LogLevel::Error)),
            ("dir", 0, |vm, a| {
                let v = a.get(vm, 0);
                let t = inspect(vm, v);
                emit(vm, LogLevel::Log, &t)
            }),
            ("trace", 0, |vm, a| {
                let list = a.collect(vm, 0);
                let t = format(vm, &list);
                let t = format!("Trace: {t}{}", vm.stack_trace(0));
                emit(vm, LogLevel::Log, &t)
            }),
            ("assert", 0, |vm, a| {
                if vm.truthy(a.get(vm, 0)) {
                    return Ok(Value::UNDEFINED);
                }
                let list = a.collect(vm, 1);
                let t = format(vm, &list);
                let t = if t.is_empty() { "Assertion failed".to_owned() } else { format!("Assertion failed: {t}") };
                emit(vm, LogLevel::Error, &t)
            }),
            ("group", 0, |vm, a| {
                if !a.is_empty() {
                    log(vm, a, LogLevel::Log)?;
                }
                vm.console.indent += 1;
                Ok(Value::UNDEFINED)
            }),
            ("groupCollapsed", 0, |vm, a| {
                if !a.is_empty() {
                    log(vm, a, LogLevel::Log)?;
                }
                vm.console.indent += 1;
                Ok(Value::UNDEFINED)
            }),
            ("groupEnd", 0, |vm, _| {
                vm.console.indent = vm.console.indent.saturating_sub(1);
                Ok(Value::UNDEFINED)
            }),
            ("count", 0, |vm, a| {
                let l = label(vm, a)?;
                let n = vm.console.counts.entry(l.clone()).or_insert(0);
                *n += 1;
                let t = format!("{l}: {n}");
                emit(vm, LogLevel::Log, &t)
            }),
            ("countReset", 0, |vm, a| {
                let l = label(vm, a)?;
                vm.console.counts.remove(&l);
                Ok(Value::UNDEFINED)
            }),
            ("time", 0, |vm, a| {
                let l = label(vm, a)?;
                let now = vm.host.now();
                vm.console.timers.insert(l, now);
                Ok(Value::UNDEFINED)
            }),
            ("timeLog", 0, |vm, a| timer(vm, a, false)),
            ("timeEnd", 0, |vm, a| timer(vm, a, true)),
            ("table", 1, table),
            ("clear", 0, |_, _| Ok(Value::UNDEFINED)),
        ],
    );
}

fn label(vm: &mut Vm, a: Args) -> JsResult<String> {
    let v = a.get(vm, 0);
    if v.is_undefined() { Ok("default".into()) } else { vm.to_text(v) }
}

fn emit(vm: &mut Vm, level: LogLevel, text: &str) -> JsResult<Value> {
    if vm.console.indent > 0 {
        let pad = "  ".repeat(vm.console.indent);
        let text: Vec<String> = text.split('\n').map(|l| format!("{pad}{l}")).collect();
        vm.host.console(level, &text.join("\n"));
    } else {
        vm.host.console(level, text);
    }
    Ok(Value::UNDEFINED)
}

fn log(vm: &mut Vm, a: Args, level: LogLevel) -> JsResult<Value> {
    let list = a.collect(vm, 0);
    let t = format(vm, &list);
    emit(vm, level, &t)
}

fn timer(vm: &mut Vm, a: Args, end: bool) -> JsResult<Value> {
    let l = label(vm, a)?;
    let Some(&start) = vm.console.timers.get(&l) else {
        return emit(vm, LogLevel::Warn, &format!("Timer '{l}' does not exist"));
    };
    let ms = vm.host.now() - start;
    if end {
        vm.console.timers.remove(&l);
    }
    let t = if ms >= 1000.0 { format!("{:.3}s", ms / 1000.0) } else { format!("{ms:.3}ms") };
    emit(vm, LogLevel::Log, &format!("{l}: {t}"))
}

/// Joins arguments, expanding `%s`-style directives in a leading string.
pub(crate) fn format(vm: &mut Vm, args: &[Value]) -> String {
    let mut out = String::new();
    let mut rest = args;
    if let Some(f) = args.first().and_then(|v| v.as_string()).filter(|_| args.len() > 1) {
        let f = vm.heap.str_to_rust(f);
        rest = &args[1..];
        let mut chars = f.chars().peekable();
        while let Some(c) = chars.next() {
            let Some(&d) = chars.peek().filter(|_| c == '%') else {
                out.push(c);
                continue;
            };
            if d == '%' {
                chars.next();
                out.push('%');
                continue;
            }
            let Some((&v, tail)) = rest.split_first().filter(|_| "sdifoOcj".contains(d)) else {
                out.push('%');
                continue;
            };
            rest = tail;
            chars.next();
            match d {
                'c' => {}
                's' => out.push_str(&display(vm, v)),
                'd' | 'i' | 'f' => {
                    let n = if v.is_object() { f64::NAN } else { vm.to_num(v).unwrap_or(f64::NAN) };
                    let n = if d == 'i' { n.trunc() } else { n };
                    out.push_str(&crate::numconv::number_to_string(n));
                }
                'j' => {
                    let s = json::stringify(vm, v, Value::UNDEFINED, Value::UNDEFINED).unwrap_or(Value::UNDEFINED);
                    out.push_str(&display(vm, s));
                }
                _ => out.push_str(&inspect_depth(vm, v, 4)),
            }
        }
        if !rest.is_empty() {
            out.push(' ');
        }
    }
    for (i, v) in rest.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&display(vm, *v));
    }
    out
}

fn table(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let data = a.get(vm, 0);
    let Some(o) = data.as_object() else { return log(vm, a, LogLevel::Log) };
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for k in vm.enumerable_keys(o)? {
        let v = vm.get(data, k)?;
        let mut cells = Vec::new();
        match v.as_object() {
            Some(r) if !vm.is_callable(v) => {
                for c in vm.enumerable_keys(r)? {
                    let name = vm.heap.key_to_string(c);
                    let v = vm.get(v, c)?;
                    if !columns.contains(&name) {
                        columns.push(name.clone());
                    }
                    cells.push((name, inspect_depth(vm, v, 0)));
                }
            }
            _ => cells.push(("\0".into(), inspect(vm, v))),
        }
        rows.push((vm.heap.key_to_string(k), cells));
    }
    let filter = a.get(vm, 1);
    if !filter.is_undefined() {
        columns.clear();
        for c in vm.list_from_array_like(filter)? {
            columns.push(vm.to_text(c)?);
        }
    }
    let has_values = rows.iter().any(|r| r.1.iter().any(|c| c.0 == "\0"));
    let mut header = vec!["(index)".to_owned()];
    header.extend(columns.iter().cloned());
    if has_values {
        header.push("Values".into());
        columns.push("\0".into());
    }
    let mut lines = vec![header];
    for (k, cells) in rows {
        let mut line = vec![k];
        line.extend(columns.iter().map(|c| cells.iter().find(|x| x.0 == *c).map(|x| x.1.clone()).unwrap_or_default()));
        lines.push(line);
    }
    let widths: Vec<usize> =
        (0..lines[0].len()).map(|c| lines.iter().map(|l| l[c].chars().count()).max().unwrap_or(0) + 2).collect();
    let rule = |l: &str, m: &str, r: &str| {
        let parts: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
        format!("{l}{}{r}", parts.join(m))
    };
    let mut out = vec![rule("┌", "┬", "┐")];
    for (i, l) in lines.iter().enumerate() {
        let cells: Vec<String> = l
            .iter()
            .zip(&widths)
            .map(|(c, w)| format!(" {c}{}", " ".repeat(w - 1 - c.chars().count())))
            .collect();
        out.push(format!("│{}│", cells.join("│")));
        if i == 0 {
            out.push(rule("├", "┼", "┤"));
        }
    }
    out.push(rule("└", "┴", "┘"));
    emit(vm, LogLevel::Log, &out.join("\n"))
}
