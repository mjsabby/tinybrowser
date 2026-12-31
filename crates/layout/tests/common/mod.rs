//! A page that is only laid out, for tests and the example.

use std::rc::Rc;
use tb_css::condition::Device;
use tb_css::length::Unit;
use tb_css::properties::Style;
use tb_css::sheet::Sheet;
use tb_css::styler::{Env, Styler};
use tb_css::types::paint::Image;
use tb_dom::{Document, Namespace, NodeId, html, names};
use tb_layout::tree::Inner;
use tb_layout::{BoxId, Fonts, Host, Layout, LineItem, Natural};
use tb_text::WebFont;

pub struct FontEnv<'a>(pub &'a Fonts);
impl Env for FontEnv<'_> {
    fn measure(&self, style: &Style, unit: Unit) -> f32 {
        self.0.measure(style, unit)
    }
    fn join(&self, _: &str, url: &str) -> String {
        url.to_string()
    }
}

/// Knows only elements whose size is in their attributes.
pub struct Plain<'a>(pub &'a Document);
impl Host for Plain<'_> {
    fn inner(&self, doc: &Document, node: NodeId) -> Inner {
        let Some(e) = doc.element(node) else { return Inner::Children };
        match (e.namespace, e.name) {
            (Namespace::Html, names::IMG | names::CANVAS) => Inner::Replaced,
            (Namespace::Svg, _) => Inner::Replaced,
            _ => Inner::Children,
        }
    }
    fn natural(&self, node: NodeId, _: &Style) -> Natural {
        let number = |name| self.0.attribute(node, name).and_then(|v| v.parse::<f32>().ok());
        let (width, height) = (number(names::WIDTH), number(names::HEIGHT));
        let is_canvas = self.0.element(node).is_some_and(|e| e.name == names::CANVAS);
        let (width, height) = if is_canvas { (width.or(Some(300.0)), height.or(Some(150.0))) } else { (width, height) };
        let ratio = width.zip(height).map(|(w, h)| w / h);
        Natural { width, height, ratio, baseline: None }
    }
    fn image(&self, _: &Image, _: &Style) -> Natural {
        Natural::default()
    }
}

pub struct Page {
    pub doc: Document,
    pub styler: Styler,
    pub layout: Layout,
}

impl Page {
    /// Parses a page; the fonts are those of the system and "Boxes".
    pub fn new(source: &str) -> Page {
        let (doc, messages) = html::parse(source);
        for m in messages {
            eprintln!("{}:{}: {}", m.line, m.column, m.message);
        }
        Page::of(doc)
    }

    pub fn of(mut doc: Document) -> Page {
        doc.take_changes();
        let layout = Layout::default();
        let family = WebFont { family: "boxes".into(), ..WebFont::default() };
        layout.fonts.db.add(&family, tb_text::box_font());
        let mut styler = Styler::new(Device::default());
        let mut sheets = Vec::new();
        for n in doc.descendants(Document::ROOT) {
            if doc.is_element(n, names::STYLE) {
                let sheet = Sheet::parse(&doc.text_content(n), &"".into(), &|u| u.to_string());
                for m in &sheet.messages {
                    eprintln!("{m:?}");
                }
                sheets.push(Rc::new(sheet));
            }
        }
        styler.set_sheets(sheets);
        let mut page = Page { doc, styler, layout };
        page.update();
        page
    }

    /// Takes over changes of the document.
    pub fn update(&mut self) {
        let mut changes = self.doc.take_changes();
        self.styler.note(&self.doc, &FontEnv(&self.layout.fonts), &changes, 0.0);
        let (w, h) = self.styler.device().viewport;
        for _ in 0..8 {
            let damage = self.styler.update(&self.doc, &FontEnv(&self.layout.fonts), 0.0);
            self.layout.update(&self.doc, &self.styler, &Plain(&self.doc), &changes, &damage);
            if std::env::var_os("SHOW").is_some() {
                eprintln!("{changes:?} {damage:?}");
            }
            if let Err(e) = self.layout.tree.check() {
                panic!("{e}\nthe page is {}", self.doc.outer_html(self.doc.document_element().expect("a root")));
            }
            self.layout.run(&self.doc, &Plain(&self.doc), w, h);
            changes.clear();
            let mut any = false;
            for (node, size) in self.layout.containers() {
                any |= self.styler.set_container_size(&self.doc, node, size);
            }
            if !any {
                break;
            }
        }
    }

    /// The place of a box on the page.
    #[allow(dead_code)]
    fn origin(&self, mut id: BoxId) -> (f32, f32) {
        let (mut x, mut y) = (0.0, 0.0);
        while let Some(p) = self.layout.placed(id) {
            x += p.at.x.f();
            y += p.at.y.f();
            if id == BoxId::VIEW {
                break;
            }
            id = p.parent;
        }
        (x, y)
    }

    /// The elements with their areas: left, top, width and height.
    #[allow(dead_code)]
    pub fn areas(&self) -> Vec<(NodeId, String, [f32; 4])> {
        let mut out = Vec::new();
        for n in self.doc.descendants(Document::ROOT) {
            let Some(e) = self.doc.element(n) else { continue };
            let mut all: Option<(f32, f32, f32, f32)> = None;
            for (b, a) in self.layout.areas(&self.doc, n) {
                let (x, y) = self.origin(b);
                let r = (x + a.x0.f(), y + a.y0.f(), x + a.x1.f(), y + a.y1.f());
                let empty = |r: &(f32, f32, f32, f32)| r.0 == r.2 || r.1 == r.3;
                all = Some(match all {
                    Some(o) if empty(&r) => o,
                    Some(o) if !empty(&o) => (o.0.min(r.0), o.1.min(r.1), o.2.max(r.2), o.3.max(r.3)),
                    _ => r,
                });
            }
            let r = all.unwrap_or_default();
            let id = e.id().map_or(String::new(), |i| format!("#{i}"));
            out.push((n, format!("{}{id}", e.name.as_str()), [r.0, r.1, r.2 - r.0, r.3 - r.1]));
        }
        out
    }

    /// The text of the lines in a box.
    #[allow(dead_code)]
    pub fn lines(&self, node: NodeId) -> Vec<String> {
        let tb_layout::Place::Box(b) = self.layout.tree.place(node) else { return Vec::new() };
        let n = self.layout.tree.get(b);
        let (Some(i), Some(p)) = (&n.inline, &n.placed) else { return Vec::new() };
        let mut out = Vec::new();
        for l in &p.fragment.lines {
            let run = |t: &LineItem| match t {
                LineItem::Text { at, run, .. } => {
                    let text = i.text.get(run.start..run.end).unwrap_or("…");
                    Some(format!("{:?}@{:.2}+{:.2}", text, at.x.f(), run.width))
                }
                _ => None,
            };
            let runs: Vec<String> = l.items.iter().filter_map(run).collect();
            out.push(format!(
                "{:.2}..{:.2} at {:.2}: {}",
                l.area.y0.f(),
                l.area.y1.f(),
                l.baseline.f(),
                runs.join(" ")
            ));
        }
        out
    }

    /// All boxes with what they are and how large they are, to find differences.
    #[allow(dead_code)]
    pub fn boxes(&self) -> String {
        let mut out = String::new();
        self.write_box(BoxId::VIEW, 0, &mut out);
        out
    }
    #[allow(dead_code)]
    fn write_box(&self, id: BoxId, depth: usize, out: &mut String) {
        let n = self.layout.tree.get(id);
        let size = n.placed.as_ref().map(|p| (p.at.x.f(), p.at.y.f(), p.fragment.size.w.f(), p.fragment.size.h.f()));
        let name = self.doc.element(n.node).map_or("", |e| e.name.as_str());
        let sizes = (n.style.boxes.display, n.style.font_size());
        let text = n.inline.as_ref().map(|i| &i.text);
        let _ = std::fmt::Write::write_fmt(
            out,
            format_args!("{:depth$}{id:?} {name} {:?} {:?} {size:?} {sizes:?} {text:?}\n", "", n.part, n.kind),
        );
        for c in self.layout.tree.below(id) {
            self.write_box(c, depth + 1, out);
        }
    }
}
