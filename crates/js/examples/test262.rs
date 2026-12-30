//! Runs the ECMAScript conformance suite (<https://github.com/tc39/test262>).
//!
//! ```text
//! cargo run -p tb-js --profile fast --example test262 -- <checkout> [filter...] [--list] [--out file]
//! ```
//!
//! Tests that need sloppy mode or a feature listed in `UNSUPPORTED` are skipped.

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tb_js::{Args, Host, JsResult, LogLevel, NativeFn, Value, Vm};

/// Features deliberately left out; see `docs/SUPPORTED.md`.
const UNSUPPORTED: &[&str] = &[
    "Temporal",
    "SharedArrayBuffer",
    "Atomics",
    "Atomics.waitAsync",
    "Atomics.pause",
    "ShadowRealm",
    "decorators",
    "resizable-arraybuffer",
    "immutable-arraybuffer",
    "tail-call-optimization",
    "explicit-resource-management",
    "import-defer",
    "source-phase-imports",
    "source-phase-imports-module-source",
    "import-bytes",
    "import-text",
    "json-modules",
    "import-attributes",
    "iterator-sequencing",
    "joint-iteration",
    "json-parse-with-source",
    "legacy-regexp",
    "cross-realm",
    "IsHTMLDDA",
    "caller",
    "Symbol.species",
    "__getter__",
    "__setter__",
    "__proto__",
    "Intl.Locale",
    "Intl.DisplayNames",
    "Intl.DurationFormat",
    "host-gc-required",
    "canonical-tz",
    "await-dictionary",
    "export-defer",
    "nonextensible-applies-to-private",
];

#[derive(Default)]
struct Meta {
    flags: Vec<String>,
    features: Vec<String>,
    includes: Vec<String>,
    negative: Option<(String, String)>,
}

fn parse_meta(text: &str) -> Meta {
    let mut m = Meta::default();
    let Some(start) = text.find("/*---") else { return m };
    let Some(end) = text[start..].find("---*/") else { return m };
    let mut key = String::new();
    let mut phase = String::new();
    let list = |s: &str| -> Vec<String> {
        s.trim_matches(['[', ']', ' ']).split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()
    };
    let body = text[start + 5..start + end].replace("\r\n", "\n").replace('\r', "\n");
    let mut open = String::new();
    for line in body.lines() {
        // Flow lists may continue over several lines.
        if !open.is_empty() {
            open.push_str(line);
            if line.contains(']') {
                let items = list(open.split_once(':').map_or("", |x| x.1));
                match key.as_str() {
                    "flags" => m.flags = items,
                    "features" => m.features = items,
                    "includes" => m.includes = items,
                    _ => {}
                }
                open.clear();
            }
            continue;
        }
        let trimmed = line.trim();
        if let Some(item) = trimmed.strip_prefix("- ") {
            let item = item.trim().to_owned();
            match key.as_str() {
                "flags" => m.flags.push(item),
                "features" => m.features.push(item),
                "includes" => m.includes.push(item),
                _ => {}
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else { continue };
        let v = v.trim();
        if line.starts_with(' ') {
            if key == "negative" {
                match k {
                    "phase" => phase = v.to_owned(),
                    "type" => m.negative = Some((phase.clone(), v.to_owned())),
                    _ => {}
                }
            }
            continue;
        }
        key = k.to_owned();
        if v.starts_with('[') && !v.contains(']') {
            open = line.to_owned();
            continue;
        }
        match k {
            "flags" => m.flags = list(v),
            "features" => m.features = list(v),
            "includes" => m.includes = list(v),
            _ => {}
        }
    }
    m
}

#[derive(Default)]
struct TestHost {
    output: Vec<String>,
}
impl Host for TestHost {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn console(&mut self, _: LogLevel, text: &str) {
        self.output.push(text.to_owned());
    }
    fn resolve_module(&mut self, specifier: &str, referrer: &str) -> Result<String, String> {
        if !specifier.starts_with('.') {
            return Err(format!("Cannot resolve '{specifier}'"));
        }
        let dir = Path::new(referrer).parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(clean(&dir.join(specifier)))
    }
}

fn clean(p: &Path) -> String {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out.to_string_lossy().into_owned()
}

fn load(vm: &mut Vm, name: &str) -> Result<tb_js::ModuleId, String> {
    let id = match vm.find_module(name) {
        Some(id) => id,
        None => {
            let text = std::fs::read_to_string(name).map_err(|e| e.to_string())?;
            vm.add_module(name, &text).map_err(|t| vm.describe_error(t.0))?
        }
    };
    loop {
        let missing = vm.missing_modules(id);
        if missing.is_empty() {
            return Ok(id);
        }
        for m in missing {
            let text = std::fs::read_to_string(&m).map_err(|e| e.to_string())?;
            vm.add_module(&m, &text).map_err(|t| vm.describe_error(t.0))?;
        }
    }
}

fn error_name(vm: &mut Vm, v: Value) -> String {
    vm.get_str(v, "constructor")
        .and_then(|c| vm.get_str(c, "name"))
        .and_then(|n| vm.to_text(n))
        .unwrap_or_else(|_| "?".into())
}

fn define_host(vm: &mut Vm) {
    let print: NativeFn = |vm: &mut Vm, a: Args| {
        let v = a.get(vm, 0);
        let s = vm.to_text(v)?;
        vm.host.console(LogLevel::Log, &s);
        Ok(Value::UNDEFINED)
    };
    let f = vm.native("print", 1, print);
    vm.set_global("print", Value::object(f));
    let o = vm.new_object();
    let global = Value::object(vm.global());
    vm.set_str(Value::object(o), "global", global).ok();
    vm.methods(
        o,
        &[
            ("evalScript", 1, |vm, a| {
                let s = a.get(vm, 0);
                let s = vm.to_text(s)?;
                vm.eval("evalScript", &s)
            }),
            ("gc", 0, |vm, _| {
                vm.request_gc();
                Ok(Value::UNDEFINED)
            }),
            ("detachArrayBuffer", 1, |vm, a| {
                let b = a.get(vm, 0);
                vm.invoke(b, "transfer", &[])?;
                Ok(Value::NULL)
            }),
        ],
    );
    vm.set_global("$262", Value::object(o));
}

/// Runs everything that is pending, resolving dynamic imports from disk.
fn settle(vm: &mut Vm) -> JsResult<()> {
    loop {
        vm.run_jobs()?;
        let imports = vm.pending_imports();
        if imports.is_empty() && !vm.has_jobs() {
            return Ok(());
        }
        for (id, name) in imports {
            let r = load(vm, &name);
            vm.finish_import(id, r)?;
        }
    }
}

fn run(root: &Path, path: &Path, text: &str, meta: &Meta, stress: bool, slot: &Slot) -> Result<(), String> {
    let has = |f: &str| meta.flags.iter().any(|x| x == f);
    let mut vm = Vm::new(Box::new(TestHost::default()));
    vm.set_timezone(tb_js::TimeZone::load("America/Los_Angeles").unwrap_or(tb_js::TimeZone::utc()));
    *slot.lock().unwrap() = Some((Instant::now(), vm.interrupt_flag()));
    define_host(&mut vm);
    if !has("raw") {
        let mut files = vec!["assert.js", "sta.js"];
        if has("async") {
            files.push("doneprintHandle.js");
        }
        files.extend(meta.includes.iter().map(String::as_str));
        for f in files {
            let text = std::fs::read_to_string(root.join("harness").join(f)).map_err(|e| format!("{f}: {e}"))?;
            if let Err(t) = vm.run_script(f, &text) {
                return Err(format!("harness {f}: {}", vm.describe_error(t.0)));
            }
        }
    }
    vm.gc_stress = stress as u32;
    let name = path.to_string_lossy().into_owned();
    let mut phase = "runtime";
    let result = if has("module") {
        let r = match vm.add_module(&name, text) {
            Ok(_) => load(&mut vm, &name),
            Err(t) => {
                phase = "parse";
                if meta.negative.is_none() {
                    return Err(vm.describe_error(t.0));
                }
                return check(&mut vm, meta, phase, Some(t.0));
            }
        };
        match r {
            Ok(id) => match vm.run_module(id) {
                Ok(p) => {
                    let r = settle(&mut vm);
                    let state = vm.promise_state(Value::object(p));
                    match (r, state) {
                        (Err(t), _) => Err(t),
                        (_, Some((tb_js::vm::promise::PromiseState::Rejected, v))) => Err(tb_js::Throw(v)),
                        _ => Ok(()),
                    }
                }
                Err(t) => {
                    phase = "resolution";
                    Err(t)
                }
            },
            Err(e) => {
                return if meta.negative.is_some() { Ok(()) } else { Err(format!("loading: {e}")) };
            }
        }
    } else {
        let src = std::rc::Rc::new(tb_js::bytecode::Source::new(&name, text));
        if tb_js::compiler::compile_script(src, &mut vm.heap, false).is_err() {
            phase = "parse";
        }
        vm.run_script(&name, text).and_then(|_| settle(&mut vm))
    };
    let error = result.err().map(|t| t.0);
    check(&mut vm, meta, phase, error)?;
    if has("async") {
        let host = vm.host.as_any().downcast_mut::<TestHost>().unwrap();
        match host.output.iter().find(|l| l.starts_with("Test262:")) {
            Some(l) if l == "Test262:AsyncTestComplete" => {}
            Some(l) => return Err(l.clone()),
            None => return Err("async test never finished".into()),
        }
    }
    Ok(())
}

fn check(vm: &mut Vm, meta: &Meta, phase: &str, error: Option<Value>) -> Result<(), String> {
    match (&meta.negative, error) {
        (None, None) => Ok(()),
        (None, Some(e)) if e.is_uninit() => Err("timeout".into()),
        (None, Some(e)) => {
            // `Test262Error` is not an `Error`; show its message.
            let message = vm.get_str(e, "message").and_then(|m| vm.to_text(m));
            match (error_name(vm, e).as_str(), message) {
                ("Test262Error", Ok(m)) => Err(format!("Test262Error: {m}")),
                _ => Err(vm.describe_error(e)),
            }
        }
        (Some((p, ty)), None) => Err(format!("expected {ty} in phase {p}")),
        (Some((p, ty)), Some(e)) => {
            let name = error_name(vm, e);
            if name != *ty {
                Err(format!("expected {ty}, got {}", vm.describe_error(e)))
            } else if p == "parse" && phase != "parse" {
                Err(format!("{ty} raised at run time instead of when parsing"))
            } else {
                Ok(())
            }
        }
    }
}

type Slot = Mutex<Option<(Instant, Arc<AtomicBool>)>>;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "js") && !p.to_string_lossy().contains("_FIXTURE") {
            out.push(p);
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next().map(PathBuf::from) else {
        eprintln!("usage: test262 <checkout> [filter...] [--list] [--gc-stress] [--out file]");
        std::process::exit(2);
    };
    let (mut filters, mut list, mut stress, mut out) = (Vec::new(), false, false, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--list" => list = true,
            "--gc-stress" => stress = true,
            "--out" => out = args.next(),
            _ => filters.push(a),
        }
    }
    let mut files = Vec::new();
    for d in ["language", "built-ins"] {
        walk(&root.join("test").join(d), &mut files);
    }
    if filters.iter().any(|f| f.starts_with("staging") || f.starts_with("annexB") || f.starts_with("intl402")) {
        for d in ["staging", "annexB", "intl402"] {
            walk(&root.join("test").join(d), &mut files);
        }
    }
    let base = root.join("test");
    files.retain(|f| {
        let rel = f.strip_prefix(&base).unwrap_or(f).to_string_lossy();
        filters.is_empty() || filters.iter().any(|x| rel.starts_with(x.as_str()))
    });
    files.sort();
    let next = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let slots: Vec<Slot> = (0..threads).map(|_| Mutex::new(None)).collect();
    let done = AtomicBool::new(false);
    std::panic::set_hook(Box::new(|_| {}));
    let start = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                for slot in &slots {
                    if let Some((t, flag)) = &*slot.lock().unwrap() {
                        if t.elapsed() > Duration::from_secs(if stress { 60 } else { 10 }) {
                            flag.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
        });
        let workers: Vec<_> = slots
            .iter()
            .map(|slot| {
                let (files, next, skipped, failures, root) = (&files, &next, &skipped, &failures, &root);
                std::thread::Builder::new()
                    .stack_size(16 << 20)
                    .spawn_scoped(s, move || {
                        while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let text = String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned();
                            let meta = parse_meta(&text);
                            let skip = meta.flags.iter().any(|f| f == "noStrict" || f == "raw")
                                || meta.features.iter().any(|f| UNSUPPORTED.contains(&f.as_str()));
                            if skip {
                                skipped.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                run(root, path, &text, &meta, stress, slot)
                            }));
                            *slot.lock().unwrap() = None;
                            let error = match r {
                                Ok(Ok(())) => continue,
                                Ok(Err(e)) => e,
                                Err(p) => format!(
                                    "PANIC {}",
                                    p.downcast_ref::<String>()
                                        .cloned()
                                        .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                                        .unwrap_or_default()
                                ),
                            };
                            failures.lock().unwrap().push((path.clone(), error));
                        }
                    })
                    .expect("spawning a worker")
            })
            .collect();
        for w in workers {
            let _ = w.join();
        }
        done.store(true, Ordering::Relaxed);
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    let rel = |p: &Path| p.strip_prefix(&base).unwrap_or(p).to_string_lossy().into_owned();
    let lines: Vec<String> = failures
        .iter()
        .map(|(p, e)| format!("{}\t{}", rel(p), e.lines().next().unwrap_or("").chars().take(200).collect::<String>()))
        .collect();
    if let Some(o) = out {
        std::fs::write(o, lines.join("\n")).ok();
    }
    if list {
        for l in &lines {
            println!("{l}");
        }
    }
    let mut groups: BTreeMap<String, usize> = BTreeMap::new();
    for (p, _) in &failures {
        let r = rel(p);
        let g: Vec<&str> = r.split('/').take(3).collect();
        *groups.entry(g.join("/")).or_default() += 1;
    }
    if !list {
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|g| std::cmp::Reverse(g.1));
        for (g, n) in groups.iter().take(70) {
            println!("{n:6} {g}");
        }
    }
    let skipped = skipped.into_inner();
    let ran = files.len() - skipped;
    println!(
        "{} passed, {} failed, {skipped} skipped, {:.1}% in {:.1} s",
        ran - failures.len(),
        failures.len(),
        100.0 * (ran - failures.len()) as f64 / ran.max(1) as f64,
        start.elapsed().as_secs_f64()
    );
}
