//! What Java can ask a view for. Each request is a list that begins with its name.
#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Duration;
use tinybrowser::{
    Answer, Button, Color, Config, Event, File, IRect, Key, Loader, Modifiers, PointerEvent, PointerKind, PointerPhase,
    Value, View, Wait,
};

/// The items of a request.
pub struct Request<'a>(pub &'a [Value]);

impl<'a> Request<'a> {
    fn text(&self, i: usize) -> &'a str {
        self.0.get(i).and_then(|v| v.as_str()).unwrap_or("")
    }
    fn number(&self, i: usize) -> f64 {
        self.0.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
    }
    fn float(&self, i: usize) -> f32 {
        self.number(i) as f32
    }
    fn is(&self, i: usize) -> bool {
        self.0.get(i).and_then(|v| v.as_bool()).unwrap_or(false)
    }
    fn modifiers(&self, i: usize) -> Modifiers {
        let bits = self.number(i) as u32;
        Modifiers { shift: bits & 1 != 0, control: bits & 2 != 0, alt: bits & 4 != 0, meta: bits & 8 != 0 }
    }
}

/// Functions for scripts that are written in Java, by their number.
pub trait Functions {
    /// Calls one and returns what it gives. With an `answer` the result comes later.
    fn call(&self, function: i32, arguments: Value, answer: Option<Answer>) -> Result<Value, String>;
}

/// The settings of a view from a map; what is missing keeps its default.
pub fn config(v: &Value, loader: Arc<dyn Loader>, wake: Arc<dyn Fn() + Send + Sync>) -> Config {
    let d = Config::default();
    let number = |name| v.get(name).and_then(|v| v.as_f64());
    let is = |name, or| v.get(name).and_then(|v| v.as_bool()).unwrap_or(or);
    let text = |name| v.get(name).and_then(|v| v.as_str()).map(|s| s.to_string());
    let list = |name| v.get(name).and_then(|v| v.as_list()).unwrap_or(&[]);
    let area: Vec<f32> = list("safeArea").iter().filter_map(|v| v.as_f64()).map(|v| v as f32).collect();
    let font = |f: &Value| match f.as_list()? {
        [Value::Text(name), Value::Bytes(data)] => Some((name.clone(), data.clone())),
        _ => None,
    };
    let [a, r, g, b] = (number("background").unwrap_or(-1.0) as i64 as u32).to_be_bytes();
    let screen = number("screenWidth").zip(number("screenHeight")).filter(|s| s.0 > 0.0 && s.1 > 0.0);
    Config {
        width: number("width").map_or(d.width, |v| v as u32),
        height: number("height").map_or(d.height, |v| v as u32),
        scale: number("scale").map_or(d.scale, |v| v as f32),
        screen: screen.map(|(w, h)| (w as u32, h as u32)),
        loader,
        dark: is("dark", d.dark),
        reduced_motion: is("reducedMotion", d.reduced_motion),
        touch: is("touch", d.touch),
        safe_area: area.try_into().unwrap_or(d.safe_area),
        language: text("language").unwrap_or(d.language),
        timezone: text("timezone"),
        background: Color::rgba8(r, g, b, a),
        fonts: list("fonts").iter().filter_map(font).collect(),
        memory_limit: number("memoryLimit").map(|v| v as usize).filter(|v| *v > 0),
        threads: number("threads").map(|v| v as usize).filter(|v| *v > 0).unwrap_or(d.threads),
        manual_time: is("manualTime", d.manual_time),
        wake: Some(wake),
        storage: text("storage").map(|s| s.into()),
        follow_links: is("followLinks", d.follow_links),
        scrollbars: is("scrollbars", d.scrollbars),
    }
}

/// Does what Java wants from a view.
pub fn run(view: &mut View, request: &[Value], functions: impl Functions + 'static) -> Value {
    let r = Request(request);
    let time = |ms: f64| Duration::try_from_secs_f64((ms / 1000.0).max(0.0)).unwrap_or(Duration::from_secs(1 << 30));
    match r.text(0) {
        "loadHtml" => view.load_html(r.text(1), r.text(2)),
        "loadUrl" => view.load_url(r.text(1)),
        "reload" => view.reload(),
        "go" => return view.go(r.number(1) as isize).into(),
        "canGo" => return view.can_go(r.number(1) as isize).into(),
        "url" => return view.url().into(),
        "title" => return view.title().into(),
        "run" => {
            return match view.run() {
                Wait::Frame => -1.0,
                Wait::Idle => -2.0,
                Wait::Until(t) => t.as_secs_f64() * 1000.0,
            }
            .into();
        }
        "settle" => return view.settle(time(r.number(1))).into(),
        "advance" => view.advance(r.number(1)),
        "frame" => {
            let flat = |a: &IRect| [a.x0, a.y0, a.x1, a.y1];
            return Value::Ints(view.frame().iter().flat_map(flat).collect());
        }
        "resize" => view.resize(r.number(1) as u32, r.number(2) as u32, r.float(3)),
        "invalidate" => view.invalidate(),
        "dark" => view.set_dark(r.is(1)),
        "reducedMotion" => view.set_reduced_motion(r.is(1)),
        "safeArea" => view.set_safe_area([r.float(1), r.float(2), r.float(3), r.float(4)]),
        "pointer" => {
            let e = PointerEvent {
                phase: match r.number(1) as i32 {
                    1 => PointerPhase::Down,
                    2 => PointerPhase::Up,
                    3 => PointerPhase::Cancel,
                    4 => PointerPhase::Leave,
                    _ => PointerPhase::Move,
                },
                kind: match r.number(2) as i32 {
                    1 => PointerKind::Touch,
                    2 => PointerKind::Pen,
                    _ => PointerKind::Mouse,
                },
                x: r.float(3),
                y: r.float(4),
                button: match r.number(5) as i32 {
                    1 => Button::Middle,
                    2 => Button::Right,
                    3 => Button::Back,
                    4 => Button::Forward,
                    _ => Button::Left,
                },
                id: r.number(6) as i32,
                pressure: r.float(7),
                modifiers: r.modifiers(8),
            };
            return view.pointer(&e).into();
        }
        "wheel" => return view.wheel(r.float(1), r.float(2), r.float(3), r.float(4), r.modifiers(5)).into(),
        "key" => {
            let (key, code) = (r.text(1).into(), r.text(2).into());
            let k = Key { key, code, down: r.is(3), repeat: r.is(4), modifiers: r.modifiers(5) };
            return view.key(&k).into();
        }
        "text" => view.text(r.text(1)),
        "compose" => {
            let selected = (r.number(2) >= 0.0).then_some((r.number(2) as usize, r.number(3) as usize));
            view.compose(r.text(1), selected);
        }
        "paste" => view.paste(r.text(1)),
        "chooseFiles" => {
            let file = |f: &Value| {
                let f = Request(f.as_list()?);
                let Some(Value::Bytes(bytes)) = f.0.get(2) else { return None };
                let (name, kind) = (f.text(0).into(), f.text(1).into());
                Some(File { name, kind, bytes: bytes[..].into(), modified: f.number(3) })
            };
            view.choose_files(request.iter().skip(1).filter_map(file).collect());
        }
        "focus" => view.focus(r.is(1)),
        "events" => {
            let one = |e: Event| {
                let (name, value) = e.to_value();
                Value::List(vec![name.into(), value])
            };
            return Value::List(view.take_events().into_iter().map(one).collect());
        }
        "eval" => {
            let limit = Duration::try_from_secs_f64(r.number(2) / 1000.0).unwrap_or_default();
            let result = if limit.is_zero() { view.eval(r.text(1)) } else { view.eval_wait(r.text(1), limit) };
            return match result {
                Ok(v) => Value::List(vec![true.into(), v]),
                Err(e) => Value::List(vec![false.into(), e.into()]),
            };
        }
        "bind" => {
            let id = r.number(1) as i32;
            if r.is(3) {
                view.bind_async(r.text(2), move |args, answer| {
                    // Without a result the answer comes later. A failure drops it, which
                    // tells the script.
                    let _ = functions.call(id, Value::List(args), Some(answer));
                });
            } else {
                view.bind(r.text(2), move |args| functions.call(id, Value::List(args.to_vec()), None));
            }
        }
        "post" => view.post_message(request.get(1).unwrap_or(&Value::Null)),
        "collectGarbage" => view.collect_garbage(),
        other => return Value::Text(format!("There is no command {other}")),
    }
    Value::Null
}
