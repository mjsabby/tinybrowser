//! Opens windows on an X server without a screen. Skipped where there is none.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tb_x11::{Options, Window};
use tinybrowser::{Config, Event};

struct Server {
    process: Child,
    display: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.process.kill());
        drop(self.process.wait());
    }
}

fn server() -> Option<Server> {
    use std::io::Read;
    let mut c = Command::new("Xvfb");
    c.args(["-displayfd", "1", "-screen", "0", "800x600x24", "-noreset", "-nolisten", "tcp"]);
    let mut process = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut number = String::new();
    let mut out = process.stdout.take()?;
    let mut b = [0];
    while out.read(&mut b).ok()? == 1 && b[0] != b'\n' {
        number.push(b[0] as char);
    }
    Some(Server { process, display: format!(":{number}") })
}

fn window(s: &Server, body: &str) -> Window {
    let config = Config { scrollbars: false, ..Config::default() };
    let display = Some(s.display.clone());
    let mut w =
        Window::new(Options { width: 300, height: 200, display, config, ..Options::default() }).expect("a window");
    let html = format!(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>Tést</title>\
         <style>body{{margin:0}} body>*{{position:absolute;left:0}}</style></head><body>{body}</body></html>"
    );
    w.view().load_html(&html, "about:blank");
    run(&mut w, 150);
    w
}

fn run(w: &mut Window, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end && w.is_open() {
        w.step(Duration::from_millis(5), &mut |_, e| Some(e));
    }
}

/// Runs a program while the window goes on.
fn with(w: &mut Window, s: &Server, program: &str, args: &[&str]) -> Vec<u8> {
    let (program, args) = (program.to_string(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    let display = s.display.clone();
    let work = std::thread::spawn(move || {
        Command::new(program)
            .args(args)
            .env("DISPLAY", display)
            .env("LC_ALL", "C.UTF-8")
            .output()
            .expect("the program runs")
            .stdout
    });
    while !work.is_finished() {
        run(w, 5);
    }
    run(w, 50);
    work.join().expect("no panic")
}

fn text(w: &mut Window, script: &str) -> String {
    let v = w.view().eval(script).expect("no error");
    v.as_str().map_or_else(|| v.to_json(), |s| s.to_string())
}

#[test]
fn mouse_and_keys() {
    let (Some(s), Ok(_)) = (server(), Command::new("xdotool").arg("version").output()) else {
        println!("skipped: this needs Xvfb and xdotool");
        return;
    };
    let mut w = window(
        &s,
        "<div id=d style='top:0;width:100px;height:50px;background:#f80;cursor:pointer'></div>\
         <input id=i style='top:60px;width:200px;height:30px'><div style='top:1000px'>end</div>\
         <script>var log = [];\
         for (const k of ['mousedown', 'click', 'contextmenu', 'dblclick', 'mouseleave'])\
             d.addEventListener(k, (e) => log.push(k + e.button + '@' + e.clientX + ',' + e.clientY));\
         i.addEventListener('keydown', (e) => log.push(e.key + '/' + e.code + (e.repeat ? '!' : '')));</script>",
    );
    let id = w.id().to_string();
    let picture = |w: &mut Window| with(w, &s, "import", &["-window", &id, "-depth", "8", "rgba:-"]);
    let pixel = |p: &[u8], x: usize, y: usize| p.get((y * 300 + x) * 4..).map_or([0; 3], |p| [p[0], p[1], p[2]]);
    let has_import = Command::new("import").arg("-version").output().is_ok();
    if has_import {
        let p = picture(&mut w);
        assert_eq!(p.len(), 300 * 200 * 4);
        assert_eq!((pixel(&p, 10, 10), pixel(&p, 150, 10)), ([0xff, 0x88, 0], [255; 3]));
    }
    assert_eq!(with(&mut w, &s, "xdotool", &["getwindowname", &id]), "Tést\n".as_bytes());

    let tool = |w: &mut Window, line: &str| {
        with(w, &s, "xdotool", &line.split(' ').collect::<Vec<_>>());
    };
    tool(&mut w, "mousemove 20 30 click 1");
    tool(&mut w, "mousemove 25 30 click 3");
    tool(&mut w, "mousemove 250 30");
    assert_eq!(
        text(&mut w, "log.splice(0).join(' ')"),
        "mousedown0@20,30 click0@20,30 mousedown2@25,30 contextmenu2@25,30 mouseleave0@250,30"
    );
    tool(&mut w, "mousemove 50 75 click 1");
    // Without a window manager, somebody has to give the focus.
    tool(&mut w, &format!("windowfocus {id}"));
    // Some of these are not on the keyboard, so that it is changed for a moment.
    tool(&mut w, "type --delay 100 aB1ä€");
    assert_eq!(text(&mut w, "i.value"), "aB1ä€");
    tool(&mut w, "key Left BackSpace Home shift+End");
    assert_eq!(text(&mut w, "i.value + i.selectionStart + i.selectionEnd"), "aB1€04");
    tool(&mut w, "key ctrl+x");
    assert_eq!(text(&mut w, "i.value"), "");
    tool(&mut w, "key ctrl+v");
    assert_eq!(text(&mut w, "i.value"), "aB1€");
    let keys = text(&mut w, "log.splice(0).join(' ')");
    assert!(
        keys.contains("a/KeyA") && keys.contains("Backspace/Backspace Home/Home Shift/ShiftLeft End/End"),
        "{keys}"
    );
    tool(&mut w, "mousemove 250 150 click 5");
    run(&mut w, 400);
    assert_eq!(text(&mut w, "scrollY"), "53");

    if has_import {
        tool(&mut w, &format!("windowsize {id} 400 300"));
        run(&mut w, 100);
        assert_eq!(text(&mut w, "innerWidth + ' ' + innerHeight"), "400 300");
        w.view().eval("scrollTo(0, 0); document.documentElement.style.background = '#00f'").expect("no error");
        run(&mut w, 100);
        let p = with(&mut w, &s, "import", &["-window", &id, "-depth", "8", "rgba:-"]);
        assert_eq!(p.len(), 400 * 300 * 4);
        assert_eq!(p[(290 * 400 + 390) * 4..][..3], [0, 0, 255]);
        assert_eq!(p[(10 * 400 + 10) * 4..][..3], [0xff, 0x88, 0]);
    }
}

#[test]
fn copying_between_windows() {
    let Some(s) = server() else {
        println!("skipped: this needs Xvfb");
        return;
    };
    let page = "<textarea id=a></textarea>";
    let (mut from, mut to) = (window(&s, page), window(&s, page));
    // The second one is longer than what fits into one request.
    for (value, count) in [("'kopiert ✓'", 1), ("'0123456789✓\\n'.repeat(150000)", 150_000)] {
        from.view().eval(&format!("a.value = {value}; a.select(); document.execCommand('copy')")).expect("no error");
        run(&mut from, 20);
        to.view().eval("a.value = ''; a.focus()").expect("no error");
        let control = tinybrowser::Modifiers { control: true, ..Default::default() };
        let key =
            tinybrowser::Key { key: "v".into(), code: "KeyV".into(), down: true, repeat: false, modifiers: control };
        to.view().key(&key);
        let start = Instant::now();
        while text(&mut to, "a.value.length") == "0" && start.elapsed() < Duration::from_secs(10) {
            to.step(Duration::from_millis(2), &mut |_, e| Some(e));
            from.step(Duration::from_millis(2), &mut |_, e| Some(e));
        }
        let expected = text(&mut from, "a.value.length");
        assert_eq!(text(&mut to, "a.value.length"), expected, "{count}");
        assert_eq!(text(&mut to, "a.value.slice(-8)"), text(&mut from, "a.value.slice(-8)"));
    }
}

#[test]
fn closing() {
    let Some(s) = server() else { return };
    let mut w = window(&s, "a");
    let mut events = 0;
    w.view().eval("close()").expect("no error");
    w.run(|_, e| {
        events += matches!(e, Event::Close) as u32;
        Some(e)
    });
    assert_eq!(events, 1);
    let refused = Window::new(Options { display: Some(":987".into()), ..Options::default() });
    assert!(refused.is_err());
    // A window ends when its server does.
    let mut w = window(&s, "a");
    drop(s);
    w.run(|_, e| Some(e));
}
