//! A page as an application sees it.

use crate::config::{Config, Event};
use crate::frame;
use crate::input::{self, Key, PointerEvent};
use crate::js::{self, checkpoint, hosting, window};
use crate::load::{self, Next};
use crate::page::{Clock, Page, Shared, page};
use crate::timers;
use crate::value::Value;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tb_gfx::IRect;
use tb_js::{JsResult, PromiseState, Throw, Vm};
use tb_net::{Request, Url, mime};

pub use crate::js::hosting::Answer;

/// What a view waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wait {
    /// Something has changed: call [`View::frame`] when the next picture is due.
    Frame,
    /// Call [`View::run`] again after this time.
    Until(Duration),
    /// Nothing happens unless the application or a loader does something.
    Idle,
}

/// Where a view has been.
struct Visit {
    url: String,
    /// Offsets of the window.
    scroll: (f32, f32),
}

/// A document in a window or a part of one.
pub struct View {
    vm: Vm,
    shared: Rc<Shared>,
    visits: Vec<Visit>,
    at: usize,
    events: VecDeque<Event>,
    bound: hosting::Bound,
    /// How many pages there have been.
    opened: u64,
    /// The latest picture that nobody has asked for.
    last_frame: Option<Instant>,
}

impl View {
    /// Makes a view with an empty page.
    pub fn new(config: Config) -> View {
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        let (own, theirs) = (signal.clone(), config.wake.clone());
        let wake = Arc::new(move || {
            if let Ok(mut s) = own.0.lock() {
                *s = true;
            }
            own.1.notify_all();
            if let Some(w) = &theirs {
                w();
            }
        });
        let clock = Clock::new(config.manual_time);
        let shared = Rc::new(Shared {
            config,
            wake,
            signal,
            clock,
            storages: Default::default(),
            interrupt: Default::default(),
        });
        let bound = hosting::Bound::default();
        let url = Url::parse("about:blank").expect("is a valid address");
        let vm = make_vm(&shared, url, &bound);
        let mut view =
            View { vm, shared, visits: Vec::new(), at: 0, events: VecDeque::new(), bound, opened: 0, last_frame: None };
        load::open(&mut view.vm, "");
        view
    }

    fn page(&mut self) -> &mut Page {
        page(&mut self.vm)
    }

    // ---- loading ---------------------------------------------------------------------------

    /// Shows a document. `base` is its address, which relative ones are based on.
    pub fn load_html(&mut self, html: &str, base: &str) {
        let url = Url::parse(base).or_else(|| Url::parse("about:blank")).expect("is a valid address");
        self.open(url, html, true);
    }

    /// Loads a page. The one before stays until it has arrived.
    pub fn load_url(&mut self, url: &str) {
        let Some(u) = Url::parse(url) else {
            let failed = Event::Failed { url: url.into(), why: "The address is not valid".into() };
            self.events.push_back(failed);
            return;
        };
        self.start(Request::get(u), true);
    }

    pub fn reload(&mut self) {
        let url = self.page().url.clone();
        self.start(Request::get(url), false);
    }

    fn start(&mut self, request: Request, is_new: bool) {
        let p = self.page();
        load::navigate(p, request, is_new);
    }

    fn open(&mut self, url: Url, html: &str, is_new: bool) {
        self.leave();
        let mut fresh = make_vm(&self.shared, url.clone(), &self.bound);
        let size = {
            let d = self.page().styler.device();
            (d.viewport, d.scale, d.dark, d.reduced_motion, d.safe_area, d.screen, d.mouse)
        };
        page(&mut fresh).set_device(|d| {
            (d.viewport, d.scale, d.dark, d.reduced_motion, d.safe_area, d.screen, d.mouse) = size;
        });
        let old = std::mem::replace(&mut self.vm, fresh);
        self.opened += 1;
        drop(old);
        self.events.push_back(Event::Started { url: url.to_string() });
        let visit = Visit { url: url.to_string(), scroll: (0.0, 0.0) };
        if is_new || self.visits.is_empty() {
            self.visits.truncate(self.at + 1);
            self.visits.push(visit);
            self.at = self.visits.len() - 1;
        } else {
            self.visits[self.at].url = visit.url;
        }
        load::open(&mut self.vm, html);
        let scroll = self.visits[self.at].scroll;
        self.page().load.scroll = Some(scroll).filter(|s| *s != (0.0, 0.0));
    }

    /// Takes over what remains to be told of a page that goes away.
    fn leave(&mut self) {
        window::leave(&mut self.vm);
        let p = page(&mut self.vm);
        let scroll = p.scroll_offset(tb_dom::Document::ROOT);
        let mut events = std::mem::take(&mut p.out);
        self.events.append(&mut events);
        if let Some(v) = self.visits.get_mut(self.at) {
            v.scroll = scroll;
        }
    }

    /// Goes to a page before or after this one. Returns whether there is one.
    pub fn go(&mut self, by: isize) -> bool {
        if by == 0 {
            self.reload();
            return true;
        }
        if window::go(&mut self.vm, by) {
            checkpoint(&mut self.vm);
            return true;
        }
        let Some(at) = self.at.checked_add_signed(by).filter(|a| *a < self.visits.len()) else { return false };
        let scroll = self.page().scroll_offset(tb_dom::Document::ROOT);
        self.visits[self.at].scroll = scroll;
        self.at = at;
        let url = self.visits[at].url.clone();
        if let Some(u) = Url::parse(&url) {
            self.start(Request::get(u), false);
        }
        true
    }
    pub fn can_go(&mut self, by: isize) -> bool {
        window::can_go(&mut self.vm, by) || self.at.checked_add_signed(by).is_some_and(|a| a < self.visits.len())
    }

    pub fn url(&mut self) -> String {
        self.page().url.to_string()
    }
    pub fn title(&mut self) -> String {
        self.page().title.clone()
    }

    // ---- running ---------------------------------------------------------------------------

    /// Does everything that can be done now: takes in what has been loaded, runs scripts and
    /// timers. To be called whenever the application has done something with the view and
    /// when it is woken up.
    pub fn run(&mut self) -> Wait {
        if let Ok(mut s) = self.shared.signal.0.lock() {
            *s = false;
        }
        let p = self.page();
        p.now = p.time();
        for _ in 0..4 {
            load::receive(&mut self.vm);
            hosting::take_answers(&mut self.vm);
            load::advance(&mut self.vm);
            timers::run(&mut self.vm);
            let Some(next) = page(&mut self.vm).load.next.take() else { break };
            self.follow(next);
        }
        frame::wait(&mut self.vm)
    }

    /// Does what the page wants to happen to the view.
    fn follow(&mut self, next: Next) {
        match next {
            Next::Go(by) => {
                self.go(by);
            }
            Next::Loaded { head, result, is_new } => {
                let url = Url::parse(&head.url).unwrap_or_else(|| self.page().url.clone());
                match result {
                    Ok(data) if load::is_file(&head) => self.events.push_back(load::download(&head, None, data)),
                    Ok(data) => {
                        let kind = head.header("content-type").unwrap_or("text/html");
                        let html = as_html(&data, kind, &url);
                        self.open(url, &html, is_new);
                    }
                    Err(why) => self.events.push_back(Event::Failed { url: url.to_string(), why }),
                }
            }
        }
    }

    /// Waits until there is something to do, but not longer than `limit`. For applications
    /// without a loop of their own.
    pub fn wait(&mut self, limit: Duration) {
        let (lock, news) = &*self.shared.signal;
        let Ok(s) = lock.lock() else { return };
        if !*s {
            drop(news.wait_timeout(s, limit));
        }
    }

    /// Runs until the page has been loaded, everything that it has asked for has arrived, and
    /// nothing is left to be done, or time is up. Timers that are far away do not count, and
    /// movements only for two seconds. Returns whether it is complete.
    pub fn settle(&mut self, limit: Duration) -> bool {
        const MOVING: Duration = Duration::from_secs(2);
        let start = Instant::now();
        let mut complete = None;
        loop {
            let wait = self.run();
            let p = self.page();
            let is_waiting = p.res.decoding > 0 || !p.res.jobs.is_empty() || p.js.calls.is_open();
            let done = p.load.is_complete() && !is_waiting;
            if !done {
                complete = None;
            }
            let left = limit.saturating_sub(start.elapsed());
            let is_quiet = match wait {
                Wait::Idle => true,
                Wait::Until(d) => d > Duration::from_millis(50),
                Wait::Frame => false,
            };
            if left.is_zero() || done && (is_quiet || complete.get_or_insert_with(Instant::now).elapsed() > MOVING) {
                return done;
            }
            self.step(wait, left);
        }
    }

    /// Runs the page for a while, with what moves on it.
    pub fn run_for(&mut self, time: Duration) {
        let start = Instant::now();
        loop {
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return;
            }
            let wait = self.run();
            self.step(wait, left);
        }
    }

    /// Does what [`View::run`] has told to do next.
    fn step(&mut self, wait: Wait, limit: Duration) {
        match wait {
            Wait::Idle => self.wait(limit),
            Wait::Until(d) => self.wait(d.min(limit)),
            Wait::Frame => {
                // Nobody looks at the pictures, but more of them would only cost time.
                const PAUSE: Duration = Duration::from_millis(4);
                if let Some(t) = self.last_frame {
                    std::thread::sleep(PAUSE.saturating_sub(t.elapsed()).min(limit));
                }
                self.last_frame = Some(Instant::now());
                self.frame();
            }
        }
    }

    /// Lets time pass if it does not do that by itself.
    pub fn advance(&mut self, milliseconds: f64) {
        if let Some(t) = &self.shared.clock.manual {
            t.set(t.get() + milliseconds);
        }
    }

    /// Everything that the page has to tell since the last time.
    pub fn take_events(&mut self) -> Vec<Event> {
        let mut out: Vec<Event> = self.events.drain(..).collect();
        out.extend(self.page().out.drain(..));
        out
    }

    // ---- pictures --------------------------------------------------------------------------

    /// Prepares the next picture. Returns the parts of the window that have changed, which
    /// are then to be drawn with [`View::paint`].
    pub fn frame(&mut self) -> Vec<IRect> {
        frame::frame(&mut self.vm)
    }

    /// Draws a part of the window into a buffer of the size of the whole. Pixels have their
    /// red part in the lowest byte and are multiplied with their opacity.
    pub fn paint(&mut self, pixels: &mut [u32], stride: usize, area: IRect) {
        self.page().draw(pixels, stride, area);
    }

    /// The whole window as a new picture.
    pub fn picture(&mut self) -> (u32, u32, Vec<u32>) {
        self.frame();
        let w = self.page().window();
        let mut pixels = vec![0; (w.width() * w.height()) as usize];
        self.paint(&mut pixels, w.width() as usize, w);
        (w.width() as u32, w.height() as u32, pixels)
    }

    /// The size of the window in device pixels.
    pub fn size(&mut self) -> (u32, u32) {
        let w = self.page().window();
        (w.width() as u32, w.height() as u32)
    }

    /// Sets the size of the window in device pixels, and how many of them are a CSS pixel.
    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        let p = self.page();
        let old = p.window();
        p.set_device(|d| {
            d.viewport = (width as f32 / scale, height as f32 / scale);
            d.scale = scale;
        });
        let new = p.window();
        if old != new {
            p.is_resized = true;
            p.stale.push(new);
            p.needs_paint = true;
        }
    }

    /// The whole window has to be drawn again, for example since the buffer is a new one.
    pub fn invalidate(&mut self) {
        let p = self.page();
        p.stale.push(p.window());
        p.needs_paint = true;
    }

    pub fn set_dark(&mut self, dark: bool) {
        let p = self.page();
        p.set_device(|d| d.dark = dark);
        p.is_resized = true;
    }

    pub fn set_reduced_motion(&mut self, on: bool) {
        let p = self.page();
        p.set_device(|d| d.reduced_motion = on);
        p.is_resized = true;
    }

    /// Space that is covered by the device at the top, right, bottom and left, in CSS pixels.
    pub fn set_safe_area(&mut self, area: [f32; 4]) {
        self.page().set_device(|d| d.safe_area = area);
    }

    // ---- input -----------------------------------------------------------------------------

    /// Tells what a mouse, a finger or a pen does. Returns whether the page has used it.
    pub fn pointer(&mut self, event: &PointerEvent) -> bool {
        let used = input::pointer(&mut self.vm, event);
        checkpoint(&mut self.vm);
        used
    }

    /// Turns the wheel at a point, by CSS pixels. Returns whether anything can use it.
    pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, keys: input::Modifiers) -> bool {
        let used = input::wheel(&mut self.vm, (x, y), (dx, dy), keys);
        checkpoint(&mut self.vm);
        used
    }

    /// A key goes down or up. Returns whether the page has used it.
    pub fn key(&mut self, key: &Key) -> bool {
        let used = input::key(&mut self.vm, key);
        checkpoint(&mut self.vm);
        used
    }

    /// Enters text where the focus is.
    pub fn text(&mut self, text: &str) {
        input::text(&mut self.vm, text);
        checkpoint(&mut self.vm);
    }

    /// Text that an input method is still working on, with the part of it that is selected,
    /// in bytes. An empty text ends it.
    pub fn compose(&mut self, text: &str, selected: Option<(usize, usize)>) {
        input::compose(&mut self.vm, text, selected);
        checkpoint(&mut self.vm);
    }

    /// The content of the clipboard, after [`Event::Paste`].
    pub fn paste(&mut self, text: &str) {
        input::paste(&mut self.vm, text);
        checkpoint(&mut self.vm);
    }

    /// The files that the user has chosen, after [`Event::ChooseFiles`].
    pub fn choose_files(&mut self, files: Vec<crate::File>) {
        input::choose_files(&mut self.vm, files);
        checkpoint(&mut self.vm);
    }

    /// The window gets the focus or loses it.
    pub fn focus(&mut self, on: bool) {
        input::focus_window(&mut self.vm, on);
        checkpoint(&mut self.vm);
    }

    // ---- scripts ---------------------------------------------------------------------------

    /// Runs a script and returns the value of its last expression. Promises are not waited
    /// for.
    pub fn eval(&mut self, source: &str) -> Result<Value, String> {
        let r = self.vm.eval("eval", source);
        self.outcome(r)
    }

    fn outcome(&mut self, r: JsResult<tb_js::Value>) -> Result<Value, String> {
        let out = match r {
            Ok(v) => {
                let slot = self.vm.protect(v);
                let r = Value::from_js(&mut self.vm, v);
                self.vm.unprotect(slot);
                r.map_err(|t| self.vm.describe_error(t.0))
            }
            Err(t) => Err(self.vm.describe_error(t.0)),
        };
        checkpoint(&mut self.vm);
        out
    }

    /// Runs a script like [`View::eval`]. If its value is a promise, the page goes on until that
    /// has an outcome, which is what is returned, or time is up. For applications without a loop
    /// of their own.
    pub fn eval_wait(&mut self, source: &str, limit: Duration) -> Result<Value, String> {
        let start = Instant::now();
        let promise = match self.vm.eval("eval", source) {
            Ok(v) if self.vm.promise_state(v).is_some() => self.vm.root(v),
            r => return self.outcome(r),
        };
        let opened = self.opened;
        if let Some(p) = promise.get().as_object() {
            // The caller gets to know it.
            self.vm.ignore_rejection(p);
        }
        checkpoint(&mut self.vm);
        loop {
            match self.vm.promise_state(promise.get()) {
                Some((PromiseState::Fulfilled, v)) => return self.outcome(Ok(v)),
                Some((PromiseState::Rejected, v)) => return self.outcome(Err(Throw(v))),
                _ => {}
            }
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err("The promise does not have an outcome yet".into());
            }
            let wait = self.run();
            if self.opened != opened {
                return Err("The page has been replaced by another one".into());
            }
            if self.vm.promise_state(promise.get()).is_some_and(|s| s.0 == PromiseState::Pending) {
                self.step(wait, left);
            }
        }
    }

    /// Gives pages a function `host.name(…)`.
    pub fn bind(&mut self, name: &str, f: impl Fn(&[Value]) -> Result<Value, String> + 'static) {
        self.bound.add(name, hosting::Function::Now(Rc::new(f)));
        hosting::define(&mut self.vm, &self.bound);
    }

    /// Gives pages a function `host.name(…)` that returns a promise. The [`Answer`] can be
    /// given from any thread.
    pub fn bind_async(&mut self, name: &str, f: impl Fn(Vec<Value>, Answer) + 'static) {
        self.bound.add(name, hosting::Function::Later(Rc::new(f)));
        hosting::define(&mut self.vm, &self.bound);
    }

    /// Sends a `message` event to `host`.
    pub fn post_message(&mut self, value: &Value) {
        hosting::message(&mut self.vm, value);
        checkpoint(&mut self.vm);
    }

    /// Something that ends a script that takes too long, from another thread: it is set to
    /// `true` for that. It stays the same for all pages.
    pub fn interrupt_handle(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.shared.interrupt.clone()
    }

    /// Frees memory that is not needed any more.
    pub fn collect_garbage(&mut self) {
        self.vm.collect();
    }

    /// For tests within this crate.
    #[doc(hidden)]
    pub fn vm(&mut self) -> &mut Vm {
        &mut self.vm
    }
}

fn make_vm(shared: &Rc<Shared>, url: Url, bound: &hosting::Bound) -> Vm {
    let c = &shared.config;
    let mut vm = Vm::new(Box::new(Page::new(shared.clone(), url)));
    if let Some(m) = c.memory_limit {
        vm.set_memory_limit(m);
    }
    vm.set_interrupt_flag(shared.interrupt.clone());
    vm.set_locale(&c.language);
    if let Some(z) = c.timezone.as_deref().and_then(tb_js::TimeZone::load) {
        vm.set_timezone(z);
    }
    js::install(&mut vm);
    hosting::define(&mut vm, bound);
    vm
}

/// Other kinds of documents as pages.
fn as_html(data: &[u8], kind: &str, url: &Url) -> String {
    let name = mime::parse(kind).0;
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    if name.starts_with("image/") && name != "image/svg+xml" {
        return format!(
            "<!DOCTYPE html><title>{0}</title><body style=\"margin:0;display:grid;place-items:center;min-height:100vh\">\
             <img alt=\"\" src=\"{0}\">",
            escape(&url.to_string())
        );
    }
    let text = mime::decode_text(data, kind);
    let is_page = name.is_empty() || name == "text/html" || name == "application/xhtml+xml" || name == "image/svg+xml";
    if is_page {
        return text;
    }
    let title = escape(&url.to_string());
    format!("<!DOCTYPE html><title>{title}</title><pre style=\"white-space:pre-wrap\">{}</pre>", escape(&text))
}
