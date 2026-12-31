//! Views, what the user does with them, and what they tell.

use crate::guard;
use crate::loader::{Load, Own, Owned, User, secure};
use crate::text::{give, items, sized, terminated, text};
use crate::value::tb_value;
use engine::{Button, Color, Config, Event, File, IRect, Key, Modifiers, Network, PointerEvent, PointerKind};
use engine::{PointerPhase, View, Wait};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::{ThreadId, current};
use std::time::Duration;

/// A view and the thread that it belongs to. Functions of the program can be called while the
/// view is busy, and could try to use it again; that is refused.
pub struct tb_view {
    owner: ThreadId,
    view: Rc<RefCell<View>>,
    events: RefCell<Events>,
    /// What has to know when something has been done with it.
    after: Option<Box<dyn Fn()>>,
}

impl tb_view {
    pub fn new(view: Rc<RefCell<View>>, after: Option<Box<dyn Fn()>>) -> tb_view {
        tb_view { owner: current().id(), view, events: RefCell::default(), after }
    }

    /// Lets C see an event, which stays valid until the next one. Returns nothing if the program
    /// looks at one right now.
    pub fn show(&self, e: Event) -> Option<tb_event> {
        let kind = number(&e);
        let (name, value) = e.to_value();
        let mut events = self.events.try_borrow_mut().ok()?;
        let told = events.told.insert((terminated(name), Box::new(value.into())));
        Some(tb_event { kind, name: told.0.as_ptr(), value: &*told.1 })
    }
}

#[derive(Default)]
struct Events {
    waiting: VecDeque<Event>,
    /// The latest event that C knows.
    told: Option<(CString, Box<tb_value>)>,
}

#[repr(C)]
pub struct tb_font {
    family: *const c_char,
    data: *const u8,
    length: usize,
}

#[repr(C)]
pub struct tb_config {
    size: usize,
    width: u32,
    height: u32,
    scale: f32,
    screen_width: u32,
    screen_height: u32,
    safe_area: [f32; 4],
    background: u32,
    threads: u32,
    memory_limit: usize,
    language: *const c_char,
    timezone: *const c_char,
    storage: *const c_char,
    fonts: *const tb_font,
    font_count: usize,
    dark: bool,
    reduced_motion: bool,
    touch: bool,
    read_files: bool,
    follow_links: bool,
    scrollbars: bool,
    manual_time: bool,
    user: *mut c_void,
    wake: Option<unsafe extern "C" fn(*mut c_void)>,
    load: Option<Load>,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct tb_rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[repr(C)]
pub struct tb_pointer {
    phase: i32,
    kind: i32,
    x: f32,
    y: f32,
    button: i32,
    id: i32,
    pressure: f32,
    modifiers: u32,
}

#[repr(C)]
pub struct tb_file {
    name: *const c_char,
    kind: *const c_char,
    data: *const u8,
    length: usize,
    modified: f64,
}

#[repr(C)]
pub struct tb_event {
    kind: c_int,
    name: *const c_char,
    value: *const tb_value,
}

/// Does something with a view, if there is one.
///
/// # Safety
/// `view` is null or comes from `tb_view_new` and still exists.
pub unsafe fn with<T>(view: *const tb_view, otherwise: T, f: impl FnOnce(&mut View) -> T) -> T {
    // SAFETY: Promised by the caller.
    let Some(v) = (unsafe { view.as_ref() }).filter(|v| v.owner == current().id()) else { return otherwise };
    let r = match v.view.try_borrow_mut() {
        Ok(mut v) => guard(otherwise, || f(&mut v)),
        Err(_) => return otherwise,
    };
    if let Some(f) = &v.after {
        f();
    }
    r
}

fn modifiers(bits: u32) -> Modifiers {
    Modifiers { shift: bits & 1 != 0, control: bits & 2 != 0, alt: bits & 4 != 0, meta: bits & 8 != 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_config_init(config: *mut tb_config) {
    if config.is_null() {
        return;
    }
    let d = Config::default();
    let new = tb_config {
        size: size_of::<tb_config>(),
        width: d.width,
        height: d.height,
        scale: d.scale,
        screen_width: 0,
        screen_height: 0,
        safe_area: d.safe_area,
        background: 0xffff_ffff,
        threads: 0,
        memory_limit: 0,
        language: c"en-US".as_ptr(),
        timezone: null_mut(),
        storage: null_mut(),
        fonts: null_mut(),
        font_count: 0,
        dark: d.dark,
        reduced_motion: d.reduced_motion,
        touch: d.touch,
        read_files: false,
        follow_links: d.follow_links,
        scrollbars: d.scrollbars,
        manual_time: d.manual_time,
        user: null_mut(),
        wake: None,
        load: None,
        release: None,
    };
    // SAFETY: As described in the header.
    unsafe { config.write(new) };
}

/// The settings as the engine knows them.
///
/// # Safety
/// The pointers in the settings are valid.
pub unsafe fn settings(c: &tb_config) -> Config {
    let d = Config::default();
    let rest = secure(if c.read_files { Network::with_files() } else { Network::default() });
    let user = Arc::new(Owned { user: User(c.user), release: c.release });
    let own = user.clone();
    let wake = c.wake.map(|f| -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(move || {
            // SAFETY: The program is ready to be called from any thread, as the header says.
            unsafe { f(own.user.0) }
        })
    });
    // SAFETY: Promised by the caller.
    let (language, timezone, storage, fonts) = unsafe {
        let fonts = items(c.fonts, c.font_count).iter();
        let fonts = fonts.map(|f| (text(f.family).unwrap_or_default().into_owned(), items(f.data, f.length).to_vec()));
        (text(c.language), text(c.timezone), text(c.storage), fonts.collect())
    };
    let [r, g, b, a] = c.background.to_be_bytes();
    Config {
        width: c.width,
        height: c.height,
        scale: c.scale,
        screen: (c.screen_width > 0 && c.screen_height > 0).then_some((c.screen_width, c.screen_height)),
        loader: Arc::new(Own { load: c.load, user, rest }),
        dark: c.dark,
        reduced_motion: c.reduced_motion,
        touch: c.touch,
        safe_area: c.safe_area,
        language: language.map_or(d.language, |l| l.into_owned()),
        timezone: timezone.map(|t| t.into_owned()).or_else(system_zone),
        background: Color::rgba8(r, g, b, a),
        fonts,
        memory_limit: Some(c.memory_limit).filter(|m| *m > 0),
        threads: if c.threads == 0 { d.threads } else { c.threads as usize },
        manual_time: c.manual_time,
        wake,
        storage: storage.map(|s| s.into_owned().into()),
        follow_links: c.follow_links,
        scrollbars: c.scrollbars,
    }
}

/// The settings, or nothing if they were made for another version of this library.
///
/// # Safety
/// The pointer is null or valid, as are those in the settings.
pub unsafe fn all_settings(config: *const tb_config) -> Option<Config> {
    // SAFETY: Promised by the caller.
    match unsafe { config.as_ref() } {
        None => Some(Config { timezone: system_zone(), ..Config::default() }),
        Some(c) if c.size != size_of::<tb_config>() => None,
        // SAFETY: Promised by the caller.
        Some(c) => Some(unsafe { settings(c) }),
    }
}

/// The time zone where the engine cannot find it out quickly itself.
fn system_zone() -> Option<String> {
    #[cfg(windows)]
    return tb_win32::time_zone();
    #[cfg(not(windows))]
    None
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_new(config: *const tb_config) -> *mut tb_view {
    // SAFETY: As described in the header.
    let Some(config) = (unsafe { all_settings(config) }) else { return null_mut() };
    guard(null_mut(), || {
        let view = Rc::new(RefCell::new(View::new(config)));
        Box::into_raw(Box::new(tb_view::new(view, None)))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_free(view: *mut tb_view) {
    // SAFETY: As described in the header.
    let is_busy = unsafe { view.as_ref() }.is_none_or(|v| v.view.try_borrow_mut().is_err());
    if !is_busy {
        // SAFETY: As described in the header.
        let v = unsafe { Box::from_raw(view) };
        guard((), || drop(v));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_load_html(
    view: *mut tb_view,
    html: *const c_char,
    length: usize,
    base: *const c_char,
) {
    // SAFETY: As described in the header.
    unsafe {
        let (html, base) = (sized(html, length), text(base));
        with(view, (), |v| v.load_html(&html, base.as_deref().unwrap_or("about:blank")));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_load_url(view: *mut tb_view, url: *const c_char) {
    // SAFETY: As described in the header.
    unsafe {
        let url = text(url).unwrap_or_default();
        with(view, (), |v| v.load_url(&url));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_reload(view: *mut tb_view) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), View::reload) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_go(view: *mut tb_view, by: c_int) -> bool {
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.go(by as isize)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_can_go(view: *mut tb_view, by: c_int) -> bool {
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.can_go(by as isize)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_url(view: *mut tb_view) -> *mut c_char {
    // SAFETY: As described in the header.
    give(unsafe { with(view, String::new(), View::url) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_title(view: *mut tb_view) -> *mut c_char {
    // SAFETY: As described in the header.
    give(unsafe { with(view, String::new(), View::title) })
}

/// A time from C, which can be anything.
fn time(milliseconds: f64) -> Duration {
    Duration::try_from_secs_f64((milliseconds / 1000.0).max(0.0)).unwrap_or(Duration::from_secs(1 << 30))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_run(view: *mut tb_view, milliseconds: *mut f64) -> c_int {
    // SAFETY: As described in the header.
    let wait = unsafe { with(view, Wait::Idle, View::run) };
    let (kind, time) = match wait {
        Wait::Frame => (0, 0.0),
        Wait::Until(t) => (1, t.as_secs_f64() * 1000.0),
        Wait::Idle => (2, f64::INFINITY),
    };
    if !milliseconds.is_null() {
        // SAFETY: As described in the header.
        unsafe { milliseconds.write(time) };
    }
    kind
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_settle(view: *mut tb_view, milliseconds: f64) -> bool {
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.settle(time(milliseconds))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_advance(view: *mut tb_view, milliseconds: f64) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.advance(milliseconds)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_frame(view: *mut tb_view, rects: *mut tb_rect, capacity: usize) -> usize {
    // SAFETY: As described in the header.
    let mut areas = unsafe { with(view, Vec::new(), View::frame) };
    if areas.len() > capacity && !areas.is_empty() {
        let all = areas
            .iter()
            .fold(areas[0], |a, b| IRect::new(a.x0.min(b.x0), a.y0.min(b.y0), a.x1.max(b.x1), a.y1.max(b.y1)));
        areas = vec![all];
    }
    if !rects.is_null() {
        for (i, a) in areas.iter().take(capacity).enumerate() {
            let r = tb_rect { x: a.x0, y: a.y0, width: a.x1 - a.x0, height: a.y1 - a.y0 };
            // SAFETY: There is space for `capacity` of them.
            unsafe { rects.add(i).write(r) };
        }
    }
    areas.len()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_paint(
    view: *mut tb_view,
    pixels: *mut c_void,
    stride: usize,
    area: *const tb_rect,
    format: c_int,
) {
    let pixels = pixels.cast::<u32>();
    // SAFETY: As described in the header.
    let area = unsafe { area.as_ref() };
    let f = |v: &mut View| {
        let (width, height) = v.size();
        let (w, h, row) = (width as usize, height as usize, stride / 4);
        if pixels.is_null() || !pixels.is_aligned() || !stride.is_multiple_of(4) || row < w || w == 0 || h == 0 {
            return;
        }
        // SAFETY: The program has a buffer for the whole view with rows of this length. The
        // last one can be shorter.
        let buffer = unsafe { std::slice::from_raw_parts_mut(pixels, row * (h - 1) + w) };
        let all = IRect::new(0, 0, width as i32, height as i32);
        let area = area.map_or(all, |a| {
            IRect::new(a.x, a.y, a.x.saturating_add(a.width), a.y.saturating_add(a.height)).intersect(&all)
        });
        if area.is_empty() {
            return;
        }
        v.paint(buffer, row, area);
        if format == 1 {
            engine::swap_red_and_blue(buffer, row, area);
        }
    };
    // SAFETY: As described in the header.
    unsafe { with(view, (), f) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_resize(view: *mut tb_view, width: u32, height: u32, scale: f32) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.resize(width, height, scale)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_invalidate(view: *mut tb_view) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), View::invalidate) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_set_dark(view: *mut tb_view, dark: bool) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.set_dark(dark)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_set_reduced_motion(view: *mut tb_view, on: bool) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.set_reduced_motion(on)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_set_safe_area(view: *mut tb_view, top: f32, right: f32, bottom: f32, left: f32) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.set_safe_area([top, right, bottom, left])) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_pointer(view: *mut tb_view, event: *const tb_pointer) -> bool {
    // SAFETY: As described in the header.
    let Some(e) = (unsafe { event.as_ref() }) else { return false };
    let event = PointerEvent {
        phase: match e.phase {
            1 => PointerPhase::Down,
            2 => PointerPhase::Up,
            3 => PointerPhase::Cancel,
            4 => PointerPhase::Leave,
            _ => PointerPhase::Move,
        },
        kind: match e.kind {
            1 => PointerKind::Touch,
            2 => PointerKind::Pen,
            _ => PointerKind::Mouse,
        },
        button: match e.button {
            1 => Button::Middle,
            2 => Button::Right,
            3 => Button::Back,
            4 => Button::Forward,
            _ => Button::Left,
        },
        x: e.x,
        y: e.y,
        id: e.id,
        pressure: e.pressure,
        modifiers: modifiers(e.modifiers),
    };
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.pointer(&event)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_wheel(view: *mut tb_view, x: f32, y: f32, dx: f32, dy: f32, keys: u32) -> bool {
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.wheel(x, y, dx, dy, modifiers(keys))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_key(
    view: *mut tb_view,
    key: *const c_char,
    code: *const c_char,
    down: bool,
    repeat: bool,
    keys: u32,
) -> bool {
    // SAFETY: As described in the header.
    let (key, code) = unsafe { (text(key).unwrap_or_default(), text(code).unwrap_or_default()) };
    let k = Key { key: key.into(), code: code.into(), down, repeat, modifiers: modifiers(keys) };
    // SAFETY: As described in the header.
    unsafe { with(view, false, |v| v.key(&k)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_text(view: *mut tb_view, content: *const c_char) {
    // SAFETY: As described in the header.
    unsafe {
        let s = text(content).unwrap_or_default();
        with(view, (), |v| v.text(&s));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_compose(view: *mut tb_view, content: *const c_char, start: i32, end: i32) {
    // SAFETY: As described in the header.
    unsafe {
        let s = text(content).unwrap_or_default();
        let selected = usize::try_from(start).ok().zip(usize::try_from(end).ok());
        with(view, (), |v| v.compose(&s, selected));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_paste(view: *mut tb_view, content: *const c_char) {
    // SAFETY: As described in the header.
    unsafe {
        let s = text(content).unwrap_or_default();
        with(view, (), |v| v.paste(&s));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_choose_files(view: *mut tb_view, files: *const tb_file, count: usize) {
    // SAFETY: As described in the header.
    let files = unsafe { items(files, count) };
    let files = files.iter().map(|f| {
        // SAFETY: As described in the header.
        let (name, kind, data) = unsafe { (text(f.name), text(f.kind), items(f.data, f.length)) };
        let text = |t: Option<std::borrow::Cow<str>>| t.unwrap_or_default().into_owned();
        File { name: text(name), kind: text(kind), bytes: data.into(), modified: f.modified }
    });
    let files: Vec<File> = files.collect();
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.choose_files(files)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_focus(view: *mut tb_view, on: bool) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), |v| v.focus(on)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_collect_garbage(view: *mut tb_view) {
    // SAFETY: As described in the header.
    unsafe { with(view, (), View::collect_garbage) }
}

/// The number of an event in the header.
fn number(e: &Event) -> c_int {
    match e {
        Event::Title(_) => 0,
        Event::ThemeColor(_) => 1,
        Event::Cursor(_) => 2,
        Event::Console { .. } => 3,
        Event::Message(_) => 4,
        Event::Navigate { .. } => 5,
        Event::Started { .. } => 6,
        Event::Loaded => 7,
        Event::Failed { .. } => 8,
        Event::Address(_) => 9,
        Event::Copy(_) => 10,
        Event::Paste => 11,
        Event::Download { .. } => 12,
        Event::ChooseFiles { .. } => 13,
        Event::TextInput(_) => 14,
        Event::Fullscreen(_) => 15,
        Event::Alert(_) => 16,
        Event::Print => 17,
        Event::Close => 18,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tb_view_next_event(view: *mut tb_view, event: *mut tb_event) -> bool {
    // SAFETY: As described in the header.
    let Some(Ok(mut events)) = (unsafe { view.as_ref() }).map(|v| v.events.try_borrow_mut()) else { return false };
    events.told = None;
    if events.waiting.is_empty() {
        // SAFETY: As described in the header.
        events.waiting = unsafe { with(view, Vec::new(), View::take_events) }.into();
    }
    let Some(e) = events.waiting.pop_front() else { return false };
    drop(events);
    // SAFETY: As described in the header.
    let new = unsafe { view.as_ref() }.and_then(|v| v.show(e));
    if let Some(new) = new.filter(|_| !event.is_null()) {
        // SAFETY: As described in the header.
        unsafe { event.write(new) };
    }
    true
}
