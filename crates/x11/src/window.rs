//! A window with a view in it.

use crate::files;
use crate::keys::{self, Keyboard};
use crate::wire::{Connection, Message, Visual, i16_at, u16_at, u32_at, words};
use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tinybrowser::{
    Button, Config, Event, File, IRect, Key, Modifiers, PointerEvent, PointerKind, PointerPhase, Shortcut, View, Wait,
    swap_red_and_blue,
};

/// The time between two pictures.
const FRAME: Duration = Duration::from_micros(16_667);
/// How far one step of a wheel goes.
const STEP: f32 = 53.0;

/// How a window should be.
pub struct Options {
    /// The title until the page has one.
    pub title: String,
    /// The size in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// How many pixels of the screen a CSS pixel has. Without one, it is what the user has set.
    pub scale: Option<f32>,
    /// A window of another program that this one becomes a part of.
    pub parent: Option<u32>,
    /// The display such as `:0`. Without one, it is that of the environment.
    pub display: Option<String>,
    /// Whether keys do what they do in browsers, such as F5 for loading the page again.
    pub shortcuts: bool,
    /// Everything else. The size, the scale and the function that wakes the view are set by the
    /// window.
    pub config: Config,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            title: "tinybrowser".into(),
            width: 1024,
            height: 768,
            scale: None,
            parent: None,
            display: None,
            shortcuts: false,
            config: Config::default(),
        }
    }
}

macro_rules! atoms {
    ($($name:ident)*) => {
        /// Names that both sides know by numbers.
        #[allow(non_snake_case)]
        struct Atoms { $($name: u32),* }

        impl Atoms {
            fn new(c: &mut Connection) -> Atoms {
                Atoms { $($name: c.atom(stringify!($name))),* }
            }
        }
    };
}
atoms! {
    WM_PROTOCOLS WM_DELETE_WINDOW _NET_WM_PING _NET_WM_NAME _NET_WM_STATE _NET_WM_STATE_FULLSCREEN
    UTF8_STRING CLIPBOARD TARGETS TEXT INCR _TINYBROWSER_CLIPBOARD
}

const ATOM: u32 = 4;
const CARDINAL: u32 = 6;
const RESOURCE_MANAGER: u32 = 23;
const STRING: u32 = 31;
const WM_CLASS: u32 = 67;
const WM_NAME: u32 = 39;

/// A copied text on its way to another window, in parts.
struct Sending {
    window: u32,
    property: u32,
    target: u32,
    data: Arc<[u8]>,
    at: usize,
}

pub struct Window {
    view: View,
    c: Connection,
    atoms: Atoms,
    id: u32,
    gc: u32,
    depth: u8,
    /// Whether red and blue have to be exchanged.
    is_swapped: bool,
    keyboard: Keyboard,
    /// The kind of the event that tells of another keyboard.
    keyboard_event: u8,
    /// Pixels of the screen for each CSS pixel, without and with what the user has made larger.
    base_scale: f32,
    scale: f32,
    zoom: f32,
    shortcuts: bool,
    is_fullscreen: bool,
    /// The size in pixels of the screen, and the picture with that size.
    size: (u32, u32),
    pixels: Vec<u32>,
    /// Keys that are held down.
    down: Vec<u8>,
    /// Buttons of the mouse that are held down.
    buttons: u32,
    cursors: HashMap<&'static str, u32>,
    cursor_font: u32,
    /// Text that other programs can get from here.
    copied: Option<Arc<[u8]>>,
    sending: Vec<Sending>,
    /// Text that comes in parts.
    incoming: Option<Vec<u8>>,
    /// The time of the last thing that the user did, as the server counts.
    time: u32,
    last_frame: Instant,
    is_visible: bool,
    is_open: bool,
}

impl Window {
    /// Opens a window with an empty page.
    pub fn new(options: Options) -> Result<Window> {
        let display = options.display.or_else(|| std::env::var("DISPLAY").ok());
        let display = display.ok_or_else(|| Error::new(ErrorKind::NotFound, "DISPLAY is not set"))?;
        let mut c = Connection::new(&display)?;
        let atoms = Atoms::new(&mut c);
        let visual = visual(&c)
            .ok_or_else(|| Error::new(ErrorKind::Unsupported, "The screen does not have eight bits for each color"))?;
        let settings = c.property(c.screen.root, RESOURCE_MANAGER, false);
        let scale = options.scale.or_else(|| {
            let text = String::from_utf8_lossy(&settings.as_ref()?.1).into_owned();
            let dpi: f32 = text.lines().find_map(|l| l.strip_prefix("Xft.dpi:"))?.trim().parse().ok()?;
            Some((dpi / 96.0).clamp(0.5, 8.0))
        });
        let scale = scale.unwrap_or(1.0);
        let device = |v: u32| ((v as f32 * scale).round() as u32).clamp(1, 32767);
        let size = (device(options.width), device(options.height));

        let (id, colors, gc) = (c.new_id(), c.new_id(), c.new_id());
        let parent = options.parent.unwrap_or(c.screen.root);
        c.request(78, 0, &words(&[colors, c.screen.root, visual.id]));
        // No background, which would flash; pictures stay at the top left when the size changes.
        const VALUES: u32 = 1 | 8 | 0x10 | 0x800 | 0x2000;
        const EVENTS: u32 = 0x7f | 0x8000 | 0x2_0000 | 0x20_0000 | 0x40_0000;
        let half = |a: u32, b: u32| a | b << 16;
        let body =
            words(&[id, parent, 0, half(size.0, size.1), half(0, 1), visual.id, VALUES, 0, 0, 1, EVENTS, colors]);
        c.request(1, visual.depth, &body);
        c.request(55, 0, &words(&[gc, id, 0]));

        let own = [atoms.WM_DELETE_WINDOW, atoms._NET_WM_PING];
        c.set_property(id, atoms.WM_PROTOCOLS, ATOM, 32, &words(&own));
        c.set_property(id, WM_CLASS, STRING, 8, b"tinybrowser\0tinybrowser\0");
        let pid = c.atom("_NET_WM_PID");
        c.set_property(id, pid, CARDINAL, 32, &words(&[std::process::id()]));

        // Keys that are held down come without being released in between.
        let mut keyboard_event = 0;
        if let Some((code, event)) = c.extension("XKEYBOARD") {
            c.request(code, 0, &[1, 0, 0, 0]);
            c.reply();
            c.request(code, 21, &words(&[0x100, 1, 1, 0, 0, 0]));
            c.reply();
            // From now on, changes of the keyboard are only told in this way.
            keyboard_event = event;
            c.request(code, 1, &words(&[0x100 | 3 << 16, 3 << 16, 0xff | 0xff << 16]));
        }
        let keyboard = Keyboard::read(&mut c);
        let cursor_font = c.new_id();
        let mut body = words(&[cursor_font, 6]);
        body.extend(b"cursor");
        c.request(45, 0, &body);

        let sender = std::sync::Mutex::new(c.sender());
        let mut config = options.config;
        config.width = size.0;
        config.height = size.1;
        config.scale = scale;
        config.screen = Some((c.screen.width as u32, c.screen.height as u32));
        config.wake = Some(Arc::new(move || {
            if let Ok(s) = sender.lock() {
                drop(s.send(Message::Wake));
            }
        }));
        let mut w = Window {
            view: View::new(config),
            atoms,
            id,
            gc,
            depth: visual.depth,
            is_swapped: visual.red == 0xff_0000,
            keyboard,
            keyboard_event,
            base_scale: scale,
            scale,
            zoom: 1.0,
            shortcuts: options.shortcuts,
            is_fullscreen: false,
            size,
            pixels: vec![0; (size.0 * size.1) as usize],
            down: Vec::new(),
            buttons: 0,
            cursors: HashMap::new(),
            cursor_font,
            copied: None,
            sending: Vec::new(),
            incoming: None,
            time: 0,
            last_frame: Instant::now() - FRAME,
            is_visible: false,
            is_open: true,
            c,
        };
        w.set_title(&options.title);
        w.c.request(8, 0, &words(&[id]));
        w.c.flush();
        Ok(w)
    }

    /// What is in the window.
    pub fn view(&mut self) -> &mut View {
        &mut self.view
    }

    /// The number of the window on the server.
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn set_title(&mut self, title: &str) {
        self.c.set_property(self.id, self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING, 8, title.as_bytes());
        // For old window managers.
        let latin: Vec<u8> = title.chars().map(|c| u8::try_from(c as u32).unwrap_or(b'?')).collect();
        self.c.set_property(self.id, WM_NAME, STRING, 8, &latin);
    }

    /// Asks the window manager to use the whole screen, or not any more.
    pub fn set_fullscreen(&mut self, on: bool) {
        self.is_fullscreen = on;
        let mut event = vec![33, 32, 0, 0];
        let what = self.atoms._NET_WM_STATE_FULLSCREEN;
        event.extend(words(&[self.id, self.atoms._NET_WM_STATE, on as u32, what, 0, 1, 0]));
        self.send_event(self.c.screen.root, 0x18_0000, &event);
    }

    /// Makes [`Window::run`] return.
    pub fn close(&mut self) {
        self.is_open = false;
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Runs the window until it is closed. `handle` gets what the page tells, and returns what
    /// the window should take care of as usual.
    pub fn run(&mut self, mut handle: impl FnMut(&mut Window, Event) -> Option<Event>) {
        while self.is_open {
            self.step(Duration::from_secs(3600), &mut handle);
        }
    }

    /// Does what there is to do, after waiting for it for some time at most. For programs with a
    /// loop of their own.
    pub fn step(&mut self, limit: Duration, handle: &mut dyn FnMut(&mut Window, Event) -> Option<Event>) {
        let wait = self.view.run();
        self.tell(handle);
        if !self.is_open {
            return;
        }
        let wait = match wait {
            Wait::Frame if !self.is_visible => limit,
            Wait::Frame => {
                let left = FRAME.saturating_sub(self.last_frame.elapsed());
                if left.is_zero() {
                    self.last_frame = Instant::now();
                    self.draw();
                    self.tell(handle);
                    return self.take(Duration::ZERO);
                }
                left
            }
            Wait::Until(d) => d,
            Wait::Idle => limit,
        };
        self.take(wait.min(limit));
    }

    // ---- pictures ----

    fn draw(&mut self) {
        for area in self.view.frame() {
            self.view.paint(&mut self.pixels, self.size.0 as usize, area);
            if self.is_swapped {
                swap_red_and_blue(&mut self.pixels, self.size.0 as usize, area);
            }
            self.show(area);
        }
    }

    /// Sends a part of the picture to the server.
    fn show(&mut self, area: IRect) {
        let area = area.intersect(&IRect::new(0, 0, self.size.0 as i32, self.size.1 as i32));
        if area.is_empty() {
            return;
        }
        let width = area.width() as usize;
        const HEAD: usize = 28;
        // Several requests, so that the server can draw while the rest is on its way.
        let most = (self.c.max_length.min(1 << 20) - HEAD) / (width * 4);
        let columns = area.x0 as usize..area.x1 as usize;
        for y in (area.y0..area.y1).step_by(most.max(1)) {
            let bottom = (y + most.max(1) as i32).min(area.y1);
            let rows = y as usize..bottom as usize;
            let (id, gc, depth, stride) = (self.id, self.gc, self.depth as u32, self.size.0 as usize);
            let (pixels, is_big) = (&self.pixels, self.c.is_big_endian);
            const Z_PIXMAP: u8 = 2;
            self.c.request_with(72, Z_PIXMAP, 20 + rows.len() * width * 4, |out| {
                let half = |a: usize, b: usize| (a | b << 16) as u32;
                out.extend(words(&[id, gc, half(width, rows.len()), half(columns.start, y as usize), depth << 8]));
                for row in pixels.chunks_exact(stride).take(rows.end).skip(rows.start) {
                    let row = &row[columns.clone()];
                    if is_big {
                        out.extend(row.iter().flat_map(|p| p.to_be_bytes()));
                    } else {
                        out.extend(row.iter().flat_map(|p| p.to_le_bytes()));
                    }
                }
            });
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == self.size || width == 0 || height == 0 {
            return;
        }
        // What is there stays until the next picture.
        let mut pixels = vec![0; (width * height) as usize];
        let old = self.pixels.chunks_exact(self.size.0 as usize);
        let shared = width.min(self.size.0) as usize;
        for (new, old) in pixels.chunks_exact_mut(width as usize).zip(old) {
            new[..shared].copy_from_slice(&old[..shared]);
        }
        self.pixels = pixels;
        self.size = (width, height);
        self.view.resize(width, height, self.scale);
        self.view.invalidate();
    }

    // ---- what the page tells ----

    fn tell(&mut self, handle: &mut dyn FnMut(&mut Window, Event) -> Option<Event>) {
        for e in self.view.take_events() {
            if let Some(e) = handle(self, e) {
                self.usual(e);
            }
        }
    }

    fn usual(&mut self, e: Event) {
        match e {
            Event::Title(t) => self.set_title(&t),
            Event::Cursor(name) => self.set_cursor(name),
            Event::Copy(text) => {
                self.copied = Some(text.into_bytes().into());
                self.c.request(22, 0, &words(&[self.id, self.atoms.CLIPBOARD, self.time]));
            }
            Event::Paste => match &self.copied {
                Some(t) => self.view.paste(&String::from_utf8_lossy(t)),
                None => {
                    let a = &self.atoms;
                    let property = a._TINYBROWSER_CLIPBOARD;
                    let body = words(&[self.id, a.CLIPBOARD, a.UTF8_STRING, property, self.time]);
                    self.c.request(24, 0, &body);
                }
            },
            Event::Fullscreen(on) => self.set_fullscreen(on),
            Event::Close => self.close(),
            Event::ChooseFiles { multiple, accept } => {
                let sender = self.c.sender();
                std::thread::spawn(move || {
                    // Without a program that asks, nothing has been chosen, so that the page can go on.
                    drop(sender.send(Message::Chosen(files::ask(multiple, &accept).unwrap_or_default())));
                });
            }
            _ => {}
        }
    }

    fn set_cursor(&mut self, name: &'static str) {
        let id = match self.cursors.get(name) {
            Some(id) => *id,
            None => {
                let id = self.make_cursor(name);
                self.cursors.insert(name, id);
                id
            }
        };
        const CURSOR: u32 = 0x4000;
        self.c.request(2, 0, &words(&[self.id, CURSOR, id]));
    }

    fn make_cursor(&mut self, name: &str) -> u32 {
        let id = self.c.new_id();
        if name == "none" {
            // A picture of one pixel without anything in it.
            let dot = self.c.new_id();
            self.c.request(53, 1, &words(&[dot, self.id, 1 | 1 << 16]));
            let gc = self.c.new_id();
            self.c.request(55, 0, &words(&[gc, dot, 0]));
            let mut area = words(&[dot, gc, 0, 1 | 1 << 16]);
            area.truncate(16);
            self.c.request(70, 0, &area);
            self.c.request(93, 0, &words(&[id, dot, dot, 0, 0, 0, 0]));
            return id;
        }
        let glyph: u32 = match name {
            "pointer" => 60,
            "text" | "vertical-text" => 152,
            "crosshair" | "cell" => 34,
            "wait" | "progress" => 150,
            "help" => 92,
            "move" | "all-scroll" | "grabbing" => 52,
            "grab" => 58,
            "not-allowed" | "no-drop" => 24,
            "ew-resize" | "col-resize" => 108,
            "ns-resize" | "row-resize" => 116,
            "n-resize" => 138,
            "s-resize" => 16,
            "e-resize" => 96,
            "w-resize" => 70,
            "ne-resize" | "nesw-resize" => 136,
            "sw-resize" => 12,
            "nw-resize" | "nwse-resize" => 134,
            "se-resize" => 14,
            _ => 68,
        };
        // Its shape and the shape around it; black on white.
        let font = self.cursor_font;
        let body = words(&[id, font, font, glyph | (glyph + 1) << 16, 0, 0xffff << 16, 0xffff_ffff]);
        self.c.request(94, 0, &body);
        id
    }

    // ---- what the server tells ----

    /// Waits for messages and handles all that are there.
    fn take(&mut self, wait: Duration) {
        let Some(mut m) = self.c.next(wait) else { return };
        let mut moved: Option<Vec<u8>> = None;
        // More would let the page wait for too long.
        for _ in 0..1000 {
            // Only the last of several movements counts.
            let is_move = matches!(&m, Message::Event(e) if e[0] & 0x7f == 6);
            if let Some(e) = moved.take_if(|_| !is_move) {
                self.event(&e);
            }
            match m {
                Message::Event(e) if is_move => moved = Some(e),
                Message::Event(e) => self.event(&e),
                Message::Closed => self.is_open = false,
                Message::Chosen(paths) => {
                    self.view.choose_files(paths.iter().filter_map(|p| File::read(p).ok()).collect())
                }
                Message::Wake | Message::Reply(_) | Message::Error(_) => {}
            }
            match self.c.next(Duration::ZERO) {
                Some(next) => m = next,
                None => break,
            }
        }
        if let Some(e) = moved {
            self.event(&e);
        }
    }

    fn event(&mut self, e: &[u8]) {
        match e[0] & 0x7f {
            2 | 3 => self.key(e),
            4 | 5 => self.button(e),
            6 => {
                self.time = u32_at(e, 4);
                self.pointer(PointerPhase::Move, Button::Left, e);
            }
            // Leaving does not count while a button is held down or something else has the mouse.
            8 if self.buttons == 0 && e[1] != 2 && e[30] == 0 => {
                self.pointer(PointerPhase::Leave, Button::Left, e);
            }
            // Those that only come from menus and shortcuts of the desktop do not count.
            9 | 10 if matches!(e[8], 0 | 3) && e[1] < 5 => {
                let on = e[0] & 0x7f == 9;
                if !on {
                    self.down.clear();
                }
                self.view.focus(on);
            }
            12 => {
                let at = |i: usize| u16_at(e, i) as i32;
                self.show(IRect::new(at(8), at(10), at(8) + at(12), at(10) + at(14)));
            }
            17 if u32_at(e, 8) == self.id => self.is_open = false,
            18 => self.is_visible = false,
            19 => self.is_visible = true,
            22 => self.resize(u16_at(e, 20) as u32, u16_at(e, 22) as u32),
            28 => self.property(e),
            29 => self.copied = None,
            30 => self.give_text(e),
            31 => self.take_text(e),
            33 => self.message(e),
            34 if e[4] != 2 => self.keyboard = Keyboard::read(&mut self.c),
            kind if kind == self.keyboard_event && e[1] < 2 => self.keyboard = Keyboard::read(&mut self.c),
            _ => {}
        }
    }

    fn pointer(&mut self, phase: PointerPhase, button: Button, e: &[u8]) {
        let modifiers = self.keyboard.modifiers(u16_at(e, 28));
        self.view.pointer(&PointerEvent {
            phase,
            kind: PointerKind::Mouse,
            x: i16_at(e, 24) as f32 / self.scale,
            y: i16_at(e, 26) as f32 / self.scale,
            button,
            id: 0,
            pressure: if self.buttons != 0 { 0.5 } else { 0.0 },
            modifiers,
        });
    }

    fn button(&mut self, e: &[u8]) {
        self.time = u32_at(e, 4);
        let down = e[0] & 0x7f == 4;
        let button = match e[1] {
            1 => Button::Left,
            2 => Button::Middle,
            3 => Button::Right,
            n @ 4..=7 => {
                if down {
                    let (x, y) = (i16_at(e, 24) as f32 / self.scale, i16_at(e, 26) as f32 / self.scale);
                    let (dx, dy) = [(0.0, -STEP), (0.0, STEP), (-STEP, 0.0), (STEP, 0.0)][n as usize - 4];
                    let modifiers = self.keyboard.modifiers(u16_at(e, 28));
                    // As everywhere, shift makes a wheel go sideways.
                    let is_across = modifiers == Modifiers { shift: true, ..Modifiers::default() } && dx == 0.0;
                    let (dx, dy) = if is_across { (dy, 0.0) } else { (dx, dy) };
                    self.view.wheel(x, y, dx, dy, modifiers);
                }
                return;
            }
            8 => Button::Back,
            9 => Button::Forward,
            _ => return,
        };
        let bit = 1 << e[1];
        self.buttons = if down { self.buttons | bit } else { self.buttons & !bit };
        self.pointer(if down { PointerPhase::Down } else { PointerPhase::Up }, button, e);
    }

    fn key(&mut self, e: &[u8]) {
        self.time = u32_at(e, 4);
        let (code, state, down) = (e[1], u16_at(e, 28), e[0] & 0x7f == 2);
        let repeat = down && self.down.contains(&code);
        self.down.retain(|c| *c != code);
        if down {
            self.down.push(code);
        }
        let m = self.keyboard.meaning(code, state, down);
        let mut modifiers = self.keyboard.modifiers(state);
        // The state is that before the event.
        match &m.key[..] {
            "Shift" => modifiers.shift = down,
            "Control" => modifiers.control = down,
            "Alt" => modifiers.alt = down,
            "Meta" => modifiers.meta = down,
            _ => {}
        }
        let key = Key { key: m.key, code: keys::code(code).into(), down, repeat, modifiers };
        let is_used = self.view.key(&key);
        if !is_used
            && self.shortcuts
            && let Some(s) = Shortcut::of(&key)
        {
            return self.shortcut(s);
        }
        if down && !m.text.is_empty() {
            self.view.text(&m.text);
        }
    }

    fn shortcut(&mut self, s: Shortcut) {
        match s {
            Shortcut::Back => drop(self.view.go(-1)),
            Shortcut::Forward => drop(self.view.go(1)),
            Shortcut::Reload => self.view.reload(),
            Shortcut::Fullscreen => self.set_fullscreen(!self.is_fullscreen),
            Shortcut::ZoomIn | Shortcut::ZoomOut | Shortcut::ZoomReset => {
                self.zoom = s.zoom(self.zoom);
                self.scale = self.base_scale * self.zoom;
                self.view.resize(self.size.0, self.size.1, self.scale);
            }
        }
    }

    fn message(&mut self, e: &[u8]) {
        if u32_at(e, 8) != self.atoms.WM_PROTOCOLS {
            return;
        }
        let what = u32_at(e, 12);
        if what == self.atoms.WM_DELETE_WINDOW {
            self.is_open = false;
        } else if what == self.atoms._NET_WM_PING {
            let mut answer = e.to_vec();
            let root = self.c.screen.root;
            answer[4..8].copy_from_slice(&root.to_le_bytes());
            self.send_event(root, 0x18_0000, &answer);
        }
    }

    fn send_event(&mut self, to: u32, mask: u32, event: &[u8]) {
        let mut body = words(&[to, mask]);
        body.extend(event);
        self.c.request(25, 0, &body);
    }

    // ---- copied text ----

    /// How much of a text goes into one property.
    fn part(&self) -> usize {
        (self.c.max_length - 64).min(1 << 18)
    }

    /// Another program wants to have what was copied here.
    fn give_text(&mut self, e: &[u8]) {
        let (time, window, selection) = (u32_at(e, 4), u32_at(e, 12), u32_at(e, 16));
        let (target, property) = (u32_at(e, 20), u32_at(e, 24));
        // Old programs do not give one.
        let property = if property == 0 { target } else { property };
        let a = &self.atoms;
        let (targets, utf8, text, incr) = (a.TARGETS, a.UTF8_STRING, a.TEXT, a.INCR);
        let mut given = property;
        match self.copied.clone() {
            Some(_) if target == targets => {
                self.c.set_property(window, property, ATOM, 32, &words(&[targets, utf8, text, STRING]));
            }
            Some(data) if target == utf8 || target == text || target == STRING => {
                let target = if target == text { utf8 } else { target };
                let data = if target != STRING {
                    data
                } else {
                    let s = String::from_utf8_lossy(&data);
                    s.chars().map(|c| u8::try_from(c as u32).unwrap_or(b'?')).collect()
                };
                if data.len() > self.part() {
                    // To hear when a part has been taken.
                    self.c.request(2, 0, &words(&[window, 0x800, 0x40_0000]));
                    self.c.set_property(window, property, incr, 32, &words(&[data.len() as u32]));
                    self.sending.push(Sending { window, property, target, data, at: 0 });
                } else {
                    self.c.set_property(window, property, target, 8, &data);
                }
            }
            _ => given = 0,
        }
        let mut answer = vec![31, 0, 0, 0];
        answer.extend(words(&[time, window, selection, target, given, 0, 0]));
        self.send_event(window, 0, &answer);
    }

    /// The text of another program has arrived.
    fn take_text(&mut self, e: &[u8]) {
        let (target, property) = (u32_at(e, 16), u32_at(e, 20));
        if property == 0 {
            // Some only have the old kind of text.
            if target == self.atoms.UTF8_STRING {
                let property = self.atoms._TINYBROWSER_CLIPBOARD;
                let body = words(&[self.id, self.atoms.CLIPBOARD, STRING, property, self.time]);
                self.c.request(24, 0, &body);
            }
            return;
        }
        let Some((kind, data)) = self.c.property(self.id, property, true) else { return };
        if kind == self.atoms.INCR {
            self.incoming = Some(Vec::new());
        } else {
            self.paste(kind, &data);
        }
    }

    fn paste(&mut self, kind: u32, data: &[u8]) {
        let text = if kind == STRING {
            data.iter().map(|b| *b as char).collect()
        } else {
            String::from_utf8_lossy(data).into_owned()
        };
        self.view.paste(&text);
    }

    fn property(&mut self, e: &[u8]) {
        let (window, name, is_gone) = (u32_at(e, 4), u32_at(e, 8), e[16] == 1);
        if window == self.id {
            if is_gone || name != self.atoms._TINYBROWSER_CLIPBOARD || self.incoming.is_none() {
                return;
            }
            let Some((kind, data)) = self.c.property(window, name, true) else { return };
            if !data.is_empty() {
                self.incoming.get_or_insert_default().extend(data);
            } else if let Some(all) = self.incoming.take() {
                self.paste(kind, &all);
            }
            return;
        }
        let part = self.part();
        let Some(i) = self.sending.iter().position(|s| is_gone && s.window == window && s.property == name) else {
            return;
        };
        let s = &mut self.sending[i];
        let end = (s.at + part).min(s.data.len());
        self.c.set_property(window, name, s.target, 8, &s.data[s.at..end]);
        // An empty part is the end.
        let is_over = s.at == end;
        s.at = end;
        if is_over {
            self.sending.swap_remove(i);
        }
    }
}

/// Finds a way to store pixels that the engine can write.
fn visual(c: &Connection) -> Option<Visual> {
    let fits = |v: &&Visual| {
        v.depth == 24 && v.green == 0xff00 && matches!((v.red, v.blue), (0xff_0000, 0xff) | (0xff, 0xff_0000))
    };
    let all = || c.screen.visuals.iter().filter(fits);
    all().find(|v| v.id == c.screen.root_visual).or_else(|| all().next()).copied()
}
