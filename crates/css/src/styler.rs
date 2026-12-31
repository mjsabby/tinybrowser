//! Computes the styles of the elements of a document and keeps them up to date.

use crate::animate::{Animations, Frame, Target};
use crate::color::CssColor;
use crate::condition::Device;
use crate::custom::Registration;
use crate::declaration::{Block, CustomValue, Specified, Wide};
use crate::hash::Map;
use crate::length::{Context, Length, Unit};
use crate::properties::{Property, Style, Value};
use crate::rules::{Containers, Effects, Key, Origin, Reach, RuleSet, find_scope};
use crate::selector::{Cache, Matcher, Pseudo, depends};
use crate::sheet::Sheet;
use crate::shorthand::Shorthand;
use crate::tokens::Parser;
use crate::types::{text::*, time::Easing, *};
use crate::vars::{Sources, Vars, substitute};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tb_dom::{Atom, Change, Document, Element, Namespace, NodeId, names, state};
use tb_gfx::Color;

/// What the styles need to know from others.
pub trait Env {
    /// The size of `Ex`, `Ch`, `Cap`, `Ic` or `Lh` in pixels for the font of a style.
    fn measure(&self, style: &Style, unit: Unit) -> f32;
    /// Completes an address.
    fn join(&self, base: &str, url: &str) -> String;
}

/// What a new style means for what has been laid out and painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Damage {
    /// Nothing that can be seen.
    None,
    Paint,
    Layout,
    /// The element makes other boxes than before.
    Boxes,
}

/// The style of an element.
#[derive(Clone, Debug)]
struct Node {
    style: Rc<Style>,
    /// Without animations.
    base: Rc<Style>,
    matched: Rc<Matched>,
    pseudo: Vec<PseudoStyle>,
    /// Bits of [`uses`].
    uses: u8,
}

#[derive(Clone, Debug)]
struct PseudoStyle {
    pseudo: Pseudo,
    style: Rc<Style>,
    base: Rc<Style>,
}

mod uses {
    /// Units of the viewport and of containers, as in `Context`.
    pub const VIEWPORT: u8 = 1;
    pub const CONTAINER: u8 = 2;
    /// Attributes of the element.
    pub const ATTRIBUTES: u8 = 4;
    /// Values of the parent that are not inherited by themselves.
    pub const PARENT: u8 = 8;
}

mod dirty {
    /// The rules for the element have to be found again.
    pub const ITSELF: u8 = 1;
    /// The same for everything inside.
    pub const ALL: u8 = 2;
    /// Something inside is dirty.
    pub const INSIDE: u8 = 4;
    /// Animations have moved on.
    pub const ANIMATE: u8 = 8;
    /// The siblings after or before are marked already.
    pub const AFTER_DONE: u8 = 16;
    pub const BEFORE_DONE: u8 = 32;
}

/// The rules for an element in the order in which they apply.
#[derive(Debug, Default, PartialEq, Eq, Hash)]
struct Matched {
    rules: Vec<u32>,
    /// Those of them only for elements that have just appeared.
    starting: Vec<u32>,
    /// Whether conditions on containers were checked, met or not.
    containers: bool,
}

/// The key of styles that are used for several elements.
#[derive(PartialEq, Eq, Hash)]
struct ShareKey {
    parent: usize,
    matched: usize,
    attributes: usize,
    flags: u8,
}

struct Shared {
    style: Rc<Style>,
    uses: u8,
    // Kept so that the addresses in the key stay theirs.
    _parent: Rc<Style>,
    _matched: Rc<Matched>,
    _attributes: Option<Rc<Block>>,
}

pub struct Styler {
    device: Device,
    sheets: Vec<(Origin, Rc<Sheet>)>,
    versions: Vec<(u32, bool)>,
    browser: Rc<Sheet>,
    set: RuleSet,
    cache: Cache,
    nodes: Vec<Option<Node>>,
    dirty: Vec<u8>,
    root: Option<Rc<Style>>,
    /// The parsed `style` attributes with their text.
    inline: Map<NodeId, (Rc<str>, Rc<Block>)>,
    attributes: HashMap<Vec<(Atom, Rc<str>)>, Rc<Block>>,
    matched: HashMap<Rc<Matched>, ()>,
    shared: Map<ShareKey, Shared>,
    pub animations: Animations,
    initial_vars: Rc<Vars>,
    containers: Map<NodeId, (f32, f32)>,
    /// Mistakes in `style` attributes.
    pub messages: RefCell<Vec<String>>,
}

/// Declarations with their place in the cascade.
#[derive(Clone, Copy)]
struct Layer<'a> {
    block: &'a Block,
    important: bool,
    origin: Origin,
    layer: u32,
}

const INLINE: u32 = u32::MAX;
/// How many custom properties can refer to one another in a row.
const MAX_REFERENCES: usize = 200;

impl Default for Styler {
    fn default() -> Self {
        Self::new(Device::default())
    }
}

impl Styler {
    pub fn new(device: Device) -> Styler {
        let same = |u: &str| u.to_string();
        let browser = Rc::new(Sheet::parse(include_str!("browser.css"), &"".into(), &same));
        debug_assert!(browser.messages.is_empty(), "{:?}", browser.messages);
        let mut s = Styler {
            device,
            sheets: Vec::new(),
            versions: Vec::new(),
            browser,
            set: RuleSet::default(),
            cache: Cache::default(),
            nodes: Vec::new(),
            dirty: Vec::new(),
            root: None,
            inline: Map::default(),
            attributes: HashMap::new(),
            matched: HashMap::new(),
            shared: Map::default(),
            animations: Animations::default(),
            initial_vars: Rc::default(),
            containers: Map::default(),
            messages: RefCell::default(),
        };
        s.rebuild();
        s
    }

    pub fn device(&self) -> &Device {
        &self.device
    }
    pub fn rules(&self) -> &RuleSet {
        &self.set
    }

    /// Changes the screen. Styles that depend on it are computed again by the next update.
    pub fn set_device(&mut self, device: Device) {
        if device == self.device {
            return;
        }
        let resized = device.viewport != self.device.viewport;
        let all = device.dark != self.device.dark || device.scale != self.device.scale;
        self.device = device;
        self.shared.clear();
        if self.set.depends_on(&self.device) {
            self.rebuild();
        } else if all {
            self.mark_all();
        } else if resized {
            self.mark_users(uses::VIEWPORT);
        }
    }

    /// Sets the style sheets of the document in their order.
    pub fn set_sheets(&mut self, sheets: Vec<Rc<Sheet>>) {
        let versions = sheets.iter().map(|s| (s.version.get(), s.disabled.get())).collect::<Vec<_>>();
        let same = sheets.len() == self.sheets.len()
            && sheets.iter().zip(&self.sheets).all(|(a, b)| Rc::ptr_eq(a, &b.1))
            && versions == self.versions;
        if !same {
            self.sheets = sheets.into_iter().map(|s| (Origin::Author, s)).collect();
            self.versions = versions;
            self.rebuild();
        }
    }

    /// To be called when sheets have changed inside, such as by loading an import.
    pub fn rebuild(&mut self) {
        let mut all = vec![(Origin::Browser, self.browser.clone())];
        all.extend(self.sheets.iter().cloned());
        self.set = RuleSet::build(&all, &self.device);
        self.cache = Cache::default();
        self.shared.clear();
        self.matched.clear();
        let initial = self.set.properties.values().filter_map(|r| Some((r.name, Some(r.initial.clone()?))));
        self.initial_vars = Vars::with(&Rc::default(), initial.collect());
        self.mark_all();
    }

    fn mark_all(&mut self) {
        if let Some(d) = self.dirty.first_mut() {
            *d |= dirty::ALL;
        } else {
            self.dirty.push(dirty::ALL);
        }
    }

    fn mark_users(&mut self, bits: u8) {
        for i in 0..self.nodes.len() {
            if self.nodes[i].as_ref().is_some_and(|n| n.uses & bits != 0) {
                self.dirty[i] |= dirty::ITSELF;
            }
        }
        // The way to them is not known here.
        if let Some(d) = self.dirty.first_mut() {
            *d |= dirty::INSIDE;
        }
        for d in &mut self.dirty {
            *d |= dirty::INSIDE;
        }
    }

    // ---- results -----------------------------------------------------------------------

    /// The style of an element. There is none in parts that are not displayed.
    pub fn style(&self, node: NodeId) -> Option<&Rc<Style>> {
        self.nodes.get(node.index())?.as_ref().map(|n| &n.style)
    }

    /// The style of `::before` or `::after`, if there is something to show.
    pub fn generated(&self, node: NodeId, pseudo: Pseudo) -> Option<&Rc<Style>> {
        let l = &self.nodes.get(node.index())?.as_ref()?.pseudo;
        l.iter().find(|p| p.pseudo == pseudo).map(|p| &p.style)
    }

    /// The style of any pseudo-element, computed when it is asked for. Later updates keep
    /// it up to date.
    pub fn pseudo(&mut self, doc: &Document, env: &dyn Env, node: NodeId, pseudo: Pseudo) -> Option<Rc<Style>> {
        if let Some(s) = self.generated(node, pseudo) {
            return Some(s.clone());
        }
        let parent = self.nodes.get(node.index())?.as_ref()?.style.clone();
        let matched = self.find_rules(doc, env, node).1;
        let rules = matched.into_iter().find(|m| m.0 == pseudo).map(|m| m.1).unwrap_or_default();
        let (style, _) = self.compute(doc, env, node, Some(pseudo), &rules.rules, None, &parent, &[]);
        let style = Rc::new(style);
        let new = PseudoStyle { pseudo, style: style.clone(), base: style.clone() };
        self.nodes[node.index()].as_mut()?.pseudo.push(new);
        Some(style)
    }

    /// Finds out how selected text looks in an element, if the page says something about it.
    /// Later updates keep it up to date.
    pub fn prepare_selection(&mut self, doc: &Document, env: &dyn Env, node: NodeId) {
        if !self.set.has_selection || self.generated(node, Pseudo::Selection).is_some() || self.style(node).is_none() {
            return;
        }
        if self.find_rules(doc, env, node).1.iter().any(|m| m.0 == Pseudo::Selection) {
            self.pseudo(doc, env, node, Pseudo::Selection);
        }
    }

    /// The style of an element that has none because it is not displayed.
    pub fn compute_hidden(&self, doc: &Document, env: &dyn Env, node: NodeId) -> Option<Rc<Style>> {
        doc.element(node)?;
        let mut path = vec![node];
        let mut parent = None;
        for a in doc.ancestors(node) {
            if let Some(s) = self.style(a) {
                parent = Some(s.clone());
                break;
            }
            path.push(a);
        }
        let mut style = parent;
        while let Some(n) = path.pop() {
            if doc.element(n).is_none() {
                continue;
            }
            let parent = style.unwrap_or_else(|| self.above_root());
            let (rules, _) = self.find_rules(doc, env, n);
            let hints = self.make_hints(doc, n);
            style = Some(Rc::new(self.compute(doc, env, n, None, &rules.rules, hints.as_deref(), &parent, &[]).0));
        }
        style
    }

    fn above_root(&self) -> Rc<Style> {
        Rc::new(Style { vars: self.initial_vars.clone(), ..Style::initial() })
    }

    /// Whether anything has to be done by the next update.
    pub fn is_dirty(&self) -> bool {
        self.dirty.first().is_some_and(|d| *d != 0) || self.nodes.is_empty()
    }

    // ---- style attributes ----------------------------------------------------------------

    /// The declarations of the `style` attribute.
    pub fn inline(&self, node: NodeId) -> Option<&Rc<Block>> {
        self.inline.get(&node).map(|i| &i.1)
    }

    /// Replaces the `style` attribute by a block, whose text is returned to be stored.
    pub fn set_inline(&mut self, node: NodeId, block: Block) -> Rc<str> {
        let text: Rc<str> = block.write().into();
        self.inline.insert(node, (text.clone(), Rc::new(block)));
        text
    }

    /// Reads the `style` attribute if that has not been done.
    pub fn read_inline(&mut self, doc: &Document, env: &dyn Env, node: NodeId) {
        let Some(text) = doc.attribute(node, names::STYLE) else {
            self.inline.remove(&node);
            return;
        };
        if self.inline.get(&node).is_some_and(|i| Rc::ptr_eq(&i.0, text)) {
            return;
        }
        let messages = &self.messages;
        let block = Block::parse_attribute(text, &|u| env.join("", u), &mut |_, m| {
            messages.borrow_mut().push(m);
        });
        self.inline.insert(node, (text.clone(), Rc::new(block)));
    }

    // ---- what changes affect ---------------------------------------------------------------

    fn mark(&mut self, doc: &Document, node: NodeId, bits: u8) {
        if self.dirty.len() < doc.capacity() {
            self.dirty.resize(doc.capacity(), 0);
        }
        if !doc.node(node).connected {
            return;
        }
        self.dirty[node.index()] |= bits;
        let mut at = doc.parent(node);
        while let Some(n) = at {
            let d = &mut self.dirty[n.index()];
            if *d & dirty::INSIDE != 0 {
                break;
            }
            *d |= dirty::INSIDE;
            at = doc.parent(n);
        }
    }

    fn mark_inside(&mut self, doc: &Document, node: NodeId, key: &Key) {
        if *key == Key::Any {
            return self.mark(doc, node, dirty::ALL);
        }
        for n in doc.descendants(node) {
            if doc.element(n).is_some_and(|e| key.fits(e)) {
                self.mark(doc, n, dirty::ITSELF);
            }
        }
    }

    fn mark_reach(&mut self, doc: &Document, node: NodeId, reach: Reach, key: &Key) {
        match reach {
            Reach::Itself => self.mark(doc, node, dirty::ITSELF),
            Reach::Inside => self.mark_inside(doc, node, key),
            Reach::After | Reach::InsideAfter => {
                let mut at = doc.next_element(node);
                while let Some(n) = at {
                    if reach == Reach::InsideAfter {
                        self.mark_inside(doc, n, key);
                    } else if doc.element(n).is_some_and(|e| key.fits(e)) {
                        self.mark(doc, n, dirty::ITSELF);
                    }
                    at = doc.next_element(n);
                }
            }
            Reach::Around => {
                if let Some(p) = doc.parent(node) {
                    self.mark(doc, p, dirty::ALL);
                }
            }
        }
    }

    fn mark_effects(&mut self, doc: &Document, node: NodeId, e: &Effects) {
        for (reach, key) in &e.on {
            self.mark_reach(doc, node, *reach, key);
        }
        self.mark_has(doc, node, Some(&e.has));
    }

    /// Marks what depends on elements with `:has` around a changed one.
    fn mark_has(&mut self, doc: &Document, node: NodeId, which: Option<&[u32]>) {
        if which.is_some_and(|w| w.is_empty()) || self.set.features.has.is_empty() {
            return;
        }
        let all: Vec<_> = match which {
            Some(w) => w.iter().map(|i| self.set.features.has[*i as usize].clone()).collect(),
            None => self.set.features.has.clone(),
        };
        for h in all {
            let mut found = Vec::new();
            let mut check = |n: NodeId| {
                if doc.element(n).is_some_and(|e| h.anchor.iter().any(|k| k.fits(e))) {
                    found.push(n);
                }
            };
            for a in std::iter::once(node).chain(doc.ancestors(node)) {
                if a != node || which.is_none() {
                    check(a);
                }
                if h.sideways {
                    let mut at = doc.previous_element(a);
                    while let Some(p) = at {
                        check(p);
                        at = doc.previous_element(p);
                    }
                }
            }
            for n in found {
                for k in &h.keys {
                    self.mark_reach(doc, n, h.reach, k);
                }
            }
        }
    }

    /// Marks siblings whose style depends on their place.
    fn mark_siblings(&mut self, doc: &Document, parent: NodeId, before: Option<NodeId>, after: Option<NodeId>) {
        let flags = self.cache.flags_of(parent);
        if flags & depends::EMPTY != 0 {
            self.mark(doc, parent, dirty::ALL);
        }
        let bits = if flags & depends::DEEP != 0 { dirty::ALL } else { dirty::ITSELF };
        let mut walk = |mut at: Option<NodeId>, forward: bool| {
            let done = if forward { dirty::AFTER_DONE } else { dirty::BEFORE_DONE };
            while let Some(n) = at {
                if doc.parent(n) != Some(parent) || self.dirty.get(n.index()).is_some_and(|d| d & done != 0) {
                    break;
                }
                if doc.element(n).is_some() {
                    self.mark(doc, n, bits | done);
                }
                at = if forward { doc.node(n).next } else { doc.node(n).previous };
            }
        };
        if flags & depends::BEFORE != 0 {
            walk(after, true);
        }
        if flags & depends::AFTER != 0 {
            walk(before, false);
        }
    }

    /// Finds out what has to be styled again after changes of the document.
    pub fn note(&mut self, doc: &Document, env: &dyn Env, changes: &[Change], now: f64) {
        for c in changes {
            match c {
                Change::Attribute { node, name, old } => self.note_attribute(doc, env, *node, *name, old.as_deref()),
                Change::State { node, bits } => {
                    for i in 0..self.set.features.states.len() {
                        if self.set.features.states[i].0 & bits != 0 {
                            let e = self.set.features.states[i].1.clone();
                            self.mark_effects(doc, *node, &e);
                        }
                    }
                    // Backdrops are not known to the document.
                    if bits & (state::MODAL | state::POPOVER_OPEN | state::FULLSCREEN) != 0 {
                        self.mark(doc, *node, dirty::ITSELF);
                    }
                }
                Change::Text { node, .. } => {
                    if let Some(p) = doc.parent(*node)
                        && self.cache.flags_of(p) & depends::EMPTY != 0
                    {
                        self.mark(doc, p, dirty::ALL);
                    }
                }
                Change::Inserted { parent, node } => {
                    self.mark(doc, *node, dirty::ALL);
                    let n = doc.node(*node);
                    if n.element().is_some() {
                        self.mark_siblings(doc, *parent, n.previous, n.next);
                        self.mark_has(doc, *node, None);
                    } else if self.cache.flags_of(*parent) & depends::EMPTY != 0 {
                        self.mark(doc, *parent, dirty::ALL);
                    }
                }
                Change::Removed { parent, node, previous, next } => {
                    self.forget(doc, *node, now);
                    self.mark_siblings(doc, *parent, *previous, *next);
                    if doc.element(*parent).is_some() {
                        self.mark_has(doc, *parent, None);
                    }
                }
            }
        }
    }

    fn note_attribute(&mut self, doc: &Document, env: &dyn Env, node: NodeId, name: Atom, old: Option<&str>) {
        let Some(e) = doc.element(node) else { return };
        if name == names::CLASS {
            let before = old.map(tb_dom::split_classes).unwrap_or_default();
            let gone = before.iter().filter(|c| !e.classes.contains(c));
            let new = e.classes.iter().filter(|c| !before.contains(c));
            for c in gone.chain(new) {
                if let Some(e) = self.set.features.classes.get(c).cloned() {
                    self.mark_effects(doc, node, &e);
                }
            }
        } else if name == names::ID {
            for id in old.into_iter().chain(e.id().map(|i| &**i)) {
                if let Some(e) = self.set.features.ids.get(id).cloned() {
                    self.mark_effects(doc, node, &e);
                }
            }
        } else if name == names::STYLE {
            self.read_inline(doc, env, node);
            self.mark(doc, node, dirty::ITSELF);
        }
        if let Some(e) = self.set.features.attributes.get(&name).cloned() {
            self.mark_effects(doc, node, &e);
        }
        let uses = self.nodes.get(node.index()).and_then(|n| n.as_ref()).map_or(0, |n| n.uses);
        if uses & uses::ATTRIBUTES != 0 || is_hint(e, name) {
            self.mark(doc, node, dirty::ITSELF);
        }
    }

    /// Forgets the styles of elements that are no longer in the document.
    fn forget(&mut self, doc: &Document, node: NodeId, now: f64) {
        for n in doc.subtree(node) {
            if let Some(s) = self.nodes.get_mut(n.index()) {
                *s = None;
            }
            self.animations.remove(n, now);
            self.containers.remove(&n);
        }
    }

    /// Tells the size of the inside of a container after layout. Returns whether styles
    /// depend on it that have to be computed again.
    pub fn set_container_size(&mut self, doc: &Document, node: NodeId, size: (f32, f32)) -> bool {
        if self.containers.insert(node, size) == Some(size) {
            return false;
        }
        let mut any = false;
        let inside: Vec<NodeId> = doc.descendants(node).collect();
        for n in inside {
            if self.nodes.get(n.index()).and_then(|n| n.as_ref()).is_some_and(|n| n.uses & uses::CONTAINER != 0) {
                self.mark(doc, n, dirty::ITSELF);
                any = true;
            }
        }
        any
    }

    // ---- update ----------------------------------------------------------------------------

    /// Computes all styles that are out of date. Returns the elements whose style has
    /// changed.
    pub fn update(&mut self, doc: &Document, env: &dyn Env, now: f64) -> Vec<(NodeId, Damage)> {
        let mut out = Vec::new();
        if self.nodes.len() < doc.capacity() {
            self.nodes.resize_with(doc.capacity(), || None);
        }
        if self.dirty.len() < doc.capacity() {
            self.dirty.resize(doc.capacity(), if self.dirty.is_empty() { dirty::ALL } else { 0 });
        }
        for n in self.animations.tick(now) {
            self.mark(doc, n, dirty::ANIMATE);
        }
        let own = std::mem::take(&mut self.dirty[Document::ROOT.index()]);
        if own == 0 {
            return out;
        }
        if self.shared.len() > 4096 {
            self.shared.clear();
            self.matched.clear();
        }
        // Elements with what follows from their parents.
        let mut stack: Vec<(NodeId, u8, bool)> = Vec::new();
        let from_root = own & dirty::ALL;
        stack.extend(doc.document_element().map(|e| (e, from_root, false)));
        while let Some((node, forced, parent_changed)) = stack.pop() {
            let d = std::mem::take(&mut self.dirty[node.index()]);
            let mut to_children = (d | forced) & dirty::ALL;
            let mut changed = false;
            let known = self.nodes[node.index()].as_ref();
            let needed = match known {
                None => true,
                Some(n) => {
                    (d | forced) & (dirty::ITSELF | dirty::ALL | dirty::ANIMATE) != 0
                        || parent_changed && (forced & INHERIT != 0 || n.uses & uses::PARENT != 0)
                }
            };
            if needed {
                let parent = doc.parent_element(node).and_then(|p| self.style(p)).cloned();
                let parent = parent.unwrap_or_else(|| self.above_root());
                let find = (d | forced) & (dirty::ITSELF | dirty::ALL) != 0 || known.is_none();
                let before = known.map(|n| n.style.clone());
                let damage = self.restyle(doc, env, node, &parent, find, now);
                if damage != Damage::None {
                    out.push((node, damage));
                }
                let after = self.nodes[node.index()].as_ref().map(|n| n.style.clone());
                changed = match (&before, &after) {
                    (Some(a), Some(b)) => !Rc::ptr_eq(a, b),
                    _ => true,
                };
                if let (true, Some(new)) = (changed, &after) {
                    let old = before.as_deref();
                    if old.is_none_or(|old| inherits_differently(old, new)) {
                        to_children |= INHERIT;
                    }
                    // Conditions can be about another container now.
                    let container = |s: &Style| (s.boxes.container_type, s.boxes.container_name.clone());
                    if old.is_some_and(|old| container(old) != container(new)) {
                        self.containers.remove(&node);
                        to_children |= dirty::ALL;
                    }
                    if doc.parent(node) == Some(Document::ROOT) {
                        let differs = self.root.as_ref().is_none_or(|r| {
                            r.font_size() != new.font_size() || r.font.line_height != new.font.line_height
                        });
                        self.root = Some(new.clone());
                        if differs {
                            // Units of the root can be anywhere.
                            self.shared.clear();
                            to_children |= dirty::ALL;
                        }
                    }
                }
            }
            let hidden = self.style(node).is_none_or(|s| s.boxes.display == Display::None);
            if hidden {
                if changed {
                    self.hide(doc, node, now);
                }
                continue;
            }
            if to_children != 0 || changed || d & dirty::INSIDE != 0 {
                let first = stack.len();
                stack.extend(doc.element_children(node).map(|c| (c, to_children, changed)));
                stack[first..].reverse();
            }
        }
        out
    }

    /// Forgets the styles inside of an element that is not displayed.
    fn hide(&mut self, doc: &Document, node: NodeId, now: f64) {
        for n in doc.descendants(node) {
            if self.nodes[n.index()].take().is_some() {
                self.animations.remove(n, now);
            }
            self.dirty[n.index()] = 0;
        }
    }

    fn restyle(
        &mut self,
        doc: &Document,
        env: &dyn Env,
        node: NodeId,
        parent: &Rc<Style>,
        find: bool,
        now: f64,
    ) -> Damage {
        let old = self.nodes[node.index()].take();
        let (matched, pseudos) = match &old {
            Some(n) if !find => (n.matched.clone(), None),
            _ => {
                if doc.has_attribute(node, names::STYLE) || self.inline.contains_key(&node) {
                    self.read_inline(doc, env, node);
                }
                let (own, pseudos) = self.find_rules(doc, env, node);
                (self.intern(own), Some(pseudos))
            }
        };
        let hints = self.hints(doc, node);
        let (mut base, mut uses) = self.shared_style(doc, env, node, &matched, hints.as_ref(), parent);
        if matched.containers {
            uses |= uses::CONTAINER;
        }
        // Keeping the old one if nothing differs keeps everything after it still.
        if let Some(o) = &old
            && !Rc::ptr_eq(&o.base, &base)
            && *o.base == *base
        {
            base = o.base.clone();
        }
        let target = Target { node, pseudo: None };
        let appears = old.as_ref().is_none_or(|o| o.base.boxes.display == Display::None);
        let starting = (appears && !matched.starting.is_empty())
            .then(|| Rc::new(self.compute(doc, env, node, None, &matched.starting, hints.as_deref(), parent, &[]).0));
        let before = starting.or_else(|| old.as_ref().map(|o| o.base.clone()));
        let (base, style) = self.animate(doc, env, target, before, base, &matched.rules, hints, parent, now);
        let mut damage = match &old {
            None => Damage::Boxes,
            Some(o) => damage(&o.style, &style),
        };
        let mut n = Node { style, base, matched, pseudo: Vec::new(), uses };
        self.nodes[node.index()] = Some(n.clone());

        // Pseudo-elements: `before` and `after` if they have content, the look of a
        // selection if it has been asked for, others always.
        let mut old_pseudo = old.map_or_else(Vec::new, |o| o.pseudo);
        let pseudos = pseudos
            .unwrap_or_else(|| if old_pseudo.is_empty() { Vec::new() } else { self.find_rules(doc, env, node).1 });
        let mut new_pseudo = Vec::new();
        if n.style.boxes.display != Display::None {
            for (pseudo, rules) in &pseudos {
                let known = old_pseudo.iter().position(|p| p.pseudo == *pseudo);
                let generated = matches!(pseudo, Pseudo::Before | Pseudo::After);
                let has_content = |r: &u32| {
                    self.set.entries[*r as usize].block.declarations.iter().any(|d| d.property == Property::Content)
                };
                if generated && !rules.rules.iter().any(has_content) || *pseudo == Pseudo::Selection && known.is_none()
                {
                    continue;
                }
                let (style, uses) = self.compute(doc, env, node, Some(*pseudo), &rules.rules, None, &n.style, &[]);
                n.uses |= uses;
                if generated && matches!(style.boxes.content, Content::Normal | Content::None)
                    || style.boxes.display == Display::None
                {
                    continue;
                }
                let old = known.map(|i| old_pseudo.remove(i));
                let mut base = Rc::new(style);
                if let Some(o) = &old
                    && *o.base == *base
                {
                    base = o.base.clone();
                }
                let target = Target { node, pseudo: Some(*pseudo) };
                let before = old.as_ref().map(|o| o.base.clone());
                let parent = n.style.clone();
                let (base, style) = self.animate(doc, env, target, before, base, &rules.rules, None, &parent, now);
                damage = damage.max(match &old {
                    None => Damage::Boxes,
                    Some(o) => self::damage(&o.style, &style),
                });
                new_pseudo.push(PseudoStyle { pseudo: *pseudo, style, base });
            }
        }
        if old_pseudo.iter().any(|p| matches!(p.pseudo, Pseudo::Before | Pseudo::After)) {
            damage = Damage::Boxes;
        } else if !old_pseudo.is_empty() {
            // Those without rules any more are computed again when they are needed.
            damage = damage.max(Damage::Layout);
        }
        let slot = self.nodes[node.index()].as_mut().expect("just set");
        slot.uses = n.uses;
        slot.pseudo = new_pseudo;
        damage
    }

    /// Starts and applies animations. Returns the style without and with them.
    fn animate(
        &mut self,
        doc: &Document,
        env: &dyn Env,
        target: Target,
        before: Option<Rc<Style>>,
        mut base: Rc<Style>,
        rules: &[u32],
        hints: Option<Rc<Block>>,
        parent: &Rc<Style>,
        now: f64,
    ) -> (Rc<Style>, Rc<Style>) {
        let has = !base.animation.name[0].0.is_empty() || base.animation.transition_duration.iter().any(|d| d.0 > 0.0);
        if !has && self.animations.of(target).is_empty() {
            return (base.clone(), base);
        }
        let mut animations = std::mem::take(&mut self.animations);
        {
            let resolve = |b: &Block| self.keyframe(doc, env, target, b, &base, parent);
            animations.restyle(target, before.as_ref(), &base, &self.set, &resolve, now);
        }
        let custom = animations.custom(target, &base, &self.set.properties, now);
        let plain = base.clone();
        if !custom.is_empty() {
            // Others may use them, so everything is computed with their values.
            let style = self.compute(doc, env, target.node, target.pseudo, rules, hints.as_deref(), parent, &custom);
            base = Rc::new(style.0);
        }
        let important = |p: Property| {
            let inline = self.inline.get(&target.node).filter(|_| target.pseudo.is_none()).map(|i| &i.1);
            let blocks = rules.iter().map(|r| &self.set.entries[*r as usize].block).chain(inline);
            blocks.flat_map(|b| &b.declarations).any(|d| d.important && d.property == p)
        };
        let mut style = animations.apply(target, &base, &important, now);
        if !Rc::ptr_eq(&style, &base) {
            let mut s = (*style).clone();
            fix_up(
                &mut s,
                parent,
                target.pseudo.is_none() && doc.parent(target.node) == Some(Document::ROOT),
                &self.device,
            );
            style = Rc::new(s);
        }
        self.animations = animations;
        (plain, style)
    }

    fn keyframe(
        &self,
        doc: &Document,
        env: &dyn Env,
        target: Target,
        block: &Block,
        base: &Rc<Style>,
        parent: &Rc<Style>,
    ) -> (Vec<Value>, Vec<(Atom, Rc<str>)>) {
        let layer = Layer { block, important: false, origin: Origin::Author, layer: 0 };
        let mut style = (**base).clone();
        let used = Cell::new(0);
        let cascade = Cascade { styler: self, doc, env, node: target.node, parent, layers: &[layer], used: &used };
        let custom: Vec<(Atom, Rc<str>)> = block
            .custom
            .iter()
            .filter_map(|c| {
                let vars = cascade.vars(&base.vars, &[c.name], &[]);
                Some((c.name, vars.get(c.name)?.clone()))
            })
            .collect();
        cascade.run(&mut style);
        let mut values: Vec<Value> = Vec::new();
        for d in &block.declarations {
            let p = if d.relative && base.is_rtl() { d.property.mirrored() } else { d.property };
            if !values.iter().any(|v| v.property() == p) {
                values.push(style.get(p));
            }
        }
        (values, custom)
    }

    /// An animation of an element was changed by a script.
    pub fn note_animation(&mut self, doc: &Document, node: NodeId) {
        self.mark(doc, node, dirty::ANIMATE);
    }

    /// Computes the values of keyframes given by a script.
    pub fn keyframes(
        &self,
        doc: &Document,
        env: &dyn Env,
        target: Target,
        frames: &[(f32, Easing, Block)],
    ) -> Vec<Frame> {
        let base = self.style(target.node).cloned().or_else(|| self.compute_hidden(doc, env, target.node));
        let base = base.unwrap_or_else(|| self.above_root());
        let parent = doc.parent_element(target.node).and_then(|p| self.style(p)).cloned();
        let parent = parent.unwrap_or_else(|| self.above_root());
        let frame = |(offset, easing, block): &(f32, Easing, Block)| {
            let (values, custom) = self.keyframe(doc, env, target, block, &base, &parent);
            Frame { offset: *offset, easing: easing.clone(), values, custom }
        };
        frames.iter().map(frame).collect()
    }

    // ---- finding rules -----------------------------------------------------------------------

    fn intern(&mut self, m: Matched) -> Rc<Matched> {
        if let Some((k, ())) = self.matched.get_key_value(&m) {
            return k.clone();
        }
        let m = Rc::new(m);
        self.matched.insert(m.clone(), ());
        m
    }

    /// The rules for an element and those for its pseudo-elements.
    fn find_rules(&self, doc: &Document, env: &dyn Env, node: NodeId) -> (Matched, Vec<(Pseudo, Matched)>) {
        type Found = ((Origin, u32, u32, u32, u32), u32);
        let mut own: Vec<Found> = Vec::new();
        let mut pseudos: Vec<(Pseudo, Vec<Found>)> = Vec::new();
        let Some(e) = doc.element(node) else { return Default::default() };
        let m = Matcher::new(doc, &self.cache, None);
        let mut containers = false;
        self.set.candidates(e, |i| {
            let entry = &self.set.entries[i as usize];
            let s = entry.selector();
            if s.pseudo_state != 0 && e.state & s.pseudo_state == 0 {
                return;
            }
            let mut distance = 0;
            match &entry.scope {
                None => {
                    if !m.matches(s, node) {
                        return;
                    }
                }
                Some(scope) => {
                    let any = |l: &crate::selector::List, n: NodeId, root: Option<NodeId>| {
                        Matcher::new(doc, &self.cache, root).matches_any(l, n)
                    };
                    let scopes = find_scope(scope, doc, node, &any);
                    let fits = scopes.iter().find(|r| Matcher::new(doc, &self.cache, Some(r.0)).matches(s, node));
                    let Some(r) = fits else { return };
                    distance = r.1;
                }
            }
            if let Some(c) = &entry.containers {
                containers = true;
                if !self.container_holds(doc, env, node, c) {
                    return;
                }
            }
            let key = (entry.origin, entry.layer, s.specificity, u32::MAX - distance, i);
            match s.pseudo {
                None => own.push((key, i)),
                Some(p) => match pseudos.iter_mut().find(|o| o.0 == p) {
                    Some(o) => o.1.push((key, i)),
                    None => pseudos.push((p, vec![(key, i)])),
                },
            }
        });
        let sorted = |mut l: Vec<Found>| {
            l.sort_unstable();
            l.dedup();
            let all: Vec<u32> = l.into_iter().map(|f| f.1).collect();
            if !self.set.has_starting || !all.iter().any(|i| self.set.entries[*i as usize].starting) {
                return Matched { rules: all, starting: Vec::new(), containers };
            }
            let rules = all.iter().copied().filter(|i| !self.set.entries[*i as usize].starting).collect();
            Matched { rules, starting: all, containers }
        };
        (sorted(own), pseudos.into_iter().map(|(p, l)| (p, sorted(l))).collect())
    }

    /// Whether the conditions on the containers around an element hold.
    fn container_holds(&self, doc: &Document, env: &dyn Env, node: NodeId, c: &Containers) -> bool {
        if let Some(outer) = &c.outer
            && !self.container_holds(doc, env, node, outer)
        {
            return false;
        }
        let (width, height) = c.query.needs();
        for a in doc.ancestors(node) {
            let Some(s) = self.style(a) else { continue };
            let kind = s.boxes.container_type;
            let sized = match kind {
                ContainerType::Normal => !width && !height,
                ContainerType::InlineSize => !height,
                ContainerType::Size => true,
            };
            let named = c.query.name.as_ref().is_none_or(|n| s.boxes.container_name.has(n));
            if !sized || !named {
                continue;
            }
            let font = |unit: Unit, root: bool| match (&self.root, root) {
                (Some(r), true) => env.measure(r, unit),
                _ => env.measure(s, unit),
            };
            let context = Context {
                font_size: s.font_size(),
                root_font_size: self.root.as_ref().map_or(16.0, |r| r.font_size()),
                viewport: self.device.viewport,
                container: self.device.viewport,
                font: &font,
                dark: self.is_dark(s),
                color: s.color(),
                used: None,
            };
            let size = self.containers.get(&a).copied().unwrap_or((0.0, 0.0));
            return c.query.holds(size, &context, &s.vars);
        }
        false
    }

    fn is_dark(&self, s: &Style) -> bool {
        s.ink.color_scheme.is_dark(self.device.dark)
    }

    /// The sizes that units of containers refer to.
    fn container_size(&self, doc: &Document, node: NodeId) -> (f32, f32) {
        let (mut w, mut h) = (None, None);
        for a in doc.ancestors(node) {
            let Some(s) = self.style(a) else { continue };
            let size = self.containers.get(&a).copied().unwrap_or((0.0, 0.0));
            match s.boxes.container_type {
                ContainerType::Normal => {}
                ContainerType::InlineSize => {
                    w.get_or_insert(size.0);
                }
                ContainerType::Size => {
                    w.get_or_insert(size.0);
                    h.get_or_insert(size.1);
                }
            }
            if w.is_some() && h.is_some() {
                break;
            }
        }
        (w.unwrap_or(self.device.viewport.0), h.unwrap_or(self.device.viewport.1))
    }

    // ---- styles from attributes ----------------------------------------------------------------

    fn hints(&mut self, doc: &Document, node: NodeId) -> Option<Rc<Block>> {
        let key = hint_key(doc, node)?;
        if let Some(b) = self.attributes.get(&key) {
            return Some(b.clone());
        }
        if self.attributes.len() > 10_000 {
            self.attributes.clear();
            self.shared.clear();
        }
        let block = Rc::new(hint_block(doc, node, &key));
        self.attributes.insert(key, block.clone());
        Some(block)
    }
    fn make_hints(&self, doc: &Document, node: NodeId) -> Option<Rc<Block>> {
        hint_key(doc, node).map(|k| Rc::new(hint_block(doc, node, &k)))
    }

    // ---- computing -----------------------------------------------------------------------------

    fn shared_style(
        &mut self,
        doc: &Document,
        env: &dyn Env,
        node: NodeId,
        matched: &Rc<Matched>,
        hints: Option<&Rc<Block>>,
        parent: &Rc<Style>,
    ) -> (Rc<Style>, u8) {
        let is_root = doc.parent(node) == Some(Document::ROOT);
        let alone = is_root || self.inline.contains_key(&node);
        let key = ShareKey {
            parent: Rc::as_ptr(parent) as usize,
            matched: Rc::as_ptr(matched) as usize,
            attributes: hints.map_or(0, |h| Rc::as_ptr(h) as usize),
            flags: 0,
        };
        if !alone && let Some(s) = self.shared.get(&key) {
            return (s.style.clone(), s.uses);
        }
        let (style, uses) = self.compute(doc, env, node, None, &matched.rules, hints.map(|h| &**h), parent, &[]);
        let style = Rc::new(style);
        if !alone && uses & (uses::CONTAINER | uses::ATTRIBUTES) == 0 {
            let shared = Shared {
                style: style.clone(),
                uses,
                _parent: parent.clone(),
                _matched: matched.clone(),
                _attributes: hints.cloned(),
            };
            self.shared.insert(key, shared);
        }
        (style, uses)
    }

    /// Applies the rules in their order. `custom` replaces custom properties.
    fn compute(
        &self,
        doc: &Document,
        env: &dyn Env,
        node: NodeId,
        pseudo: Option<Pseudo>,
        rules: &[u32],
        hints: Option<&Block>,
        parent: &Rc<Style>,
        custom: &[(Atom, Option<Rc<str>>)],
    ) -> (Style, u8) {
        let mut layers: Vec<Layer> = Vec::with_capacity(rules.len() + 2);
        let mut has_important = false;
        let mut used = 0;
        let entries = &self.set.entries;
        let is_own = |r: &u32| entries[*r as usize].origin == Origin::Browser;
        let split = rules.iter().position(|r| !is_own(r)).unwrap_or(rules.len());
        for (i, r) in rules.iter().enumerate() {
            if i == split {
                layers.extend(hints.map(|b| Layer { block: b, important: false, origin: Origin::Attribute, layer: 0 }));
            }
            let e = &entries[*r as usize];
            has_important |= e.has_important;
            if e.containers.is_some() {
                used |= uses::CONTAINER;
            }
            layers.push(Layer { block: &e.block, important: false, origin: e.origin, layer: e.layer });
        }
        if split == rules.len() {
            layers.extend(hints.map(|b| Layer { block: b, important: false, origin: Origin::Attribute, layer: 0 }));
        }
        if pseudo.is_none()
            && let Some((_, block)) = self.inline.get(&node)
        {
            has_important |= block.declarations.iter().any(|d| d.important) || block.custom.iter().any(|c| c.important);
            layers.push(Layer { block, important: false, origin: Origin::Author, layer: INLINE });
        }
        if has_important {
            // Important declarations follow in the reverse order of origins and layers.
            let mut again = layers.clone();
            again.sort_by_key(|l| (std::cmp::Reverse(l.origin), l.layer != INLINE, std::cmp::Reverse(l.layer)));
            // Those in the `style` attribute win over all others of the author.
            let inline: Vec<Layer> = again.iter().filter(|l| l.layer == INLINE).copied().collect();
            again.retain(|l| l.layer != INLINE);
            let at = again.iter().position(|l| l.origin != Origin::Author).unwrap_or(again.len());
            again.splice(at..at, inline);
            layers.extend(again.into_iter().map(|l| Layer { important: true, ..l }));
        }
        let mut style = parent.inherited();
        let cell = Cell::new(used);
        let cascade = Cascade { styler: self, doc, env, node, parent, layers: &layers, used: &cell };
        let mut names: Vec<Atom> = Vec::new();
        for l in &layers {
            names.extend(l.block.custom.iter().filter(|c| c.important == l.important).map(|c| c.name));
        }
        if !names.is_empty() || !custom.is_empty() || !self.set.properties.is_empty() {
            names.sort_unstable();
            names.dedup();
            style.vars = cascade.vars(&parent.vars, &names, custom);
        }
        cascade.run(&mut style);
        let is_root = pseudo.is_none() && doc.parent(node) == Some(Document::ROOT);
        fix_up(&mut style, parent, is_root, &self.device);
        // Closed lists have lines of a normal height as long as they look like those of the system.
        if pseudo.is_none()
            && style.font.line_height != LineHeight::Normal
            && style.boxes.appearance != Appearance::None
            && doc.element(node).is_some_and(is_closed_list)
        {
            Rc::make_mut(&mut style.font).line_height = LineHeight::Normal;
        }
        (style, cell.get())
    }
}

fn is_closed_list(e: &tb_dom::Element) -> bool {
    let size = || e.attribute(names::SIZE).and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
    e.namespace == Namespace::Html && e.name == names::SELECT && !e.has_attribute(names::MULTIPLE) && size() < 2
}

/// Inherited values of the parent have changed.
const INHERIT: u8 = 64;

fn inherits_differently(old: &Style, new: &Style) -> bool {
    fn same<T: PartialEq>(a: &Rc<T>, b: &Rc<T>) -> bool {
        Rc::ptr_eq(a, b) || a == b
    }
    let makes_blocks = |s: &Style| s.boxes.display.is_flex() || s.boxes.display.is_grid();
    !(same(&old.font, &new.font)
        && same(&old.text, &new.text)
        && same(&old.ink, &new.ink)
        && same(&old.svg, &new.svg)
        && same(&old.vars, &new.vars))
        || makes_blocks(old) != makes_blocks(new)
        || old.boxes.display == Display::None
}

/// The text of a computed value as scripts see it, except for those that depend on the
/// layout. `line` is the used height of lines.
pub fn resolved(s: &Style, p: Property, line: f32) -> String {
    let mut out = String::new();
    let none = |s: BorderStyle| matches!(s, BorderStyle::None | BorderStyle::Hidden);
    let e = &s.border;
    match p {
        Property::LineHeight if s.font.line_height != LineHeight::Normal => return format_px(line),
        Property::LetterSpacing if s.font.letter_spacing.is_zero() => return "normal".into(),
        Property::BorderTopWidth if none(e.top_style) => return "0px".into(),
        Property::BorderRightWidth if none(e.right_style) => return "0px".into(),
        Property::BorderBottomWidth if none(e.bottom_style) => return "0px".into(),
        Property::BorderLeftWidth if none(e.left_style) => return "0px".into(),
        Property::WillChange if s.effects.will_change.0.is_empty() => return "auto".into(),
        Property::WillChange => {
            s.write(p, &mut out);
            return out.replace(' ', ", ");
        }
        _ => {}
    }
    s.write(p, &mut out);
    let current = |out: &str| {
        let mut color = String::new();
        CssColor::Absolute(s.color().into()).write(&mut color);
        out.replace("currentcolor", &color)
    };
    match p {
        Property::CaretColor | Property::OutlineColor if out == "auto" => current("currentcolor"),
        _ if out.contains("currentcolor") && !out.contains("url(") => current(&out),
        _ => out,
    }
}

fn format_px(v: f32) -> String {
    let mut out = String::new();
    Length::Px(v).write(&mut out);
    out
}

/// What has to be done if the style of an element changes.
fn damage(old: &Rc<Style>, new: &Rc<Style>) -> Damage {
    if Rc::ptr_eq(old, new) {
        return Damage::None;
    }
    let mut out = if old.was_inline != new.was_inline { Damage::Layout } else { Damage::None };
    old.differences(new, |p| {
        use Property::*;
        let d = match p {
            Display | Position | Content | CounterReset | CounterIncrement | CounterSet | ListStyleType
            | ListStylePosition | ListStyleImage | OverflowX | OverflowY | Quotes | ContentVisibility
            | WhiteSpaceCollapse | TextTransform | Direction | UnicodeBidi | Appearance | Order | CaptionSide => {
                Damage::Boxes
            }
            // Boxes that contain others with a position.
            Transform | Translate | Rotate | Scale | Filter | BackdropFilter | WillChange | Contain => {
                let contains = |s: &Style| contains_fixed(s);
                if contains(old) != contains(new) { Damage::Boxes } else { Damage::Paint }
            }
            ContainerType | ContainerName => Damage::Layout,
            // Rows of tables that vanish.
            Visibility if [old, new].iter().any(|s| s.ink.visibility == crate::types::Visibility::Collapse) => {
                Damage::Layout
            }
            _ if p < Property::ColorScheme => Damage::Layout,
            ObjectFit | ObjectPosition => Damage::Paint,
            _ if (Property::Direction..=Property::EmptyCells).contains(&p) => Damage::Layout,
            StrokeWidth | TextAnchor | DominantBaseline => Damage::Paint,
            _ if (Property::Display..=Property::BorderLeftWidth).contains(&p) => Damage::Layout,
            _ if p >= Property::ScrollMarginTop && p <= Property::ScrollPaddingLeft => Damage::None,
            _ if p >= Property::AnimationName => Damage::None,
            _ => Damage::Paint,
        };
        out = out.max(d);
    });
    out
}

/// Whether boxes with fixed positions inside are placed relative to this one.
pub fn contains_fixed(s: &Style) -> bool {
    let e = &s.effects;
    !e.transform.0.is_empty()
        || e.translate.0.is_some()
        || e.rotate.0.is_some()
        || e.scale.0.is_some()
        || !e.filter.0.is_empty()
        || !e.backdrop.0.is_empty()
        || s.boxes.contain.has(Contain::LAYOUT | Contain::PAINT)
        || s.boxes.content_visibility != ContentVisibility::Visible
        || ["transform", "filter", "backdrop-filter", "translate", "rotate", "scale"]
            .iter()
            .any(|p| e.will_change.has(p))
}

/// Rules that involve several properties.
fn fix_up(s: &mut Style, parent: &Style, is_root: bool, device: &Device) {
    let b = &s.boxes;
    let positioned = matches!(b.position, Position::Absolute | Position::Fixed);
    let in_flex = parent.boxes.display.is_flex() || parent.boxes.display.is_grid();
    s.was_inline = b.display.is_inline_level();
    let mut display = b.display;
    if positioned || is_root || in_flex && display != Display::Contents {
        display = display.blockified();
    }
    if is_root && display == Display::Contents {
        display = Display::Block;
    }
    let (mut x, mut y) = (b.overflow_x, b.overflow_y);
    let simple = |o: Overflow| matches!(o, Overflow::Visible | Overflow::Clip);
    let scrolling = |o: Overflow| match o {
        Overflow::Visible => Overflow::Auto,
        Overflow::Clip => Overflow::Hidden,
        o => o,
    };
    if simple(x) != simple(y) {
        (x, y) = (scrolling(x), scrolling(y));
    }
    if (display, x, y) != (b.display, b.overflow_x, b.overflow_y) {
        let b = Rc::make_mut(&mut s.boxes);
        (b.display, b.overflow_x, b.overflow_y) = (display, x, y);
    }
    // Lines are as wide as a number of pixels of the screen, but never vanish.
    let snap = |l: &mut Length| {
        if let Length::Px(v) = l
            && *v > 0.0
        {
            *v = (*v * device.scale).floor().max(1.0) / device.scale;
        }
    };
    let fits = |l: &Length| l.px().is_none_or(|v| (v * device.scale).fract() == 0.0);
    let e = &s.border;
    if !(fits(&e.top_width) && fits(&e.right_width) && fits(&e.bottom_width) && fits(&e.left_width)) {
        let e = Rc::make_mut(&mut s.border);
        [&mut e.top_width, &mut e.right_width, &mut e.bottom_width, &mut e.left_width].into_iter().for_each(snap);
    }
    if !fits(&s.edge.outline_width) {
        snap(&mut Rc::make_mut(&mut s.edge).outline_width);
    }
    // Headers of tables are centred unless something else is inherited.
    if s.text.align == TextAlign::InternalCenter {
        let align = if parent.text.align == TextAlign::Start { TextAlign::Center } else { parent.text.align };
        Rc::make_mut(&mut s.text).align = align;
    } else if s.text.align == TextAlign::MatchParent {
        let align = match (parent.text.align, parent.is_rtl()) {
            (TextAlign::Start, false) | (TextAlign::End, true) => TextAlign::Left,
            (TextAlign::Start, true) | (TextAlign::End, false) => TextAlign::Right,
            (a, _) => a,
        };
        Rc::make_mut(&mut s.text).align = align;
    }
}

/// Finds the winning declarations and computes their values.
struct Cascade<'a> {
    styler: &'a Styler,
    doc: &'a Document,
    env: &'a dyn Env,
    node: NodeId,
    parent: &'a Rc<Style>,
    /// From the weakest to the strongest.
    layers: &'a [Layer<'a>],
    used: &'a Cell<u8>,
}

#[derive(Clone, Copy)]
struct Winner {
    layer: u16,
    at: u16,
}

impl Cascade<'_> {
    fn attribute(&self, name: &str) -> Option<Rc<str>> {
        self.used.set(self.used.get() | uses::ATTRIBUTES);
        self.doc.attribute(self.node, Atom::find(&name.to_ascii_lowercase())?).cloned()
    }

    /// Computes the custom properties with these names.
    fn vars(&self, parent: &Rc<Vars>, names: &[Atom], fixed: &[(Atom, Option<Rc<str>>)]) -> Rc<Vars> {
        let registered = &self.styler.set.properties;
        let mut own: Map<Atom, Option<Rc<str>>> = fixed.iter().cloned().collect();
        // Those that are not inherited begin with their initial value.
        for r in registered.values().filter(|r| !r.inherits) {
            if !own.contains_key(&r.name) && !names.contains(&r.name) {
                own.insert(r.name, r.initial.clone());
            }
        }
        let mut open = Vec::new();
        for n in names {
            self.var(*n, parent, names, &mut own, &mut open);
        }
        Vars::with(parent, own.into_iter().collect())
    }

    fn var(
        &self,
        name: Atom,
        parent: &Rc<Vars>,
        names: &[Atom],
        own: &mut Map<Atom, Option<Rc<str>>>,
        open: &mut Vec<Atom>,
    ) -> Option<Rc<str>> {
        if let Some(v) = own.get(&name) {
            return v.clone();
        }
        if names.binary_search(&name).is_err() {
            return parent.get(name).cloned();
        }
        if open.len() > MAX_REFERENCES {
            return None;
        }
        if open.contains(&name) {
            // All in the circle have no value.
            let start = open.iter().position(|o| *o == name).unwrap_or(0);
            for o in &open[start..] {
                own.insert(*o, None);
            }
            return None;
        }
        let registration: Option<&Rc<Registration>> = self.styler.set.properties.get(&name);
        let initial = || registration.and_then(|r| r.initial.clone());
        let unset = || match registration {
            Some(r) if !r.inherits => r.initial.clone(),
            _ => parent.get(name).cloned().or_else(initial),
        };
        // From the strongest to the weakest.
        let mut skip: Option<(Origin, Option<u32>)> = None;
        let mut value = None;
        for l in self.layers.iter().rev() {
            if skip.is_some_and(|(o, layer)| l.origin == o && layer.is_none_or(|x| x == l.layer)) {
                continue;
            }
            let Some(c) = l.block.custom.iter().find(|c| c.name == name && c.important == l.important) else {
                continue;
            };
            match &c.value {
                CustomValue::Wide(Wide::Revert) => skip = Some((l.origin, None)),
                CustomValue::Wide(Wide::RevertLayer) => skip = Some((l.origin, Some(l.layer))),
                CustomValue::Wide(Wide::Initial) => {
                    value = Some(initial());
                    break;
                }
                CustomValue::Wide(Wide::Inherit) => {
                    value = Some(parent.get(name).cloned().or_else(initial));
                    break;
                }
                CustomValue::Wide(Wide::Unset) => break,
                CustomValue::Text(t, false) => {
                    value = Some(Some(t.clone()));
                    break;
                }
                CustomValue::Text(t, true) => {
                    open.push(name);
                    let attribute = |n: &str| self.attribute(n);
                    let env = |n: &str| self.styler.device.env(n);
                    let mut var = |n: Atom| self.var(n, parent, names, own, open);
                    let text = substitute(t, &mut Sources { var: &mut var, attribute: &attribute, env: &env });
                    open.pop();
                    if let Some(v) = own.get(&name) {
                        return v.clone();
                    }
                    value = Some(text.map(Rc::from));
                    break;
                }
            }
        }
        let mut value = value.unwrap_or_else(unset);
        if let Some(r) = registration
            && let Some(text) = &value
            && !r.syntax.is_any()
        {
            let context = Context {
                font_size: self.parent.font_size(),
                root_font_size: self.root_font_size(),
                viewport: self.styler.device.viewport,
                font: &|u, _| self.env.measure(self.parent, u),
                dark: self.styler.is_dark(self.parent),
                used: Some(self.used),
                ..Context::BASIC
            };
            value = r.syntax.computed(text, &context).map(Rc::from).or_else(unset);
        }
        own.insert(name, value.clone());
        value
    }

    fn root_font_size(&self) -> f32 {
        let is_root = self.doc.parent(self.node) == Some(Document::ROOT);
        if is_root { 16.0 } else { self.styler.root.as_ref().map_or(16.0, |r| r.font_size()) }
    }

    fn run(&self, style: &mut Style) {
        thread_local! {
            static WINNERS: RefCell<Vec<Winner>> = const { RefCell::new(Vec::new()) };
        }
        WINNERS.with_borrow_mut(|winners| {
            const NONE: Winner = Winner { layer: u16::MAX, at: 0 };
            winners.clear();
            winners.resize(Property::COUNT, NONE);
            let relative = self.collect(winners, false);
            if relative {
                // Which side is meant depends on the direction, which comes first.
                self.apply(style, winners[Property::Direction as usize], Property::Direction, &mut Vec::new());
                if style.is_rtl() {
                    winners.fill(NONE);
                    self.collect(winners, true);
                }
            }
            let mut read = Vec::new();
            for (i, w) in winners.iter().enumerate() {
                if w.layer != u16::MAX {
                    self.apply(style, *w, Property::ALL[i], &mut read);
                }
            }
        });
    }

    fn collect(&self, winners: &mut [Winner], rtl: bool) -> bool {
        let mut relative = false;
        for (i, l) in self.layers.iter().enumerate() {
            for (j, d) in l.block.declarations.iter().enumerate() {
                if d.important != l.important {
                    continue;
                }
                relative |= d.relative;
                let p = if d.relative && rtl { d.property.mirrored() } else { d.property };
                winners[p as usize] = Winner { layer: i as u16, at: j as u16 };
            }
        }
        relative
    }

    fn apply(&self, style: &mut Style, w: Winner, p: Property, read: &mut Vec<(usize, Vec<Value>)>) {
        if w.layer == u16::MAX {
            return;
        }
        let l = &self.layers[w.layer as usize];
        let d = &l.block.declarations[w.at as usize];
        let mirror = d.property != p;
        let mut specified = &d.value;
        let mut found;
        // Goes back to what weaker rules say.
        if let Specified::Wide(Wide::Revert | Wide::RevertLayer) = specified {
            found = self.weaker(p, w.layer as usize, specified, style.is_rtl());
            specified = &found;
        }
        let wide = match specified {
            Specified::Value(v) => {
                let v = if mirror { v.clone().mirrored() } else { v.clone() };
                return self.set(style, &v);
            }
            Specified::Pending(pending) => {
                let key = Rc::as_ptr(pending) as usize;
                let values = match read.iter().position(|r| r.0 == key) {
                    Some(i) => &read[i].1,
                    None => {
                        let values =
                            self.read(style, &pending.text, pending.shorthand, d.property, pending.base.as_ref());
                        read.push((key, values));
                        &read[read.len() - 1].1
                    }
                };
                match values.iter().find(|v| v.property() == d.property) {
                    Some(v) => {
                        let v = if mirror { v.clone().mirrored() } else { v.clone() };
                        return self.set(style, &v);
                    }
                    None => {
                        // The text itself may be one of the words.
                        let text = self.substituted(style, &pending.text);
                        found = Specified::Wide(match text.as_deref().map(str::trim) {
                            Some("inherit") => Wide::Inherit,
                            Some("initial") => Wide::Initial,
                            _ => Wide::Unset,
                        });
                        let Specified::Wide(w) = &found else { return };
                        *w
                    }
                }
            }
            Specified::Wide(w) => *w,
        };
        match wide {
            Wide::Initial => style.copy(p, &Style::initial()),
            Wide::Inherit => {
                if !p.is_inherited() {
                    self.used.set(self.used.get() | uses::PARENT);
                }
                style.copy(p, self.parent);
            }
            // The style has started with the right one.
            _ => {
                if p.is_inherited() {
                    style.copy(p, self.parent);
                } else {
                    style.copy(p, &Style::initial());
                }
            }
        }
    }

    /// What the rules before a layer say about a property.
    fn weaker(&self, p: Property, from: usize, why: &Specified, rtl: bool) -> Specified {
        let mut layer = from;
        let mut why = why.clone();
        while let Specified::Wide(Wide::Revert | Wide::RevertLayer) = why {
            let l = &self.layers[layer];
            let whole = why == Specified::Wide(Wide::Revert);
            let next = self.layers[..layer].iter().enumerate().rev().find_map(|(i, o)| {
                if o.origin == l.origin && (whole || o.layer == l.layer) || whole && o.origin == Origin::Attribute {
                    return None;
                }
                let d = o.block.declarations.iter().rev().find(|d| {
                    let own = if d.relative && rtl { d.property.mirrored() } else { d.property };
                    d.important == o.important && own == p
                })?;
                Some((i, d.value.clone()))
            });
            match next {
                Some((i, v)) => (layer, why) = (i, v),
                None => return Specified::Wide(Wide::Unset),
            }
        }
        why
    }

    fn substituted(&self, style: &Style, text: &str) -> Option<String> {
        let attribute = |n: &str| self.attribute(n);
        let env = |n: &str| self.styler.device.env(n);
        let mut var = |n: Atom| style.vars.get(n).cloned();
        substitute(text, &mut Sources { var: &mut var, attribute: &attribute, env: &env })
    }

    /// Reads a value after putting in the variables.
    fn read(
        &self,
        style: &Style,
        text: &str,
        shorthand: Option<&'static str>,
        p: Property,
        base: Option<&Rc<str>>,
    ) -> Vec<Value> {
        let Some(text) = self.substituted(style, text) else { return Vec::new() };
        let mut parser = Parser::new(&text);
        let mut values = match shorthand.and_then(Shorthand::from_name) {
            Some(s) => s.parse(&mut parser).unwrap_or_default(),
            None => p.parse(&mut parser).filter(|_| parser.at_end()).into_iter().collect(),
        };
        let base = base.map_or("", |b| &**b);
        values.iter_mut().for_each(|v| v.complete_urls(&|u| self.env.join(base, u)));
        values
    }

    fn set(&self, style: &mut Style, v: &Value) {
        let computed = {
            // The size of the font itself is relative to that of the parent.
            let own: &Style = if matches!(v, Value::FontSize(_)) { self.parent } else { style };
            let root = &self.styler.root;
            let font = |unit: Unit, of_root: bool| {
                let of_root = of_root && self.doc.parent(self.node) != Some(Document::ROOT);
                match root {
                    Some(r) if of_root => self.env.measure(r, unit),
                    _ => self.env.measure(own, unit),
                }
            };
            let font_size = own.font_size();
            let is_root = self.doc.parent(self.node) == Some(Document::ROOT);
            let context = Context {
                font_size,
                root_font_size: match root {
                    Some(r) if !is_root => r.font_size(),
                    _ if matches!(v, Value::FontSize(_)) => 16.0,
                    _ => font_size,
                },
                viewport: self.styler.device.viewport,
                container: (0.0, 0.0),
                font: &font,
                dark: self.styler.is_dark(style),
                color: match v {
                    Value::Color(_) => self.parent.color(),
                    _ => Color::BLACK,
                },
                used: Some(self.used),
            };
            match v {
                Value::Color(CssColor::Current) => Value::Color(self.parent.ink.color.clone()),
                Value::FontWeight(w) => Value::FontWeight(w.relative_to(self.parent.font.weight.value())),
                Value::FontSize(l) => {
                    let l = self.contained(l, &context);
                    let size = l.computed(&context).resolve(font_size);
                    Value::FontSize(Length::Px(size.clamp(0.0, 10_000.0)))
                }
                v => {
                    let before = self.used.replace(0);
                    let mut out = v.computed(&context);
                    if self.used.get() & uses::CONTAINER != 0 {
                        let container = self.styler.container_size(self.doc, self.node);
                        out = v.computed(&Context { container, ..context });
                    }
                    self.used.set(before | self.used.get());
                    out
                }
            }
        };
        style.set(computed);
    }

    /// Finds the containers if the length depends on them.
    fn contained(&self, l: &Length, context: &Context) -> Length {
        let used = Cell::new(0);
        l.computed(&Context { used: Some(&used), ..*context });
        self.used.set(self.used.get() | used.get());
        if used.get() & uses::CONTAINER == 0 {
            return l.clone();
        }
        l.computed(&Context { container: self.styler.container_size(self.doc, self.node), ..*context })
    }
}

// ---- attributes that are styles ---------------------------------------------------------------

/// The names of attributes of drawings that are properties.
fn svg_hint(name: Atom) -> bool {
    matches!(
        name.as_str(),
        "fill"
            | "fill-opacity"
            | "fill-rule"
            | "stroke"
            | "stroke-width"
            | "stroke-opacity"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "opacity"
            | "color"
            | "display"
            | "visibility"
            | "clip-path"
            | "clip-rule"
            | "mask"
            | "filter"
            | "font-family"
            | "font-size"
            | "font-style"
            | "font-weight"
            | "font-variant"
            | "font-stretch"
            | "letter-spacing"
            | "word-spacing"
            | "text-anchor"
            | "dominant-baseline"
            | "text-decoration"
            | "direction"
            | "unicode-bidi"
            | "stop-color"
            | "stop-opacity"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "paint-order"
            | "vector-effect"
            | "pointer-events"
            | "cursor"
            | "shape-rendering"
            | "overflow"
            | "image-rendering"
            | "transform-origin"
            | "white-space"
            | "mix-blend-mode"
    )
}

/// Whether an attribute of this element acts as a style.
fn is_hint(e: &Element, name: Atom) -> bool {
    match e.namespace {
        Namespace::Svg => svg_hint(name) || e.name == names::SVG && matches!(name, names::WIDTH | names::HEIGHT),
        Namespace::Html => match e.name {
            names::IMG | names::VIDEO | names::IFRAME | names::EMBED | names::OBJECT => {
                matches!(name, names::WIDTH | names::HEIGHT)
            }
            names::INPUT => matches!(name, names::WIDTH | names::HEIGHT | names::TYPE),
            _ => false,
        },
        Namespace::MathMl => false,
    }
}

fn hint_key(doc: &Document, node: NodeId) -> Option<Vec<(Atom, Rc<str>)>> {
    let e = doc.element(node)?;
    if e.namespace == Namespace::Html
        && !matches!(e.name, names::IMG | names::VIDEO | names::IFRAME | names::EMBED | names::OBJECT | names::INPUT)
    {
        return None;
    }
    let l: Vec<(Atom, Rc<str>)> =
        e.attributes.iter().filter(|a| is_hint(e, a.name)).map(|a| (a.name, a.value.clone())).collect();
    if l.is_empty() || e.name == names::INPUT && !l.iter().any(|h| h.1.eq_ignore_ascii_case("image")) {
        return None;
    }
    // Relative sizes and ratios differ between images and drawings.
    Some(if e.namespace == Namespace::Svg { l } else { [(names::IMG, "".into())].into_iter().chain(l).collect() })
}

fn hint_block(doc: &Document, node: NodeId, key: &[(Atom, Rc<str>)]) -> Block {
    let mut block = Block::default();
    let same = |u: &str| u.to_string();
    let is_svg = doc.element(node).is_some_and(|e| e.namespace == Namespace::Svg);
    let mut sizes = [None, None];
    for (name, value) in key {
        let value = value.trim();
        if matches!(*name, names::WIDTH | names::HEIGHT) {
            // Plain numbers are pixels.
            let digits = value.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(value.len());
            if let Ok(v) = value[..digits].parse::<f32>() {
                let percent = value[digits..].starts_with('%');
                let text = match (is_svg, percent) {
                    (_, true) => format!("{v}%"),
                    (true, false) if digits < value.len() => value.to_string(),
                    _ => format!("{v}px"),
                };
                sizes[usize::from(*name == names::HEIGHT)] = (!percent).then_some(v);
                block.set_text(name.as_str(), &text, false, &same);
            }
        } else if is_svg {
            // Lengths can do without a unit in drawings.
            let plain = matches!(name.as_str(), "font-size" | "letter-spacing" | "word-spacing" | "baseline-shift")
                && value.parse::<f32>().is_ok();
            let value = if plain { format!("{value}px") } else { value.to_string() };
            block.set_text(name.as_str(), &value, false, &same);
        }
    }
    // The space for a picture is known before it is loaded.
    if let [Some(w), Some(h)] = sizes
        && !is_svg
        && w > 0.0
        && h > 0.0
    {
        block.set_text("aspect-ratio", &format!("auto {w} / {h}"), false, &same);
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use tb_dom::html;

    struct Plain;
    impl Env for Plain {
        fn measure(&self, style: &Style, unit: Unit) -> f32 {
            let size = style.font_size();
            match unit {
                Unit::Lh => size * 1.25,
                Unit::Cap | Unit::Ic => size,
                _ => size / 2.0,
            }
        }
        fn join(&self, base: &str, url: &str) -> String {
            format!("{base}{url}")
        }
    }

    struct Page {
        doc: Document,
        styler: Styler,
        now: f64,
    }

    impl Page {
        fn new(css: &str, body: &str) -> Page {
            let (mut doc, messages) = html::parse(&format!(
                "<!DOCTYPE html><html id=html><head><title>t</title></head><body id=body>{body}</body></html>"
            ));
            assert!(messages.is_empty(), "{messages:?}");
            doc.take_changes();
            let sheet = Sheet::parse(css, &"base/".into(), &|u| format!("base/{u}"));
            assert!(sheet.messages.is_empty(), "{:?}", sheet.messages);
            let mut styler = Styler::default();
            styler.set_sheets(vec![Rc::new(sheet)]);
            let mut p = Page { doc, styler, now: 0.0 };
            p.update();
            p
        }
        fn update(&mut self) -> Vec<(String, Damage)> {
            let changes = self.doc.take_changes();
            self.styler.note(&self.doc, &Plain, &changes, self.now);
            let l = self.styler.update(&self.doc, &Plain, self.now);
            l.iter().map(|(n, d)| (self.doc.element(*n).unwrap().id().map_or("?", |i| i).to_string(), *d)).collect()
        }
        fn id(&self, id: &str) -> NodeId {
            self.doc.by_id(id).unwrap()
        }
        fn get(&self, id: &str, property: &str) -> String {
            let Some(s) = self.styler.style(self.id(id)) else { return "no style".into() };
            text(s, property)
        }
        /// The style after an update and the same computed from the beginning.
        fn check(&mut self) {
            self.update();
            let sheets: Vec<Rc<Sheet>> = self.styler.sheets.iter().map(|s| s.1.clone()).collect();
            let mut other = Styler::default();
            other.set_sheets(sheets);
            other.update(&self.doc, &Plain, self.now);
            for n in self.doc.subtree(Document::ROOT) {
                let (a, b) = (self.styler.style(n), other.style(n));
                assert_eq!(a.is_some(), b.is_some(), "{n:?}");
                if let (Some(a), Some(b)) = (a, b) {
                    a.differences(b, |p| panic!("{:?} differs in {p:?}", self.doc.element(n).unwrap().id()));
                }
            }
        }
    }

    fn text(s: &Style, property: &str) -> String {
        if let Some(name) = Some(property).filter(|p| p.starts_with("--")) {
            return s.vars.get(Atom::new(name)).map_or("none".into(), |v| v.to_string());
        }
        let mut out = String::new();
        s.write(Property::from_name(property).unwrap().0, &mut out);
        out
    }

    #[test]
    fn cascade() {
        let p = Page::new(
            "@layer low, high;
             p { color: red; color: green !important }
             #a { color: blue; width: 1px }
             p#a { width: 2px }
             @layer high { #a { height: 3px; min-width: 4px !important } }
             @layer low { #a { height: 4px; min-width: 5px !important } }
             #a { min-width: 6px !important }
             #a::before { content: 'x'; color: inherit }
             #a::after { color: red }
             ul { margin-left: 5px }
             #u { margin: revert; padding: revert-layer; list-style: square }
             .r { direction: rtl; margin-inline: 1px 2px; margin-left: 9px }
             em { font-size: 2em; line-height: 150%; letter-spacing: 1em; border: solid }",
            "<p id=a style='width: 7px'>a <em id=e>e</em></p><ul id=u><li id=l>x</ul><div id=r class=r><b id=b>b</b></div>",
        );
        for (id, property, want) in [
            ("a", "color", "rgb(0, 128, 0)"),
            ("a", "width", "7px"),
            ("a", "height", "3px"),
            ("a", "min-width", "5px"),
            ("a", "margin-top", "16px"),
            ("u", "margin-left", "0px"),
            ("u", "margin-top", "16px"),
            ("u", "padding-left", "40px"),
            ("l", "list-style-type", "square"),
            ("l", "display", "list-item"),
            ("r", "margin-right", "1px"),
            ("r", "margin-left", "9px"),
            ("b", "font-weight", "700"),
            ("e", "font-size", "32px"),
            ("e", "line-height", "48px"),
            ("e", "letter-spacing", "32px"),
            ("e", "font-style", "italic"),
            ("e", "border-top-width", "3px"),
            ("e", "color", "rgb(0, 128, 0)"),
        ] {
            assert_eq!(p.get(id, property), want, "{id} {property}");
        }
        let a = p.id("a");
        assert_eq!(text(p.styler.generated(a, Pseudo::Before).unwrap(), "color"), "rgb(0, 128, 0)");
        assert!(p.styler.generated(a, Pseudo::After).is_none());
    }

    #[test]
    fn variables() {
        let p = Page::new(
            "@property --len { syntax: '<length>'; inherits: false; initial-value: 3px }
             :root { --a: 10px; --b: calc(var(--a) * 2); --x: var(--y); --y: var(--x); --pad: 1px 2px }
             #a { width: var(--b); height: var(--none, 5px); padding: var(--pad); margin: var(--none); --a: 1px; --len: 2em }
             #b { width: var(--a); height: var(--x, 6px); left: var(--len); font-size: 20px; color: var(--c) }
             #a { min-height: attr(data-h px); min-width: attr(data-w px, 9px) }",
            "<div id=a data-h=12><div id=b>x</div></div>",
        );
        for (id, property, want) in [
            ("a", "width", "20px"),
            ("a", "height", "5px"),
            ("a", "padding-left", "2px"),
            ("a", "margin-left", "0px"),
            ("a", "--len", "32px"),
            ("a", "min-height", "12px"),
            ("a", "min-width", "9px"),
            ("b", "width", "1px"),
            ("b", "height", "6px"),
            ("b", "left", "3px"),
            ("b", "color", "rgb(0, 0, 0)"),
            ("b", "--b", "calc(10px * 2)"),
            ("b", "--x", "none"),
        ] {
            assert_eq!(p.get(id, property), want, "{id} {property}");
        }
    }

    #[test]
    fn special_rules() {
        let p = Page::new(
            "#f { display: flex; overflow-x: auto } #i { display: inline } #abs { position: absolute }
             @scope (#f) to (.stop) { b { top: 5px } }
             b { left: 1px } #f { & > b { left: 2px } }
             body { color-scheme: dark; color: CanvasText }",
            "<div id=f><span id=i><b id=b1>x</b></span><b id=b2>y</b><i class=stop><b id=b3>z</b></i></div>
             <span id=abs>q</span><table id=t><tr id=tr><th id=th>h</th></table>
             <img id=img width=20 height='10' alt=x><svg id=svg width=30><rect id=rect fill=red stroke-width=2 /></svg>",
        );
        for (id, property, want) in [
            ("f", "overflow-y", "auto"),
            ("i", "display", "block"),
            ("abs", "display", "block"),
            ("b1", "top", "5px"),
            ("b3", "top", "auto"),
            ("b1", "left", "1px"),
            ("b2", "left", "2px"),
            ("body", "color", "rgb(255, 255, 255)"),
            ("th", "text-align", "center"),
            ("th", "vertical-align", "middle"),
            ("img", "width", "20px"),
            ("img", "aspect-ratio", "auto 20 / 10"),
            ("svg", "width", "30px"),
            ("rect", "fill", "rgb(255, 0, 0)"),
            ("rect", "stroke-width", "2px"),
        ] {
            assert_eq!(p.get(id, property), want, "{id} {property}");
        }
        assert!(p.styler.style(p.id("abs")).unwrap().was_inline);
    }

    #[test]
    fn updates() {
        let mut p = Page::new(
            ".on { color: red } .on b { top: 1px } .dark .x { left: 1px } li:nth-child(2n) { width: 1px }
             li:first-child b { width: 2px } li:last-child { height: 2px } .y:hover + .y { bottom: 1px }
             ul:has(.z) { top: 3px } :has(> #gone) { right: 3px } p:empty { top: 4px } [data-k] ~ p { left: 4px }
             .hide { display: none } #root .deep { opacity: 0.5 } b { left: inherit }",
            "<div id=d><p id=p>x</p><p id=q></p><ul id=u><li id=l1><b id=b1>1</b><li id=l2><b id=b2>2</b><li id=l3>3</ul>\
             <i id=i1 class=y>1</i><i id=i2 class=y>2</i></div>",
        );
        p.check();
        let set = |p: &mut Page, id: &str, name: &str, value: &str| {
            let n = p.id(id);
            p.doc.set_attribute(n, Atom::new(name), value);
        };
        set(&mut p, "i1", "class", "y on");
        assert_eq!(p.update(), [("i1".to_string(), Damage::Paint)]);
        set(&mut p, "i1", "class", "y");
        p.update();
        for (id, name, value) in [
            ("u", "class", "on"),
            ("html", "class", "dark"),
            ("b1", "class", "x z"),
            ("l3", "class", "hide"),
            ("p", "data-k", ""),
            ("u", "style", "left: 5px; color: blue"),
            ("b1", "class", "x"),
            ("d", "id", "root"),
            ("b2", "class", "deep"),
            ("l3", "class", ""),
        ] {
            set(&mut p, id, name, value);
            p.check();
        }
        let i1 = p.id("i1");
        p.doc.set_state(i1, state::HOVER, true);
        assert_eq!(p.update(), [("i2".to_string(), Damage::Layout)]);
        assert_eq!(p.get("i2", "bottom"), "1px");
        // Children come, go and move.
        let ul = p.id("u");
        let new = p.doc.create_element(names::LI, Namespace::Html);
        let first = p.doc.node(ul).first_child;
        p.doc.insert(ul, new, first).unwrap();
        p.check();
        assert_eq!(p.get("l1", "width"), "1px");
        let gone = p.doc.create_element(names::B, Namespace::Html);
        p.doc.set_attribute(gone, names::ID, "gone");
        let q = p.id("q");
        p.doc.append(q, gone).unwrap();
        p.check();
        assert_eq!((p.get("q", "right"), p.get("q", "top")), ("3px".into(), "auto".into()));
        p.doc.remove(gone);
        p.check();
        let l3 = p.id("l3");
        p.doc.remove(l3);
        p.check();
        assert_eq!(p.get("l2", "height"), "2px");
        assert!(p.update().is_empty());
    }

    #[test]
    fn screens_and_containers() {
        let mut p = Page::new(
            "@media (width < 500px) { #a { color: red } } #a { width: 10vw } #b { width: 1px }
             #c { container: box / inline-size } @container box (width > 200px) { #b { width: 50cqw } }",
            "<p id=a>x</p><div id=c><p id=b>y</p></div>",
        );
        assert_eq!((p.get("a", "width"), p.get("b", "width")), ("102.4px".into(), "1px".into()));
        let c = p.id("c");
        assert!(p.styler.set_container_size(&p.doc, c, (300.0, 10.0)));
        assert_eq!(p.update(), [("b".to_string(), Damage::Layout)]);
        assert_eq!(p.get("b", "width"), "150px");
        assert!(!p.styler.set_container_size(&p.doc, c, (300.0, 20.0)) || p.update().is_empty());
        p.styler.set_device(Device { viewport: (400.0, 300.0), ..Device::default() });
        p.check_viewport();
    }

    impl Page {
        fn check_viewport(&mut self) {
            self.update();
            assert_eq!((self.get("a", "width"), self.get("a", "color")), ("40px".into(), "rgb(255, 0, 0)".into()));
        }
        fn at(&mut self, now: f64, id: &str, property: &str) -> String {
            self.now = now;
            self.update();
            self.get(id, property)
        }
        fn events(&mut self) -> String {
            let l = std::mem::take(&mut self.styler.animations.events);
            let l: Vec<String> = l.iter().map(|e| format!("{:?} {} {}", e.kind, e.name, e.elapsed)).collect();
            l.join(", ")
        }
    }

    #[test]
    fn transitions() {
        let mut p = Page::new(
            "@property --w { syntax: '<length>'; inherits: true; initial-value: 0px }
             #a { width: 0px; transition: width 1s linear, --w 1s linear; --w: 10px; height: var(--w) }
             #a.on { width: 100px; --w: 20px }
             @starting-style { #n { opacity: 0 } } #n { transition: opacity 1s linear }",
            "<p id=a>x</p>",
        );
        let a = p.id("a");
        p.doc.set_attribute(a, names::CLASS, "on");
        assert_eq!(p.at(0.0, "a", "width"), "0px");
        assert_eq!(p.at(0.25, "a", "width"), "25px");
        assert_eq!(p.at(0.25, "a", "height"), "12.5px");
        assert_eq!(
            p.events(),
            "TransitionRun width 0, TransitionRun --w 0, TransitionStart width 0, TransitionStart --w 0"
        );
        // Turning around takes no longer than the way so far.
        p.doc.remove_attribute(a, names::CLASS);
        assert_eq!(p.at(0.25, "a", "width"), "25px");
        assert_eq!(p.at(0.375, "a", "width"), "12.5px");
        assert_eq!(p.at(0.6, "a", "width"), "0px");
        assert!(p.events().contains("TransitionEnd width 0.25"));
        assert!(p.styler.animations.is_empty());
        let n = p.doc.create_element(names::P, Namespace::Html);
        p.doc.set_attribute(n, names::ID, "n");
        let body = p.id("body");
        p.doc.append(body, n).unwrap();
        assert_eq!(p.at(1.0, "n", "opacity"), "0");
        assert_eq!(p.at(1.5, "n", "opacity"), "0.5");
        assert_eq!(p.at(2.5, "n", "opacity"), "1");
    }

    #[test]
    fn keyframes() {
        let mut p = Page::new(
            "@keyframes k { from { width: 0; color: red !important } 50% { width: 50px; height: 2em } to { width: 200px } }
             #a { animation: k 2s linear 1s 2 alternate both; width: 7px } #a b { width: inherit }
             #a.stop { animation: none } #a.wait { animation-play-state: paused }",
            "<p id=a>x<b id=b>y</b></p>",
        );
        assert_eq!((p.at(0.5, "a", "width"), p.get("a", "color")), ("0px".into(), "rgb(0, 0, 0)".into()));
        assert_eq!(p.at(1.5, "a", "width"), "25px");
        assert_eq!((p.get("b", "width"), p.get("a", "height")), ("25px".into(), "32px".into()));
        assert_eq!(p.at(2.5, "a", "width"), "125px");
        assert_eq!(p.at(3.5, "a", "width"), "125px");
        let a = p.id("a");
        p.doc.set_attribute(a, names::CLASS, "wait");
        assert_eq!((p.at(3.5, "a", "width"), p.at(4.0, "a", "width")), ("125px".into(), "125px".into()));
        assert_eq!(p.styler.animations.next_change(4.0), None);
        p.doc.remove_attribute(a, names::CLASS);
        p.update();
        assert_eq!(p.at(9.0, "a", "width"), "0px");
        assert_eq!(p.events(), "AnimationStart k 0, AnimationIteration k 2, AnimationEnd k 4");
        p.doc.set_attribute(a, names::CLASS, "stop");
        assert_eq!(p.at(9.0, "a", "width"), "7px");
    }
}
