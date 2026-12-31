//! What a page consists of besides its document: images, fonts and other things that are
//! loaded, and everything that is on its way.

use crate::page::Shared;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use tb_css::sheet::{FaceStyle, FontFace, FontSource, Import, Sheet};
use tb_css::styler::{Env, Styler};
use tb_dom::{Document, NodeId};
use tb_gfx::{Image, Size};
use tb_image::Picture;
use tb_layout::{Fonts, Natural};
use tb_net::{Content, Message, Reply, Request, Response, Url};
use tb_text::{Slope, WebFont};

/// What something is loaded for.
#[derive(Clone)]
pub(crate) enum Purpose {
    /// Another page instead of this one.
    Page,
    Script(NodeId),
    Sheet(NodeId),
    Import(Rc<Import>),
    Image(Rc<str>),
    /// A face from the sheets by its index.
    Font(usize),
    Module(String),
    /// A request by a script, by its number.
    Fetch(u32),
    /// A file for the application, with the name that the page wants.
    Download(Option<String>),
}

impl Purpose {
    /// Whether the page is not complete without it.
    pub fn is_part(&self) -> bool {
        !matches!(self, Purpose::Page | Purpose::Fetch(_) | Purpose::Download(_))
    }
}

pub(crate) struct Job {
    pub purpose: Purpose,
    pub head: Option<Response>,
    pub data: Vec<u8>,
    cancelled: Arc<AtomicBool>,
}

/// An image that is itself a document.
pub(crate) struct Drawing {
    pub doc: Document,
    pub styler: Styler,
    pub fonts: Fonts,
    pub size: Natural,
    cache: RefCell<tb_paint::Cache>,
    /// Pictures of the sizes that were needed last.
    made: RefCell<Vec<((u32, u32), Image)>>,
}

pub(crate) enum Look {
    Loading,
    Failed,
    Picture { frames: Vec<(Image, u32)>, loops: u32 },
    Drawing(Box<Drawing>),
}

pub(crate) struct ImageEntry {
    pub look: Look,
    /// When it was shown first, for those that move.
    pub since: Cell<Option<f64>>,
    pub current: Cell<usize>,
    /// Elements that show it.
    pub users: Vec<NodeId>,
}

impl ImageEntry {
    pub fn is_broken(&self) -> bool {
        matches!(self.look, Look::Failed)
    }
    pub fn natural(&self) -> Option<Natural> {
        match &self.look {
            Look::Picture { frames, .. } => {
                let (w, h) = (frames[0].0.width() as f32, frames[0].0.height() as f32);
                Some(Natural { width: Some(w), height: Some(h), ratio: Some(w / h), baseline: None })
            }
            Look::Drawing(d) => Some(d.size),
            _ => None,
        }
    }
    pub fn is_ready(&self) -> bool {
        matches!(self.look, Look::Picture { .. } | Look::Drawing(_))
    }

    pub fn image(&self, w: f32, h: f32) -> Option<Image> {
        match &self.look {
            Look::Picture { frames, .. } => Some(frames[self.current.get().min(frames.len() - 1)].0.clone()),
            Look::Drawing(d) => d.image(w, h),
            _ => None,
        }
    }

    /// Goes on to the frame for a time. Returns when the next one is due and whether there
    /// is something new to see.
    fn advance(&self, now: f64) -> (Option<f64>, bool) {
        let Look::Picture { frames, loops } = &self.look else { return (None, false) };
        if frames.len() < 2 {
            return (None, false);
        }
        let since = self.since.get().unwrap_or(now);
        self.since.set(Some(since));
        let all: f64 = frames.iter().map(|f| f.1 as f64).sum();
        let round = ((now - since) / all).floor();
        if *loops > 0 && round >= *loops as f64 {
            let last = frames.len() - 1;
            return (None, self.current.replace(last) != last);
        }
        let mut at = since + round * all;
        for (i, f) in frames.iter().enumerate() {
            at += f.1 as f64;
            if now < at || i == frames.len() - 1 {
                return (Some(at.max(now + 1.0)), self.current.replace(i) != i);
            }
        }
        (None, false)
    }
}

/// Pictures in documents that are images themselves.
struct NoSource;
impl tb_paint::Source for NoSource {
    fn image_size(&self, url: &str) -> Option<Natural> {
        let i = self.image(url, 0.0, 0.0)?;
        let (w, h) = (i.width() as f32, i.height() as f32);
        Some(Natural { width: Some(w), height: Some(h), ratio: Some(w / h), baseline: None })
    }
    fn image(&self, url: &str, _: f32, _: f32) -> Option<Image> {
        // Only what is within the address itself can be used there.
        let data = tb_net::read_data(&Url::parse(url).filter(|u| u.scheme() == "data")?)?;
        let p = tb_image::decode(&data.bytes).ok()?;
        to_frames(p).into_iter().next().map(|f| f.0)
    }
    fn replaced(&self, _: &mut tb_paint::Painter, _: tb_layout::BoxId, _: tb_gfx::Rect) {}
}

struct FontEnv<'a>(&'a Fonts);
impl Env for FontEnv<'_> {
    fn measure(&self, style: &tb_css::properties::Style, unit: tb_css::length::Unit) -> f32 {
        self.0.measure(style, unit)
    }
    fn join(&self, _: &str, url: &str) -> String {
        url.to_string()
    }
}

impl Drawing {
    /// Reads an SVG document.
    pub fn new(source: &str) -> Option<Drawing> {
        let source = source.trim_start_matches('\u{feff}').trim_start();
        // What comes before the root does not matter here.
        let start = source.find("<svg")?;
        let mut doc = Document::new();
        let nodes =
            tb_dom::html::parse_fragment(&mut doc, &source[start..], tb_dom::names::DIV, tb_dom::Namespace::Html);
        let root = doc.element_children(nodes.0).next()?;
        doc.append(Document::ROOT, root).ok()?;
        let fonts = Fonts::default();
        let mut styler = Styler::default();
        let mut sheets = Vec::new();
        for n in doc.descendants(root) {
            if doc.element(n).is_some_and(|e| e.name == tb_dom::names::STYLE) {
                sheets.push(Rc::new(Sheet::parse(&doc.text_content(n), &"".into(), &|u| u.to_string())));
            }
        }
        styler.set_sheets(sheets);
        doc.take_changes();
        styler.update(&doc, &FontEnv(&fonts), 0.0);
        let svg = tb_paint::Svg { doc: &doc, styler: &styler, fonts: &fonts };
        // Shares of an area that is not known yet do not count.
        let own = |name: &str| {
            let text = doc.attribute(root, tb_dom::Atom::new(name))?;
            if text.trim_end().ends_with('%') { None } else { svg.length(root, name, 0.0) }
        };
        let (width, height) = (own("width"), own("height"));
        let view = svg.view_box(root);
        let ratio = width.zip(height).map(|(w, h)| w / h).or(view.map(|v| v.w / v.h)).filter(|r| r.is_finite());
        let size = Natural { width, height, ratio, baseline: None };
        Some(Drawing { doc, styler, fonts, size, cache: RefCell::default(), made: RefCell::default() })
    }

    fn image(&self, w: f32, h: f32) -> Option<Image> {
        let key = (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
        if key.0 > 16384 || key.1 > 16384 {
            return None;
        }
        let mut made = self.made.borrow_mut();
        if let Some(m) = made.iter().find(|m| m.0 == key) {
            return Some(m.1.clone());
        }
        let n = &self.size;
        // In the coordinates of the drawing.
        let size = match (n.width, n.height, n.ratio) {
            (Some(w), Some(h), _) => Size::new(w, h),
            (Some(w), None, Some(r)) => Size::new(w, w / r),
            (None, Some(h), Some(r)) => Size::new(h * r, h),
            _ => Size::new(key.0 as f32, key.1 as f32),
        };
        let svg = tb_paint::Svg { doc: &self.doc, styler: &self.styler, fonts: &self.fonts };
        let image = tb_paint::draw_image(svg, &mut self.cache.borrow_mut(), &NoSource, key.0, key.1, size)?;
        if made.len() >= 4 {
            made.remove(0);
        }
        made.push((key, image.clone()));
        Some(image)
    }
}

/// The frames of a picture with the time that each is shown, in milliseconds.
pub(crate) fn to_frames(p: Picture) -> Vec<(Image, u32)> {
    let (w, h) = (p.width, p.height);
    let frame = |f: tb_image::Frame| {
        let bytes: Vec<u8> = f.pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        // As browsers do with those that are too quick.
        let delay = if f.delay <= 10 { 100 } else { f.delay };
        (Image::from_rgba8(w, h, &bytes), delay)
    };
    p.frames.into_iter().map(frame).collect()
}

/// Images take a while to be decoded; this is what a thread says when it is done.
pub(crate) type Decoded = (String, Option<(Vec<(Image, u32)>, u32)>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FaceState {
    Unloaded,
    Loading,
    Loaded,
    Failed,
}

pub(crate) struct Face {
    pub face: Rc<FontFace>,
    pub state: FaceState,
    /// Which of its sources is next.
    source: usize,
}

pub(crate) struct Resources {
    shared: Rc<Shared>,
    next: u64,
    pub jobs: HashMap<u64, Job>,
    inbox: Receiver<(u64, Message)>,
    outbox: Sender<(u64, Message)>,
    pub decoded: Receiver<Decoded>,
    decode: Sender<Decoded>,
    /// Images that are being decoded.
    pub decoding: usize,
    pub images: HashMap<Rc<str>, ImageEntry>,
    /// The addresses that `img` elements show, and the pixels of the image for each CSS
    /// pixel unless that is one.
    pub shown: HashMap<NodeId, Rc<str>>,
    pub density: HashMap<NodeId, f32>,
    /// Addresses that were needed while there was no way to load them.
    pub wanted: RefCell<HashSet<Rc<str>>>,
    pub faces: Vec<Face>,
    pub blobs: Blobs,
}

/// Data that scripts have given an address, with its type.
#[derive(Default)]
pub(crate) struct Blobs {
    pub all: HashMap<String, (String, Rc<[u8]>)>,
    pub next: u32,
}

/// Larger images are decoded in the background.
const QUICK: usize = 24 * 1024;

impl Resources {
    pub fn new(shared: Rc<Shared>) -> Resources {
        let (outbox, inbox) = channel();
        let (decode, decoded) = channel();
        Resources {
            shared,
            next: 1,
            jobs: HashMap::new(),
            inbox,
            outbox,
            decoded,
            decode,
            decoding: 0,
            images: HashMap::new(),
            shown: HashMap::new(),
            density: HashMap::new(),
            wanted: RefCell::default(),
            faces: Vec::new(),
            blobs: Blobs::default(),
        }
    }

    /// Starts to load something and returns its number.
    pub fn load(&mut self, request: Request, purpose: Purpose) -> u64 {
        let id = self.next;
        self.next += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        let job = Job { purpose, head: None, data: Vec::new(), cancelled: cancelled.clone() };
        self.jobs.insert(id, job);
        let reply = Reply::new(id, self.outbox.clone(), self.shared.wake.clone(), cancelled);
        match request.url.scheme() {
            "data" => match tb_net::read_data(&request.url) {
                Some(c) => reply.content(&request.url, c),
                None => reply.fail("The address contains no valid data"),
            },
            "blob" => match self.blobs.all.get(&request.url.without_fragment().to_string()) {
                Some((kind, bytes)) => {
                    let c = Content { kind: kind.clone(), bytes: bytes.to_vec(), headers: Vec::new() };
                    reply.content(&request.url, c);
                }
                None => reply.fail("There is no such object"),
            },
            _ => self.shared.config.loader.load(request, reply),
        }
        id
    }

    pub fn cancel(&mut self, id: u64) {
        if let Some(j) = self.jobs.remove(&id) {
            j.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn next_message(&mut self) -> Option<(u64, Message)> {
        self.inbox.try_recv().ok()
    }

    /// Whether parts of the page are still missing.
    pub fn is_busy(&self) -> bool {
        self.decoding > 0 || self.jobs.values().any(|j| j.purpose.is_part())
    }

    /// Whether style sheets are missing that everything else has to wait for.
    pub fn waits_for_sheets(&self) -> bool {
        self.jobs.values().any(|j| matches!(j.purpose, Purpose::Sheet(_) | Purpose::Import(_)))
    }

    // ---- images --------------------------------------------------------------------------

    /// Makes sure that an image is loaded.
    pub fn want_image(&mut self, url: &str) -> &mut ImageEntry {
        if !self.images.contains_key(url) {
            let key: Rc<str> = url.into();
            let look = match Url::parse(url) {
                Some(u) => {
                    self.load(Request::get(u), Purpose::Image(key.clone()));
                    Look::Loading
                }
                None => Look::Failed,
            };
            let entry = ImageEntry { look, since: Cell::new(None), current: Cell::new(0), users: Vec::new() };
            self.images.insert(key, entry);
        }
        self.images.get_mut(url).expect("was just added")
    }

    /// Takes the data of an image. Returns whether it is ready now.
    pub fn image_loaded(&mut self, url: &Rc<str>, kind: &str, data: Vec<u8>) -> bool {
        let is_svg = kind.starts_with("image/svg") || {
            let start = String::from_utf8_lossy(&data[..data.len().min(512)]).into_owned();
            tb_image::format(&data).is_none() && start.contains("<svg")
        };
        if is_svg {
            let text = tb_net::mime::decode_text(&data, kind);
            let look = Drawing::new(&text).map_or(Look::Failed, |d| Look::Drawing(Box::new(d)));
            self.set_look(url, look);
            return true;
        }
        let decode = |data: &[u8]| {
            let p = tb_image::decode(data).ok()?;
            let loops = p.loops.unwrap_or(0);
            Some((to_frames(p), loops))
        };
        if data.len() <= QUICK {
            self.take_decoded((url.to_string(), decode(&data)));
            return true;
        }
        self.decoding += 1;
        let (send, wake, url) = (self.decode.clone(), self.shared.wake.clone(), url.to_string());
        std::thread::spawn(move || {
            // A mistake in a decoder must not keep the page waiting.
            let result = std::panic::catch_unwind(|| decode(&data)).unwrap_or(None);
            if send.send((url, result)).is_ok() {
                wake();
            }
        });
        false
    }

    pub fn take_decoded(&mut self, (url, result): Decoded) {
        let look = result.filter(|r| !r.0.is_empty()).map(|(frames, loops)| Look::Picture { frames, loops });
        self.set_look(&url, look.unwrap_or(Look::Failed));
    }

    pub fn set_look(&mut self, url: &str, look: Look) {
        if let Some(i) = self.images.get_mut(url) {
            i.look = look;
        }
    }

    /// An image for painting; one that is not known is loaded later.
    pub fn image(&self, url: &str) -> Option<&ImageEntry> {
        match self.images.get(url) {
            Some(i) => Some(i),
            None => {
                self.wanted.borrow_mut().insert(url.into());
                None
            }
        }
    }

    /// Lets pictures move on. Returns when to look again and whether any has changed.
    pub fn advance(&self, now: f64) -> (Option<f64>, bool) {
        let mut next: Option<f64> = None;
        let mut any = false;
        for i in self.images.values() {
            let (at, changed) = i.advance(now);
            any |= changed;
            next = match (next, at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        (next, any)
    }

    // ---- fonts ---------------------------------------------------------------------------

    /// Takes over the faces that style sheets describe.
    pub fn set_faces(&mut self, faces: &[Rc<FontFace>]) {
        for f in faces {
            if !self.faces.iter().any(|o| Rc::ptr_eq(&o.face, f) || *o.face == **f) {
                self.faces.push(Face { face: f.clone(), state: FaceState::Unloaded, source: 0 });
            }
        }
    }

    /// Adds a face of a script and returns its number. The data may be there already.
    pub fn add_face(&mut self, face: Rc<FontFace>) -> usize {
        self.faces.push(Face { face, state: FaceState::Unloaded, source: 0 });
        self.faces.len() - 1
    }

    /// Loads the faces of families that are in use. `uses` tells whether a character of a
    /// range occurs in the document. Returns whether there are new fonts already.
    pub fn load_fonts(&mut self, fonts: &Fonts, uses: &dyn Fn(&[(u32, u32)]) -> bool) -> bool {
        let asked = fonts.asked.borrow();
        let wanted: Vec<usize> = (0..self.faces.len())
            .filter(|i| {
                let f = &self.faces[*i];
                f.state == FaceState::Unloaded
                    && asked.contains(&f.face.family.to_lowercase()[..])
                    && (f.face.ranges.is_empty() || uses(&f.face.ranges))
            })
            .collect();
        drop(asked);
        let mut any = false;
        for i in wanted {
            any |= self.load_face(i, fonts);
        }
        any
    }

    /// Goes on with the next source of a face. Returns whether it is ready already.
    pub fn load_face(&mut self, i: usize, fonts: &Fonts) -> bool {
        loop {
            let f = &mut self.faces[i];
            let Some(source) = f.face.sources.get(f.source).cloned() else {
                f.state = FaceState::Failed;
                return false;
            };
            f.source += 1;
            match source {
                FontSource::Url(url) => {
                    let Some(url) = Url::parse(&url) else { continue };
                    f.state = FaceState::Loading;
                    self.load(Request::get(url), Purpose::Font(i));
                    return false;
                }
                FontSource::Local(name) => {
                    if fonts.db.add_local(&web_font(&f.face), &name) {
                        f.state = FaceState::Loaded;
                        return true;
                    }
                }
            }
        }
    }

    /// Takes the data of a font. Returns whether it can be used.
    pub fn font_loaded(&mut self, i: usize, data: Vec<u8>, fonts: &Fonts) -> bool {
        if fonts.db.add(&web_font(&self.faces[i].face), data) {
            self.faces[i].state = FaceState::Loaded;
            return true;
        }
        self.load_face(i, fonts)
    }
}

pub(crate) fn web_font(f: &FontFace) -> WebFont {
    let slope = match f.style {
        FaceStyle::Normal => Slope::Normal,
        FaceStyle::Italic => Slope::Italic,
        FaceStyle::Oblique(a) => Slope::Oblique(a),
    };
    WebFont {
        family: f.family.to_lowercase(),
        weight: Some(f.weight),
        stretch: Some(f.stretch),
        slope: Some(slope),
        ranges: f.ranges.clone(),
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        for j in self.jobs.values() {
            j.cancelled.store(true, Ordering::Relaxed);
        }
    }
}
