//! One document with everything that belongs to it.

use crate::config::{Config, Event, LogLevel};
use crate::forms::Forms;
use crate::input::Input;
use crate::js::Js;
use crate::load::Load;
use crate::resources::{FaceState, Look, Purpose, Resources};
use crate::timers::Timers;
use std::any::Any;
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;
use tb_css::condition::{Device, Media};
use tb_css::length::Unit;
use tb_css::properties::Style;
use tb_css::sheet::Sheet;
use tb_css::styler::{Damage, Env, Styler};
use tb_css::types::FieldSizing;
use tb_css::types::paint::Image as CssImage;
use tb_dom::{Change, Document, Namespace, NodeId, names, state};
use tb_gfx::{IRect, Rect};
use tb_js::{HostRef, Marker, Value, Vm};
use tb_layout::tree::Inner;
use tb_layout::{BoxId, Fonts, Host, Layout, Natural, Place};
use tb_net::{Request, Url};
use tb_paint::{Geometry, Scene};

/// What pages of the same view have in common.
pub struct Shared {
    pub config: Config,
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// Is set when there is news for a view that waits.
    pub signal: Arc<(Mutex<bool>, Condvar)>,
    pub clock: Clock,
    /// `localStorage` and `sessionStorage`.
    pub storages: std::cell::RefCell<crate::js::window::Storages>,
    /// Ends the script that is running.
    pub interrupt: Arc<std::sync::atomic::AtomicBool>,
}

/// The time, which can be under control of the application.
pub struct Clock {
    start: Instant,
    /// Milliseconds since the start if time does not go by itself.
    pub manual: Option<Cell<f64>>,
}

impl Clock {
    pub fn new(manual: bool) -> Clock {
        Clock { start: Instant::now(), manual: manual.then(|| Cell::new(0.0)) }
    }
    pub fn now(&self) -> f64 {
        match &self.manual {
            Some(t) => t.get(),
            None => self.start.elapsed().as_secs_f64() * 1000.0,
        }
    }
}

/// The style sheets of the document by the elements that they come from.
#[derive(Default)]
pub(crate) struct Sheets {
    pub all: Vec<(NodeId, Option<Rc<Sheet>>)>,
    /// Sheets that scripts have made.
    pub adopted: Vec<Rc<Sheet>>,
    /// Custom properties that scripts have registered.
    pub registered: Vec<Rc<Sheet>>,
    pub changed: bool,
    /// An import has arrived.
    pub rebuild: bool,
}

/// An offset that changes bit by bit.
pub(crate) struct Glide {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub start: f64,
}

pub(crate) struct Page {
    pub shared: Rc<Shared>,
    pub url: Url,
    /// What relative addresses are based on.
    pub base: Url,
    /// The page's own zero of time.
    pub start: f64,
    /// The time of the frame, which stays the same while scripts run.
    pub now: f64,

    pub doc: Document,
    pub styler: Styler,
    pub layout: Layout,
    pub fonts: Rc<Fonts>,
    pub res: Resources,
    pub sheets: Sheets,
    /// Changes that styles and layout do not know of yet.
    pub pending: Vec<Change>,
    /// Elements that need other boxes for reasons of their own.
    pub damaged: Vec<(NodeId, Damage)>,
    batch: Batch,
    /// What layout has not heard of yet, as nobody has asked for positions.
    for_layout: (Vec<Change>, Vec<(NodeId, Damage)>),
    pub needs_layout: bool,
    pub needs_paint: bool,
    pub cache: tb_paint::Cache,
    pub scene: Scene,
    /// What lies on top of the page, such as an open list.
    pub over: Scene,
    /// Parts of the window that have to be drawn again in any case.
    pub stale: Vec<IRect>,
    /// The window has another size or another setting.
    pub is_resized: bool,

    pub scroll: HashMap<NodeId, (f32, f32)>,
    pub glides: HashMap<NodeId, Glide>,
    /// Where scroll offsets have changed since the last frame.
    pub scrolled: Vec<NodeId>,
    /// Dialogs and popovers, from the lowest to the highest.
    pub top: Vec<NodeId>,

    pub load: Load,
    pub timers: Timers,
    pub input: Input,
    pub forms: Forms,
    pub js: Js,
    pub out: VecDeque<Event>,
    pub title: String,
}

/// The page of a script.
pub(crate) fn page(vm: &mut Vm) -> &mut Page {
    vm.host.as_any().downcast_mut::<Page>().expect("the host is a page")
}

impl tb_js::Host for Page {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn trace(&self, m: &mut Marker<'_>) {
        self.trace_all(m);
    }
    fn trace_refs(&self, refs: &[HostRef], m: &mut Marker<'_>) {
        self.trace_from(refs, m);
    }
    fn after_mark(&mut self, alive: &dyn Fn(Value) -> bool) {
        self.sweep(alive);
    }
    fn console(&mut self, level: LogLevel, text: &str) {
        self.log(level, text);
    }
    fn resolve_module(&mut self, specifier: &str, referrer: &str) -> Result<String, String> {
        crate::load::resolve_module(self, specifier, referrer)
    }
    fn now(&self) -> f64 {
        match &self.shared.clock.manual {
            // Some day in the year 2025, to have the same results all the time.
            Some(t) => 1_750_000_000_000.0 + t.get(),
            None => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| (d.as_secs_f64() * 1000.0).floor()),
        }
    }
}

/// What styles need to know.
pub(crate) struct PageEnv<'a> {
    pub fonts: &'a Fonts,
    pub base: &'a Url,
}

impl Env for PageEnv<'_> {
    fn measure(&self, style: &Style, unit: Unit) -> f32 {
        self.fonts.measure(style, unit)
    }
    fn join(&self, base: &str, url: &str) -> String {
        let base = if base.is_empty() { None } else { Url::parse(base) };
        join(base.as_ref().unwrap_or(self.base), url)
    }
}

/// Completes an address in a style sheet. References within the document stay as they are.
pub(crate) fn join(base: &Url, url: &str) -> String {
    if url.starts_with('#') || url.is_empty() {
        return url.to_string();
    }
    base.join(url).map_or_else(|| url.to_string(), |u| u.to_string())
}

/// What the layout needs to know about elements.
struct LayoutHost<'a> {
    res: &'a Resources,
    forms: &'a Forms,
    fonts: &'a Fonts,
    doc: &'a Document,
    styler: &'a Styler,
}

impl Host for LayoutHost<'_> {
    fn inner(&self, doc: &Document, node: NodeId) -> Inner {
        let Some(e) = doc.element(node) else { return Inner::Children };
        match (e.namespace, e.name) {
            (Namespace::Svg, _) => Inner::Replaced,
            (Namespace::Html, names::IMG) => {
                // The text instead of an image that is not there.
                let failed = match self.res.shown.get(&node) {
                    Some(url) => self.res.images.get(url).is_some_and(|i| matches!(i.look, Look::Failed)),
                    None => true,
                };
                match e.attribute(names::ALT) {
                    Some(alt) if failed && !alt.is_empty() => Inner::Text(alt.to_string()),
                    _ => Inner::Replaced,
                }
            }
            (
                Namespace::Html,
                names::CANVAS | names::VIDEO | names::IFRAME | names::EMBED | names::OBJECT | names::AUDIO,
            ) => Inner::Replaced,
            (Namespace::Html, names::INPUT | names::TEXTAREA | names::SELECT | names::PROGRESS | names::METER) => {
                self.forms.inner(doc, node)
            }
            _ => Inner::Children,
        }
    }

    fn natural(&self, node: NodeId, style: &Style) -> Natural {
        let Some(e) = self.doc.element(node) else { return Natural::default() };
        if e.namespace == Namespace::Svg {
            return natural_svg(self.doc, self.styler, self.fonts, node);
        }
        let number = |name| e.attribute(name).and_then(|v| v.trim().parse::<f32>().ok());
        match e.name {
            names::IMG => {
                let shown = self.res.shown.get(&node).and_then(|u| self.res.images.get(u));
                let mut n = shown.and_then(|i| i.natural()).unwrap_or(match shown.map(|i| &i.look) {
                    Some(Look::Loading) => Natural { width: Some(0.0), height: Some(0.0), ratio: None, baseline: None },
                    // Without a text and an image there is nothing to be seen.
                    _ => Natural { width: Some(0.0), height: Some(0.0), ratio: None, baseline: None },
                });
                if let Some(d) = self.res.density.get(&node) {
                    n.width = n.width.map(|w| w / d);
                    n.height = n.height.map(|h| h / d);
                }
                n
            }
            names::CANVAS => {
                let (w, h) = (number(names::WIDTH).unwrap_or(300.0), number(names::HEIGHT).unwrap_or(150.0));
                Natural {
                    width: Some(w),
                    height: Some(h),
                    ratio: Some(w / h).filter(|r| r.is_finite()),
                    baseline: None,
                }
            }
            names::INPUT | names::TEXTAREA | names::SELECT => self.forms.natural(self.doc, self.fonts, node, style),
            names::PROGRESS | names::METER => Natural::default(),
            _ => Natural { width: Some(300.0), height: Some(150.0), ratio: None, baseline: None },
        }
    }

    fn image(&self, image: &CssImage, _: &Style) -> Natural {
        match image {
            CssImage::Url(url) => self.res.image(url).and_then(|i| i.natural()).unwrap_or_default(),
            _ => Natural::default(),
        }
    }
}

/// The size of a drawing by its attributes.
fn natural_svg(doc: &Document, styler: &Styler, fonts: &Fonts, node: NodeId) -> Natural {
    let svg = tb_paint::Svg { doc, styler, fonts };
    let own = |name| {
        let text = doc.attribute(node, name)?;
        if text.trim_end().ends_with('%') { None } else { svg.length(node, name.as_str(), 0.0).filter(|v| *v >= 0.0) }
    };
    let (width, height) = (own(names::WIDTH), own(names::HEIGHT));
    let view = svg.view_box(node).map(|v| v.w / v.h);
    let ratio = width.zip(height).map(|(w, h)| w / h).or(view).filter(|r| r.is_finite() && *r > 0.0);
    Natural { width, height, ratio, baseline: None }
}

/// How often styles and layout may depend on each other in a row.
const MAX_ROUNDS: usize = 8;

/// What has been done for the changes that are looked at together.
#[derive(Default)]
struct Batch {
    number: u32,
    /// The last batch in which a node has been taken in, by the index of the node.
    marks: Vec<u32>,
    /// Elements whose children are others now.
    contents: Vec<NodeId>,
}

impl Batch {
    fn start(&mut self) {
        self.number = self.number.checked_add(1).unwrap_or_else(|| {
            self.marks.clear();
            1
        });
    }
    /// Returns false if it had been marked.
    fn mark(&mut self, node: NodeId) -> bool {
        let i = node.index();
        if i >= self.marks.len() {
            self.marks.resize((i + 1).next_power_of_two(), 0);
        }
        std::mem::replace(&mut self.marks[i], self.number) != self.number
    }
    fn unmark(&mut self, node: NodeId) {
        if let Some(m) = self.marks.get_mut(node.index()) {
            *m = 0;
        }
    }
    fn is_marked(&self, node: NodeId) -> bool {
        self.marks.get(node.index()) == Some(&self.number)
    }
}

impl Page {
    pub fn new(shared: Rc<Shared>, url: Url) -> Page {
        let c = &shared.config;
        let layout = Layout::default();
        let fonts = layout.fonts.clone();
        for f in &c.fonts {
            let web = tb_text::WebFont { family: f.0.to_lowercase(), ..Default::default() };
            fonts.db.add(&web, f.1.clone());
        }
        let start = shared.clock.now();
        Page {
            base: url.clone(),
            url,
            start,
            now: 0.0,
            doc: Document::new(),
            styler: Styler::new(device(c, (c.width, c.height), c.scale)),
            layout,
            fonts,
            res: Resources::new(shared.clone()),
            sheets: Sheets::default(),
            pending: Vec::new(),
            damaged: Vec::new(),
            batch: Batch::default(),
            for_layout: Default::default(),
            needs_layout: true,
            needs_paint: true,
            cache: Default::default(),
            scene: Scene::default(),
            over: Scene::default(),
            stale: Vec::new(),
            is_resized: false,
            scroll: HashMap::new(),
            glides: HashMap::new(),
            scrolled: Vec::new(),
            top: Vec::new(),
            load: Load::default(),
            timers: Timers::default(),
            input: Input::default(),
            forms: Forms::default(),
            js: Js::default(),
            out: VecDeque::new(),
            title: String::new(),
            shared,
        }
    }

    /// Milliseconds since the page was opened.
    pub fn time(&self) -> f64 {
        self.shared.clock.now() - self.start
    }

    pub fn log(&mut self, level: LogLevel, text: &str) {
        self.out.push_back(Event::Console { level, text: text.to_string() });
    }

    pub fn scale(&self) -> f32 {
        self.styler.device().scale
    }
    pub fn viewport(&self) -> (f32, f32) {
        self.styler.device().viewport
    }

    /// The window in device pixels.
    pub fn window(&self) -> IRect {
        let ((w, h), k) = (self.viewport(), self.scale());
        IRect::new(0, 0, (w * k).round() as i32, (h * k).round() as i32)
    }

    pub fn set_device(&mut self, change: impl FnOnce(&mut Device)) {
        let mut d = self.styler.device().clone();
        change(&mut d);
        if d != *self.styler.device() {
            self.needs_layout |= d.viewport != self.styler.device().viewport;
            self.styler.set_device(d);
            self.needs_paint = true;
        }
    }

    // ---- changes of the document --------------------------------------------------------

    /// Looks at what has changed and does what belongs to it, such as loading images.
    pub fn absorb(&mut self) {
        loop {
            for (n, was_open) in std::mem::take(&mut self.doc.toggled) {
                if !self.js.toggled.iter().any(|t| t.0 == n) {
                    self.js.toggled.push((n, was_open));
                }
            }
            let changes = self.doc.take_changes();
            if changes.is_empty() {
                return;
            }
            self.needs_paint = true;
            self.batch.start();
            for c in &changes {
                self.react(c);
            }
            for n in std::mem::take(&mut self.batch.contents) {
                self.contents_changed(n);
            }
            self.follow_changes(&changes);
            self.record(&changes);
            self.js.custom.note(&self.doc, &changes);
            self.forms.settle(&mut self.doc);
            // Those outside of the tree are only for observers.
            let doc = &self.doc;
            let inside = |c: &Change| match c {
                Change::Attribute { node, .. } | Change::State { node, .. } | Change::Text { node, .. } => {
                    doc.node(*node).connected
                }
                Change::Inserted { parent, .. } | Change::Removed { parent, .. } => doc.node(*parent).connected,
            };
            self.pending.extend(changes.into_iter().filter(|c| !doc.log_all || inside(c)));
        }
    }

    fn react(&mut self, c: &Change) {
        match *c {
            Change::Inserted { parent, node } => {
                if !self.doc.node(node).connected {
                    return;
                }
                // The parser reports all nodes, from the outermost to the innermost.
                if self.batch.mark(node) {
                    self.inserted(node);
                    let mut next = self.doc.next_in(node, node);
                    while let Some(n) = next {
                        if self.batch.mark(n) {
                            self.inserted(n);
                        }
                        next = self.doc.next_in(node, n);
                    }
                }
                self.note_contents(parent);
            }
            Change::Removed { parent, node, .. } => {
                if self.doc.node(parent).connected || !self.doc.node(node).connected {
                    for n in self.doc.subtree(node) {
                        self.batch.unmark(n);
                        self.removed(n);
                    }
                }
                self.note_contents(parent);
            }
            Change::Text { node, .. } => {
                if let Some(p) = self.doc.parent(node) {
                    self.note_contents(p);
                }
            }
            Change::Attribute { node, name, .. } => self.attribute_changed(node, name),
            Change::State { .. } => {}
        }
    }

    /// The children of an element are others now. What follows from that is done once, after
    /// all changes.
    fn note_contents(&mut self, node: NodeId) {
        let Some(e) = self.doc.element(node) else { return };
        let owner = match e.name {
            // Has been read as a whole.
            names::STYLE | names::TITLE if self.batch.is_marked(node) => return,
            names::STYLE | names::TITLE | names::TEXTAREA => node,
            names::OPTION | names::OPTGROUP | names::SELECT => {
                let mut around = [node].into_iter().chain(self.doc.ancestors(node));
                let Some(s) = around.find(|n| self.doc.is_element(*n, names::SELECT)) else { return };
                s
            }
            names::SCRIPT => {
                if self.doc.node(node).connected {
                    self.load.found.push(node);
                }
                return;
            }
            _ => return,
        };
        if self.batch.contents.last() != Some(&owner) && !self.batch.contents.contains(&owner) {
            self.batch.contents.push(owner);
        }
    }

    fn inserted(&mut self, node: NodeId) {
        let Some(e) = self.doc.element(node) else { return };
        if e.namespace != Namespace::Html {
            if e.name == names::STYLE {
                self.read_sheet(node);
            }
            return;
        }
        match e.name {
            names::STYLE => self.read_sheet(node),
            names::LINK => self.load_link(node),
            names::SCRIPT => self.load.found.push(node),
            names::IMG => self.choose_image(node),
            names::BASE => self.find_base(),
            names::TITLE => self.contents_changed(node),
            names::META => self.read_meta(node),
            names::INPUT | names::TEXTAREA | names::SELECT => self.forms.inserted(&mut self.doc, node),
            _ => {}
        }
        if self.doc.has_attribute(node, names::AUTOFOCUS) && self.input.autofocus.is_none() {
            self.input.autofocus = Some(node);
        }
    }

    fn removed(&mut self, node: NodeId) {
        let Some(e) = self.doc.element(node) else { return };
        if matches!(e.name, names::STYLE | names::LINK) {
            let before = self.sheets.all.len();
            self.sheets.all.retain(|s| s.0 != node);
            self.sheets.changed |= self.sheets.all.len() != before;
        }
        self.scroll.remove(&node);
        self.glides.remove(&node);
        self.top.retain(|n| *n != node);
        self.input_removed(node);
    }

    fn contents_changed(&mut self, node: NodeId) {
        let Some(e) = self.doc.element(node) else { return };
        match e.name {
            names::STYLE if self.doc.node(node).connected => self.read_sheet(node),
            names::TITLE => {
                let text = self.doc.text_content(node);
                let text = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                if text != self.title && e.namespace == Namespace::Html {
                    self.title = text.clone();
                    self.out.push_back(Event::Title(text));
                }
            }
            names::TEXTAREA => self.forms.default_changed(&mut self.doc, node),
            names::SELECT => {
                self.forms.options_changed(&mut self.doc, node);
                self.layout.resized(node);
                self.needs_layout = true;
            }
            _ => {}
        }
    }

    fn attribute_changed(&mut self, node: NodeId, name: tb_dom::Atom) {
        let Some(e) = self.doc.element(node) else { return };
        match (e.name, name) {
            (names::IMG, names::SRC | names::SRCSET | names::SIZES) => self.choose_image(node),
            (names::SOURCE, _) => {
                if let Some(p) = self.doc.parent(node) {
                    let is_image = |i: &NodeId| self.doc.is_element(*i, names::IMG);
                    let images: Vec<NodeId> = self.doc.element_children(p).filter(is_image).collect();
                    for i in images {
                        self.choose_image(i);
                    }
                }
            }
            (names::IMG, names::ALT) => self.damaged.push((node, Damage::Boxes)),
            (names::CANVAS, names::WIDTH | names::HEIGHT) => {
                self.js.canvas_resized(&self.doc, node);
                self.layout.resized(node);
                self.needs_layout = true;
            }
            (names::LINK, _) if self.doc.node(node).connected => {
                if matches!(name, names::HREF | names::REL) {
                    self.load_link(node);
                } else if matches!(name, names::MEDIA | names::DISABLED) {
                    self.read_media(node);
                }
            }
            (names::STYLE, names::MEDIA) => self.read_media(node),
            (names::SCRIPT, names::SRC) if self.doc.node(node).connected => self.load.found.push(node),
            (names::BASE, _) => self.find_base(),
            (names::META, _) => self.read_meta(node),
            (names::INPUT | names::TEXTAREA | names::SELECT | names::OPTION, _) => {
                let damage = self.forms.attribute_changed(&mut self.doc, node, name);
                if let Some((n, d)) = damage {
                    self.damaged.push((n, d));
                    self.layout.resized(n);
                    self.needs_layout = true;
                }
            }
            (names::PROGRESS, _) => self.forms.progress_changed(&mut self.doc, node),
            _ if e.namespace == Namespace::Svg => {
                if matches!(name, names::WIDTH | names::HEIGHT) || name.as_str() == "viewBox" {
                    self.layout.resized(node);
                    self.needs_layout = true;
                }
            }
            _ => {}
        }
    }

    pub fn find_base(&mut self) {
        let mut all = self.doc.descendants(Document::ROOT);
        let href = all.find_map(|n| {
            let e = self.doc.element(n).filter(|e| e.is_html(names::BASE))?;
            e.attribute(names::HREF).cloned()
        });
        drop(all);
        self.base = href.and_then(|h| self.url.join(&h)).unwrap_or_else(|| self.url.clone());
    }

    /// Settings of the page in its head.
    fn read_meta(&mut self, node: NodeId) {
        let name = self.doc.attribute(node, names::NAME).cloned();
        if name.as_deref() == Some("theme-color")
            && let Some(c) = self.doc.attribute(node, names::CONTENT)
        {
            self.out.push_back(Event::ThemeColor(c.to_string()));
        }
    }

    // ---- style sheets --------------------------------------------------------------------

    fn set_sheet(&mut self, node: NodeId, sheet: Option<Rc<Sheet>>) {
        match self.sheets.all.iter_mut().find(|s| s.0 == node) {
            Some(s) => s.1 = sheet,
            None => self.sheets.all.push((node, sheet)),
        }
        self.sheets.changed = true;
        self.read_media(node);
    }

    fn read_media(&mut self, node: NodeId) {
        let Some((_, Some(sheet))) = self.sheets.all.iter().find(|s| s.0 == node) else { return };
        let media = self.doc.attribute(node, names::MEDIA).map_or("", |m| &**m);
        if *sheet.media.borrow().text != *media {
            *sheet.media.borrow_mut() = Media::from_text(media);
            sheet.version.set(sheet.version.get() + 1);
        }
        if self.doc.is_element(node, names::LINK) {
            sheet.disabled.set(self.doc.has_attribute(node, names::DISABLED));
        }
        self.sheets.changed = true;
    }

    /// Reads the content of a `style` element.
    fn read_sheet(&mut self, node: NodeId) {
        let kind = self.doc.attribute(node, names::TYPE).map_or("", |t| &**t);
        if !kind.is_empty() && !kind.eq_ignore_ascii_case("text/css") {
            return;
        }
        let text = self.doc.text_content(node);
        let sheet = self.parse_sheet(&text, &self.base.clone());
        self.set_sheet(node, Some(sheet));
    }

    /// Parses a sheet, reports its mistakes and loads what it imports.
    pub fn parse_sheet(&mut self, text: &str, base: &Url) -> Rc<Sheet> {
        let sheet = Rc::new(Sheet::parse(text, &base.to_string().into(), &|u| join(base, u)));
        for m in sheet.messages.iter().take(20) {
            let text = format!("{base}:{}:{}: {}", m.line, m.column, m.text);
            self.log(LogLevel::Warn, &text);
        }
        for i in sheet.imports() {
            if let Some(u) = Url::parse(&i.url) {
                self.res.load(Request::get(u), Purpose::Import(i.clone()));
            }
        }
        sheet
    }

    fn load_link(&mut self, node: NodeId) {
        let rel = self.doc.attribute(node, names::REL).map_or(String::new(), |r| r.to_ascii_lowercase());
        if !rel.split_ascii_whitespace().any(|r| r == "stylesheet") {
            return;
        }
        let href = self.doc.attribute(node, names::HREF).cloned();
        let Some(url) = href.filter(|h| !h.is_empty()).and_then(|h| self.base.join(&h)) else { return };
        let old: Vec<u64> = self
            .res
            .jobs
            .iter()
            .filter(|j| matches!(j.1.purpose, Purpose::Sheet(n) if n == node))
            .map(|j| *j.0)
            .collect();
        for id in old {
            self.res.cancel(id);
        }
        // Keeps the place in the order.
        if !self.sheets.all.iter().any(|s| s.0 == node) {
            self.sheets.all.push((node, None));
        }
        self.res.load(Request::get(url), Purpose::Sheet(node));
    }

    pub fn sheet_loaded(&mut self, node: NodeId, text: Option<String>, url: &Url) {
        let sheet = text.map(|t| self.parse_sheet(&t, url));
        self.set_sheet(node, sheet);
    }

    /// The sheets in the order of the document.
    pub fn sheets_in_order(&mut self) -> Vec<Rc<Sheet>> {
        let doc = &self.doc;
        self.sheets.all.sort_by(|a, b| doc.compare(a.0, b.0));
        self.sheets.all.iter().filter_map(|s| s.1.clone()).collect()
    }

    // ---- images ----------------------------------------------------------------------------

    /// Decides which address an `img` element shows, and loads it.
    pub fn choose_image(&mut self, node: NodeId) {
        let found = self.pick_source(node);
        let old = self.res.shown.get(&node).cloned();
        let Some((url, density)) = found else {
            if old.is_some() {
                self.res.shown.remove(&node);
                self.damaged.push((node, Damage::Boxes));
            }
            return;
        };
        if density == 1.0 {
            self.res.density.remove(&node);
        } else {
            self.res.density.insert(node, density);
        }
        if let Some(o) = &old
            && let Some(i) = self.res.images.get_mut(o)
        {
            i.users.retain(|n| *n != node);
        }
        let entry = self.res.want_image(&url);
        entry.users.push(node);
        let is_done = !matches!(entry.look, Look::Loading);
        self.res.shown.insert(node, url);
        self.damaged.push((node, Damage::Boxes));
        self.layout.resized(node);
        self.needs_layout = true;
        if is_done {
            self.js.loaded_images.push(node);
        }
    }

    /// Finds the best of the sources for an image: its address and its pixels for each CSS
    /// pixel.
    fn pick_source(&self, node: NodeId) -> Option<(Rc<str>, f32)> {
        let device = self.styler.device();
        let from_set = |set: &str, sizes: Option<&Rc<str>>| {
            let list = parse_srcset(set);
            let width = self.image_width(sizes.map_or("100vw", |s| s));
            let list: Vec<(String, f32)> = list
                .into_iter()
                .map(|(u, d)| match d {
                    Descriptor::Density(d) => (u, d),
                    Descriptor::Width(w) => (u, w / width.max(1.0)),
                })
                .collect();
            let enough = list.iter().filter(|c| c.1 >= device.scale).min_by(|a, b| a.1.total_cmp(&b.1));
            enough.or(list.iter().max_by(|a, b| a.1.total_cmp(&b.1))).cloned()
        };
        let mut found = None;
        if let Some(p) = self.doc.parent(node).filter(|p| self.doc.is_element(*p, names::PICTURE)) {
            for s in self.doc.element_children(p).take_while(|s| *s != node) {
                let Some(e) = self.doc.element(s).filter(|e| e.is_html(names::SOURCE)) else { continue };
                let fits = e.attribute(names::MEDIA).is_none_or(|m| Media::from_text(m).holds(device));
                let known = e.attribute(names::TYPE).is_none_or(|t| {
                    let known = ["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml"];
                    known.contains(&t.trim())
                });
                if fits
                    && known
                    && let Some(set) = e.attribute(names::SRCSET)
                {
                    found = from_set(set, e.attribute(names::SIZES));
                    break;
                }
            }
        }
        let e = self.doc.element(node)?;
        let own = || {
            let set = e.attribute(names::SRCSET).and_then(|s| from_set(s, e.attribute(names::SIZES)));
            set.or_else(|| Some((e.attribute(names::SRC)?.to_string(), 1.0)))
        };
        let (url, density) = found.or_else(own)?;
        if url.trim().is_empty() {
            return None;
        }
        Some((join(&self.base, url.trim()).into(), density))
    }

    /// The width that a `sizes` attribute promises.
    fn image_width(&self, sizes: &str) -> f32 {
        let device = self.styler.device();
        for part in sizes.split(',') {
            let part = part.trim();
            let (media, length) = match part.rfind(')') {
                Some(i) if part.starts_with('(') => part.split_at(i + 1),
                _ => ("", part),
            };
            if (media.is_empty() || Media::from_text(media).holds(device))
                && let Some(l) = crate::js::style::parse_length(self, length.trim())
            {
                return l;
            }
        }
        device.viewport.0
    }

    /// An image has arrived or failed.
    pub fn image_ready(&mut self, url: &str) {
        self.needs_paint = true;
        let Some(i) = self.res.images.get(url) else { return };
        let (users, failed) = (i.users.clone(), !i.is_ready());
        for n in users {
            if failed {
                self.damaged.push((n, Damage::Boxes));
            }
            self.layout.resized(n);
            self.js.loaded_images.push(n);
        }
        // Generated boxes and those of list items show images too.
        let shows = |b: &BoxId| {
            let n = self.layout.tree.get(*b);
            matches!(&n.image, Some(CssImage::Url(u)) if **u == *url)
        };
        let boxes: Vec<BoxId> = self.layout.tree.all().filter(shows).collect();
        for b in boxes {
            self.layout.tree.invalidate(b);
        }
        self.needs_layout = true;
    }

    /// The value of a control is another one.
    pub fn control_changed(&mut self, node: NodeId) {
        if self.doc.is_element(node, names::SELECT) {
            // The width can depend on what is shown.
            self.layout.resized(node);
            self.needs_layout = true;
        } else if self.styler.style(node).is_some_and(|s| s.boxes.field_sizing == FieldSizing::Content) {
            self.layout.resized(node);
            self.needs_layout = true;
        }
        self.needs_paint = true;
    }

    // ---- styles and layout ----------------------------------------------------------------

    /// Brings all styles up to date.
    pub fn update_styles(&mut self) {
        self.absorb();
        if self.layout.containers().is_empty() {
            self.style();
        } else {
            self.update_layout();
        }
    }

    fn style(&mut self) {
        if std::mem::take(&mut self.sheets.changed) {
            let mut all = self.sheets_in_order();
            all.extend(self.sheets.adopted.iter().chain(&self.sheets.registered).cloned());
            self.styler.set_sheets(all);
            self.needs_paint = true;
            if std::mem::take(&mut self.sheets.rebuild) {
                self.styler.rebuild();
            }
            let faces = self.styler.rules().fonts.clone();
            self.res.set_faces(&faces);
        }
        let env = PageEnv { fonts: &self.fonts, base: &self.base };
        let changes = std::mem::take(&mut self.pending);
        if !changes.is_empty() {
            self.styler.note(&self.doc, &env, &changes, self.now / 1000.0);
        }
        let mut damage = Vec::new();
        if self.styler.is_dirty() || !self.styler.animations.is_empty() {
            damage = self.styler.update(&self.doc, &env, self.now / 1000.0);
        }
        damage.append(&mut self.damaged);
        if changes.is_empty() && damage.is_empty() {
            return;
        }
        self.needs_paint = true;
        let messages = std::mem::take(&mut *self.styler.messages.borrow_mut());
        for m in messages.iter().take(20) {
            self.log(LogLevel::Warn, m);
        }
        self.for_layout.0.extend(changes);
        self.for_layout.1.extend(damage);
        self.needs_layout = true;
    }

    /// Tells layout about changes of the document and of styles.
    pub fn update_boxes(&mut self) {
        let (changes, damage) = std::mem::take(&mut self.for_layout);
        if changes.is_empty() && damage.is_empty() {
            return;
        }
        let host =
            LayoutHost { res: &self.res, forms: &self.forms, fonts: &self.fonts, doc: &self.doc, styler: &self.styler };
        self.layout.update(&self.doc, &self.styler, &host, &changes, &damage);
    }

    /// Brings styles and positions up to date.
    pub fn update_layout(&mut self) {
        self.absorb();
        for _ in 0..MAX_ROUNDS {
            self.style();
            self.update_boxes();
            if !std::mem::take(&mut self.needs_layout) {
                break;
            }
            let (w, h) = self.viewport();
            let host = LayoutHost {
                res: &self.res,
                forms: &self.forms,
                fonts: &self.fonts,
                doc: &self.doc,
                styler: &self.styler,
            };
            if self.layout.run(&self.doc, &host, w, h) {
                self.needs_paint = true;
            }
            let mut again = false;
            for (node, size) in self.layout.containers() {
                again |= self.styler.set_container_size(&self.doc, node, size);
            }
            again |= self.use_fonts();
            if !again {
                break;
            }
        }
        self.load_wanted();
        self.limit_scroll();
    }

    /// Loads fonts that texts have asked for. Returns whether there are new ones.
    fn use_fonts(&mut self) -> bool {
        if self.res.faces.iter().all(|f| f.state != FaceState::Unloaded) {
            return false;
        }
        let doc = &self.doc;
        let chars: std::cell::OnceCell<Vec<u32>> = std::cell::OnceCell::new();
        let uses = |ranges: &[(u32, u32)]| {
            let all = chars.get_or_init(|| {
                let mut all: Vec<u32> = Vec::new();
                for n in doc.descendants(Document::ROOT) {
                    all.extend(doc.node(n).text().unwrap_or("").chars().map(u32::from));
                    if all.len() > 1 << 16 {
                        all.sort_unstable();
                        all.dedup();
                    }
                }
                all.sort_unstable();
                all.dedup();
                all
            });
            ranges.iter().any(|r| all.get(all.partition_point(|c| *c < r.0)).is_some_and(|c| *c <= r.1))
        };
        if !self.res.load_fonts(&self.fonts, &uses) {
            return false;
        }
        self.fonts_changed();
        true
    }

    /// There are new fonts for all texts.
    pub fn fonts_changed(&mut self) {
        let host =
            LayoutHost { res: &self.res, forms: &self.forms, fonts: &self.fonts, doc: &self.doc, styler: &self.styler };
        self.layout.renew(&self.doc, &self.styler, &host);
        self.cache = Default::default();
        self.forms.forget_texts();
        self.needs_layout = true;
        self.needs_paint = true;
    }

    /// Loads what painting and layout have asked for.
    pub fn load_wanted(&mut self) {
        let wanted = std::mem::take(&mut *self.res.wanted.borrow_mut());
        for u in wanted {
            self.res.want_image(&u);
        }
    }

    pub fn geometry<T>(&self, f: impl FnOnce(&Geometry) -> T) -> T {
        let scroll = |n: NodeId| self.scroll.get(&n).copied().unwrap_or_default();
        f(&Geometry::new(&self.doc, &self.layout, &scroll, self.scale()))
    }

    /// The box of an element if it has one of its own.
    pub fn box_of(&self, node: NodeId) -> Option<BoxId> {
        match self.layout.tree.place(node) {
            Place::Box(b) => Some(b).filter(|b| self.layout.placed(*b).is_some()),
            _ => None,
        }
    }

    pub fn is_displayed(&self, node: NodeId) -> bool {
        self.layout.tree.place(node) != Place::None
    }

    /// The smallest rectangle around an element, in CSS pixels of the window.
    pub fn bounds(&self, node: NodeId) -> Rect {
        if self.doc.is_element(node, names::OPTION) || self.doc.is_element(node, names::OPTGROUP) {
            return self.row_bounds(node);
        }
        self.geometry(|g| union(&g.rects(node)))
    }

    /// The row of an option in a list that is always open.
    fn row_bounds(&self, node: NodeId) -> Rect {
        let find = || {
            let select = self.doc.ancestors(node).find(|a| self.doc.is_element(*a, names::SELECT))?;
            if !crate::forms::look::is_list(&self.doc, select) {
                return None;
            }
            let i = crate::forms::look::list_rows(&self.doc, select).iter().position(|r| r.0 == node)?;
            let c = self.layout.placed(self.box_of(select)?)?.fragment.content_area().rect();
            let h = self.forms.row_height(&self.doc, &self.fonts, select, self.styler.style(select)?);
            let at = self.bounds(select);
            let y = at.y + c.y + i as f32 * h - self.forms.get(select).map_or(0.0, |c| c.scroll.1);
            Some(Rect::new(at.x + c.x, y, c.w, h))
        };
        find().unwrap_or_default()
    }

    // ---- scrolling ---------------------------------------------------------------------------

    /// The element whose offset is that of the window.
    pub fn scroll_offset(&self, node: NodeId) -> (f32, f32) {
        self.scroll.get(&node).copied().unwrap_or_default()
    }

    pub fn scroll_range(&self, node: NodeId) -> (f32, f32) {
        let id = if node == Document::ROOT { Some(BoxId::VIEW) } else { self.box_of(node) };
        let Some(id) = id else { return (0.0, 0.0) };
        self.geometry(|g| if g.scrolls(id) { g.scroll_range(id) } else { (0.0, 0.0) })
    }

    /// Scrolls an element, or the window for the root. Returns whether it has moved.
    pub fn scroll_to(&mut self, node: NodeId, x: f32, y: f32, smooth: bool) -> bool {
        let (max_x, max_y) = self.scroll_range(node);
        // Whole device pixels keep the content sharp.
        let k = self.scale();
        let clean = |v: f32, max: f32| if v.is_nan() { 0.0 } else { (v.clamp(0.0, max) * k).round() / k };
        let to = (clean(x, max_x), clean(y, max_y));
        let from = self.scroll_offset(node);
        if smooth && from != to {
            self.glides.insert(node, Glide { from, to, start: self.now });
            return true;
        }
        self.glides.remove(&node);
        self.set_scroll(node, to)
    }

    fn set_scroll(&mut self, node: NodeId, to: (f32, f32)) -> bool {
        if self.scroll_offset(node) == to {
            return false;
        }
        self.scroll.insert(node, to);
        if !self.scrolled.contains(&node) {
            self.scrolled.push(node);
        }
        self.needs_paint = true;
        true
    }

    /// Where smooth scrolling ends, or the offset if there is none.
    pub fn scroll_target(&self, node: NodeId) -> (f32, f32) {
        self.glides.get(&node).map_or_else(|| self.scroll_offset(node), |g| g.to)
    }

    pub fn move_glides(&mut self) {
        const TIME: f64 = 220.0;
        let now = self.now;
        for n in self.glides.keys().copied().collect::<Vec<_>>() {
            let g = &self.glides[&n];
            let t = ((now - g.start) / TIME).clamp(0.0, 1.0) as f32;
            let e = 1.0 - (1.0 - t).powi(3);
            let k = self.scale();
            let at = |a: f32, b: f32| ((a + (b - a) * e) * k).round() / k;
            let to = (at(g.from.0, g.to.0), at(g.from.1, g.to.1));
            if t >= 1.0 {
                self.glides.remove(&n);
            }
            self.set_scroll(n, to);
        }
    }

    /// Offsets cannot be larger than what there is to scroll.
    fn limit_scroll(&mut self) {
        for n in self.scroll.keys().copied().collect::<Vec<_>>() {
            let (x, y) = self.scroll_offset(n);
            let (max_x, max_y) = self.scroll_range(n);
            if x > max_x || y > max_y {
                self.set_scroll(n, (x.min(max_x), y.min(max_y)));
            }
        }
    }

    /// Scrolls everything around an element so that it can be seen.
    pub fn scroll_into_view(&mut self, node: NodeId, area: Option<Rect>, align: (Align, Align), smooth: bool) {
        self.update_layout();
        let mut area = area.unwrap_or_else(|| self.bounds(node));
        if let Some(s) = self.styler.style(node) {
            let m = |l: &tb_css::length::Length| l.resolve(0.0);
            let e = &s.behavior;
            area = area.outset(
                m(&e.scroll_margin_top),
                m(&e.scroll_margin_right),
                m(&e.scroll_margin_bottom),
                m(&e.scroll_margin_left),
            );
        }
        let start = match self.layout.tree.place(node) {
            Place::Box(b) => b,
            Place::Inline(b, _) => b,
            _ => return,
        };
        let mut at = start;
        loop {
            let scroller = self.geometry(|g| g.scroller_of(at));
            let target = if scroller == BoxId::VIEW { Document::ROOT } else { self.layout.tree.get(scroller).node };
            let window = self.scrollport(scroller);
            let old = self.scroll_target(target);
            let shown = self.scroll_offset(target);
            let dx = move_into(area.x, area.right(), window.x, window.right(), align.0);
            let dy = move_into(area.y, area.bottom(), window.y, window.bottom(), align.1);
            if dx != 0.0 || dy != 0.0 {
                let range = self.scroll_range(target);
                let to = ((shown.0 + dx).clamp(0.0, range.0), (shown.1 + dy).clamp(0.0, range.1));
                if to != old {
                    self.scroll_to(target, to.0, to.1, smooth);
                }
                area = area.translate(shown.0 - to.0, shown.1 - to.1);
            }
            if scroller == BoxId::VIEW {
                return;
            }
            at = scroller;
        }
    }

    /// The part of the window in which the content of a box can be seen.
    pub fn scrollport(&self, id: BoxId) -> Rect {
        if id == BoxId::VIEW {
            let (w, h) = self.viewport();
            return self.inset_port(self.doc.document_element(), Rect::new(0.0, 0.0, w, h));
        }
        let Some(p) = self.layout.placed(id) else { return Rect::default() };
        let r = self.geometry(|g| g.to_window(id, p.fragment.padding_area()));
        self.inset_port(Some(self.layout.tree.get(id).node), r)
    }

    fn inset_port(&self, node: Option<NodeId>, r: Rect) -> Rect {
        let Some(s) = node.and_then(|n| self.styler.style(n)) else { return r };
        let e = &s.behavior;
        let l = |l: &tb_css::types::AutoLength, base: f32| l.get().map_or(0.0, |l| l.resolve(base));
        r.inset(
            l(&e.scroll_padding_top, r.h),
            l(&e.scroll_padding_right, r.w),
            l(&e.scroll_padding_bottom, r.h),
            l(&e.scroll_padding_left, r.w),
        )
    }

    // ---- states --------------------------------------------------------------------------------

    /// Sets a state for an element and those around it, and takes it from all others.
    pub fn set_chain(&mut self, old: Option<NodeId>, new: Option<NodeId>, bits: u32) {
        let chain = |doc: &Document, n: Option<NodeId>| -> Vec<NodeId> {
            n.filter(|n| doc.capacity() > n.index())
                .map(|n| [n].into_iter().chain(doc.ancestors(n)).filter(|n| doc.element(*n).is_some()).collect())
                .unwrap_or_default()
        };
        let (old, new) = (chain(&self.doc, old), chain(&self.doc, new));
        for n in old.iter().filter(|n| !new.contains(n)) {
            self.doc.set_state(*n, bits, false);
        }
        for n in &new {
            self.doc.set_state(*n, bits, true);
        }
    }

    /// Marks the element that the address refers to.
    pub fn find_target(&mut self) -> Option<NodeId> {
        let id = self.url.fragment().map(|f| String::from_utf8_lossy(&tb_net::percent_decode(f)).into_owned());
        let node = id.as_deref().and_then(|i| self.doc.by_id(i));
        if let Some(old) = std::mem::replace(&mut self.input.target, node)
            && self.doc.element(old).is_some()
        {
            self.doc.set_state(old, state::TARGET, false);
        }
        if let Some(n) = node {
            self.doc.set_state(n, state::TARGET, true);
        }
        node
    }
}

/// Where something that is scrolled to ends up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Align {
    Start,
    Center,
    End,
    Nearest,
}

/// How far to scroll to bring `a..b` into `from..to`.
fn move_into(a: f32, b: f32, from: f32, to: f32, align: Align) -> f32 {
    match align {
        Align::Start => a - from,
        Align::End => b - to,
        Align::Center => (a + b - from - to) / 2.0,
        Align::Nearest => {
            if a >= from && b <= to || a <= from && b >= to {
                0.0
            } else if (a < from) == (b - a <= to - from) {
                a - from
            } else {
                b - to
            }
        }
    }
}

pub(crate) fn union(rects: &[Rect]) -> Rect {
    let mut out: Option<Rect> = None;
    for r in rects {
        out = Some(match out {
            Some(o) if r.is_empty() => o,
            Some(o) if !o.is_empty() => o.union(r),
            _ => *r,
        });
    }
    out.unwrap_or_default()
}

pub(crate) fn device(c: &Config, size: (u32, u32), scale: f32) -> Device {
    let viewport = (size.0 as f32 / scale, size.1 as f32 / scale);
    Device {
        viewport,
        screen: c.screen.map_or(viewport, |s| (s.0 as f32 / scale, s.1 as f32 / scale)),
        scale,
        dark: c.dark,
        reduced_motion: c.reduced_motion,
        more_contrast: false,
        mouse: !c.touch,
        safe_area: c.safe_area,
    }
}

enum Descriptor {
    Density(f32),
    Width(f32),
}

fn parse_srcset(s: &str) -> Vec<(String, Descriptor)> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        if rest.is_empty() {
            return out;
        }
        let end = rest.find(|c: char| c.is_ascii_whitespace()).unwrap_or(rest.len());
        let (url, tail) = rest.split_at(end);
        // A comma at the end of the address ends the entry.
        let (url, descriptor) = match url.strip_suffix(',') {
            Some(u) => {
                rest = tail;
                (u.trim_end_matches(','), "")
            }
            None => {
                let end = tail.find(',').unwrap_or(tail.len());
                rest = &tail[end..];
                (url, tail[..end].trim())
            }
        };
        let number = |s: &str| s.parse::<f32>().ok().filter(|v| *v > 0.0);
        let d = match descriptor.split_at_checked(descriptor.len().saturating_sub(1)) {
            Some((n, "x")) => number(n).map(Descriptor::Density),
            Some((n, "w")) => number(n).map(Descriptor::Width),
            _ => Some(Descriptor::Density(1.0)),
        };
        if let Some(d) = d {
            out.push((url.to_string(), d));
        }
    }
}
