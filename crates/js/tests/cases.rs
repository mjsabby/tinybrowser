//! Runs the scripts in `tests/cases` and compares what they print with what
//! Node.js printed (see `tests/cases/record.sh`).

use std::any::Any;
use std::path::Path;
use tb_js::{Args, Host, JsResult, LogLevel, Root, TimeZone, Value, Vm};

/// Timers run in order of their due time, without waiting.
#[derive(Default)]
struct Recorder {
    out: String,
    clock: f64,
    timers: Vec<(f64, u32, Root, Vec<Root>, Option<f64>)>,
    next: u32,
}

impl Host for Recorder {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn console(&mut self, _: LogLevel, text: &str) {
        self.out.push_str(text);
        self.out.push('\n');
    }
    fn now(&self) -> f64 {
        self.clock
    }
}

fn recorder(vm: &mut Vm) -> &mut Recorder {
    vm.host.as_any().downcast_mut().expect("the host is a Recorder")
}

fn add_timer(vm: &mut Vm, a: Args, repeat: bool) -> JsResult<Value> {
    let (f, delay) = (a.get(vm, 0), a.get(vm, 1));
    let delay = vm.to_num(delay)?.max(1.0);
    let f = vm.root(f);
    let args = a.collect(vm, 2).into_iter().map(|v| vm.root(v)).collect();
    let r = recorder(vm);
    r.next += 1;
    let (id, due) = (r.next, r.clock + delay);
    r.timers.push((due, id, f, args, repeat.then_some(delay)));
    Ok(Value::num(id as f64))
}

fn clear_timer(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let id = a.get(vm, 0);
    let id = vm.to_num(id)? as u32;
    recorder(vm).timers.retain(|t| t.1 != id);
    Ok(Value::UNDEFINED)
}

fn run(name: &str, text: &str, stress: bool) -> String {
    let mut vm = Vm::new(Box::new(Recorder::default()));
    // These two allocate a lot; a collection at every step would take minutes.
    vm.gc_stress = if !stress { 0 } else { if ["data", "engine"].contains(&name) { 997 } else { 1 } };
    vm.set_memory_limit(200 << 20);
    let zone = if name.starts_with("dates_") { "America/New_York" } else { "UTC" };
    vm.set_timezone(TimeZone::load(zone).unwrap_or_else(|| panic!("no data for time zone {zone}")));
    vm.set_global_fn("setTimeout", 2, |vm, a| add_timer(vm, a, false));
    vm.set_global_fn("setInterval", 2, |vm, a| add_timer(vm, a, true));
    vm.set_global_fn("clearTimeout", 1, clear_timer);
    vm.set_global_fn("clearInterval", 1, clear_timer);
    let mut failures = Vec::new();
    if let Err(t) = vm.run_script(name, text) {
        failures.push(t.0);
    }
    loop {
        if let Err(t) = vm.run_jobs() {
            failures.push(t.0);
        }
        failures.extend(vm.take_uncaught());
        for f in std::mem::take(&mut failures) {
            let text = vm.describe_error(f);
            recorder(&mut vm).out.push_str(&format!("Uncaught {text}\n"));
        }
        let r = recorder(&mut vm);
        let Some(i) = (0..r.timers.len()).min_by(|&a, &b| {
            let key = |i: usize| (r.timers[i].0, r.timers[i].1);
            key(a).partial_cmp(&key(b)).expect("times are numbers")
        }) else {
            return std::mem::take(&mut r.out);
        };
        let (due, id, f, args, every) = r.timers.remove(i);
        r.clock = due;
        let list: Vec<Value> = args.iter().map(Root::get).collect();
        let f_value = f.get();
        if let Some(e) = every {
            r.timers.push((due + e, id, f, args, every));
        }
        if let Err(t) = vm.call_open(f_value, Value::UNDEFINED, &list) {
            failures.push(t.0);
        }
    }
}

fn check(name: &str, stress: bool) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let read = |ext: &str| {
        let path = dir.join(name).with_extension(ext);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let (text, want) = (read("js"), read("out"));
    let got = run(name, &text, stress);
    for (i, (g, w)) in got.lines().zip(want.lines()).enumerate() {
        assert_eq!(g, w, "{name}, line {} of the output", i + 1);
    }
    assert_eq!(got.lines().count(), want.lines().count(), "{name}: number of lines printed");
}

macro_rules! cases {
    ($($name:ident)*) => {
        mod plain { $(#[test] fn $name() { super::check(stringify!($name), false); })* }
        /// Collecting garbage at every opportunity shows handles nobody protects.
        mod stressed { $(#[test] fn $name() { super::check(stringify!($name), true); })* }
        #[test]
        fn nothing_is_left_out() {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
            for e in std::fs::read_dir(dir).expect("the directory exists") {
                let name = e.expect("a readable entry").file_name().into_string().expect("a plain name");
                if let Some(n) = name.strip_suffix(".js") {
                    assert!([$(stringify!($name)),*].contains(&n), "{name} is not listed in cases.rs");
                }
            }
        }
    };
}

cases! { language classes generators_async builtins data regexp dates_intl dates_zones engine }

/// Nothing goes wrong if they are not, but everything takes longer.
#[test]
fn shortcuts_are_taken() {
    let mut vm = Vm::new(Box::new(Recorder::default()));
    assert!(vm.intrinsics_intact());
    // Further properties of prototypes do not matter, other iterators do.
    assert!(vm.eval("a", "class A { *[Symbol.iterator]() {} }; Array.prototype.last = 1;").is_ok());
    assert!(vm.intrinsics_intact());
    let changes = [
        ("Array.prototype[Symbol.iterator]", "function* () {}"),
        ("[][Symbol.iterator]().__proto__.next", "() => ({ done: true })"),
        ("Set.prototype[Symbol.iterator]", "Set.prototype.entries"),
        ("Date.prototype.valueOf", "() => 1"),
    ];
    for (what, with) in changes {
        // Twice, since the second time is remembered.
        for _ in 0..2 {
            assert!(
                vm.eval("b", &format!("(() => {{ const p = {what}; {what} = {with}; globalThis.old = p }})()")).is_ok()
            );
            assert!(!vm.intrinsics_intact(), "{what}");
            assert!(vm.eval("c", &format!("{what} = old")).is_ok());
            assert!(vm.intrinsics_intact(), "{what}");
        }
    }
}
