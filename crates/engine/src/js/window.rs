//! The global object: the size of the window, scrolling, timers, the address, history and
//! storage.

use super::{
    LogLevel, R, Thing, call_reporting, class, dom_error, element, events, interface, key_text, name_value, new_thing,
    num_arg, opt_num_arg, opt_text_arg, page, plain_object, properties, proto, put, text_arg, this_thing, wrap,
};
use crate::config::Event;
use crate::load::{self, Next};
use crate::page::{Align, Page};
use crate::timers::What;
use events::{Init, Owner};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tb_css::condition::Media;
use tb_dom::{Document, NodeId};
use tb_js::{Args, HostClass, HostRef, JsResult, Marker, PropKey, Value, Vm, attr};
use tb_net::{Request, Url};

// ---- frames -----------------------------------------------------------------------------------

/// Functions that are called before the next picture, and lists of conditions that scripts
/// look at.
#[derive(Default)]
pub(crate) struct Frames {
    waiting: Vec<(u32, Value)>,
    /// Those that are being called now.
    running: Vec<(u32, Value)>,
    next: u32,
    queries: BTreeSet<u32>,
    /// The size that scripts know of.
    size: (f32, f32),
}

impl Frames {
    pub fn trace(&self, m: &mut Marker) {
        for f in self.waiting.iter().chain(&self.running) {
            m.mark(f.1);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

fn request_frame(vm: &mut Vm, args: Args) -> R {
    let f = args.get(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("parameter 1 is not of type 'Function'.");
    }
    let frames = &mut page(vm).js.frames;
    frames.next += 1;
    frames.waiting.push((frames.next, f));
    let id = frames.next;
    page(vm).wake_up();
    Ok(Value::uint(id))
}

fn cancel_frame(vm: &mut Vm, args: Args) -> R {
    let id = num_arg(vm, args, 0)?;
    let frames = &mut page(vm).js.frames;
    frames.waiting.retain(|f| f.0 as f64 != id);
    frames.running.retain(|f| f.0 as f64 != id);
    Ok(Value::UNDEFINED)
}

pub(crate) fn run_frames(vm: &mut Vm) {
    let p = page(vm);
    let time = p.now - p.start;
    let frames = &mut p.js.frames;
    frames.running = std::mem::take(&mut frames.waiting);
    // Taken from the end, so the first one comes first.
    frames.running.reverse();
    while let Some(f) = page(vm).js.frames.running.last().copied() {
        call_reporting(vm, f.1, Value::UNDEFINED, &[Value::num(time)]);
        page(vm).js.frames.running.retain(|r| r.0 != f.0);
        super::checkpoint(vm);
    }
}

// ---- conditions ----------------------------------------------------------------------------------

struct Query {
    media: Media,
    text: String,
    last: bool,
}
impl Thing for Query {
    fn is_target(&self) -> bool {
        true
    }
}

fn match_media(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let media = Media::from_text(&text);
    let last = media.holds(page(vm).styler.device());
    let proto = proto(vm, "MediaQueryList");
    let v = new_thing(vm, proto, Query { media, text, last });
    if let Some(id) = super::thing_id(vm, v) {
        page(vm).js.frames.queries.insert(id);
    }
    Ok(v)
}

fn query_matches(vm: &mut Vm, args: Args) -> R {
    let q = this_thing::<Query>(vm, args)?;
    let media = q.media.clone();
    Ok(Value::bool(media.holds(page(vm).styler.device())))
}

fn check_queries(vm: &mut Vm) {
    for id in page(vm).js.frames.queries.clone() {
        let p = page(vm);
        let device = p.styler.device().clone();
        let Some(q) = p.js.thing::<Query>(id) else {
            p.js.frames.queries.remove(&id);
            continue;
        };
        let now = q.media.holds(&device);
        if now == q.last {
            continue;
        }
        q.last = now;
        let text = q.text.clone();
        let text = vm.str(&text);
        let init = Init::new(&events::MEDIA_QUERY, "change").with("media", text).with("matches", Value::bool(now));
        events::fire(vm, Owner::Thing(id), init);
    }
}

impl Page {
    /// Queries whose changes somebody wants to know, although nothing else holds them.
    pub(crate) fn trace_queries(&self, m: &mut Marker) {
        for id in &self.js.frames.queries {
            if self.js.listeners.has(Owner::Thing(*id), "change")
                && let Some(w) = self.js.wrapper_of_thing(*id)
            {
                m.mark(w);
            }
        }
    }

    /// Lets the application know that there is something to do.
    pub(crate) fn wake_up(&self) {
        (self.shared.wake)();
    }
}

/// The window has another size or other settings.
pub(crate) fn resized(vm: &mut Vm) {
    let p = page(vm);
    let size = p.viewport();
    if std::mem::replace(&mut p.js.frames.size, size) != size {
        events::fire_simple(vm, Owner::Window, "resize");
        if let Some(o) = page(vm).js.own.get("visualViewport").copied().and_then(|v| events::owner_of(vm, v)) {
            events::fire_simple(vm, o, "resize");
        }
    }
    check_queries(vm);
}

pub(crate) fn send_scroll_events(vm: &mut Vm) {
    let p = page(vm);
    let mut list = std::mem::take(&mut p.scrolled);
    list.sort();
    list.dedup();
    for n in list {
        if n == Document::ROOT {
            events::fire_bubbling(vm, Owner::Node(n), "scroll");
        } else {
            events::fire_simple(vm, Owner::Node(n), "scroll");
        }
        if !page(vm).glides.contains_key(&n) {
            page(vm).js.scroll_ends.insert(n);
        }
        super::checkpoint(vm);
    }
    let ended = std::mem::take(&mut page(vm).js.scroll_ends);
    let (still, done): (Vec<NodeId>, Vec<NodeId>) = ended.into_iter().partition(|n| {
        let p = page(vm);
        p.scrolled.contains(n) || p.glides.contains_key(n)
    });
    page(vm).js.scroll_ends.extend(still);
    for n in done {
        if page(vm).js.listeners.any(tb_dom::Atom::new("scrollend")) {
            events::fire(vm, Owner::Node(n), Init::new(&events::EVENT, "scrollend"));
            super::checkpoint(vm);
        }
    }
}

// ---- timers ------------------------------------------------------------------------------------------

fn add_timer(vm: &mut Vm, args: Args, repeat: bool) -> R {
    let f = args.get(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("The first argument has to be a function");
    }
    let delay = opt_num_arg(vm, args, 1, 0.0)?;
    let rest = args.collect(vm, 2);
    let p = page(vm);
    let now = p.time();
    let id = p.timers.set(now, delay, repeat, What::Script { func: f, args: rest });
    p.wake_up();
    Ok(Value::uint(id))
}

fn clear_timer(vm: &mut Vm, args: Args) -> R {
    let id = num_arg(vm, args, 0)?;
    if id > 0.0 {
        page(vm).timers.clear(id as u32);
    }
    Ok(Value::UNDEFINED)
}

/// Calls a function as soon as the current script and its promises are done.
fn post_task(vm: &mut Vm, args: Args) -> R {
    let func = args.get(vm, 0);
    let args = args.collect(vm, 1);
    let p = page(vm);
    let now = p.time();
    p.timers.post(now, What::Script { func, args });
    p.wake_up();
    Ok(Value::UNDEFINED)
}

fn queue_microtask(vm: &mut Vm, args: Args) -> R {
    let f = args.get(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("parameter 1 is not of type 'Function'.");
    }
    vm.enqueue_job(f, Value::UNDEFINED);
    Ok(Value::UNDEFINED)
}

fn performance_now(vm: &mut Vm, _: Args) -> R {
    let p = page(vm);
    // Whole microseconds.
    Ok(Value::num(((p.time() - p.start) * 1000.0).floor() / 1000.0))
}

// ---- the address ----------------------------------------------------------------------------------------

struct Entry {
    url: Url,
    state: Value,
    scroll: (f32, f32),
}

/// The places within this page that the user can go back to.
#[derive(Default)]
pub(crate) struct History {
    entries: Vec<Entry>,
    at: usize,
    manual_scroll: bool,
}

impl History {
    pub fn trace(&self, m: &mut Marker) {
        for e in &self.entries {
            m.mark(e.state);
        }
    }
}

/// Adds the place where the page is, if it is the first one.
fn entries(p: &mut Page) -> &mut History {
    let h = &mut p.js.history;
    if h.entries.is_empty() {
        h.entries.push(Entry { url: p.url.clone(), state: Value::NULL, scroll: (0.0, 0.0) });
    }
    h
}

/// Goes to another place of the same page.
fn add_entry(vm: &mut Vm, url: Url, state: Value, replace: bool) {
    let p = page(vm);
    let scroll = p.scroll_offset(Document::ROOT);
    let h = entries(p);
    let at = h.at;
    if replace {
        (h.entries[at].url, h.entries[at].state) = (url.clone(), state);
    } else {
        h.entries[at].scroll = scroll;
        h.entries.truncate(at + 1);
        h.entries.push(Entry { url: url.clone(), state, scroll: (0.0, 0.0) });
        h.at += 1;
    }
    set_url(p, url);
}

fn set_url(p: &mut Page, url: Url) {
    if p.url.to_string() != url.to_string() {
        p.out.push_back(Event::Address(url.to_string()));
    }
    p.url = url;
    p.find_base();
    p.find_target();
}

fn hash_changed(vm: &mut Vm, old: &Url, new: &Url) {
    if old.fragment() != new.fragment() {
        let (old, new) = (vm.str(&old.to_string()), vm.str(&new.to_string()));
        let init = Init::new(&events::HASH_CHANGE, "hashchange").with("oldURL", old).with("newURL", new);
        events::fire(vm, Owner::Window, init);
    }
}

fn pop_state(vm: &mut Vm, state: Value) {
    events::fire(vm, Owner::Window, Init::new(&events::POP_STATE, "popstate").with("state", state));
}

/// Goes some steps within the history of the page. Returns whether that is possible.
pub(crate) fn go(vm: &mut Vm, by: isize) -> bool {
    if !can_go(vm, by) {
        return false;
    }
    let p = page(vm);
    let scroll = p.scroll_offset(Document::ROOT);
    let h = entries(p);
    let old = h.at;
    h.entries[old].scroll = scroll;
    h.at = h.at.saturating_add_signed(by);
    let e = &h.entries[h.at];
    let (url, state, to) = (e.url.clone(), e.state, e.scroll);
    let manual = h.manual_scroll;
    let before = p.url.clone();
    set_url(p, url.clone());
    pop_state(vm, state);
    if !manual {
        let p = page(vm);
        p.update_layout();
        p.scroll_to(Document::ROOT, to.0, to.1, false);
    }
    hash_changed(vm, &before, &url);
    true
}

pub(crate) fn can_go(vm: &mut Vm, by: isize) -> bool {
    let h = entries(page(vm));
    by != 0 && h.at.checked_add_signed(by).is_some_and(|a| a < h.entries.len())
}

/// Opens an address: a place in this page, another page or something for the application.
pub(crate) fn open(vm: &mut Vm, url: Url, replace: bool, new_window: bool) {
    let p = page(vm);
    let is_here = url.fragment().is_some() && url.without_fragment() == p.url.without_fragment();
    if new_window {
        p.out.push_back(Event::Navigate { url: url.to_string(), new_window });
    } else if is_here {
        let old = p.url.clone();
        let is_same = old.fragment() == url.fragment();
        if !is_same {
            add_entry(vm, url.clone(), Value::NULL, replace);
        }
        let p = page(vm);
        p.update_layout();
        scroll_to_target(p, &url);
        if !is_same {
            pop_state(vm, Value::NULL);
            hash_changed(vm, &old, &url);
        }
    } else if !matches!(url.scheme(), "http" | "https" | "file" | "data" | "app" | "blob")
        || !p.shared.config.follow_links
    {
        p.out.push_back(Event::Navigate { url: url.to_string(), new_window });
    } else {
        load::navigate(p, Request::get(url), !replace);
    }
}

/// Shows the element that the end of an address names.
fn scroll_to_target(p: &mut Page, url: &Url) {
    let name = tb_net::percent_decode(url.fragment().unwrap_or(""));
    let name = String::from_utf8_lossy(&name).into_owned();
    match p.find_target() {
        Some(n) => {
            p.scroll_into_view(n, None, (Align::Start, Align::Nearest), false);
        }
        None if name.is_empty() || name.eq_ignore_ascii_case("top") => {
            p.scroll_to(Document::ROOT, 0.0, 0.0, false);
        }
        None => {}
    }
}

struct Location;
impl Thing for Location {}

pub(crate) fn location(vm: &mut Vm, _: Args) -> R {
    Ok(page(vm).js.own.get("location").copied().unwrap_or(Value::NULL))
}

fn url_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<Url> {
    let text = text_arg(vm, args, i)?;
    match page(vm).base.join(text.trim()) {
        Some(u) => Ok(u),
        None => Err(dom_error(vm, "SyntaxError", &format!("'{text}' is not a valid URL."))),
    }
}

pub(crate) fn set_location(vm: &mut Vm, args: Args) -> R {
    let url = url_arg(vm, args, 0)?;
    open(vm, url, false, false);
    Ok(Value::UNDEFINED)
}

fn replace_location(vm: &mut Vm, args: Args) -> R {
    let url = url_arg(vm, args, 0)?;
    open(vm, url, true, false);
    Ok(Value::UNDEFINED)
}

fn reload(vm: &mut Vm, _: Args) -> R {
    let p = page(vm);
    let request = Request::get(p.url.clone());
    load::navigate(p, request, false);
    Ok(Value::UNDEFINED)
}

const PARTS: [&str; 9] = ["href", "protocol", "host", "hostname", "port", "pathname", "search", "hash", "origin"];

fn location_part(vm: &mut Vm, args: Args) -> R {
    let part = PARTS[vm.captured(args, 0).as_num() as usize];
    let text = super::html::url_part(&page(vm).url, part);
    Ok(vm.str(&text))
}

fn set_location_part(vm: &mut Vm, args: Args) -> R {
    let part = PARTS[vm.captured(args, 0).as_num() as usize];
    if part == "href" {
        return set_location(vm, args);
    }
    let text = text_arg(vm, args, 0)?;
    let mut url = page(vm).url.clone();
    url.set(part, &text);
    if part == "hash" && url.fragment().is_none() {
        // The page stays, with an empty name.
        url.set("href", &format!("{url}#"));
    }
    open(vm, url, false, false);
    Ok(Value::UNDEFINED)
}

fn change_state(vm: &mut Vm, args: Args, replace: bool) -> R {
    let state = args.get(vm, 0);
    let state = tb_js::structured_clone(vm, state)?;
    let slot = vm.protect(state);
    let v = args.get(vm, 2);
    let url = if v.is_nullish() { Ok(page(vm).url.clone()) } else { url_arg(vm, args, 2) };
    let state = vm.protected(slot);
    vm.unprotect(slot);
    let url = url?;
    if url.origin() != page(vm).url.origin() {
        let m = format!("A history state object with URL '{url}' cannot be created in a document with another origin.");
        return Err(dom_error(vm, "SecurityError", &m));
    }
    add_entry(vm, url, state, replace);
    Ok(Value::UNDEFINED)
}

fn history_go(vm: &mut Vm, args: Args) -> R {
    let by = opt_num_arg(vm, args, 0, 0.0)?;
    let p = page(vm);
    p.load.next = Some(Next::Go(by as isize));
    p.wake_up();
    Ok(Value::UNDEFINED)
}

/// What has to happen before another page comes.
pub(crate) fn leave(vm: &mut Vm) {
    events::fire_simple(vm, Owner::Window, "pagehide");
    events::fire_simple(vm, Owner::Window, "unload");
    super::checkpoint(vm);
    save_storage(vm);
}

// ---- storage ------------------------------------------------------------------------------------------------

/// Texts that pages keep by their origins.
#[derive(Default)]
pub(crate) struct Storages {
    local: HashMap<String, BTreeMap<String, String>>,
    session: HashMap<String, BTreeMap<String, String>>,
    is_read: bool,
    is_changed: bool,
}

const LOCAL: u32 = 0;
/// More than this does not fit.
const MAX_STORAGE: usize = 10 << 20;

fn with_storage<T>(p: &Page, which: u32, f: impl FnOnce(&mut BTreeMap<String, String>) -> T) -> T {
    let mut all = p.shared.storages.borrow_mut();
    if !all.is_read && which == LOCAL {
        all.is_read = true;
        let text = p.shared.config.storage.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        if let Some(crate::Value::Map(origins)) = text.and_then(|t| crate::Value::from_json(&t).ok()) {
            for (origin, v) in origins {
                let crate::Value::Map(own) = v else { continue };
                let own = own.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string())));
                all.local.insert(origin, own.collect());
            }
        }
    }
    let map = if which == LOCAL { &mut all.local } else { &mut all.session };
    // Files have no origin; each keeps its own things.
    let origin = p.url.origin();
    let origin = if origin == "null" { p.url.without_fragment().to_string() } else { origin };
    f(map.entry(origin).or_default())
}

fn storage_changed(vm: &mut Vm, which: u32) {
    let p = page(vm);
    if which != LOCAL || p.shared.config.storage.is_none() {
        return;
    }
    if !std::mem::replace(&mut p.shared.storages.borrow_mut().is_changed, true) {
        // Many changes are written together.
        let now = p.time();
        p.timers.set(now, 200.0, false, What::Own(save_storage));
    }
}

fn save_storage(vm: &mut Vm) {
    let p = page(vm);
    let mut all = p.shared.storages.borrow_mut();
    let Some(file) = p.shared.config.storage.as_ref().filter(|_| all.is_changed) else { return };
    all.is_changed = false;
    let text = |m: &BTreeMap<String, String>| {
        crate::Value::Map(m.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect())
    };
    let mut origins: Vec<(String, crate::Value)> =
        all.local.iter().filter(|o| !o.1.is_empty()).map(|(k, v)| (k.clone(), text(v))).collect();
    origins.sort_by(|a, b| a.0.cmp(&b.0));
    // First beside the file, so that nothing is lost if that fails.
    let beside = file.with_extension("new");
    let result =
        std::fs::write(&beside, crate::Value::Map(origins).to_json()).and_then(|()| std::fs::rename(&beside, file));
    drop(all);
    if let Err(e) = result {
        p.log(LogLevel::Error, &format!("localStorage cannot be saved: {e}"));
    }
}

pub(crate) const STORAGE: HostClass = HostClass {
    name: "Storage",
    get: Some(storage_get),
    set: Some(storage_set),
    delete: Some(storage_delete),
    keys: Some(storage_keys),
};

const STORAGE_METHODS: [&str; 7] = ["getItem", "setItem", "removeItem", "clear", "key", "length", "constructor"];

fn storage_get(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let Some(name) = key_text(vm, key).filter(|n| !STORAGE_METHODS.contains(&&n[..])) else { return Ok(None) };
    let v = with_storage(page(vm), r.id, |s| s.get(&name).cloned());
    Ok(v.map(|v| vm.str(&v)))
}

fn store(vm: &mut Vm, which: u32, name: String, value: String) -> JsResult<()> {
    let fits = with_storage(page(vm), which, |s| {
        let size: usize = s.iter().map(|(k, v)| k.len() + v.len()).sum();
        let old = s.get(&name).map_or(0, |v| name.len() + v.len());
        let fits = size - old + name.len() + value.len() <= MAX_STORAGE;
        if fits {
            s.insert(name.clone(), value);
        }
        fits
    });
    if !fits {
        return Err(dom_error(vm, "QuotaExceededError", &format!("Setting the value of '{name}' exceeded the quota.")));
    }
    storage_changed(vm, which);
    Ok(())
}

fn storage_set(vm: &mut Vm, r: HostRef, key: PropKey, v: Value) -> JsResult<bool> {
    let Some(name) = key_text(vm, key) else { return Ok(false) };
    let text = vm.to_text(v)?;
    store(vm, r.id, name, text)?;
    Ok(true)
}

fn storage_delete(vm: &mut Vm, r: HostRef, key: PropKey) -> JsResult<Option<bool>> {
    let Some(name) = key_text(vm, key) else { return Ok(None) };
    with_storage(page(vm), r.id, |s| s.remove(&name));
    storage_changed(vm, r.id);
    Ok(Some(true))
}

fn storage_keys(vm: &mut Vm, r: HostRef) -> Vec<PropKey> {
    let names: Vec<String> = with_storage(page(vm), r.id, |s| s.keys().cloned().collect());
    names.iter().map(|n| vm.heap.key(n)).collect()
}

fn this_storage(vm: &mut Vm, args: Args) -> JsResult<u32> {
    match vm.host_ref(args.this(vm)).filter(|r| r.class == class::STORAGE) {
        Some(r) => Ok(r.id),
        None => super::illegal(vm),
    }
}

fn get_item(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    let v = with_storage(page(vm), which, |s| s.get(&name).cloned());
    Ok(v.map_or(Value::NULL, |v| vm.str(&v)))
}

fn set_item(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    let (name, value) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
    store(vm, which, name, value)?;
    Ok(Value::UNDEFINED)
}

fn remove_item(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    let name = text_arg(vm, args, 0)?;
    with_storage(page(vm), which, |s| s.remove(&name));
    storage_changed(vm, which);
    Ok(Value::UNDEFINED)
}

fn clear_storage(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    with_storage(page(vm), which, |s| s.clear());
    storage_changed(vm, which);
    Ok(Value::UNDEFINED)
}

fn storage_key(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    let i = num_arg(vm, args, 0)?.max(0.0) as usize;
    let name = with_storage(page(vm), which, |s| s.keys().nth(i).cloned());
    Ok(name.map_or(Value::NULL, |n| vm.str(&n)))
}

fn storage_length(vm: &mut Vm, args: Args) -> R {
    let which = this_storage(vm, args)?;
    Ok(Value::num(with_storage(page(vm), which, |s| s.len()) as f64))
}

// ---- random numbers -------------------------------------------------------------------------------------------

/// Bytes that nobody can guess.
pub(crate) fn random_bytes(out: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::io::Read;
        if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(out)).is_ok() {
            return;
        }
    }
    // Every `RandomState` has keys that come from the system.
    use std::hash::{BuildHasher, Hasher};
    for (i, c) in out.chunks_mut(8).enumerate() {
        let mut h = std::hash::RandomState::new().build_hasher();
        h.write_usize(i);
        c.copy_from_slice(&h.finish().to_le_bytes()[..c.len()]);
    }
}

fn get_random_values(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let len = vm.buffer_source(v).map(|b| b.len());
    let Some(len) = len else { return vm.type_error("parameter 1 is not of type 'ArrayBufferView'.") };
    if len > 65_536 {
        return Err(dom_error(vm, "QuotaExceededError", &format!("The requested length exceeds {len} bytes")));
    }
    let mut bytes = vec![0; len];
    random_bytes(&mut bytes);
    if let Some(b) = vm.buffer_source_mut(v) {
        b.copy_from_slice(&bytes);
    }
    Ok(v)
}

fn random_uuid(vm: &mut Vm, _: Args) -> R {
    let mut b = [0u8; 16];
    random_bytes(&mut b);
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    let text = format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]);
    Ok(vm.str(&text))
}

// ---- the parts written in JavaScript ------------------------------------------------------------------------------

/// Scripts with functions and classes that are only read when a page uses them. Each is
/// a function that gets an object with internal functions and returns what it defines.
const LAZY: &[(&str, &str, &str)] = &[
    ("AbortController AbortSignal", "abort", include_str!("lazy/abort.js")),
    (
        "DOMPoint DOMPointReadOnly DOMMatrix DOMMatrixReadOnly SVGMatrix SVGPoint WebKitCSSMatrix",
        "geometry",
        include_str!("lazy/geometry.js"),
    ),
    ("URL URLSearchParams", "url", include_str!("lazy/url.js")),
    ("TextEncoder TextDecoder atob btoa", "text", include_str!("lazy/text.js")),
    (
        "Blob File FileReader FormData Headers Request Response fetch XMLHttpRequest ReadableStream EventSource \
         $blobBytes $makeBlob $makeFile $formBody",
        "fetch",
        include_str!("lazy/fetch.js"),
    ),
    ("NodeFilter TreeWalker NodeIterator", "walker", include_str!("lazy/walker.js")),
    (
        "MessageChannel MessagePort BroadcastChannel postMessage requestIdleCallback cancelIdleCallback DataTransfer \
         PerformanceObserver Touch",
        "messages",
        include_str!("lazy/messages.js"),
    ),
];

/// Something that is defined by one of these scripts.
pub(crate) fn own(vm: &mut Vm, name: &str) -> R {
    if let Some(v) = page(vm).js.own.get(name) {
        return Ok(*v);
    }
    let i = LAZY.iter().position(|l| l.0.split_ascii_whitespace().any(|n| n == name));
    if let Some(i) = i {
        load_lazy(vm, i)?;
    }
    Ok(page(vm).js.own.get(name).copied().unwrap_or(Value::UNDEFINED))
}

fn load_lazy(vm: &mut Vm, i: usize) -> JsResult<()> {
    let (names, file, source) = LAZY[i];
    let f = vm.eval(&format!("internal:{file}.js"), source)?;
    let internal = page(vm).js.own.get("internal").copied().unwrap_or(Value::UNDEFINED);
    let all = vm.call(f, Value::UNDEFINED, &[internal])?;
    let global = vm.global();
    for name in names.split_ascii_whitespace() {
        let v = vm.get_str(all, name)?;
        page(vm).js.own.insert(name, v);
        let key = vm.heap.key(name);
        vm.heap.define(global, key, v, attr::W | attr::C);
    }
    Ok(())
}

fn lazy_get(vm: &mut Vm, args: Args) -> R {
    let name = vm.captured(args, 0);
    let name = vm.to_text(name)?;
    own(vm, &name)
}

fn lazy_set(vm: &mut Vm, args: Args) -> R {
    let name = vm.captured(args, 0);
    let (v, key) = (args.get(vm, 0), vm.to_key(name)?);
    let global = vm.global();
    vm.heap.define(global, key, v, attr::ALL);
    Ok(Value::UNDEFINED)
}

/// Defines what the scripts above will define, and runs the one that is always needed.
pub(crate) fn run_prelude(vm: &mut Vm) {
    let global = vm.global();
    for (names, _, _) in LAZY {
        for name in names.split_ascii_whitespace() {
            let data = name_value(vm, name);
            vm.accessor_with(global, name, lazy_get, Some(lazy_set), data, attr::C);
        }
    }
    let internal = page(vm).js.own.get("internal").copied().unwrap_or(Value::UNDEFINED);
    let result = vm
        .eval("internal:start.js", include_str!("lazy/start.js"))
        .and_then(|f| vm.call(f, Value::UNDEFINED, &[internal]));
    if let Err(t) = result {
        let text = vm.describe_error(t.0);
        page(vm).log(LogLevel::Error, &text);
    }
}

/// Gives a function to the scripts above.
pub(crate) fn internal(vm: &mut Vm, name: &'static str, v: Value) {
    if !page(vm).js.own.contains_key("internal") {
        let o = vm.new_object();
        page(vm).js.own.insert("internal", Value::object(o));
    }
    if let Some(o) = page(vm).js.own.get("internal").and_then(|v| v.as_object()) {
        put(vm, o, name, v);
    }
}

pub(crate) fn internal_fn(vm: &mut Vm, name: &'static str, len: u8, f: tb_js::NativeFn) {
    let v = Value::object(vm.native(name, len, f));
    internal(vm, name, v);
}

// ---- the window ----------------------------------------------------------------------------------------------------

fn viewport_side(vm: &mut Vm, vertical: bool) -> R {
    let (w, h) = page(vm).viewport();
    Ok(Value::num(if vertical { h } else { w }.floor() as f64))
}

fn scroll_side(vm: &mut Vm, vertical: bool) -> R {
    let p = page(vm);
    // The offset is only known when it is clear how large the page is.
    p.update_layout();
    let s = p.scroll_offset(Document::ROOT);
    Ok(Value::num(if vertical { s.1 } else { s.0 } as f64))
}

fn scroll_window(vm: &mut Vm, args: Args, relative: bool) -> R {
    element::scroll(vm, args, Document::ROOT, relative)
}

fn screen_side(vm: &mut Vm, vertical: bool) -> R {
    let s = page(vm).styler.device().screen;
    Ok(Value::num(if vertical { s.1 } else { s.0 }.round() as f64))
}

fn alert(vm: &mut Vm, args: Args) -> R {
    let text = opt_text_arg(vm, args, 0)?.unwrap_or_default();
    page(vm).out.push_back(Event::Alert(text));
    Ok(Value::UNDEFINED)
}

/// Nobody can answer while a script is running.
fn no_answer(vm: &mut Vm, args: Args, v: Value) -> R {
    let text = opt_text_arg(vm, args, 0)?.unwrap_or_default();
    let p = page(vm);
    p.log(LogLevel::Warn, "confirm() and prompt() cannot wait for an answer; use a dialog element instead");
    p.out.push_back(Event::Alert(text));
    Ok(v)
}

fn open_window(vm: &mut Vm, args: Args) -> R {
    let target = opt_text_arg(vm, args, 1)?.unwrap_or_else(|| "_blank".into());
    let url = if args.get(vm, 0).is_undefined() { Url::parse("about:blank") } else { Some(url_arg(vm, args, 0)?) };
    if let Some(u) = url {
        open(vm, u, false, !matches!(&target[..], "_self" | "_top" | "_parent"));
    }
    Ok(Value::NULL)
}

fn itself(vm: &mut Vm, _: Args) -> R {
    Ok(Value::object(vm.global()))
}

fn window_name(vm: &mut Vm, _: Args) -> R {
    Ok(name_value(vm, ""))
}

fn copy_text(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    page(vm).out.push_back(Event::Copy(text));
    Ok(Value::UNDEFINED)
}

/// Asks the application for the text on the clipboard.
fn read_clipboard(vm: &mut Vm, _: Args) -> R {
    let promise = vm.new_promise();
    let root = vm.root(Value::object(promise));
    let p = page(vm);
    p.js.pastes.push(root);
    p.out.push_back(Event::Paste);
    Ok(Value::object(promise))
}

/// The text of the clipboard goes to a script that has asked for it. Returns whether there
/// was one.
pub(crate) fn give_clipboard(vm: &mut Vm, text: &str) -> bool {
    let all = std::mem::take(&mut page(vm).js.pastes);
    let any = !all.is_empty();
    for root in all {
        if let Some(o) = root.get().as_object() {
            let v = vm.str(text);
            vm.resolve_promise(o, v);
        }
    }
    any
}

/// Behind everything else that belongs to the window, elements can be found by their id.
pub(crate) const NAMED: HostClass =
    HostClass { name: "WindowProperties", get: Some(named_get), set: None, delete: None, keys: None };

fn named_get(vm: &mut Vm, _: HostRef, key: PropKey) -> JsResult<Option<Value>> {
    let Some(name) = key_text(vm, key) else { return Ok(None) };
    let n = page(vm).doc.by_id(&name);
    Ok(n.map(|n| wrap(vm, n)))
}

pub(crate) fn install(vm: &mut Vm) {
    let global = vm.global();
    let w = interface(vm, "Window", Some("EventTarget"), None);
    let parent = proto(vm, "EventTarget");
    let named = vm.new_host_object(parent, HostRef { class: class::NAMED, tag: 0, id: 0 });
    vm.heap.set_proto(w, Some(named));
    vm.heap.set_proto(global, Some(w));
    vm.tag(global, "Window");
    for name in ["window", "self", "frames", "parent", "top"] {
        vm.accessor(global, name, itself, None, attr::ALL);
    }
    properties(
        vm,
        global,
        &[
            ("innerWidth", |vm, _| viewport_side(vm, false), None),
            ("innerHeight", |vm, _| viewport_side(vm, true), None),
            ("outerWidth", |vm, _| viewport_side(vm, false), None),
            ("outerHeight", |vm, _| viewport_side(vm, true), None),
            ("scrollX", |vm, _| scroll_side(vm, false), None),
            ("scrollY", |vm, _| scroll_side(vm, true), None),
            ("pageXOffset", |vm, _| scroll_side(vm, false), None),
            ("pageYOffset", |vm, _| scroll_side(vm, true), None),
            ("devicePixelRatio", |vm, _| Ok(Value::num(page(vm).scale() as f64)), None),
            ("location", location, Some(set_location)),
            (
                "origin",
                |vm, _| {
                    let o = page(vm).url.origin();
                    Ok(vm.str(&o))
                },
                None,
            ),
        ],
    );
    let replaceable: [(&str, tb_js::NativeFn); 8] = [
        ("name", window_name),
        ("status", window_name),
        ("length", |_, _| Ok(Value::int(0))),
        ("screenX", |_, _| Ok(Value::int(0))),
        ("screenY", |_, _| Ok(Value::int(0))),
        ("closed", |_, _| Ok(Value::FALSE)),
        ("opener", |_, _| Ok(Value::NULL)),
        ("isSecureContext", |_, _| Ok(Value::TRUE)),
    ];
    for (name, get) in replaceable {
        let data = name_value(vm, name);
        vm.accessor_with(global, name, get, Some(lazy_set), data, attr::ALL);
    }
    let document = wrap(vm, Document::ROOT);
    let key = vm.heap.key("document");
    vm.heap.define(global, key, document, attr::E);
    vm.methods(
        global,
        &[
            ("requestAnimationFrame", 1, request_frame),
            ("cancelAnimationFrame", 1, cancel_frame),
            ("setTimeout", 1, |vm, args| add_timer(vm, args, false)),
            ("setInterval", 1, |vm, args| add_timer(vm, args, true)),
            ("clearTimeout", 0, clear_timer),
            ("clearInterval", 0, clear_timer),
            ("queueMicrotask", 1, queue_microtask),
            ("matchMedia", 1, match_media),
            ("scroll", 0, |vm, args| scroll_window(vm, args, false)),
            ("scrollTo", 0, |vm, args| scroll_window(vm, args, false)),
            ("scrollBy", 0, |vm, args| scroll_window(vm, args, true)),
            ("alert", 0, alert),
            ("confirm", 0, |vm, args| no_answer(vm, args, Value::FALSE)),
            ("prompt", 0, |vm, args| no_answer(vm, args, Value::NULL)),
            ("print", 0, |vm, _| {
                page(vm).out.push_back(Event::Print);
                Ok(Value::UNDEFINED)
            }),
            ("close", 0, |vm, _| {
                page(vm).out.push_back(Event::Close);
                Ok(Value::UNDEFINED)
            }),
            ("open", 0, open_window),
            ("focus", 0, |_, _| Ok(Value::UNDEFINED)),
            ("blur", 0, |_, _| Ok(Value::UNDEFINED)),
            ("stop", 0, |_, _| Ok(Value::UNDEFINED)),
        ],
    );
    events::handlers(vm, global, events::COMMON_HANDLERS);
    let own = "beforeunload hashchange languagechange message online offline pagehide pageshow popstate storage unload \
               unhandledrejection rejectionhandled";
    events::handlers(vm, global, own);

    let p = interface(vm, "MediaQueryList", Some("EventTarget"), None);
    properties(
        vm,
        p,
        &[
            ("matches", query_matches, None),
            (
                "media",
                |vm, args| {
                    let text = this_thing::<Query>(vm, args)?.text.clone();
                    Ok(vm.str(&text))
                },
                None,
            ),
        ],
    );
    let old: [(&str, u8, tb_js::NativeFn); 2] = [
        ("addListener", 1, |vm, args| {
            let (this, f) = (args.this(vm), args.get(vm, 0));
            let kind = name_value(vm, "change");
            vm.invoke(this, "addEventListener", &[kind, f])
        }),
        ("removeListener", 1, |vm, args| {
            let (this, f) = (args.this(vm), args.get(vm, 0));
            let kind = name_value(vm, "change");
            vm.invoke(this, "removeEventListener", &[kind, f])
        }),
    ];
    vm.methods(p, &old);
    events::handlers(vm, p, "change");

    let p = interface(vm, "Location", None, None);
    let l = new_thing(vm, p, Location);
    if let Some(o) = l.as_object() {
        for (i, part) in PARTS.iter().enumerate() {
            let set: Option<tb_js::NativeFn> = (*part != "origin").then_some(set_location_part);
            vm.accessor_with(o, part, location_part, set, Value::int(i as i32), attr::ALL);
        }
        let href: tb_js::NativeFn = |vm, _| {
            let u = page(vm).url.to_string();
            Ok(vm.str(&u))
        };
        vm.methods(
            o,
            &[
                ("assign", 1, set_location),
                ("replace", 1, replace_location),
                ("reload", 0, reload),
                ("toString", 0, href),
            ],
        );
    }
    page(vm).js.own.insert("location", l);

    let p = interface(vm, "History", None, None);
    properties(
        vm,
        p,
        &[
            ("length", |vm, _| Ok(Value::num(entries(page(vm)).entries.len() as f64)), None),
            (
                "state",
                |vm, _| {
                    let h = entries(page(vm));
                    Ok(h.entries[h.at].state)
                },
                None,
            ),
            (
                "scrollRestoration",
                |vm, _| {
                    let manual = page(vm).js.history.manual_scroll;
                    Ok(name_value(vm, if manual { "manual" } else { "auto" }))
                },
                Some(|vm, args| {
                    let v = text_arg(vm, args, 0)?;
                    page(vm).js.history.manual_scroll = v == "manual";
                    Ok(Value::UNDEFINED)
                }),
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("pushState", 2, |vm, args| change_state(vm, args, false)),
            ("replaceState", 2, |vm, args| change_state(vm, args, true)),
            ("go", 0, history_go),
            ("back", 0, |vm, _| {
                page(vm).load.next = Some(Next::Go(-1));
                Ok(Value::UNDEFINED)
            }),
            ("forward", 0, |vm, _| {
                page(vm).load.next = Some(Next::Go(1));
                Ok(Value::UNDEFINED)
            }),
        ],
    );
    let h = Value::object(vm.heap.new_object(Some(p), tb_js::Kind::Ordinary));
    vm.set_global("history", h);

    let p = interface(vm, "Storage", None, None);
    properties(vm, p, &[("length", storage_length, None)]);
    vm.methods(
        p,
        &[
            ("getItem", 1, get_item),
            ("setItem", 2, set_item),
            ("removeItem", 1, remove_item),
            ("clear", 0, clear_storage),
            ("key", 1, storage_key),
        ],
    );
    for (id, name) in [(LOCAL, "localStorage"), (1, "sessionStorage")] {
        let o = vm.new_host_object(p, HostRef { class: class::STORAGE, tag: 0, id });
        vm.set_global(name, Value::object(o));
    }

    let p = interface(vm, "Screen", None, None);
    properties(
        vm,
        p,
        &[
            ("width", |vm, _| screen_side(vm, false), None),
            ("height", |vm, _| screen_side(vm, true), None),
            ("availWidth", |vm, _| screen_side(vm, false), None),
            ("availHeight", |vm, _| screen_side(vm, true), None),
            ("colorDepth", |_, _| Ok(Value::int(24)), None),
            ("pixelDepth", |_, _| Ok(Value::int(24)), None),
            (
                "orientation",
                |vm, _| {
                    let s = page(vm).styler.device().screen;
                    let kind = name_value(vm, if s.0 >= s.1 { "landscape-primary" } else { "portrait-primary" });
                    Ok(plain_object(vm, &[("type", kind), ("angle", Value::int(0))]))
                },
                None,
            ),
        ],
    );
    let s = Value::object(vm.heap.new_object(Some(p), tb_js::Kind::Ordinary));
    vm.set_global("screen", s);

    let p = interface(vm, "VisualViewport", Some("EventTarget"), None);
    properties(
        vm,
        p,
        &[
            ("width", |vm, _| viewport_side(vm, false), None),
            ("height", |vm, _| viewport_side(vm, true), None),
            ("scale", |_, _| Ok(Value::int(1)), None),
            ("offsetLeft", |_, _| Ok(Value::int(0)), None),
            ("offsetTop", |_, _| Ok(Value::int(0)), None),
            ("pageLeft", |vm, _| scroll_side(vm, false), None),
            ("pageTop", |vm, _| scroll_side(vm, true), None),
        ],
    );
    events::handlers(vm, p, "resize scroll");
    let v = new_thing(vm, p, events::Target);
    page(vm).js.own.insert("visualViewport", v);
    vm.set_global("visualViewport", v);

    let c = vm.new_object();
    vm.methods(c, &[("getRandomValues", 1, get_random_values), ("randomUUID", 0, random_uuid)]);
    vm.tag(c, "Crypto");
    vm.set_global("crypto", Value::object(c));

    internal_fn(vm, "now", 0, performance_now);
    internal_fn(vm, "post", 1, post_task);
    internal_fn(vm, "copyText", 1, copy_text);
    internal_fn(vm, "readClipboard", 0, read_clipboard);
    internal_fn(vm, "handlers", 2, |vm, args| {
        let kinds = text_arg(vm, args, 1)?;
        if let Some(o) = args.get(vm, 0).as_object() {
            events::handlers(vm, o, &kinds);
        }
        Ok(Value::UNDEFINED)
    });
    internal_fn(vm, "domError", 2, |vm, args| {
        let (name, text) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
        Ok(dom_error(vm, &name, &text).0)
    });
    let p = page(vm);
    let (language, touch) = (p.shared.config.language.clone(), p.shared.config.touch);
    let origin = tb_js::Host::now(p) - (p.time() - p.start);
    let language = vm.str(&language);
    internal(vm, "language", language);
    internal(vm, "touch", Value::bool(touch));
    internal(vm, "timeOrigin", Value::num(origin));
    let platform = name_value(
        vm,
        match std::env::consts::OS {
            "windows" => "Win32",
            "macos" => "MacIntel",
            "ios" => "iPhone",
            "android" => "Linux armv8l",
            _ => "Linux x86_64",
        },
    );
    internal(vm, "platform", platform);
    page(vm).js.frames.size = page(vm).viewport();
}
