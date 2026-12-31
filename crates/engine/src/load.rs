//! Reading a page: the document piece by piece, scripts in the right order, and everything
//! else that arrives in the meantime.

use crate::config::{Event, LogLevel};
use crate::js::{self, checkpoint, events};
use crate::page::{Page, page};
use crate::resources::{FaceState, Look, Purpose};
use std::collections::{HashMap, HashSet, VecDeque};
use tb_dom::html::Parser;
use tb_dom::{Document, Namespace, NodeId, names};
use tb_js::{ModuleId, Vm};
use tb_net::{Message, Request, Response, Url, mime};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReadyState {
    #[default]
    Loading,
    Interactive,
    Complete,
}

enum Script {
    /// The text is still on its way.
    Waiting,
    Text {
        name: String,
        text: String,
    },
    Module {
        name: String,
    },
    Failed,
}

enum Module {
    Loading,
    Added(ModuleId),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Load {
    parser: Option<Parser>,
    /// Scripts that have come into the document.
    pub found: Vec<NodeId>,
    /// Those that must not run, for they have already or came as text of a script.
    pub started: HashSet<NodeId>,
    /// The parser waits for this one.
    waiting: Option<NodeId>,
    /// Run in this order when the document is complete.
    deferred: VecDeque<NodeId>,
    /// Run as soon as they are there.
    soon: Vec<NodeId>,
    scripts: HashMap<NodeId, Script>,
    modules: HashMap<String, Module>,
    map: ImportMap,
    pub state: ReadyState,
    /// Whether scripts have been told that the document is complete.
    told: bool,
    pub current: Option<NodeId>,
    inline_modules: u32,
    /// What is to happen to the view.
    pub next: Option<Next>,
    /// Whether the page that is being loaded comes after this one, not in its place.
    is_new: bool,
    /// Where to scroll to when there is something to see.
    pub scroll: Option<(f32, f32)>,
}

/// What a page wants to happen to the view.
pub(crate) enum Next {
    /// Some steps in the history.
    Go(isize),
    Loaded {
        head: Response,
        result: Result<Vec<u8>, String>,
        is_new: bool,
    },
}

impl Load {
    pub fn is_complete(&self) -> bool {
        self.state == ReadyState::Complete
    }
}

#[derive(Default)]
struct ImportMap {
    imports: Vec<(String, String)>,
    scopes: Vec<(String, Vec<(String, String)>)>,
}

/// Loads another page in place of this one or after it.
pub(crate) fn navigate(p: &mut Page, request: Request, is_new: bool) {
    let old: Vec<u64> = p.res.jobs.iter().filter(|j| matches!(j.1.purpose, Purpose::Page)).map(|j| *j.0).collect();
    for id in old {
        p.res.cancel(id);
    }
    p.load.is_new = is_new;
    p.res.load(request, Purpose::Page);
}

/// Starts to read a document.
pub(crate) fn open(vm: &mut Vm, source: &str) {
    page(vm).load.parser = Some(Parser::new(source));
}

/// The name of a module by the words of an `import`.
pub(crate) fn resolve_module(p: &Page, specifier: &str, referrer: &str) -> Result<String, String> {
    let base = Url::parse(referrer).unwrap_or_else(|| p.base.clone());
    let is_path = ["/", "./", "../"].iter().any(|s| specifier.starts_with(s));
    let url = if is_path { base.join(specifier) } else { Url::parse(specifier) };
    let key = url.as_ref().map_or(specifier.to_string(), |u| u.to_string());
    let scopes = p.load.map.scopes.iter().filter(|s| referrer.starts_with(&s.0)).map(|s| &s.1);
    for map in scopes.chain([&p.load.map.imports]) {
        // Entries with a slash at the end stand for everything below.
        let hit = map.iter().filter(|e| e.0 == key || e.0.ends_with('/') && key.starts_with(&e.0));
        if let Some((from, to)) = hit.max_by_key(|e| e.0.len()) {
            let to = p.base.join(to).ok_or_else(|| format!("The import map has no valid address for \"{from}\""))?;
            return Ok(match key.strip_prefix(&from[..]) {
                Some(rest) if !rest.is_empty() => to.join(rest).map_or(String::new(), |u| u.to_string()),
                _ => to.to_string(),
            });
        }
    }
    url.map(|u| u.to_string()).ok_or_else(|| {
        format!("Failed to resolve module specifier \"{specifier}\": it must start with \"/\", \"./\" or \"../\" or be in an import map")
    })
}

/// Takes in everything that has arrived.
pub(crate) fn receive(vm: &mut Vm) {
    while let Some((id, m)) = page(vm).res.next_message() {
        let p = page(vm);
        let Some(job) = p.res.jobs.get_mut(&id) else { continue };
        if let Purpose::Fetch(number) = job.purpose {
            if matches!(m, Message::End | Message::Failed(_)) {
                p.res.jobs.remove(&id);
            }
            js::fetch::progress(vm, number, m);
            checkpoint(vm);
            continue;
        }
        match m {
            Message::Head(h) => job.head = Some(h),
            Message::Data(d) if job.data.is_empty() => job.data = d,
            Message::Data(d) => job.data.extend(d),
            Message::End | Message::Failed(_) => {
                let Some(job) = p.res.jobs.remove(&id) else { continue };
                let head = job.head.unwrap_or_default();
                let result = match m {
                    Message::Failed(why) => Err(why),
                    // Pages for errors are pages too.
                    _ if head.status >= 400 && !matches!(job.purpose, Purpose::Page) => {
                        Err(format!("the server answered {} {}", head.status, head.reason))
                    }
                    _ => Ok(job.data),
                };
                arrived(vm, job.purpose, head, result);
                checkpoint(vm);
            }
        }
    }
    while let Ok(d) = page(vm).res.decoded.try_recv() {
        let p = page(vm);
        p.res.decoding -= 1;
        let url = d.0.clone();
        p.res.take_decoded(d);
        image_done(p, &url);
    }
}

fn image_done(p: &mut Page, url: &str) {
    if p.res.images.get(url).is_some_and(|i| matches!(i.look, Look::Failed)) {
        let short = url.get(..80).unwrap_or(url);
        p.log(LogLevel::Warn, &format!("The image {short} cannot be shown"));
    }
    p.image_ready(url);
}

/// The name in a header such as `attachment; filename="a.csv"`.
fn name_in(disposition: &str) -> Option<String> {
    let mut plain = None;
    for part in disposition.split(';').skip(1) {
        let (key, v) = part.split_once('=')?;
        let v = v.trim();
        match &key.trim().to_ascii_lowercase()[..] {
            "filename*" => {
                let text = v.rsplit('\'').next().unwrap_or(v);
                return Some(String::from_utf8_lossy(&tb_net::percent_decode(text)).into_owned());
            }
            "filename" => plain = Some(v.trim_matches('"').to_string()),
            _ => {}
        }
    }
    plain
}

/// Whether what has arrived is a file to be kept and not a page.
pub(crate) fn is_file(head: &Response) -> bool {
    let is_attachment = head
        .header("content-disposition")
        .is_some_and(|d| d.trim().split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("attachment"));
    let kind = head.header("content-type").unwrap_or("text/html");
    let (main, _) = kind.split_once(';').unwrap_or((kind, ""));
    let main = main.trim().to_ascii_lowercase();
    let is_shown = main.is_empty()
        || ["text/", "image/"].iter().any(|s| main.starts_with(s))
        || ["application/xhtml+xml", "application/json", "application/javascript", "application/xml"]
            .contains(&&main[..]);
    is_attachment || !is_shown
}

/// Hands a file to the application.
pub(crate) fn download(head: &Response, name: Option<String>, bytes: Vec<u8>) -> Event {
    let kind = head.header("content-type").unwrap_or("application/octet-stream").to_string();
    let url = Url::parse(&head.url);
    let of_url = url.filter(|u| !matches!(u.scheme(), "data" | "blob")).and_then(|u| {
        let last = u.path().rsplit('/').next().unwrap_or("").to_string();
        Some(String::from_utf8_lossy(&tb_net::percent_decode(&last)).into_owned()).filter(|n| !n.is_empty())
    });
    let name = head.header("content-disposition").and_then(name_in).or(name).or(of_url);
    // A name must not lead anywhere else.
    let clean = |n: String| n.rsplit(['/', '\\']).next().unwrap_or("").trim_start_matches('.').to_string();
    let name = name.map(clean).filter(|n| !n.is_empty()).unwrap_or_else(|| "download".into());
    Event::Download { name, kind, bytes }
}

fn arrived(vm: &mut Vm, purpose: Purpose, head: Response, result: Result<Vec<u8>, String>) {
    let kind = head.header("content-type").unwrap_or("").to_string();
    let text = |r: Result<Vec<u8>, String>| r.map(|d| mime::decode_text(&d, &kind));
    let p = page(vm);
    match purpose {
        Purpose::Page => p.load.next = Some(Next::Loaded { head, result, is_new: p.load.is_new }),
        Purpose::Fetch(_) => {}
        Purpose::Download(name) => match result {
            Ok(bytes) => p.out.push_back(download(&head, name, bytes)),
            Err(why) => p.log(LogLevel::Error, &format!("{} cannot be downloaded: {why}", head.url)),
        },
        Purpose::Sheet(node) => {
            let url = Url::parse(&head.url).unwrap_or_else(|| p.base.clone());
            let result = text(result);
            let failed = result.is_err();
            if let Err(e) = &result {
                let href = p.doc.attribute(node, names::HREF).map_or(String::new(), |h| h.to_string());
                p.log(LogLevel::Error, &format!("The style sheet {href} cannot be loaded: {e}"));
            }
            p.sheet_loaded(node, result.ok(), &url);
            events::fire_simple(vm, events::Owner::Node(node), if failed { "error" } else { "load" });
        }
        Purpose::Import(import) => {
            match text(result) {
                Ok(t) => {
                    let url = Url::parse(&head.url).unwrap_or_else(|| p.base.clone());
                    let sheet = p.parse_sheet(&t, &url);
                    let _ = import.sheet.set(sheet);
                }
                Err(e) => p.log(LogLevel::Error, &format!("The style sheet {} cannot be loaded: {e}", import.url)),
            }
            p.sheets.changed = true;
            p.sheets.rebuild = true;
        }
        Purpose::Image(url) => {
            let done = match result {
                Ok(d) => p.res.image_loaded(&url, &kind, d),
                Err(e) => {
                    let short = url.get(..80).unwrap_or(&url);
                    p.log(LogLevel::Error, &format!("The image {short} cannot be loaded: {e}"));
                    p.res.set_look(&url, Look::Failed);
                    p.image_ready(&url);
                    false
                }
            };
            if done {
                image_done(p, &url);
            }
        }
        Purpose::Font(i) => {
            let fonts = p.fonts.clone();
            let ready = match result {
                Ok(d) => p.res.font_loaded(i, d, &fonts),
                Err(_) => p.res.load_face(i, &fonts),
            };
            if p.res.faces[i].state == FaceState::Failed {
                let family = p.res.faces[i].face.family.clone();
                p.log(LogLevel::Warn, &format!("No source of the font {family} can be used"));
            }
            if ready {
                p.fonts_changed();
            }
            js::fonts::face_done(vm);
        }
        Purpose::Script(node) => {
            let state = match text(result) {
                Ok(text) => Script::Text { name: head.url, text },
                Err(e) => {
                    let src = p.doc.attribute(node, names::SRC).map_or(String::new(), |h| h.to_string());
                    p.log(LogLevel::Error, &format!("The script {src} cannot be loaded: {e}"));
                    Script::Failed
                }
            };
            p.load.scripts.insert(node, state);
        }
        Purpose::Module(name) => {
            let r = text(result).map(|t| if is_json(&name, &kind) { format!("export default ({t}\n);") } else { t });
            add_module(vm, &name, r);
        }
    }
}

fn is_json(name: &str, kind: &str) -> bool {
    mime::parse(kind).0.ends_with("json") || name.ends_with(".json")
}

// ---- modules -------------------------------------------------------------------------------

fn add_module(vm: &mut Vm, name: &str, text: Result<String, String>) {
    let state = match text {
        Err(e) => Module::Failed(format!("The module {name} cannot be loaded: {e}")),
        Ok(t) => match vm.add_module(name, &t) {
            Ok(id) => Module::Added(id),
            Err(t) => Module::Failed(vm.describe_error(t.0)),
        },
    };
    page(vm).load.modules.insert(name.to_string(), state);
}

/// Looks whether a module can run. What is missing is loaded.
fn module_ready(vm: &mut Vm, name: &str) -> Option<Result<ModuleId, String>> {
    let id = match page(vm).load.modules.get(name) {
        Some(Module::Loading) => return None,
        Some(Module::Failed(why)) => return Some(Err(why.clone())),
        Some(Module::Added(id)) => *id,
        None => {
            load_module(vm, name);
            return None;
        }
    };
    let missing = vm.missing_modules(id);
    let mut waits = false;
    for m in &missing {
        match page(vm).load.modules.get(m) {
            Some(Module::Failed(why)) => return Some(Err(why.clone())),
            Some(_) => waits = true,
            None => {
                load_module(vm, m);
                waits = true;
            }
        }
    }
    if waits { None } else { Some(Ok(id)) }
}

fn load_module(vm: &mut Vm, name: &str) {
    let p = page(vm);
    let state = match Url::parse(name) {
        Some(u) => {
            p.res.load(Request::get(u), Purpose::Module(name.to_string()));
            Module::Loading
        }
        None => Module::Failed(format!("{name} is not a valid address")),
    };
    p.load.modules.insert(name.to_string(), state);
}

/// Answers calls of `import()` whose modules are there.
fn serve_imports(vm: &mut Vm) -> bool {
    let mut any = false;
    for (id, name) in vm.pending_imports() {
        if let Some(r) = module_ready(vm, &name) {
            any = true;
            if let Err(e) = vm.finish_import(id, r) {
                js::report(vm, e);
            }
            checkpoint(vm);
        }
    }
    any
}

// ---- scripts -------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Classic,
    Module,
    ImportMap,
    /// Data for others.
    None,
}

fn kind_of(doc: &Document, node: NodeId) -> Kind {
    let Some(t) = doc.attribute(node, names::TYPE) else { return Kind::Classic };
    match &t.trim().to_ascii_lowercase()[..] {
        "" | "text/javascript" | "application/javascript" => Kind::Classic,
        "module" => Kind::Module,
        "importmap" => Kind::ImportMap,
        _ => Kind::None,
    }
}

/// Takes in a script that has just come into the document. Returns whether it can run in
/// its place, and whether the parser has to wait for it.
fn prepare(vm: &mut Vm, node: NodeId, by_parser: bool) {
    let p = page(vm);
    if p.load.started.contains(&node) || !p.doc.node(node).connected {
        return;
    }
    let kind = kind_of(&p.doc, node);
    let src = p.doc.attribute(node, names::SRC).cloned();
    let text = p.doc.text_content(node);
    if kind == Kind::None || src.is_none() && text.trim().is_empty() {
        return;
    }
    p.load.started.insert(node);
    if kind == Kind::ImportMap {
        if let Err(e) = read_import_map(p, &text) {
            p.log(LogLevel::Error, &format!("The import map is not valid: {e}"));
        }
        return;
    }
    let is_async = p.doc.has_attribute(node, names::ASYNC);
    let is_deferred = kind == Kind::Module || p.doc.has_attribute(node, names::DEFER) && src.is_some();
    let state = match src {
        Some(s) => match p.base.join(&s).filter(|_| !s.is_empty()) {
            Some(u) if kind == Kind::Module => Script::Module { name: u.to_string() },
            Some(u) => {
                p.res.load(Request::get(u), Purpose::Script(node));
                Script::Waiting
            }
            None => Script::Failed,
        },
        None if kind == Kind::Module => {
            p.load.inline_modules += 1;
            // Relative names in there refer to the page.
            let name = format!("{}#module-{}", p.base.without_fragment(), p.load.inline_modules);
            add_module(vm, &name, Ok(text));
            Script::Module { name }
        }
        None => Script::Text { name: page(vm).url.to_string(), text },
    };
    if let Script::Module { name } = &state {
        let name = name.clone();
        module_ready(vm, &name);
    }
    let p = page(vm);
    p.load.scripts.insert(node, state);
    if is_async || !by_parser {
        p.load.soon.push(node);
    } else if is_deferred {
        p.load.deferred.push_back(node);
    } else {
        p.load.waiting = Some(node);
    }
}

/// Runs a script if everything that it needs is there. Returns whether it is done.
fn try_script(vm: &mut Vm, node: NodeId) -> bool {
    let p = page(vm);
    // Scripts can ask for styles.
    if p.res.waits_for_sheets() {
        return false;
    }
    let (kind, has_src) = (kind_of(&p.doc, node), p.doc.has_attribute(node, names::SRC));
    let failed = match p.load.scripts.get(&node) {
        None => return true,
        Some(Script::Waiting) => return false,
        Some(Script::Failed) => true,
        Some(Script::Module { name }) => {
            let name = name.clone();
            let Some(r) = module_ready(vm, &name) else { return false };
            page(vm).load.scripts.remove(&node);
            match r {
                Ok(id) => {
                    if let Err(t) = vm.run_module(id) {
                        js::report(vm, t);
                    }
                    checkpoint(vm);
                    false
                }
                Err(e) => {
                    page(vm).log(LogLevel::Error, &e);
                    true
                }
            }
        }
        Some(Script::Text { .. }) => {
            let Some(Script::Text { name, text }) = p.load.scripts.remove(&node) else { return true };
            let line = if has_src { 0 } else { script_line(p, node) };
            let outer = p.load.current.replace(node);
            // Blank lines keep the numbers in messages right.
            let text = if line > 0 { "\n".repeat(line) + &text } else { text };
            if let Err(t) = vm.run_script(&name, &text) {
                js::report(vm, t);
            }
            page(vm).load.current = outer;
            checkpoint(vm);
            false
        }
    };
    page(vm).load.scripts.remove(&node);
    if has_src || failed || kind == Kind::Module {
        events::fire_simple(vm, events::Owner::Node(node), if failed { "error" } else { "load" });
        checkpoint(vm);
    }
    true
}

/// The number of lines before the content of a script that was just read.
fn script_line(p: &Page, node: NodeId) -> usize {
    let Some(parser) = p.load.parser.as_ref().filter(|_| p.load.waiting == Some(node)) else { return 0 };
    let own = p.doc.text_content(node).matches('\n').count();
    parser.position().0.saturating_sub(1).saturating_sub(own)
}

fn read_import_map(p: &mut Page, text: &str) -> Result<(), String> {
    use crate::value::Value;
    let v = Value::from_json(text)?;
    let read = |v: Option<&Value>| {
        let mut out = Vec::new();
        if let Some(Value::Map(m)) = v {
            for (k, v) in m {
                let is_path = ["/", "./", "../"].iter().any(|s| k.starts_with(s));
                let key = if is_path { p.base.join(k).map_or(k.clone(), |u| u.to_string()) } else { k.clone() };
                out.push((key, v.as_str().unwrap_or("").to_string()));
            }
        }
        out
    };
    let imports = read(v.get("imports"));
    let mut scopes = Vec::new();
    if let Some(Value::Map(m)) = v.get("scopes") {
        for (k, v) in m {
            scopes.push((p.base.join(k).map_or(k.clone(), |u| u.to_string()), read(Some(v))));
        }
    }
    scopes.sort_by_key(|s| std::cmp::Reverse(s.0.len()));
    p.load.map.imports.extend(imports);
    p.load.map.scopes.extend(scopes);
    Ok(())
}

/// Takes in scripts that other scripts have put into the document. Those with their text
/// inside run at once.
pub(crate) fn run_found(vm: &mut Vm) -> bool {
    let found = std::mem::take(&mut page(vm).load.found);
    let mut any = false;
    for n in found {
        if page(vm).load.parser.is_some() && page(vm).load.waiting == Some(n) {
            continue;
        }
        prepare(vm, n, false);
        let p = page(vm);
        if matches!(p.load.scripts.get(&n), Some(Script::Text { .. })) && p.load.soon.contains(&n) {
            p.load.soon.retain(|s| *s != n);
            if !try_script(vm, n) {
                page(vm).load.soon.push(n);
            }
            any = true;
        }
    }
    any
}

/// Goes on with loading as far as possible.
pub(crate) fn advance(vm: &mut Vm) {
    loop {
        if serve_imports(vm) {
            continue;
        }
        for n in std::mem::take(&mut page(vm).load.soon) {
            if !try_script(vm, n) {
                page(vm).load.soon.push(n);
            }
        }
        let p = page(vm);
        if let Some(n) = p.load.waiting {
            if !try_script(vm, n) {
                return;
            }
            page(vm).load.waiting = None;
            continue;
        }
        if let Some(mut parser) = p.load.parser.take() {
            let script = parser.run(&mut p.doc);
            for d in parser.diagnostics.drain(..) {
                let text = format!("{}:{}:{}: {}", p.url, d.line, d.column, d.message);
                p.log(LogLevel::Warn, &text);
            }
            let is_done = script.is_none();
            if !is_done {
                p.load.parser = Some(parser);
            }
            p.absorb();
            // The parser hands these over one by one.
            p.load.found.clear();
            match script {
                Some(s) => prepare(vm, s, true),
                None => set_state(vm, ReadyState::Interactive),
            }
            continue;
        }
        if p.load.state == ReadyState::Interactive && !p.load.told {
            if let Some(&n) = p.load.deferred.front() {
                if !try_script(vm, n) {
                    return;
                }
                page(vm).load.deferred.pop_front();
                continue;
            }
            p.load.told = true;
            events::fire_bubbling(vm, events::Owner::Node(Document::ROOT), "DOMContentLoaded");
            checkpoint(vm);
            continue;
        }
        if p.load.state == ReadyState::Interactive && p.load.soon.is_empty() && !p.res.is_busy() {
            // Whatever the layout still finds to load belongs to the page too.
            p.update_layout();
            if p.res.is_busy() {
                return;
            }
            finish(vm);
            continue;
        }
        return;
    }
}

fn set_state(vm: &mut Vm, s: ReadyState) {
    page(vm).load.state = s;
    js::fonts::settle(vm);
    events::fire_simple(vm, events::Owner::Node(Document::ROOT), "readystatechange");
    checkpoint(vm);
}

fn finish(vm: &mut Vm) {
    js::flush_image_events(vm);
    set_state(vm, ReadyState::Complete);
    events::fire_simple(vm, events::Owner::Window, "load");
    checkpoint(vm);
    let p = page(vm);
    p.out.push_back(Event::Loaded);
    if let Some(n) = p.input.autofocus.take().filter(|_| p.input.focus.is_none()) {
        crate::input::focus(vm, Some(n), false);
    }
    let p = page(vm);
    if let Some((x, y)) = p.load.scroll.take() {
        p.update_layout();
        p.scroll_to(Document::ROOT, x, y, false);
    } else if let Some(n) = p.find_target() {
        p.scroll_into_view(n, None, (crate::page::Align::Nearest, crate::page::Align::Start), false);
    }
}

/// Whether the page can be shown. Nothing is shown while its style sheets are missing.
pub(crate) fn can_show(p: &Page) -> bool {
    let has_body = p.doc.body().is_some()
        || p.doc.document_element().is_some_and(|r| p.doc.element(r).is_some_and(|e| e.namespace == Namespace::Svg));
    p.load.state == ReadyState::Complete || has_body && !p.res.waits_for_sheets()
}

/// Scripts in text that a script puts into the document do not run.
pub(crate) fn mark_inert(p: &mut Page, root: NodeId) {
    for n in p.doc.subtree(root) {
        if p.doc.element(n).is_some_and(|e| e.name == names::SCRIPT) {
            p.load.started.insert(n);
        }
    }
}
