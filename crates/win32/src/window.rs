//! A window with a view in it.
//!
//! The system calls [`procedure`] for everything that happens, on the thread of the window and at
//! nearly any time: also while a function of the system runs that this module has called, or
//! while a script runs whose host function opens a dialog. So nothing is borrowed while the
//! system or the application is called, and what arrives while the view is busy waits.

use crate::clock::{Clock, Tick};
use crate::sys::{self, Handle, Point, Rect, from_wide, wide};
use crate::{clipboard, files, keys};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::VecDeque;
use std::io::{Error, Result};
use std::ops::{Deref, DerefMut};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;
use tinybrowser::{
    Button, Config, Event, File, IRect, Key, Modifiers, PointerEvent, PointerKind, PointerPhase, Shortcut, View, Wait,
    swap_red_and_blue,
};

/// How far one step of a wheel goes.
const STEP: f32 = 100.0;

/// How a window should be.
pub struct Options {
    /// The title until the page has one.
    pub title: String,
    /// The size in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// How many pixels of the screen a CSS pixel has. Without one, it is what the user has set.
    pub scale: Option<f32>,
    /// A window (`HWND`) that this one becomes a part of, at its top left. It belongs to the same
    /// thread.
    pub parent: Option<isize>,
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
            shortcuts: false,
            config: Config::default(),
        }
    }
}

type Handler = dyn FnMut(&mut Window, Event) -> Option<Event>;

/// What the user does.
enum Input {
    Pointer(PointerEvent),
    Wheel(f32, f32, f32, f32, Modifiers),
    Key(Key),
    Text(String),
    Compose(String, Option<(usize, usize)>),
    Focus(bool),
    Paste(String),
    Files(Vec<File>),
    Resize,
}

/// A window. It is closed when this is dropped.
pub struct Window {
    inner: Rc<Inner>,
    /// Those that a handler gets are not.
    is_owner: bool,
}

struct Inner {
    /// Null when the window does not exist any more.
    window: Cell<Handle>,
    view: Rc<RefCell<View>>,
    waker: Waker,
    is_child: bool,
    shortcuts: bool,
    has_own_scale: bool,

    inputs: RefCell<VecDeque<Input>>,
    events: RefCell<VecDeque<Event>>,
    handler: RefCell<Option<Box<Handler>>>,
    is_telling: Cell<bool>,
    /// Something should have happened while the view was busy.
    has_missed: Cell<bool>,

    base_scale: Cell<f32>,
    zoom: Cell<f32>,
    size: Cell<(u32, u32)>,
    pixels: RefCell<Vec<u32>>,
    is_visible: Cell<bool>,
    is_open: Cell<bool>,
    frames: RefCell<Option<Clock>>,
    timers: RefCell<Option<Clock>>,
    /// Somebody will tell when the next picture is due.
    awaits_frame: Cell<bool>,

    cursor: Cell<Handle>,
    /// Buttons of the mouse that are held down, as bits.
    buttons: Cell<u32>,
    is_tracking: Cell<bool>,
    /// A key together with Alt has been used by the page, so that its character is not needed.
    skip_character: Cell<bool>,
    /// The first half of a character.
    surrogate: Cell<u16>,
    is_composing: Cell<bool>,
    /// How the window was before it filled the screen.
    before: Cell<Option<(isize, sys::Placement)>>,
}

/// Tells the window from any thread that its view has something to do.
#[derive(Clone)]
struct Waker {
    window: Arc<AtomicIsize>,
    is_awake: Arc<AtomicBool>,
}

const WAKE: u32 = 0x8000 + 0x71;
const FRAME: u32 = 0x8000 + 0x72;
const TIMER: usize = 1;

impl Waker {
    fn post(&self, message: u32) {
        let w = self.window.load(Ordering::Acquire);
        if w != 0 {
            // SAFETY: If the window has gone, this fails.
            unsafe { sys::PostMessageW(w as Handle, message, 0, 0) };
        }
    }

    fn wake(&self) {
        // One message is enough.
        if !self.is_awake.swap(true, Ordering::AcqRel) {
            self.post(WAKE);
        }
    }
}

/// The view of a window. When this is dropped, the window looks at what has changed.
pub struct ViewRef<'a> {
    view: RefMut<'a, View>,
    waker: &'a Waker,
}

impl Deref for ViewRef<'_> {
    type Target = View;
    fn deref(&self) -> &View {
        &self.view
    }
}
impl DerefMut for ViewRef<'_> {
    fn deref_mut(&mut self) -> &mut View {
        &mut self.view
    }
}
impl Drop for ViewRef<'_> {
    fn drop(&mut self) {
        self.waker.wake();
    }
}

/// The view while the window uses it.
struct Busy<'a> {
    view: Option<RefMut<'a, View>>,
    window: &'a Inner,
}

impl Deref for Busy<'_> {
    type Target = View;
    fn deref(&self) -> &View {
        self.view.as_ref().expect("is there until the end")
    }
}
impl DerefMut for Busy<'_> {
    fn deref_mut(&mut self) -> &mut View {
        self.view.as_mut().expect("is there until the end")
    }
}
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.view = None;
        if self.window.has_missed.take() {
            self.window.waker.wake();
        }
    }
}

const OVERLAPPED: u32 = 0x00cf_0000;
const CHILD: u32 = 0x4000_0000;
const CLIP: u32 = 0x0600_0000;
const USER_DATA: i32 = -21;
const STYLE: i32 = -16;

/// Registers the kind of window once and returns its name.
fn class() -> Result<*const u16> {
    static NAME: std::sync::OnceLock<Option<Vec<u16>>> = std::sync::OnceLock::new();
    let register = || {
        // The code can be in several libraries of a program at the same time.
        let name = wide(&format!("tinybrowser-{:x}", procedure as *const () as usize));
        let c = sys::WindowClass {
            size: size_of::<sys::WindowClass>() as u32,
            style: 0,
            proc: procedure,
            class_extra: 0,
            window_extra: 0,
            // SAFETY: Without a name, it is that of the program.
            instance: unsafe { sys::GetModuleHandleW(null()) },
            icon: null_mut(),
            cursor: null_mut(),
            background: null_mut(),
            menu_name: null(),
            class_name: name.as_ptr(),
            small_icon: null_mut(),
        };
        // SAFETY: Everything in it lives until this returns.
        let ok = unsafe { sys::RegisterClassExW(&c) } != 0;
        ok.then_some(name)
    };
    let name = NAME.get_or_init(register).as_ref();
    name.map(|n| n.as_ptr()).ok_or_else(|| Error::other("The class of the window cannot be registered"))
}

impl Window {
    /// Opens a window with an empty page.
    pub fn new(options: Options) -> Result<Window> {
        let class = class()?;
        let parent = options.parent.map_or(null_mut(), |p| p as Handle);
        let is_child = !parent.is_null();
        let title = wide(&options.title);
        let style = if is_child { CHILD | CLIP } else { OVERLAPPED | CLIP };
        const SOMEWHERE: i32 = i32::MIN;
        let (at, start) = if is_child { (0, 1) } else { (SOMEWHERE, SOMEWHERE) };
        // Windows of their own have as many pixels as the screen really has. Parts of others take
        // over what those do.
        const EACH_MONITOR: isize = -4;
        let context = if is_child { null_mut() } else { EACH_MONITOR as Handle };
        // SAFETY: All texts live until the functions return, and the window gets its data later.
        let window = unsafe {
            let before = if is_child { null_mut() } else { sys::SetThreadDpiAwarenessContext(context) };
            let instance = sys::GetModuleHandleW(null());
            let title = title.as_ptr();
            let w = sys::CreateWindowExW(
                0,
                class,
                title,
                style,
                at,
                at,
                start,
                start,
                parent,
                null_mut(),
                instance,
                null_mut(),
            );
            let error = Error::last_os_error();
            if !before.is_null() {
                sys::SetThreadDpiAwarenessContext(before);
            }
            if w.is_null() {
                return Err(error);
            }
            w
        };
        // SAFETY: The window exists.
        let system_scale = || unsafe { sys::GetDpiForWindow(window) }.max(48) as f32 / 96.0;
        let scale = options.scale.unwrap_or_else(system_scale);
        let device = |v: u32| ((v as f32 * scale).round() as i32).clamp(1, 32767);
        let mut area = Rect { left: 0, top: 0, right: device(options.width), bottom: device(options.height) };
        let mut client = Rect::default();
        // SAFETY: As above.
        unsafe {
            if !is_child {
                sys::AdjustWindowRectExForDpi(&mut area, style, 0, 0, sys::GetDpiForWindow(window));
            }
            const KEEP_PLACE_AND_ORDER: u32 = 0x2 | 0x4 | 0x10;
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            sys::SetWindowPos(window, null_mut(), 0, 0, width, height, KEEP_PLACE_AND_ORDER);
            sys::GetClientRect(window, &mut client);
        }
        let size = (client.right.max(1) as u32, client.bottom.max(1) as u32);

        let waker = Waker { window: Arc::new(AtomicIsize::new(window as isize)), is_awake: Arc::default() };
        let mut config = options.config;
        (config.width, config.height, config.scale) = (size.0, size.1, scale);
        config.screen = monitor(window).map(|m| m.area).map(|a| ((a.right - a.left) as u32, (a.bottom - a.top) as u32));
        if config.timezone.is_none() {
            config.timezone = crate::time_zone();
        }
        let (own, theirs) = (waker.clone(), config.wake.take());
        config.wake = Some(Arc::new(move || {
            own.wake();
            if let Some(w) = &theirs {
                w();
            }
        }));
        let inner = Rc::new(Inner {
            window: Cell::new(window),
            view: Rc::new(RefCell::new(View::new(config))),
            waker,
            is_child,
            shortcuts: options.shortcuts,
            has_own_scale: options.scale.is_some(),
            inputs: RefCell::default(),
            events: RefCell::default(),
            handler: RefCell::default(),
            is_telling: Cell::new(false),
            has_missed: Cell::new(false),
            base_scale: Cell::new(scale),
            zoom: Cell::new(1.0),
            size: Cell::new(size),
            pixels: RefCell::new(vec![u32::MAX; (size.0 * size.1) as usize]),
            is_visible: Cell::new(true),
            is_open: Cell::new(true),
            frames: RefCell::default(),
            timers: RefCell::default(),
            awaits_frame: Cell::new(false),
            cursor: Cell::new(cursor("default")),
            buttons: Cell::new(0),
            is_tracking: Cell::new(false),
            skip_character: Cell::new(false),
            surrogate: Cell::new(0),
            is_composing: Cell::new(false),
            before: Cell::new(None),
        });
        // SAFETY: The window keeps one count of it until it is destroyed.
        unsafe {
            sys::SetWindowLongPtrW(window, USER_DATA, Rc::into_raw(inner.clone()) as isize);
            const SHOW: i32 = 5;
            sys::ShowWindow(window, SHOW);
        }
        inner.set_text_input(None);
        inner.waker.wake();
        Ok(Window { inner, is_owner: true })
    }

    /// What is in the window. Panics if the view is in use, which is only so in functions that
    /// scripts call.
    pub fn view(&self) -> ViewRef<'_> {
        ViewRef { view: self.inner.view.borrow_mut(), waker: &self.inner.waker }
    }

    /// The same for keeping. After something has been done with it, [`Window::wake`] has to be
    /// called.
    pub fn shared_view(&self) -> Rc<RefCell<View>> {
        self.inner.view.clone()
    }

    /// Tells the window that something has been done with its view. The function can be called on
    /// any thread.
    pub fn waker(&self) -> impl Fn() + Send + Sync + use<> {
        let w = self.inner.waker.clone();
        move || w.wake()
    }

    /// The window as the system knows it (`HWND`).
    pub fn handle(&self) -> isize {
        self.inner.window.get() as isize
    }

    /// Sets what gets to know the events of the page. It returns what the window should take care
    /// of as usual. For programs that have a loop of their own; [`Window::run`] does this itself.
    pub fn on_event(&mut self, f: impl FnMut(&mut Window, Event) -> Option<Event> + 'static) {
        *self.inner.handler.borrow_mut() = Some(Box::new(f));
        self.inner.waker.wake();
    }

    pub fn set_title(&mut self, title: &str) {
        self.inner.set_title(title);
    }

    /// Uses the whole screen, or not any more. Only for windows of their own.
    pub fn set_fullscreen(&mut self, on: bool) {
        self.inner.set_fullscreen(on);
    }

    /// Closes the window, which makes [`Window::run`] return.
    pub fn close(&mut self) {
        self.inner.close();
    }

    pub fn is_open(&self) -> bool {
        self.inner.is_open.get()
    }

    /// Runs the window until it is closed. `handle` gets what the page tells, and returns what
    /// the window should take care of as usual.
    pub fn run(&mut self, mut handle: impl FnMut(&mut Window, Event) -> Option<Event>) {
        while self.is_open() {
            self.step(Duration::from_secs(3600), &mut handle);
        }
    }

    /// Does what there is to do, after waiting for it for some time at most.
    pub fn step(&mut self, limit: Duration, handle: &mut dyn FnMut(&mut Window, Event) -> Option<Event>) {
        self.tell(handle);
        if !self.is_open() {
            return;
        }
        const ALL_INPUT: u32 = 0x1cff;
        const ALSO_OLD: u32 = 4;
        let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1).min(u32::MAX - 1);
        // SAFETY: There are no handles to wait for.
        unsafe { sys::MsgWaitForMultipleObjectsEx(0, null(), ms, ALL_INPUT, ALSO_OLD) };
        let mut m = NO_MESSAGE;
        const REMOVE: u32 = 1;
        // SAFETY: The message is filled in before it is used.
        while self.is_open() && unsafe { sys::PeekMessageW(&mut m, null_mut(), 0, 0, REMOVE) } != 0 {
            const QUIT: u32 = 0x12;
            if m.message == QUIT {
                self.close();
                // Loops further up have to know it as well.
                // SAFETY: There is nothing to take care of.
                unsafe { sys::PostQuitMessage(m.w as i32) };
                break;
            }
            // SAFETY: As above.
            unsafe {
                sys::TranslateMessage(&m);
                sys::DispatchMessageW(&m);
            }
            if !self.inner.events.borrow().is_empty() {
                self.tell(handle);
            }
        }
        self.tell(handle);
    }

    fn tell(&mut self, handle: &mut dyn FnMut(&mut Window, Event) -> Option<Event>) {
        while let Some(e) = self.inner.next_event() {
            if let Some(e) = handle(self, e) {
                self.inner.usual(e);
            }
        }
    }
}

const NO_MESSAGE: sys::Message =
    sys::Message { window: null_mut(), message: 0, w: 0, l: 0, time: 0, at: Point { x: 0, y: 0 } };

impl Drop for Window {
    fn drop(&mut self) {
        if self.is_owner {
            *self.inner.handler.borrow_mut() = None;
            self.inner.destroy();
        }
    }
}

fn monitor(window: Handle) -> Option<sys::Monitor> {
    let mut m =
        sys::Monitor { size: size_of::<sys::Monitor>() as u32, area: Rect::default(), work: Rect::default(), flags: 0 };
    const NEAREST: u32 = 2;
    // SAFETY: The window exists, and the struct has the size that it says.
    let ok = unsafe { sys::GetMonitorInfoW(sys::MonitorFromWindow(window, NEAREST), &mut m) } != 0;
    ok.then_some(m)
}

/// A pointer of the system for a name in CSS.
fn cursor(name: &str) -> Handle {
    let id: usize = match name {
        "none" => return null_mut(),
        "pointer" | "grab" => 32649,
        "text" | "vertical-text" => 32513,
        "crosshair" | "cell" => 32515,
        "wait" => 32514,
        "progress" => 32650,
        "help" => 32651,
        "move" | "all-scroll" | "grabbing" => 32646,
        "not-allowed" | "no-drop" => 32648,
        "ew-resize" | "col-resize" | "e-resize" | "w-resize" => 32644,
        "ns-resize" | "row-resize" | "n-resize" | "s-resize" => 32645,
        "ne-resize" | "sw-resize" | "nesw-resize" => 32643,
        "nw-resize" | "se-resize" | "nwse-resize" => 32642,
        _ => 32512,
    };
    // SAFETY: These belong to the system. The number stands for a name.
    unsafe { sys::LoadCursorW(null_mut(), id as *const u16) }
}

impl Inner {
    fn scale(&self) -> f32 {
        self.base_scale.get() * self.zoom.get()
    }

    // ---- the view ----

    /// Hands something to the view. Returns whether it has used it. If the view is busy, that
    /// happens later.
    fn input(self: &Rc<Self>, i: Input) -> bool {
        self.inputs.borrow_mut().push_back(i);
        let used = self.flush();
        self.pump();
        used
    }

    fn flush(&self) -> bool {
        let Some(mut view) = self.try_view() else { return false };
        let mut used = false;
        loop {
            let Some(i) = self.inputs.borrow_mut().pop_front() else { return used };
            used = true;
            match i {
                Input::Pointer(e) => used = view.pointer(&e),
                Input::Wheel(x, y, dx, dy, m) => used = view.wheel(x, y, dx, dy, m),
                Input::Key(k) => used = view.key(&k),
                Input::Text(t) => view.text(&t),
                Input::Compose(t, selected) => view.compose(&t, selected),
                Input::Focus(on) => view.focus(on),
                Input::Paste(t) => view.paste(&t),
                Input::Files(f) => view.choose_files(f),
                Input::Resize => {
                    let (width, height) = self.size.get();
                    view.resize(width, height, self.scale());
                }
            }
        }
    }

    /// Lets the page go on, and sees to it that this happens again when it is time.
    fn pump(self: &Rc<Self>) {
        self.flush();
        let Some(mut view) = self.try_view() else { return };
        let wait = view.run();
        self.events.borrow_mut().extend(view.take_events());
        drop(view);
        match wait {
            Wait::Frame => {
                if self.is_visible.get() && !self.awaits_frame.replace(true) {
                    self.set_clock(&self.frames, FRAME, Tick::Frame);
                }
            }
            // Timers of the system are only precise to about 16 milliseconds.
            Wait::Until(d) if d < Duration::from_millis(20) => self.set_clock(&self.timers, WAKE, Tick::After(d)),
            Wait::Until(d) => {
                let ms = d.as_millis().min(0x7fff_ffff) as u32;
                // SAFETY: The window exists or this fails.
                unsafe { sys::SetTimer(self.window.get(), TIMER, ms, null()) };
            }
            Wait::Idle => {}
        }
        self.tell();
    }

    fn set_clock(&self, clock: &RefCell<Option<Clock>>, message: u32, t: Tick) {
        let start = || {
            let waker = self.waker.clone();
            Clock::new(move || waker.post(message))
        };
        clock.borrow_mut().get_or_insert_with(start).set(t);
    }

    /// The view, unless it is busy. Then the window wakes up when it is not any more.
    fn try_view(&self) -> Option<Busy<'_>> {
        match self.view.try_borrow_mut() {
            Ok(view) => Some(Busy { view: Some(view), window: self }),
            Err(_) => {
                self.has_missed.set(true);
                None
            }
        }
    }

    fn draw(self: &Rc<Self>) {
        let width = self.size.get().0 as usize;
        let areas = {
            let Some(mut view) = self.try_view() else { return };
            if !self.is_visible.get() {
                return;
            }
            let areas = view.frame();
            let mut pixels = self.pixels.borrow_mut();
            for a in &areas {
                view.paint(&mut pixels, width, *a);
                swap_red_and_blue(&mut pixels, width, *a);
            }
            areas
        };
        for a in &areas {
            let r = Rect { left: a.x0, top: a.y0, right: a.x1, bottom: a.y1 };
            // SAFETY: The window exists or this fails.
            unsafe { sys::InvalidateRect(self.window.get(), &r, 0) };
        }
        if !areas.is_empty() {
            // SAFETY: As above.
            unsafe { sys::UpdateWindow(self.window.get()) };
        }
    }

    /// Copies a part of the picture to the screen.
    fn show(&self, dc: Handle, area: IRect) {
        let (width, height) = self.size.get();
        let a = area.intersect(&IRect::new(0, 0, width as i32, height as i32));
        let Ok(pixels) = self.pixels.try_borrow() else { return };
        if a.is_empty() || pixels.len() < (width * height) as usize {
            return;
        }
        let rows = &pixels[a.y0 as usize * width as usize..a.y1 as usize * width as usize];
        let info = sys::Bitmap {
            size: size_of::<sys::Bitmap>() as u32,
            width: width as i32,
            // From the top to the bottom.
            height: -a.height(),
            planes: 1,
            bits: 32,
            compression: 0,
            image_size: 0,
            x_density: 0,
            y_density: 0,
            used: 0,
            important: 0,
        };
        let (w, h) = (a.width() as u32, a.height() as u32);
        // SAFETY: There are as many rows with as many pixels as `info` says.
        unsafe { sys::SetDIBitsToDevice(dc, a.x0, a.y0, w, h, a.x0, 0, 0, h, rows.as_ptr().cast(), &info, 0) };
    }

    fn resize(self: &Rc<Self>, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == self.size.get() {
            return;
        }
        {
            // What is there stays until the next picture.
            let old_size = self.size.replace((width, height));
            let mut pixels = self.pixels.borrow_mut();
            let mut new = vec![u32::MAX; (width * height) as usize];
            let shared = width.min(old_size.0) as usize;
            for (new, old) in new.chunks_exact_mut(width as usize).zip(pixels.chunks_exact(old_size.0 as usize)) {
                new[..shared].copy_from_slice(&old[..shared]);
            }
            *pixels = new;
        }
        self.input(Input::Resize);
        // While the user changes the size, there is no other occasion.
        self.draw();
    }

    fn set_scale(self: &Rc<Self>, base: f32, zoom: f32) {
        self.base_scale.set(base);
        self.zoom.set(zoom);
        self.input(Input::Resize);
    }

    // ---- what the page tells ----

    fn next_event(&self) -> Option<Event> {
        self.events.borrow_mut().pop_front()
    }

    fn tell(self: &Rc<Self>) {
        // Otherwise the events wait for `Window::step`.
        if self.is_telling.replace(true) {
            return;
        }
        let handler = self.handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            let mut window = Window { inner: self.clone(), is_owner: false };
            while let Some(e) = self.next_event() {
                if let Some(e) = handler(&mut window, e) {
                    self.usual(e);
                }
            }
            // Unless it has been replaced or the window has been dropped in the meantime.
            if !self.window.get().is_null() {
                self.handler.borrow_mut().get_or_insert(handler);
            }
        }
        self.is_telling.set(false);
    }

    fn usual(self: &Rc<Self>, e: Event) {
        let window = self.window.get();
        match e {
            Event::Title(t) if !self.is_child => self.set_title(&t),
            Event::Cursor(name) => {
                let c = cursor(name);
                self.cursor.set(c);
                if self.is_tracking.get() {
                    // SAFETY: It belongs to the system.
                    unsafe { sys::SetCursor(c) };
                }
            }
            Event::Copy(text) => clipboard::write(window, &text),
            Event::Paste => {
                if let Some(t) = clipboard::read(window) {
                    self.input(Input::Paste(t));
                }
            }
            Event::TextInput(t) => self.set_text_input(t.map(|t| t.caret)),
            Event::Fullscreen(on) => self.set_fullscreen(on),
            Event::Alert(text) => {
                let (text, title) = (wide(&text), wide(""));
                const INFORMATION: u32 = 0x40;
                // SAFETY: The texts live until this returns.
                unsafe { sys::MessageBoxW(window, text.as_ptr(), title.as_ptr(), INFORMATION) };
            }
            Event::ChooseFiles { multiple, accept } => {
                let paths = files::ask(window, multiple, &accept);
                self.input(Input::Files(paths.iter().filter_map(|p| File::read(p).ok()).collect()));
            }
            Event::Close if !self.is_child => self.close(),
            _ => {}
        }
    }

    fn set_title(&self, title: &str) {
        let title = wide(title);
        // SAFETY: The text lives until this returns.
        unsafe { sys::SetWindowTextW(self.window.get(), title.as_ptr()) };
    }

    fn set_fullscreen(&self, on: bool) {
        let window = self.window.get();
        if self.is_child || window.is_null() || on == self.before.get().is_some() {
            return;
        }
        const CHANGED: u32 = 0x20 | 0x200;
        // SAFETY: The window exists, and the structs have the sizes that they say.
        unsafe {
            if on {
                let zero = Point::default();
                let mut p = sys::Placement {
                    length: size_of::<sys::Placement>() as u32,
                    flags: 0,
                    show: 0,
                    min: zero,
                    max: zero,
                    normal: Rect::default(),
                };
                let Some(m) = monitor(window) else { return };
                sys::GetWindowPlacement(window, &mut p);
                let style = sys::GetWindowLongPtrW(window, STYLE);
                self.before.set(Some((style, p)));
                sys::SetWindowLongPtrW(window, STYLE, style & !(OVERLAPPED as isize));
                let a = m.area;
                let (width, height) = (a.right - a.left, a.bottom - a.top);
                sys::SetWindowPos(window, null_mut(), a.left, a.top, width, height, CHANGED);
            } else if let Some((style, p)) = self.before.take() {
                sys::SetWindowLongPtrW(window, STYLE, style);
                sys::SetWindowPlacement(window, &p);
                const KEEP: u32 = 0x1 | 0x2 | 0x4;
                sys::SetWindowPos(window, null_mut(), 0, 0, 0, 0, KEEP | CHANGED);
            }
        }
    }

    fn close(&self) {
        self.is_open.set(false);
        self.destroy();
    }

    fn destroy(&self) {
        let window = self.window.replace(null_mut());
        self.waker.window.store(0, Ordering::Release);
        if !window.is_null() {
            // SAFETY: It exists and belongs to this thread, because this cannot be sent to others.
            unsafe { sys::DestroyWindow(window) };
        }
    }

    // ---- what the user does ----

    fn at(&self, l: isize) -> (f32, f32) {
        let half = |v: isize| v as u16 as i16 as f32 / self.scale();
        (half(l), half(l >> 16))
    }

    fn pointer(self: &Rc<Self>, phase: PointerPhase, button: Button, (x, y): (f32, f32)) -> bool {
        let pressure = if self.buttons.get() != 0 { 0.5 } else { 0.0 };
        let kind = PointerKind::Mouse;
        self.input(Input::Pointer(PointerEvent { phase, kind, x, y, button, id: 0, pressure, modifiers: modifiers() }))
    }

    fn button(self: &Rc<Self>, button: Button, down: bool, l: isize) {
        let window = self.window.get();
        let bit = 1 << button as u32;
        let before = self.buttons.get();
        self.buttons.set(if down { before | bit } else { before & !bit });
        // SAFETY: The window exists.
        unsafe {
            if down && before == 0 {
                // Movements outside of the window are of interest as well.
                sys::SetCapture(window);
                if sys::GetFocus() != window {
                    sys::SetFocus(window);
                }
            }
        }
        self.pointer(if down { PointerPhase::Down } else { PointerPhase::Up }, button, self.at(l));
        if !down && self.buttons.get() == 0 {
            // SAFETY: There is nothing to take care of.
            unsafe { sys::ReleaseCapture() };
        }
    }

    fn wheel(self: &Rc<Self>, w: usize, l: isize, is_across: bool) {
        let mut at = Point { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
        // SAFETY: The window exists.
        unsafe { sys::ScreenToClient(self.window.get(), &mut at) };
        let steps = (w >> 16) as i16 as f32 / 120.0;
        let m = modifiers();
        let by = steps * STEP;
        let (dx, dy) = match is_across {
            true => (by, 0.0),
            // As everywhere, shift makes a wheel go sideways.
            false if m == (Modifiers { shift: true, ..Modifiers::default() }) => (-by, 0.0),
            false => (0.0, -by),
        };
        let scale = self.scale();
        self.input(Input::Wheel(at.x as f32 / scale, at.y as f32 / scale, dx, dy, m));
    }

    /// Fingers and pens. Returns whether it was one.
    fn touch(self: &Rc<Self>, message: u32, w: usize) -> bool {
        // SAFETY: All bytes of it can be zero.
        let mut p: sys::PointerInfo = unsafe { std::mem::zeroed() };
        // SAFETY: The system fills it in.
        if unsafe { sys::GetPointerInfo(w as u16 as u32, &mut p) } == 0 {
            return false;
        }
        let kind = match p.kind {
            2 => PointerKind::Touch,
            3 => PointerKind::Pen,
            _ => return false,
        };
        const CANCELLED: u32 = 0x8000;
        let phase = match message {
            _ if p.flags & CANCELLED != 0 || message == POINTER_LOST => PointerPhase::Cancel,
            POINTER_DOWN => PointerPhase::Down,
            POINTER_UP => PointerPhase::Up,
            _ => PointerPhase::Move,
        };
        let mut at = p.at;
        // SAFETY: The window exists.
        unsafe { sys::ScreenToClient(self.window.get(), &mut at) };
        let (x, y) = (at.x as f32 / self.scale(), at.y as f32 / self.scale());
        let pressure = if phase == PointerPhase::Up { 0.0 } else { 0.5 };
        let (button, id) = (Button::Left, p.id as _);
        self.input(Input::Pointer(PointerEvent { phase, kind, x, y, button, id, pressure, modifiers: modifiers() }));
        true
    }

    /// A key goes down or up. Returns whether the page has used it.
    fn key(self: &Rc<Self>, message: u32, w: usize, l: isize) -> bool {
        let (key, scan) = (w as u32 & 0xff, (l >> 16) as u8);
        let (is_extended, was_down) = (l >> 24 & 1 != 0, l >> 30 & 1 != 0);
        let down = matches!(message, KEY_DOWN | SYSTEM_KEY_DOWN);
        const OF_INPUT_METHOD: u32 = 0xe5;
        if key == OF_INPUT_METHOD {
            return true;
        }
        // Its characters are waiting already.
        let mut text = String::new();
        let mut is_dead = false;
        if message == KEY_DOWN {
            let mut units = Vec::new();
            let mut m = NO_MESSAGE;
            const REMOVE: u32 = 1;
            // SAFETY: The message is filled in before it is used.
            while unsafe { sys::PeekMessageW(&mut m, self.window.get(), CHARACTER, DEAD_CHARACTER, REMOVE) } != 0 {
                if m.message == DEAD_CHARACTER { is_dead = true } else { units.push(m.w as u16) }
            }
            text = String::from_utf16_lossy(&units).chars().filter(|c| !c.is_control()).collect();
        }
        let mut modifiers = modifiers();
        if !text.is_empty() {
            // The key at the right that gives third characters is reported as these two.
            if modifiers.control && modifiers.alt {
                (modifiers.control, modifiers.alt) = (false, false);
            }
        }
        const ALT: u32 = 0x12;
        const LEFT_CONTROL: i32 = 0xa2;
        // SAFETY: There is nothing to take care of.
        let is_third = key == ALT && is_extended && unsafe { sys::GetKeyState(LEFT_CONTROL) } < 0;
        let name = match keys::name(key) {
            _ if is_third => "AltGraph".to_string(),
            Some(n) => n.to_string(),
            None if is_dead && text.is_empty() => "Dead".into(),
            None if !text.is_empty() => text.clone(),
            None => character(key, scan as u32).unwrap_or_else(|| "Unidentified".into()),
        };
        let key =
            Key { key: name, code: keys::code(scan, is_extended).into(), down, repeat: down && was_down, modifiers };
        let mut is_used = self.input(Input::Key(key.clone()));
        if !is_used
            && self.shortcuts
            && let Some(s) = Shortcut::of(&key)
        {
            self.shortcut(s);
            is_used = true;
        }
        if !is_used && !text.is_empty() && !modifiers.control && !modifiers.meta {
            self.input(Input::Text(text));
            is_used = true;
        }
        self.skip_character.set(is_used);
        is_used
    }

    /// Characters that do not come from a key.
    fn character(self: &Rc<Self>, unit: u16) {
        let units = match (self.surrogate.replace(0), unit) {
            (_, 0xd800..=0xdbff) => return self.surrogate.set(unit),
            (0, u) => vec![u],
            (first, u) => vec![first, u],
        };
        let text: String = String::from_utf16_lossy(&units).chars().filter(|c| !c.is_control()).collect();
        if !text.is_empty() {
            self.input(Input::Text(text));
        }
    }

    fn shortcut(self: &Rc<Self>, s: Shortcut) {
        match s {
            Shortcut::Fullscreen => self.set_fullscreen(self.before.get().is_none()),
            Shortcut::ZoomIn | Shortcut::ZoomOut | Shortcut::ZoomReset => {
                self.set_scale(self.base_scale.get(), s.zoom(self.zoom.get()));
            }
            _ => {
                if let Some(mut view) = self.try_view() {
                    match s {
                        Shortcut::Back => drop(view.go(-1)),
                        Shortcut::Forward => drop(view.go(1)),
                        _ => view.reload(),
                    }
                }
                self.pump();
            }
        }
    }

    // ---- input methods ----

    /// Tells where text is entered, or that there is no such place.
    fn set_text_input(&self, caret: Option<[f32; 4]>) {
        let window = self.window.get();
        const DEFAULT: u32 = 0x10;
        // SAFETY: The window exists or this fails. Without a context, keys go to the page only.
        unsafe { sys::ImmAssociateContextEx(window, null_mut(), if caret.is_some() { DEFAULT } else { 0 }) };
        let Some(caret) = caret else { return };
        self.with_input_method(|c| {
            let [x, y, width, height] = caret.map(|v| (v * self.scale()).round() as i32);
            let at = Point { x, y };
            let area = Rect { left: x, top: y, right: x + width.max(1), bottom: y + height };
            const POINT: u32 = 2;
            const EXCLUDE: u32 = 0x80;
            // SAFETY: The structs live until the functions return.
            unsafe {
                sys::ImmSetCompositionWindow(c, &sys::CompositionForm { style: POINT, at, area });
                sys::ImmSetCandidateWindow(c, &sys::CandidateForm { index: 0, style: EXCLUDE, at, area });
            }
        });
    }

    fn with_input_method(&self, f: impl FnOnce(Handle)) {
        let window = self.window.get();
        // SAFETY: The context is given back below.
        let c = unsafe { sys::ImmGetContext(window) };
        if !c.is_null() {
            f(c);
            // SAFETY: It has been taken above.
            unsafe { sys::ImmReleaseContext(window, c) };
        }
    }

    fn composition(self: &Rc<Self>, l: isize) {
        const RESULT: u32 = 0x800;
        const TEXT: u32 = 0x8;
        const CURSOR: u32 = 0x80;
        const ATTRIBUTES: u32 = 0x10;
        let read = |c: Handle, what: u32| -> Vec<u8> {
            // SAFETY: There is room for as many bytes as it is told.
            unsafe {
                let n = sys::ImmGetCompositionStringW(c, what, null_mut(), 0).max(0);
                let mut out = vec![0u8; n as usize];
                sys::ImmGetCompositionStringW(c, what, out.as_mut_ptr().cast(), n as u32);
                out
            }
        };
        let units = |b: Vec<u8>| -> Vec<u16> { b.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect() };
        let (mut result, mut text) = (None, None);
        self.with_input_method(|c| {
            if l as u32 & RESULT != 0 {
                result = Some(units(read(c, RESULT)));
            }
            if l as u32 & TEXT != 0 {
                // SAFETY: Without a place for it, the number is returned.
                let cursor = unsafe { sys::ImmGetCompositionStringW(c, CURSOR, null_mut(), 0) } & 0xffff;
                text = Some((units(read(c, TEXT)), read(c, ATTRIBUTES), cursor as usize));
            }
        });
        if let Some(r) = result {
            self.is_composing.set(false);
            self.input(Input::Text(from_wide(&r)));
        }
        if let Some((text, attributes, cursor)) = text {
            // The part that is being worked on, or else the cursor.
            let is_target = |a: &u8| matches!(a, 1 | 3);
            let start = attributes.iter().position(is_target);
            let end = attributes.iter().rposition(is_target).map(|i| i + 1);
            let (start, end) = start.zip(end).unwrap_or((cursor, cursor));
            let bytes = |i: usize| String::from_utf16_lossy(&text[..i.min(text.len())]).len();
            let selected = Some((bytes(start), bytes(end)));
            self.is_composing.set(!text.is_empty());
            self.input(Input::Compose(String::from_utf16_lossy(&text), selected));
        }
    }

    // ---- messages ----

    /// Handles a message. Returns nothing if the system should do what it usually does.
    fn message(self: &Rc<Self>, message: u32, w: usize, l: isize) -> Option<isize> {
        match message {
            WAKE => {
                self.waker.is_awake.store(false, Ordering::Release);
                self.pump();
            }
            FRAME => {
                self.awaits_frame.set(false);
                self.draw();
                self.pump();
            }
            0x113 if w == TIMER => {
                // SAFETY: The window exists.
                unsafe { sys::KillTimer(self.window.get(), TIMER) };
                self.pump();
            }
            // Painting, and erasing before that.
            0x0f => {
                let window = self.window.get();
                let mut p = sys::Paint {
                    dc: null_mut(),
                    erase: 0,
                    area: Rect::default(),
                    restore: 0,
                    update: 0,
                    reserved: [0; 32],
                };
                // SAFETY: Both are called for each such message.
                unsafe {
                    let dc = sys::BeginPaint(window, &mut p);
                    let a = p.area;
                    self.show(dc, IRect::new(a.left, a.top, a.right, a.bottom));
                    sys::EndPaint(window, &p);
                }
            }
            0x14 => return Some(1),
            // The size.
            0x05 => {
                const MINIMIZED: usize = 1;
                let was_visible = self.is_visible.replace(w != MINIMIZED);
                if w != MINIMIZED {
                    self.resize(l as u16 as u32, (l >> 16) as u16 as u32);
                    if !was_visible {
                        self.pump();
                    }
                }
            }
            0x02e0 if !self.is_child => {
                if !self.has_own_scale {
                    self.base_scale.set((w as u16).max(48) as f32 / 96.0);
                }
                // SAFETY: The message comes with a place for the window.
                unsafe {
                    let r = *(l as *const Rect);
                    const KEEP_ORDER: u32 = 0x4 | 0x10;
                    let (width, height) = (r.right - r.left, r.bottom - r.top);
                    sys::SetWindowPos(self.window.get(), null_mut(), r.left, r.top, width, height, KEEP_ORDER);
                }
                self.input(Input::Resize);
            }
            0x02e3 if self.is_child && !self.has_own_scale => {
                // SAFETY: The window exists.
                let dpi = unsafe { sys::GetDpiForWindow(self.window.get()) };
                self.set_scale(dpi.max(48) as f32 / 96.0, self.zoom.get());
            }

            // The mouse.
            0x200 => {
                if !self.is_tracking.replace(true) {
                    const LEAVE: u32 = 2;
                    let size = size_of::<sys::TrackMouse>() as u32;
                    let mut t = sys::TrackMouse { size, flags: LEAVE, window: self.window.get(), hover_time: 0 };
                    // SAFETY: The struct has the size that it says.
                    unsafe { sys::TrackMouseEvent(&mut t) };
                }
                self.pointer(PointerPhase::Move, Button::Left, self.at(l));
            }
            0x2a3 => {
                self.is_tracking.set(false);
                self.pointer(PointerPhase::Leave, Button::Left, (-1.0, -1.0));
            }
            0x201 | 0x203 => self.button(Button::Left, true, l),
            0x202 => self.button(Button::Left, false, l),
            0x204 | 0x206 => self.button(Button::Right, true, l),
            0x205 => self.button(Button::Right, false, l),
            0x207 | 0x209 => self.button(Button::Middle, true, l),
            0x208 => self.button(Button::Middle, false, l),
            0x20b..=0x20d => {
                let button = if w >> 16 & 0xffff == 1 { Button::Back } else { Button::Forward };
                self.button(button, message != 0x20c, l);
                return Some(1);
            }
            // Something else has taken the mouse.
            0x215 if self.buttons.replace(0) != 0 => {
                self.pointer(PointerPhase::Cancel, Button::Left, (0.0, 0.0));
            }
            0x20a => self.wheel(w, l, false),
            0x20e => self.wheel(w, l, true),
            0x20 if l as u16 == 1 => {
                // SAFETY: It belongs to the system.
                unsafe { sys::SetCursor(self.cursor.get()) };
                return Some(1);
            }
            POINTER_UPDATE | POINTER_DOWN | POINTER_UP | POINTER_LOST if self.touch(message, w) => {}

            // The keyboard.
            KEY_DOWN | KEY_UP | SYSTEM_KEY_DOWN | SYSTEM_KEY_UP => {
                if !self.key(message, w, l) {
                    return None;
                }
            }
            CHARACTER => self.character(w as u16),
            // Otherwise there would be a sound, because no menu knows it.
            0x106 if self.skip_character.get() => {}
            // All keys are wanted, also in dialogs.
            0x87 => return Some(0x4 | 0x80 | 0x1),
            0x07 => drop(self.input(Input::Focus(true))),
            0x08 => drop(self.input(Input::Focus(false))),

            // Input methods. The text is shown by the page itself.
            0x281 => {
                const SHOW_TEXT: isize = 0x8000_0000;
                // SAFETY: The message is passed on.
                return Some(unsafe { sys::DefWindowProcW(self.window.get(), message, w, l & !SHOW_TEXT) });
            }
            0x10d => {}
            0x10f => self.composition(l),
            0x10e => {
                if self.is_composing.replace(false) {
                    self.input(Input::Compose(String::new(), None));
                }
            }

            0x10 if !self.is_child => self.close(),
            _ => return None,
        }
        Some(0)
    }
}

const KEY_DOWN: u32 = 0x100;
const KEY_UP: u32 = 0x101;
const CHARACTER: u32 = 0x102;
const DEAD_CHARACTER: u32 = 0x103;
const SYSTEM_KEY_DOWN: u32 = 0x104;
const SYSTEM_KEY_UP: u32 = 0x105;
const POINTER_UPDATE: u32 = 0x245;
const POINTER_DOWN: u32 = 0x246;
const POINTER_UP: u32 = 0x247;
const POINTER_LOST: u32 = 0x24c;

fn modifiers() -> Modifiers {
    // SAFETY: There is nothing to take care of.
    let is_down = |k: i32| unsafe { sys::GetKeyState(k) } < 0;
    Modifiers { shift: is_down(0x10), control: is_down(0x11), alt: is_down(0x12), meta: is_down(0x5b) || is_down(0x5c) }
}

/// What a key would write without Ctrl and Alt.
fn character(key: u32, scan: u32) -> Option<String> {
    let mut state = [0u8; 256];
    let mut out = [0u16; 8];
    // SAFETY: Both arrays are as large as the functions expect.
    let n = unsafe {
        sys::GetKeyboardState(state.as_mut_ptr());
        for k in [0x11, 0x12, 0xa2, 0xa3, 0xa4, 0xa5] {
            state[k] = 0;
        }
        const KEEP_STATE: u32 = 4;
        sys::ToUnicode(key, scan, state.as_ptr(), out.as_mut_ptr(), out.len() as i32, KEEP_STATE)
    };
    let text = String::from_utf16_lossy(out.get(..usize::try_from(n).ok()?)?);
    (!text.is_empty() && !text.contains(char::is_control)).then_some(text)
}

/// What the system calls for each message of a window.
unsafe extern "system" fn procedure(window: Handle, message: u32, w: usize, l: isize) -> isize {
    const DESTROYED: u32 = 0x82;
    // SAFETY: This is either null or what `Window::new` has stored, which counts as one owner until
    // the last message.
    let inner = unsafe {
        let p = sys::GetWindowLongPtrW(window, USER_DATA) as *const Inner;
        if p.is_null() {
            return sys::DefWindowProcW(window, message, w, l);
        }
        if message == DESTROYED {
            sys::SetWindowLongPtrW(window, USER_DATA, 0);
        } else {
            Rc::increment_strong_count(p);
        }
        Rc::from_raw(p)
    };
    if message == DESTROYED {
        // Also if somebody else has destroyed it, such as its parent.
        inner.window.set(null_mut());
        inner.waker.window.store(0, Ordering::Release);
        inner.is_open.set(false);
    } else if !inner.window.get().is_null()
        && let Ok(Some(r)) = catch_unwind(AssertUnwindSafe(|| inner.message(message, w, l)))
    {
        return r;
    }
    // SAFETY: The message is passed on.
    unsafe { sys::DefWindowProcW(window, message, w, l) }
}
