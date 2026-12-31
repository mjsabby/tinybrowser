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
