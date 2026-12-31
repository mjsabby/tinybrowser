//! Uses a page as the lines of a file tell it to, and collects what the page says. The same
//! files are used to record what Chromium does (`tests/record.js`).

use std::path::Path;
use std::time::Duration;
use tinybrowser::{Button, Config, Event, Key, Modifiers, Network, PointerEvent, PointerPhase, Url, Value, View, Wait};

pub struct Driver {
    pub view: View,
    pub out: Vec<String>,
    at: (f32, f32),
    fingers: Vec<(i32, (f32, f32))>,
    keys: Modifiers,
    clipboard: String,
}

impl Driver {
    pub fn new(page: &Path) -> Driver {
        let config = Config {
            width: 800,
            height: 600,
            scrollbars: false,
            manual_time: true,
            loader: std::sync::Arc::new(Network::with_files()),
            ..Config::default()
        };
        let mut view = View::new(config);
        let page = std::path::absolute(page).expect("a path");
        view.load_url(&Url::from_file_path(&page).expect("a path").to_string());
        view.settle(Duration::from_secs(20));
        let mut d = Driver {
            view,
            out: Vec::new(),
            at: (0.0, 0.0),
            fingers: Vec::new(),
            keys: Modifiers::default(),
            clipboard: String::new(),
        };
        d.pass(50.0);
        if !page.to_string_lossy().contains("touch") {
            d.mouse(PointerPhase::Move, Button::Left);
        }
        d.pass(50.0);
        d.out.retain(|l| !l.starts_with("pointermove") && !l.starts_with("mousemove"));
        d
    }

    /// Lets some time pass.
    pub fn pass(&mut self, ms: f64) {
        let mut left = ms;
        while left > 0.0 {
            self.view.advance(left.min(16.0));
            left -= 16.0;
            for _ in 0..4 {
                if self.view.run() == Wait::Frame {
                    self.view.frame();
                }
            }
            self.collect();
        }
    }

    fn collect(&mut self) {
        for e in self.view.take_events() {
            match e {
                Event::Console { text, .. } => self.out.push(text),
                Event::Alert(text) => self.out.push(format!("dialog: {text}")),
                Event::ChooseFiles { multiple, .. } => self.out.push(format!("chooser {multiple}")),
                Event::Copy(text) => self.clipboard = text,
                Event::Paste => {
                    let text = self.clipboard.clone();
                    self.view.paste(&text);
                    self.collect();
                }
                Event::Navigate { url, new_window } => self.out.push(format!("navigate {url} {new_window}")),
                _ => {}
            }
        }
    }

    fn place(&mut self, a: &[&str]) -> (f32, f32) {
        let number = |s: &str| s.parse::<f32>().unwrap_or_else(|_| panic!("{s} is not a number"));
        if a[0].starts_with(|c: char| c.is_ascii_digit() || c == '-') {
            return (number(a[0]), number(a[1]));
        }
        let code = format!(
            "(() => {{ const r = document.querySelector({:?}).getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; }})()",
            a[0]
        );
        let v = self.view.eval(&code).expect("finds the element");
        let Value::List(r) = v else { panic!("no rectangle") };
        let r: Vec<f32> = r.iter().map(|v| v.as_f64().expect("a number") as f32).collect();
        if a.len() > 1 {
            (r[0] + number(a[1]), r[1] + number(a[2]))
        } else {
            ((r[0] + r[2] / 2.0).floor(), (r[1] + r[3] / 2.0).floor())
        }
    }

    fn mouse(&mut self, phase: PointerPhase, button: Button) {
        let e = PointerEvent { button, modifiers: self.keys, ..PointerEvent::mouse(phase, self.at.0, self.at.1) };
        self.view.pointer(&e);
        self.collect();
    }

    fn go(&mut self, a: &[&str]) {
        self.at = self.place(a);
        self.mouse(PointerPhase::Move, Button::Left);
    }

    fn click(&mut self) {
        self.mouse(PointerPhase::Down, Button::Left);
        self.mouse(PointerPhase::Up, Button::Left);
    }

    /// A key goes down, with the text that it makes.
    fn hold(&mut self, name: &str) {
        let (key, code) = named(name, self.keys.shift);
        match &key[..] {
            "Shift" => self.keys.shift = true,
            "Control" => self.keys.control = true,
            "Alt" => self.keys.alt = true,
            "Meta" => self.keys.meta = true,
            _ => {}
        }
        self.view.key(&Key::down(&key, &code, self.keys));
        self.collect();
        if key.chars().count() == 1 && !self.keys.control && !self.keys.alt && !self.keys.meta {
            self.view.text(&key);
            self.collect();
        }
    }

    fn release(&mut self, name: &str) {
        let (key, code) = named(name, self.keys.shift);
        match &key[..] {
            "Shift" => self.keys.shift = false,
            "Control" => self.keys.control = false,
            "Alt" => self.keys.alt = false,
            "Meta" => self.keys.meta = false,
            _ => {}
        }
        self.view.key(&Key::up(&key, &code, self.keys));
        self.collect();
    }

    fn press(&mut self, names: &str) {
        let mut all: Vec<&str> = names.split('+').collect();
        if names.ends_with("++") || names == "+" {
            all.retain(|n| !n.is_empty());
            all.push("+");
        }
        for n in &all {
            self.hold(n);
        }
        for n in all.iter().rev() {
            self.release(n);
        }
    }

    pub fn run(&mut self, line: &str) {
        let line = line.trim();
        let mut words = line.split(' ');
        let what = words.next().unwrap_or("");
        let a: Vec<&str> = words.collect();
        if what.is_empty() || what == "//" {
            return;
        }
        self.out.push(format!("> {line}"));
        let button = |a: &[&str]| match a.first() {
            Some(&"right") => Button::Right,
            Some(&"middle") => Button::Middle,
            _ => Button::Left,
        };
        match what {
            "move" => self.go(&a),
            "down" => self.mouse(PointerPhase::Down, button(&a)),
            "up" => self.mouse(PointerPhase::Up, button(&a)),
            "click" | "double" | "triple" => {
                self.go(&a);
                // Not together with what was before.
                self.view.advance(600.0);
                for _ in 0..["click", "double", "triple"].iter().position(|w| *w == what).unwrap_or(0) + 1 {
                    self.click();
                }
            }
            "wheel" => {
                let by = (a[0].parse().expect("a number"), a[1].parse().expect("a number"));
                self.view.wheel(self.at.0, self.at.1, by.0, by.1, self.keys);
                self.collect();
            }
            "key" => self.press(a[0]),
            "hold" => self.hold(a[0]),
            "release" => self.release(a[0]),
            "type" => {
                for c in line[5..].chars() {
                    self.hold(&c.to_string());
                    self.release(&c.to_string());
                }
            }
            "wait" => self.pass(a[0].parse().expect("a number")),
            "eval" => {
                if let Err(e) = self.view.eval(&line[5..]) {
                    self.out.push(format!("error: {e}"));
                }
            }
            "touch" => {
                let id = a[0].parse().expect("a number");
                let phase = match a[1] {
                    "down" => PointerPhase::Down,
                    "move" => PointerPhase::Move,
                    _ => PointerPhase::Up,
                };
                let old = self.fingers.iter().find(|f| f.0 == id).map(|f| f.1);
                let at = if phase == PointerPhase::Up { old.expect("a finger") } else { self.place(&a[2..]) };
                self.fingers.retain(|f| f.0 != id);
                if phase != PointerPhase::Up {
                    self.fingers.push((id, at));
                }
                self.view.pointer(&PointerEvent::touch(id, phase, at.0, at.1));
            }
            _ => panic!("unknown action {what}"),
        }
        self.pass(if what == "wheel" { 400.0 } else { 40.0 });
    }

    pub fn run_all(&mut self, lines: &str) {
        for l in lines.lines() {
            self.run(l);
        }
    }
}

/// The meaning of a key and its place on a keyboard from the USA.
fn named(name: &str, shift: bool) -> (String, String) {
    const SIGNS: &[(&str, &str)] = &[
        ("-_", "Minus"),
        ("=+", "Equal"),
        (",<", "Comma"),
        (".>", "Period"),
        ("/?", "Slash"),
        (";:", "Semicolon"),
        ("'\"", "Quote"),
        ("[{", "BracketLeft"),
        ("]}", "BracketRight"),
        ("\\|", "Backslash"),
        ("`~", "Backquote"),
    ];
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(' '), None) => (" ".into(), "Space".into()),
        (Some(c), None) if c.is_ascii_alphabetic() => {
            let key = if shift { c.to_ascii_uppercase() } else { c };
            (key.to_string(), format!("Key{}", c.to_ascii_uppercase()))
        }
        (Some(c), None) if c.is_ascii_digit() => (c.to_string(), format!("Digit{c}")),
        (Some(c), None) => {
            let code = SIGNS.iter().find(|s| s.0.contains(c)).map_or("", |s| s.1);
            (c.to_string(), code.into())
        }
        _ => match name {
            "Space" => (" ".into(), "Space".into()),
            "Shift" | "Control" | "Alt" | "Meta" => (name.into(), format!("{name}Left")),
            _ => (name.into(), name.into()),
        },
    }
}
