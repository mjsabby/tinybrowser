//! Command-line runner for the JavaScript engine.
//!
//! ```text
//! js [--module] [--gc-stress] [--time] [--dump] file.js...
//! js -e 'console.log(1 + 1)'
//! ```

use std::any::Any;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::Write;
use tb_js::{Args, Host, JsResult, LogLevel, Root, Value, Vm};

struct Timer {
    due: f64,
    id: u32,
    func: Root,
    args: Vec<Root>,
    every: Option<f64>,
}

impl PartialEq for Timer {
    fn eq(&self, o: &Timer) -> bool {
        self.id == o.id
    }
}
impl Eq for Timer {}
impl PartialOrd for Timer {
    fn partial_cmp(&self, o: &Timer) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Timer {
    fn cmp(&self, o: &Timer) -> std::cmp::Ordering {
        self.due.total_cmp(&o.due).then(self.id.cmp(&o.id))
    }
}

struct Shell {
    timers: BinaryHeap<Reverse<Timer>>,
    cancelled: Vec<u32>,
    next: u32,
    out: std::io::BufWriter<std::io::Stdout>,
}

impl Host for Shell {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn console(&mut self, level: LogLevel, text: &str) {
        if matches!(level, LogLevel::Warn | LogLevel::Error) {
            let _ = self.out.flush();
            eprintln!("{text}");
        } else {
            let _ = writeln!(self.out, "{text}");
        }
    }
    fn resolve_module(&mut self, specifier: &str, referrer: &str) -> Result<String, String> {
        if !specifier.starts_with('.') && !specifier.starts_with('/') {
            return Err(format!("Cannot find package '{specifier}'"));
        }
        let dir = std::path::Path::new(referrer).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        Ok(dir.join(specifier).components().collect::<std::path::PathBuf>().to_string_lossy().into_owned())
    }
}

fn shell(vm: &mut Vm) -> &mut Shell {
    vm.host.as_any().downcast_mut().expect("the host is a Shell")
}

fn add_timer(vm: &mut Vm, a: Args, repeat: bool) -> JsResult<Value> {
    let (func, delay) = (a.get(vm, 0), a.get(vm, 1));
    let delay = vm.to_num(delay)?.max(0.0);
    let delay = if delay.is_nan() { 0.0 } else { delay };
    let func = vm.root(func);
    let args = a.collect(vm, 2).into_iter().map(|v| vm.root(v)).collect();
    let now = vm.host.now();
    let s = shell(vm);
    s.next += 1;
    let id = s.next;
    s.timers.push(Reverse(Timer { due: now + delay, id, func, args, every: repeat.then_some(delay.max(1.0)) }));
    Ok(Value::num(id as f64))
}

fn clear_timer(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let id = a.get(vm, 0);
    let id = vm.to_num(id)? as u32;
    shell(vm).cancelled.push(id);
    Ok(Value::UNDEFINED)
}

fn load(vm: &mut Vm, name: &str) -> Result<tb_js::ModuleId, String> {
    if let Some(id) = vm.find_module(name) {
        return Ok(id);
    }
    let text = std::fs::read_to_string(name).map_err(|e| format!("Cannot load {name}: {e}"))?;
    let id = vm.add_module(name, &text).map_err(|t| vm.describe_error(t.0))?;
    loop {
        let missing = vm.missing_modules(id);
        if missing.is_empty() {
            return Ok(id);
        }
        for m in missing {
            let text = std::fs::read_to_string(&m).map_err(|e| format!("Cannot load {m}: {e}"))?;
            vm.add_module(&m, &text).map_err(|t| vm.describe_error(t.0))?;
        }
    }
}

/// Runs jobs, dynamic imports and timers until nothing is left. Returns whether
/// an exception escaped.
fn settle(vm: &mut Vm) -> bool {
    let mut failed = false;
    loop {
        if let Err(t) = vm.run_jobs() {
            failed = true;
            report(vm, t.0);
        }
        for e in vm.take_uncaught() {
            failed = true;
            report(vm, e);
        }
        let imports = vm.pending_imports();
        if !imports.is_empty() {
            for (id, name) in imports {
                let r = load(vm, &name);
                if let Err(t) = vm.finish_import(id, r) {
                    failed = true;
                    report(vm, t.0);
                }
            }
            continue;
        }
        if vm.has_jobs() {
            continue;
        }
        vm.collect_if_needed();
        let Some(Reverse(t)) = shell(vm).timers.pop() else { return failed };
        if let Some(i) = shell(vm).cancelled.iter().position(|c| *c == t.id) {
            shell(vm).cancelled.swap_remove(i);
            continue;
        }
        let wait = t.due - vm.host.now();
        if wait > 0.0 {
            let _ = shell(vm).out.flush();
            std::thread::sleep(std::time::Duration::from_secs_f64(wait / 1000.0));
        }
        let args: Vec<Value> = t.args.iter().map(Root::get).collect();
        if let Err(e) = vm.call_open(t.func.get(), Value::UNDEFINED, &args) {
            failed = true;
            report(vm, e.0);
        }
        if let Some(every) = t.every {
            let due = t.due + every;
            shell(vm).timers.push(Reverse(Timer { due, ..t }));
        }
    }
}

fn report(vm: &mut Vm, v: Value) {
    let text = vm.describe_error(v);
    let _ = shell(vm).out.flush();
    eprintln!("Uncaught {text}");
}

fn main() {
    let mut files = Vec::new();
    let (mut module, mut stress, mut time, mut negative) = (false, false, false, false);
    let mut code = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--module" => module = true,
            "--gc-stress" => stress = true,
            "--time" => time = true,
            // Expect a syntax error; used by the conformance runner.
            "--parse-only" => negative = true,
            "-e" => code = args.next(),
            _ => files.push(a),
        }
    }
    let host = Shell {
        timers: BinaryHeap::new(),
        cancelled: Vec::new(),
        next: 0,
        out: std::io::BufWriter::new(std::io::stdout()),
    };
    let start = std::time::Instant::now();
    let mut vm = Vm::new(Box::new(host));
    if time {
        eprintln!("startup {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
    }
    vm.gc_stress = stress as u32;
    for (name, len, f) in [
        ("setTimeout", 2, (|vm, a| add_timer(vm, a, false)) as tb_js::NativeFn),
        ("setInterval", 2, |vm, a| add_timer(vm, a, true)),
        ("clearTimeout", 1, clear_timer),
        ("clearInterval", 1, clear_timer),
        ("print", 1, |vm, a| {
            let v = a.get(vm, 0);
            let s = vm.to_text(v)?;
            vm.host.console(LogLevel::Log, &s);
            Ok(Value::UNDEFINED)
        }),
        ("gc", 0, |vm, _| {
            vm.request_gc();
            Ok(Value::UNDEFINED)
        }),
    ] {
        let f = vm.native(name, len, f);
        vm.set_global(name, Value::object(f));
    }
    let perf = vm.new_object();
    let now = vm.host_fn("now", move |_, _| Ok(Value::num(start.elapsed().as_secs_f64() * 1000.0)));
    vm.set_str(Value::object(perf), "now", now).ok();
    vm.set_global("performance", Value::object(perf));

    let mut failed = false;
    if let Some(c) = code {
        match vm.eval("[eval]", &c) {
            Ok(v) => {
                let root = vm.root(v);
                failed |= settle(&mut vm);
                let v = root.get();
                let shown = match vm.promise_state(v) {
                    Some((_, r)) if c.contains("await") => r,
                    _ => v,
                };
                if !shown.is_undefined() {
                    let s = tb_js::inspect(&mut vm, shown);
                    vm.host.console(LogLevel::Log, &s);
                }
            }
            Err(t) => {
                failed = true;
                report(&mut vm, t.0);
            }
        }
    }
    for f in files {
        let text = match std::fs::read(&f) {
            Ok(t) => String::from_utf8_lossy(&t).into_owned(),
            Err(e) => {
                eprintln!("{f}: {e}");
                std::process::exit(2);
            }
        };
        let start = std::time::Instant::now();
        let r = if negative {
            let src = std::rc::Rc::new(tb_js::bytecode::Source::new(&f, &text));
            let bad = if module {
                tb_js::compiler::compile_module(src, &mut vm.heap).is_err()
            } else {
                tb_js::compiler::compile_script(src, &mut vm.heap, false).is_err()
            };
            println!("{}", if bad { "SyntaxError" } else { "ok" });
            continue;
        } else if module || f.ends_with(".mjs") {
            match vm.add_module(&f, &text) {
                Ok(_) => match load(&mut vm, &f) {
                    Ok(id) => vm.run_module(id).map(Value::object),
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                },
                Err(t) => Err(t),
            }
        } else {
            vm.run_script(&f, &text)
        };
        if let Err(t) = r {
            failed = true;
            report(&mut vm, t.0);
        }
        failed |= settle(&mut vm);
        if time {
            let _ = shell(&mut vm).out.flush();
            eprintln!("{f}: {:.1} ms, {} collections", start.elapsed().as_secs_f64() * 1000.0, vm.gc_count);
        }
    }
    let _ = shell(&mut vm).out.flush();
    std::process::exit(failed as i32);
}
