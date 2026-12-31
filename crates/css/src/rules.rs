//! All rules that apply, sorted so that those for an element are found quickly, and
//! what the selectors depend on.

use crate::condition::{ContainerQuery, Device, Media};
use crate::custom::Registration;
use crate::declaration::Block;
use crate::hash::Map;
use crate::selector::{Combinator, List, Part, Pseudo, Selector};
use crate::sheet::{FontFace, Keyframes, Path, Rule, RuleKind, Scope, Sheet};
use std::rc::Rc;
use tb_dom::{Atom, Document, Element, NodeId, names, state};

/// Where a rule comes from. Later ones win.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The style built in.
    Browser,
    /// Attributes such as `width` or `fill`.
    Attribute,
    Author,
}

/// Conditions on containers that have to hold together.
#[derive(Debug)]
pub struct Containers {
    pub query: Rc<ContainerQuery>,
    pub outer: Option<Rc<Containers>>,
}

#[derive(Debug)]
pub struct Entry {
    list: List,
    at: usize,
    pub block: Rc<Block>,
    pub origin: Origin,
    /// The rank of the layer; rules outside of layers have the highest.
    pub layer: u32,
    pub containers: Option<Rc<Containers>>,
    pub scope: Option<Rc<Scope>>,
    /// Only for elements that have just appeared.
    pub starting: bool,
    pub has_important: bool,
}

impl Entry {
    pub fn selector(&self) -> &Selector {
        &self.list[self.at]
    }
}

/// What the last compound of a selector asks for: one of these is enough to look it up.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Id(Rc<str>),
    Class(Atom),
    Attribute(Atom),
    Type(Atom),
    Any,
}

impl Key {
    pub fn fits(&self, e: &Element) -> bool {
        match self {
            Key::Id(id) => e.id() == Some(id),
            Key::Class(c) => e.classes.contains(c),
            Key::Attribute(a) => e.has_attribute(*a),
            Key::Type(t) => e.name == *t,
            Key::Any => true,
        }
    }

    /// The keys of a selector, any of which an element must have.
    fn of(parts: &[Part]) -> Vec<Key> {
        let own = parts.iter().take_while(|p| !matches!(p, Part::Combinator(_)));
        let mut best = (0, vec![Key::Any]);
        for p in own {
            let (rank, keys) = match p {
                Part::Id(i) => (5, vec![Key::Id(i.clone())]),
                Part::Class(c) => (4, vec![Key::Class(*c)]),
                Part::Attribute { name, .. } if name.0 == name.1 => (3, vec![Key::Attribute(name.1)]),
                Part::Type(n, l) if *n != names::ANY && n == l => (2, vec![Key::Type(*l)]),
                // Written differently in HTML and SVG.
                Part::Type(n, l) if *n != names::ANY => (2, vec![Key::Type(*l), Key::Type(*n)]),
                Part::Is(l) if best.0 < 1 && l.len() <= 16 => {
                    let mut keys: Vec<Key> = l.iter().flat_map(|s| Key::of(&s.parts)).collect();
                    keys.sort_by_key(|k| format!("{k:?}"));
                    keys.dedup();
                    if keys.contains(&Key::Any) {
                        continue;
                    }
                    (1, keys)
                }
                _ => continue,
            };
            if rank > best.0 {
                best = (rank, keys);
            }
        }
        best.1
    }
}

/// Where the elements are whose style depends on a changed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Itself,
    Inside,
    /// Siblings after it.
    After,
    /// Inside of the siblings after it.
    InsideAfter,
    /// All siblings with what is in them.
    Around,
}

impl Reach {
    /// `self` leads from the changed element to one and `then` from there to others.
    fn then(self, then: Reach) -> Reach {
        match (self, then) {
            (Reach::Itself, r) | (r, Reach::Itself) => r,
            (Reach::Inside, _) => Reach::Inside,
            (Reach::Around, _) | (_, Reach::Around) => Reach::Around,
            (Reach::After, Reach::After) => Reach::After,
            _ => Reach::InsideAfter,
        }
    }
}

/// The elements to be styled again after a change of something.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    /// Those that have the key.
    pub on: Vec<(Reach, Key)>,
    /// Numbers of conditions with `:has` that look for it.
    pub has: Vec<u32>,
}

impl Effects {
    fn add(&mut self, reach: Reach, keys: &[Key]) {
        if reach == Reach::Itself || reach == Reach::Around {
            if !self.on.iter().any(|o| o.0 == reach) {
                self.on.push((reach, Key::Any));
            }
            return;
        }
        if self.on.contains(&(reach, Key::Any)) {
            return;
        }
        if keys.contains(&Key::Any) {
            self.on.retain(|o| o.0 != reach);
            self.on.push((reach, Key::Any));
            return;
        }
        for k in keys {
            let v = (reach, k.clone());
            if !self.on.contains(&v) {
                self.on.push(v);
            }
        }
    }
}

/// A use of `:has`.
#[derive(Clone, Debug)]
pub struct Has {
    /// One of these is needed for the element that has it.
    pub anchor: Vec<Key>,
    /// Looks at siblings and not only inside.
    pub sideways: bool,
    /// Where the elements are that depend on the anchor.
    pub reach: Reach,
    pub keys: Vec<Key>,
}

/// What selectors look at.
#[derive(Debug, Default)]
pub struct Features {
    pub classes: Map<Atom, Effects>,
    pub ids: Map<Rc<str>, Effects>,
    pub attributes: Map<Atom, Effects>,
    pub states: Vec<(u32, Effects)>,
    pub has: Vec<Has>,
}

/// How the parts that are looked at are related to the elements that are styled.
struct Place<'a> {
    reach: Reach,
    keys: &'a [Key],
    /// Inside of `:has` with this number.
    has: Option<u32>,
}

impl Features {
    fn add(&mut self, s: &Selector) {
        let keys = Key::of(&s.parts);
        if s.pseudo_state != 0 {
            self.state(s.pseudo_state, &Place { reach: Reach::Itself, keys: &keys, has: None });
        }
        self.walk(&s.parts, &Place { reach: Reach::Itself, keys: &keys, has: None });
    }

    fn state(&mut self, bits: u32, place: &Place) {
        for bit in (0..32).map(|i| 1 << i).filter(|b| bits & b != 0) {
            let i = self.states.iter().position(|s| s.0 == bit).unwrap_or_else(|| {
                self.states.push((bit, Effects::default()));
                self.states.len() - 1
            });
            place.note(&mut self.states[i].1);
        }
    }

    fn walk(&mut self, parts: &[Part], place: &Place) {
        let mut reach = place.reach;
        for (i, part) in parts.iter().enumerate() {
            let here = Place { reach, ..*place };
            let attribute = |f: &mut Features, names: &[Atom], reach: Reach| {
                let p = Place { reach: reach.then(here.reach), ..here };
                for n in names {
                    p.note(f.attributes.entry(*n).or_default());
                }
            };
            match part {
                Part::Class(c) => here.note(self.classes.entry(*c).or_default()),
                Part::Id(i) => here.note(self.ids.entry(i.clone()).or_default()),
                Part::Attribute { name, .. } => attribute(self, &[name.0, name.1], Reach::Itself),
                Part::State(bits) => self.state(*bits, &here),
                Part::NoState(bits, needed) => self.state(bits | needed, &here),
                Part::Link => attribute(self, &[names::HREF], Reach::Itself),
                Part::Disabled | Part::Enabled => {
                    attribute(self, &[names::DISABLED], Reach::Itself);
                    attribute(self, &[names::DISABLED], Reach::Inside);
                }
                Part::Required | Part::Optional => attribute(self, &[names::REQUIRED], Reach::Itself),
                Part::ReadOnly | Part::ReadWrite => {
                    let all = [names::READONLY, names::DISABLED, names::CONTENTEDITABLE, names::TYPE];
                    attribute(self, &all, Reach::Itself);
                    attribute(self, &all, Reach::Inside);
                }
                Part::Open => attribute(self, &[names::OPEN], Reach::Itself),
                Part::Lang(_) => {
                    attribute(self, &[names::LANG], Reach::Itself);
                    attribute(self, &[names::LANG], Reach::Inside);
                }
                Part::Dir(_) => {
                    attribute(self, &[names::DIR], Reach::Itself);
                    attribute(self, &[names::DIR], Reach::Inside);
                }
                Part::Is(l) | Part::Not(l) => l.iter().for_each(|s| self.walk(&s.parts, &here)),
                Part::Nth(n) => {
                    if let Some(l) = &n.of {
                        let around = Place { reach: Reach::Around.then(here.reach), ..here };
                        l.iter().for_each(|s| self.walk(&s.parts, &around));
                    }
                }
                Part::Has(l) => {
                    // What is written next to it says which elements it can be.
                    let start = parts[..i].iter().rposition(|p| matches!(p, Part::Combinator(_))).map_or(0, |i| i + 1);
                    let anchor = Key::of(&parts[start..]);
                    let sideways = |s: &Selector| {
                        s.parts.iter().any(|p| matches!(p, Part::Combinator(Combinator::Next | Combinator::Subsequent)))
                    };
                    let number = self.has.len() as u32;
                    let sideways = l.iter().any(sideways);
                    self.has.push(Has { anchor, sideways, reach: here.reach, keys: here.keys.to_vec() });
                    let inner = Place { reach: Reach::Itself, keys: &[], has: Some(number) };
                    l.iter().for_each(|s| self.walk(&s.parts, &inner));
                }
                Part::Combinator(c) => {
                    let step = match c {
                        Combinator::Child | Combinator::Descendant => Reach::Inside,
                        Combinator::Next | Combinator::Subsequent => Reach::After,
                    };
                    reach = step.then(reach);
                }
                _ => {}
            }
        }
    }
}

impl Place<'_> {
    fn note(&self, e: &mut Effects) {
        match self.has {
            Some(n) => {
                if !e.has.contains(&n) {
                    e.has.push(n);
                }
            }
            None => e.add(self.reach, self.keys),
        }
    }
}

/// The rules of all sheets.
#[derive(Debug, Default)]
pub struct RuleSet {
    pub entries: Vec<Entry>,
    ids: Map<Rc<str>, Vec<u32>>,
    classes: Map<Atom, Vec<u32>>,
    attributes: Map<Atom, Vec<u32>>,
    types: Map<Atom, Vec<u32>>,
    any: Vec<u32>,
    pub features: Features,
    pub keyframes: Map<Rc<str>, Rc<Keyframes>>,
    pub fonts: Vec<Rc<FontFace>>,
    pub properties: Map<Atom, Rc<Registration>>,
    /// Whether there are rules for elements that have just appeared.
    pub has_starting: bool,
    /// Whether there are rules for selected text.
    pub has_selection: bool,
    /// The media queries met and whether they applied.
    media: Vec<(Media, bool)>,
}

#[derive(Clone, Default)]
struct Surroundings {
    layer: usize,
    containers: Option<Rc<Containers>>,
    scope: Option<Rc<Scope>>,
    starting: bool,
}

struct Layer {
    name: Option<Atom>,
    inner: Vec<usize>,
    rank: u32,
}

struct Builder<'a> {
    set: RuleSet,
    device: &'a Device,
    origin: Origin,
    layers: Vec<Layer>,
}

impl RuleSet {
    pub fn build(sheets: &[(Origin, Rc<Sheet>)], device: &Device) -> RuleSet {
        let layer = Layer { name: None, inner: Vec::new(), rank: 0 };
        let mut b = Builder { set: RuleSet::default(), device, origin: Origin::Browser, layers: vec![layer] };
        for (origin, sheet) in sheets {
            b.origin = *origin;
            b.sheet(sheet, &Surroundings::default(), 0);
        }
        // Inner layers come before what is directly in the outer one.
        let mut next = 0;
        rank(&mut b.layers, 0, &mut next);
        for e in &mut b.set.entries {
            e.layer = b.layers[e.layer as usize].rank;
        }
        b.set.index();
        b.set
    }

    /// Whether other rules apply on another screen.
    pub fn depends_on(&self, device: &Device) -> bool {
        self.media.iter().any(|(m, held)| m.holds(device) != *held)
    }

    fn index(&mut self) {
        for (i, e) in self.entries.iter().enumerate() {
            let i = i as u32;
            let s = e.selector();
            for key in Key::of(&s.parts) {
                match key {
                    Key::Id(id) => self.ids.entry(id).or_default().push(i),
                    Key::Class(c) => self.classes.entry(c).or_default().push(i),
                    Key::Attribute(a) => self.attributes.entry(a).or_default().push(i),
                    Key::Type(t) => self.types.entry(t).or_default().push(i),
                    Key::Any => self.any.push(i),
                }
            }
            self.features.add(s);
            if let Some(scope) = &e.scope {
                // Whether something is in the scope changes everything inside.
                let place = Place { reach: Reach::Inside, keys: &[Key::Any], has: None };
                let itself = Place { reach: Reach::Itself, keys: &[Key::Any], has: None };
                for s in scope.start.iter().chain(&scope.end).flat_map(|l| l.iter()) {
                    self.features.walk(&s.parts, &place);
                    self.features.walk(&s.parts, &itself);
                }
            }
        }
        // States that the built-in style of controls depends on without naming them.
        self.features.states.retain(|s| s.0 != state::VALIDATES);
    }

    /// Calls `f` with the numbers of rules that may apply to an element. The same one can
    /// come more than once.
    pub fn candidates(&self, e: &Element, mut f: impl FnMut(u32)) {
        let mut all = |l: Option<&Vec<u32>>| l.into_iter().flatten().for_each(|i| f(*i));
        if !self.ids.is_empty()
            && let Some(id) = e.id()
        {
            all(self.ids.get(id));
        }
        e.classes.iter().for_each(|c| all(self.classes.get(c)));
        if !self.attributes.is_empty() {
            e.attributes.iter().for_each(|a| all(self.attributes.get(&a.name)));
        }
        all(self.types.get(&e.name));
        all(Some(&self.any));
    }
}

fn rank(layers: &mut [Layer], i: usize, next: &mut u32) {
    for j in layers[i].inner.clone() {
        rank(layers, j, next);
    }
    layers[i].rank = *next;
    *next += 1;
}

impl Builder<'_> {
    fn sheet(&mut self, sheet: &Sheet, around: &Surroundings, depth: u32) {
        if sheet.disabled.get() || !self.applies(&sheet.media.borrow()) || depth > 8 {
            return;
        }
        self.rules(&sheet.rules.borrow(), around, depth);
    }

    fn applies(&mut self, m: &Media) -> bool {
        if m.text.is_empty() {
            return true;
        }
        let holds = m.holds(self.device);
        if !self.set.media.iter().any(|o| o.0.text == m.text) {
            self.set.media.push((m.clone(), holds));
        }
        holds
    }

    fn layer(&mut self, outer: usize, path: Option<&Path>) -> usize {
        let Some(path) = path else { return self.add_layer(outer, None) };
        path.iter().fold(outer, |at, name| {
            let known = self.layers[at].inner.iter().find(|i| self.layers[**i].name == Some(*name));
            known.copied().unwrap_or_else(|| self.add_layer(at, Some(*name)))
        })
    }
    fn add_layer(&mut self, outer: usize, name: Option<Atom>) -> usize {
        self.layers.push(Layer { name, inner: Vec::new(), rank: 0 });
        let new = self.layers.len() - 1;
        self.layers[outer].inner.push(new);
        new
    }

    fn rules(&mut self, rules: &[Rule], around: &Surroundings, depth: u32) {
        for rule in rules {
            match &rule.kind {
                RuleKind::Style { selectors, block, rules } => {
                    if !block.is_empty() {
                        let has_important =
                            block.declarations.iter().any(|d| d.important) || block.custom.iter().any(|c| c.important);
                        self.set.has_starting |= around.starting;
                        for at in 0..selectors.len() {
                            self.set.has_selection |= selectors[at].pseudo == Some(Pseudo::Selection);
                            self.set.entries.push(Entry {
                                list: selectors.clone(),
                                at,
                                block: block.clone(),
                                origin: self.origin,
                                layer: around.layer as u32,
                                containers: around.containers.clone(),
                                scope: around.scope.clone(),
                                starting: around.starting,
                                has_important,
                            });
                        }
                    }
                    self.rules(rules, around, depth);
                }
                RuleKind::Media(m, l) => {
                    if self.applies(m) {
                        self.rules(l, around, depth);
                    }
                }
                RuleKind::Supports(holds, l) => {
                    if *holds {
                        self.rules(l, around, depth);
                    }
                }
                RuleKind::Container(q, l) => {
                    let containers = Containers { query: q.clone(), outer: around.containers.clone() };
                    let inner = Surroundings { containers: Some(Rc::new(containers)), ..around.clone() };
                    self.rules(l, &inner, depth);
                }
                RuleKind::Layer(path, l) => {
                    let layer = self.layer(around.layer, path.as_ref());
                    self.rules(l, &Surroundings { layer, ..around.clone() }, depth);
                }
                RuleKind::LayerOrder(l) => {
                    for path in l {
                        self.layer(around.layer, Some(path));
                    }
                }
                RuleKind::Scope(s, l) => {
                    self.rules(l, &Surroundings { scope: Some(s.clone()), ..around.clone() }, depth);
                }
                RuleKind::StartingStyle(l) => {
                    self.rules(l, &Surroundings { starting: true, ..around.clone() }, depth);
                }
                RuleKind::Import(i) => {
                    let layer = match &i.layer {
                        Some(path) => self.layer(around.layer, path.as_ref()),
                        None => around.layer,
                    };
                    if i.supported
                        && self.applies(&i.media)
                        && let Some(s) = i.sheet.get()
                    {
                        self.sheet(s, &Surroundings { layer, ..around.clone() }, depth + 1);
                    }
                }
                RuleKind::Keyframes(k) => {
                    self.set.keyframes.insert(k.name.clone(), k.clone());
                }
                RuleKind::FontFace(f) => self.set.fonts.push(f.clone()),
                RuleKind::Property(r) => {
                    self.set.properties.insert(r.name, r.clone());
                }
            }
        }
    }
}

/// The closest scope around an element and how far away it is.
pub fn find_scope(
    scope: &Scope,
    doc: &Document,
    node: NodeId,
    matches: &dyn Fn(&List, NodeId, Option<NodeId>) -> bool,
) -> Vec<(NodeId, u32)> {
    let mut out = Vec::new();
    let mut at = Some(node);
    let mut distance = 0;
    while let Some(n) = at {
        let parent = doc.parent_element(n);
        let starts = match &scope.start {
            Some(l) => matches(l, n, None),
            None => parent.is_none(),
        };
        if starts {
            // Nothing between may end it.
            let ended = scope.end.as_ref().is_some_and(|end| {
                let mut m = Some(node);
                while let Some(e) = m {
                    if matches(end, e, Some(n)) {
                        return true;
                    }
                    m = if e == n { None } else { doc.parent_element(e) };
                }
                false
            });
            if !ended {
                out.push((n, distance));
            }
        }
        distance += 1;
        at = parent;
    }
    out
}
