//! Things that move by themselves, with a clock that does not wait. The other tests let time
//! pass by hand.

use std::time::{Duration, Instant};
use tinybrowser::{Button, Config, Event, Modifiers, PointerEvent, PointerKind, PointerPhase, View, Wait};

fn show(body: &str) -> View {
    let mut view = View::new(Config { width: 300, height: 300, scrollbars: false, ..Config::default() });
    let html = format!("<!DOCTYPE html><html lang=en><head><title>a</title></head><body>{body}</body></html>");
    view.load_html(&html, "about:blank");
    assert!(view.settle(Duration::from_secs(5)));
    view
}

fn number(view: &mut View, script: &str) -> f64 {
    view.eval(script).expect("no error").as_f64().expect("a number")
}

/// Runs a page like an application does and counts the pictures.
fn run(view: &mut View, time: u64) -> u32 {
    let (start, mut pictures) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_millis(time) {
        match view.run() {
            Wait::Frame => {
                view.frame();
                pictures += 1;
                std::thread::sleep(Duration::from_millis(4));
            }
            Wait::Until(d) => view.wait(d.min(Duration::from_millis(time))),
            Wait::Idle => view.wait(Duration::from_millis(20)),
        }
    }
    pictures
}

#[test]
fn fling() {
    let mut view = show("<div style='height:3000px'></div>");
    let touch = |view: &mut View, phase, y| {
        let kind = PointerKind::Touch;
        let (button, modifiers) = (Button::Left, Modifiers::default());
        view.pointer(&PointerEvent { phase, kind, x: 100.0, y, button, id: 0, pressure: 1.0, modifiers });
        run(view, 10);
    };
    touch(&mut view, PointerPhase::Down, 250.0);
    for i in 1..10 {
        touch(&mut view, PointerPhase::Move, 250.0 - 10.0 * i as f32);
    }
    touch(&mut view, PointerPhase::Up, 160.0);
    let before = number(&mut view, "scrollY");
    run(&mut view, 200);
    let after = number(&mut view, "scrollY");
    assert!(after > before + 30.0, "{before} {after}");
}

#[test]
fn caret() {
    let mut view = show("<input autofocus>");
    view.focus(true);
    run(&mut view, 100);
    // It blinks once or twice, and nothing else is drawn.
    let pictures = run(&mut view, 1100);
    assert!((1..=4).contains(&pictures), "{pictures}");
}

#[test]
fn promises() {
    let mut view = show("<p id=p>a</p>");
    let mut wait = |code: &str| view.eval_wait(code, Duration::from_millis(300)).map(|v| v.to_json());
    assert_eq!(wait("1 + 1"), Ok("2".into()));
    assert_eq!(wait("new Promise((r) => setTimeout(r, 20, [1, 'a']))"), Ok("[1,\"a\"]".into()));
    assert_eq!(wait("new Promise((r) => requestAnimationFrame(() => r(3)))"), Ok("3".into()));
    assert_eq!(
        wait("(async () => { await null; throw new RangeError('no') })()").unwrap_err().lines().next(),
        Some("RangeError: no")
    );
    assert!(wait("new Promise(() => {})").unwrap_err().contains("outcome"));
    assert!(wait("missing()").unwrap_err().contains("missing is not defined"));
    // Only failures that nobody has asked for are told as such.
    assert_eq!(view.take_events().iter().filter(|e| matches!(e, Event::Console { .. })).count(), 0);
}

#[test]
fn settling_with_endless_movement() {
    let mut view = show(
        "<style>@keyframes a { to { transform: rotate(360deg) } } p { animation: a 1s linear infinite }</style><p>a</p>",
    );
    let start = Instant::now();
    assert!(view.settle(Duration::from_secs(20)));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn animation() {
    let mut view = show(
        "<style>@keyframes a { to { transform: translateX(100px) } } p { animation: a 300ms linear forwards }</style>\
         <p id=p>a</p><script>let ended = 0, steps = 0; p.onanimationend = () => ended++;\
         (function step() { if (++steps < 20) requestAnimationFrame(step) })()</script>",
    );
    run(&mut view, 400);
    assert_eq!(number(&mut view, "ended"), 1.0);
    assert_eq!(number(&mut view, "steps"), 20.0);
    assert_eq!(run(&mut view, 100), 0);
}

/// A keyboard on the screen takes space from the page.
#[test]
fn field_stays_visible() {
    let config = Config { width: 300, height: 300, touch: true, ..Config::default() };
    let mut view = View::new(config);
    view.load_html(
        "<!DOCTYPE html><p style='height:200px'>a</p><input id=i><p style='height:900px'>b</p>",
        "about:blank",
    );
    assert!(view.settle(Duration::from_secs(5)));
    view.focus(true);
    view.eval("i.focus()").expect("no error");
    view.settle(Duration::from_secs(1));
    assert_eq!(number(&mut view, "scrollY"), 0.0);
    view.resize(300, 120, 1.0);
    view.settle(Duration::from_secs(1));
    let bottom = number(&mut view, "i.getBoundingClientRect().bottom");
    assert!(bottom <= 120.5 && bottom > 60.0, "{bottom}");
}

/// Runs something on a thread with as little stack as those of Java or the main thread of iOS
/// and Windows have.
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(1 << 20).spawn(f).expect("a thread").join().expect("no panic");
}

#[test]
fn deep_pages_on_small_stacks() {
    on_small_stack(|| {
        for kind in ["div", "span", "b", "ul", "table><tr><td"] {
            let last = kind.split(['>', '<']).next().unwrap_or(kind);
            let n = if last == "table" { 300 } else { 3000 };
            let html = format!("<{kind}>").repeat(n) + "text";
            let mut view = show(&html);
            view.frame();
            number(&mut view, "document.body.textContent.length");
            number(&mut view, "document.documentElement.outerHTML.length");
            view.eval("document.body.cloneNode(true).normalize(); document.body.innerHTML = ''").expect("no error");
            view.settle(Duration::from_secs(1));
        }
    });
}

#[test]
fn deep_scripts_on_small_stacks() {
    on_small_stack(|| {
        let mut view = show("<p>a</p>");
        let mut run = |code: &str| view.eval(code).map(|v| v.to_json()).unwrap_or_else(|e| e.to_string());
        for code in [
            "(function f() { return f() + 1 })()",
            "(function f() { return [1].map(f) })()",
            "const o = { get a() { return this.a } }; o.a",
            "const p = new Proxy({}, { get: (t, k, r) => r[k] }); p.a",
            "const s = { toString() { return `${this}` } }; `${s}`",
            "JSON.parse('['.repeat(1e5) + ']'.repeat(1e5))",
            "let a = []; for (let i = 0; i < 1e5; i++) a = [a]; JSON.stringify(a)",
            "let b = []; for (let i = 0; i < 1e5; i++) b = [b]; structuredClone(b)",
            "let c = []; for (let i = 0; i < 1e5; i++) c = [c]; c.flat(Infinity).length",
            "let d = []; for (let i = 0; i < 1e5; i++) d = [d]; String(d).length",
            "let e = {}; for (let i = 0; i < 1e5; i++) e = { e }; console.log(e); host.postMessage(e)",
            "let l = []; l[0] = l; l.flat(Infinity)",
            "let m = null; for (let i = 0; i < 1e6; i++) m = { m }; m = 0",
            "let r = ''; for (let i = 0; i < 1e6; i++) r = 'a' + r + 'b'; r.charCodeAt(7)",
            "let q = Promise.resolve(); for (let i = 0; i < 1e5; i++) { const o = q; q = new Promise((r) => r(o)) }",
            "let f = function () {}; for (let i = 0; i < 1e5; i++) f = f.bind(null); f()",
            "new f()",
            "({}) instanceof f",
            "let g = {}; for (let i = 0; i < 1e5; i++) g = Object.create(g); g.missing; g instanceof Array",
            "let h = {}; for (let i = 0; i < 1e5; i++) h = new Proxy(h, {}); h.missing",
            "eval('('.repeat(1e5))",
            "eval('1' + '+1'.repeat(1e5))",
            "eval('[' .repeat(1e5))",
            "eval('a=>'.repeat(1e5) + '1')",
            "new RegExp('(?:'.repeat(1e5) + ')'.repeat(1e5))",
            "/(a*)*b/.test('a'.repeat(1e5))",
            "document.body.dispatchEvent(new Event('a')); document.body.addEventListener('b', function f() { document.body.dispatchEvent(new Event('b')) }); document.body.dispatchEvent(new Event('b'))",
            "eval('1' + '**1'.repeat(1e5))",
            "eval('x' + '.x'.repeat(1e5))",
            "eval('x' + '?.x'.repeat(1e5))",
            "eval('x=>{'.repeat(1e4) + '}'.repeat(1e4))",
            "eval('if(1);else '.repeat(1e5) + ';')",
            "eval('!'.repeat(1e5) + '1')",
            "eval('`${'.repeat(1e5))",
            "eval('var a' + ',a'.repeat(1e5))",
            "eval('1' + ',1'.repeat(1e5))",
            "eval('1' + '&&1'.repeat(1e5))",
            "eval('1' + '?1:1'.repeat(1e5))",
            "document.body.innerHTML = '<p>'; let t = document.body; for (let i = 0; i < 2e4; i++) { const n = document.createElement('i'); t.append(n); t = n } document.body.querySelectorAll('i i i').length",
            "document.body.textContent.length + new XMLSerializer().serializeToString(document.body).length",
            "document.body.style.setProperty('--a', '('.repeat(1e5)); document.body.style.width = 'calc('.repeat(1e4) + '1px' + ')'.repeat(1e4)",
            "document.querySelector(':not('.repeat(1e4) + 'a' + ')'.repeat(1e4))",
            "document.body.style.cssText = '--b: ' + '{'.repeat(1e4); document.body.innerHTML = '<style>' + 'a{'.repeat(1e4) + '</style>'",
            "document.body.innerHTML = '<svg>' + '<g>'.repeat(1e4) + '<path d=\"M0 0\"/>'",
            "class A { constructor() { new A() } } new A()",
            "[3, 2, 1].sort(function f() { return [3, 2, 1].sort(f) })",
            "'a'.replace(/a/, function f() { return 'a'.replace(/a/, f) })",
        ] {
            println!("{code}: {}", run(code).chars().take(80).collect::<String>());
            assert_eq!(run("1 + 1"), "2");
        }
    });
}
