//! The order in which boxes are painted that are not simply in the flow.

use std::collections::HashSet;
use tb_css::properties::Style;
use tb_css::styler::contains_fixed;
use tb_css::types::paint::{ClipPath, FilterOp, Image};
use tb_css::types::{BlendMode, Contain, Isolation, OutlineStyle, Position};
use tb_dom::NodeId;
use tb_layout::content::ItemKind;
use tb_layout::{BoxId, Kind, Place, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Which {
    Box(BoxId),
    /// An inline element by the box with the lines and its index there.
    Inline(BoxId, u32),
}

/// Something that is painted as a whole after what is in the flow, or before it.
#[derive(Debug)]
pub struct Layer {
    pub which: Which,
    pub z: i32,
    /// Others behind and in front of its own content, if it keeps them inside.
    pub below: Vec<u32>,
    pub above: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Stack {
    pub layers: Vec<Layer>,
    /// How far shadows and outlines reach beyond their boxes, in CSS pixels.
    pub reach: f32,
    /// The same for the content of filters: what is outside of the window can blur into it.
    pub spill: f32,
    known: HashSet<Which>,
}

/// Whether nothing from outside can get between what is inside.
fn is_context(s: &Style, in_flex: bool) -> bool {
    let e = &s.effects;
    let p = s.boxes.position;
    matches!(p, Position::Fixed | Position::Sticky)
        || e.z_index.is_some() && (p != Position::Static || in_flex)
        || has_effect(s)
        || contains_fixed(s)
        || e.isolation == Isolation::Isolate
        || s.boxes.contain.has(Contain::LAYOUT | Contain::PAINT)
        || ["opacity", "z-index", "position", "clip-path", "mask", "mix-blend-mode"]
            .iter()
            .any(|p| e.will_change.has(p))
}

/// Whether everything inside is changed together.
pub fn has_effect(s: &Style) -> bool {
    let e = &s.effects;
    e.opacity < 1.0
        || !e.filter.0.is_empty()
        || !e.backdrop.0.is_empty()
        || e.blend != BlendMode::Normal
        || e.clip_path != ClipPath::None
        || e.mask_image.iter().any(|i| *i != Image::None)
}

struct Maker<'a> {
    tree: &'a Tree,
    top: &'a [NodeId],
    out: Stack,
    /// Those on top of everything, by their number in `top`.
    last: Vec<(usize, u32)>,
}

impl Stack {
    /// Elements in `top` come last, whatever is around them.
    pub fn new(tree: &Tree, top: &[NodeId]) -> Stack {
        let root = Layer { which: Which::Box(BoxId::VIEW), z: 0, below: Vec::new(), above: Vec::new() };
        let mut m = Maker {
            tree,
            top,
            out: Stack { layers: vec![root], reach: 0.0, spill: 0.0, known: HashSet::from([Which::Box(BoxId::VIEW)]) },
            last: Vec::new(),
        };
        m.inside(BoxId::VIEW, 0);
        let mut out = m.out;
        for i in 0..out.layers.len() {
            let mut l = std::mem::take(&mut out.layers[i].above);
            l.sort_by_key(|c| out.layers[*c as usize].z);
            let n = l.partition_point(|c| out.layers[*c as usize].z < 0);
            out.layers[i].above = l.split_off(n);
            out.layers[i].below = l;
        }
        m.last.sort_unstable();
        out.layers[0].above.extend(m.last.iter().map(|l| l.1));
        out
    }

    pub fn is_layer(&self, which: Which) -> bool {
        self.known.contains(&which)
    }
}

impl Maker<'_> {
    fn add(&mut self, which: Which, z: i32, outer: u32, context: bool) -> u32 {
        let i = self.out.layers.len() as u32;
        self.out.layers.push(Layer { which, z, below: Vec::new(), above: Vec::new() });
        self.out.known.insert(which);
        let node = match which {
            Which::Box(b) => self.tree.get(b).node,
            Which::Inline(..) => NodeId::from_index(0),
        };
        match self.top.iter().position(|t| *t == node && self.tree.place(node) == Place::Box(which.owner())) {
            Some(n) => self.last.push((n, i)),
            None => self.out.layers[outer as usize].above.push(i),
        }
        if context { i } else { outer }
    }

    /// Takes note of what is painted outside of a box.
    fn measure(&mut self, s: &Style) {
        let mut far = |l: f32| self.out.reach = self.out.reach.max(l);
        let texts = s.ink.text_shadow.iter().map(|t| &t.0);
        for w in s.effects.shadow.iter().filter(|w| !w.inset).chain(texts) {
            let px = |l: &tb_css::length::Length| l.px().unwrap_or(0.0);
            far(px(&w.x).abs().max(px(&w.y).abs()) + px(&w.blur) * 1.5 + px(&w.spread).max(0.0));
        }
        if s.edge.outline_style != OutlineStyle::None {
            far(s.edge.outline_offset.px().unwrap_or(0.0) + s.edge.outline_width.px().unwrap_or(0.0) + 3.0);
        }
        for f in s.effects.filter.0.iter() {
            let px = |l: &tb_css::length::Length| l.px().unwrap_or(0.0);
            let far = match f {
                FilterOp::Blur(l) => px(l) * 3.0,
                FilterOp::DropShadow(s) => px(&s.blur) * 3.0 + px(&s.x).abs().max(px(&s.y).abs()),
                _ => 0.0,
            };
            self.out.spill = self.out.spill.max(far.min(300.0));
            self.out.reach = self.out.reach.max(far.min(300.0));
        }
    }

    fn enter(&mut self, id: BoxId, outer: u32, in_flex: bool) {
        let s = &self.tree.get(id).style;
        self.measure(s);
        let context = is_context(s, in_flex);
        let mut inner = outer;
        if context || s.boxes.position != Position::Static {
            inner = self.add(Which::Box(id), s.effects.z_index.unwrap_or(0), outer, context);
        }
        self.inside(id, inner);
    }

    fn inside(&mut self, id: BoxId, outer: u32) {
        let n = self.tree.get(id);
        let in_flex = matches!(n.kind, Kind::Flex | Kind::Grid);
        for c in n.children.iter().copied().chain(n.marker) {
            self.enter(c, outer, in_flex);
        }
        let Some(inline) = &n.inline else { return };
        let mut open: Vec<u32> = Vec::new();
        let mut at = outer;
        for i in &inline.items {
            match i.kind {
                ItemKind::Atomic(b) | ItemKind::Out(b) => self.enter(b, at, false),
                ItemKind::Open => {
                    open.push(at);
                    let s = &inline.boxes[i.parent as usize].style;
                    self.measure(s);
                    // Transforms and containment are not for inline boxes.
                    let context = s.boxes.position == Position::Sticky
                        || s.boxes.position != Position::Static && s.effects.z_index.is_some()
                        || has_effect(s)
                        || s.effects.isolation == Isolation::Isolate;
                    if context || s.boxes.position != Position::Static {
                        at = self.add(Which::Inline(id, i.parent), s.effects.z_index.unwrap_or(0), at, context);
                    }
                }
                ItemKind::Close => at = open.pop().unwrap_or(outer),
                ItemKind::Text => {}
            }
        }
    }
}

impl Which {
    fn owner(self) -> BoxId {
        match self {
            Which::Box(b) | Which::Inline(b, _) => b,
        }
    }
}
