//! Paints pages for tests and the example.

#[path = "../../../layout/tests/common/mod.rs"]
pub mod page;

pub use page::Page;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use tb_dom::{Document, Namespace, NodeId, names};
use tb_gfx::{Color, IRect, Image, Rect};
use tb_layout::{BoxId, Natural};
use tb_paint::{Cache, Geometry, Handle, Painter, Scene, Source, paint};

/// Images from files next to a page.
#[derive(Default)]
pub struct Files {
    pub folder: PathBuf,
    images: RefCell<HashMap<String, Option<Image>>>,
    top: Vec<NodeId>,
}

impl Files {
    fn load(&self, url: &str) -> Option<Image> {
        let decode = || {
            let p = tb_image::decode(&std::fs::read(self.folder.join(url)).ok()?).ok()?;
            let f = p.frames.first()?;
            let bytes: Vec<u8> = f.pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
            Some(Image::from_rgba8(p.width, p.height, &bytes))
        };
        self.images.borrow_mut().entry(url.to_string()).or_insert_with(decode).clone()
    }
}

impl Source for Files {
    fn image_size(&self, url: &str) -> Option<Natural> {
        let i = self.load(url)?;
        let (w, h) = (i.width() as f32, i.height() as f32);
        Some(Natural { width: Some(w), height: Some(h), ratio: Some(w / h), baseline: None })
    }
    fn image(&self, url: &str, _: f32, _: f32) -> Option<Image> {
        self.load(url)
    }
    fn replaced(&self, p: &mut Painter, id: BoxId, area: Rect) {
        let n = p.geo.layout.tree.get(id);
        let Some(e) = p.geo.doc.element(n.node) else { return };
        if e.namespace == Namespace::Svg {
            return p.drawing(n.node, id, area);
        }
        let Some(url) = p.geo.doc.attribute(n.node, names::SRC) else { return };
        if let Some(size) = self.image_size(url) {
            p.fitted(&size, area, &n.style.clone(), |_, _| self.load(url));
        }
    }
    fn handle(&self, _: NodeId, _: bool) -> Handle {
        Handle::Hidden
    }
    fn top_layer(&self) -> &[NodeId] {
        &self.top
    }
}

pub struct Shot {
    pub page: Page,
    pub files: Files,
    pub cache: Cache,
    pub scale: f32,
    pub scroll: HashMap<NodeId, (f32, f32)>,
}

impl Shot {
    pub fn new(source: &str) -> Shot {
        let page = Page::new(source);
        let mut scroll = HashMap::new();
        // Offsets are given as `data-scroll="x y"`.
        for n in page.doc.descendants(Document::ROOT) {
            let Some(e) = page.doc.element(n) else { continue };
            if let Some(a) = e.attributes.iter().find(|a| a.name.as_str() == "data-scroll") {
                let mut v = a.value.split(' ').map(|v| v.parse().unwrap_or(0.0));
                let n = if Some(n) == page.doc.document_element() { Document::ROOT } else { n };
                scroll.insert(n, (v.next().unwrap_or(0.0), v.next().unwrap_or(0.0)));
            }
        }
        Shot { page, files: Files::default(), cache: Cache::default(), scale: 1.0, scroll }
    }

    pub fn area(&self) -> IRect {
        let (w, h) = self.page.styler.device().viewport;
        IRect::new(0, 0, (w * self.scale) as i32, (h * self.scale) as i32)
    }

    pub fn scene(&mut self) -> Scene {
        let area = self.area();
        let scroll = |n: NodeId| self.scroll.get(&n).copied().unwrap_or_default();
        let geo = Geometry::new(&self.page.doc, &self.page.layout, &scroll, self.scale);
        paint(&geo, &self.page.styler, &self.files, &mut self.cache, area, Color::WHITE)
    }

    #[allow(dead_code)]
    pub fn pixels(&mut self, threads: usize) -> Vec<u32> {
        let (scene, area) = (self.scene(), self.area());
        let mut pixels = vec![0; area.area()];
        scene.render(&mut pixels, area.width() as usize, area, threads);
        pixels
    }
}
