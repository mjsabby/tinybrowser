//! Counters and quotes, which depend on everything before them in the document.

use crate::tree::Part;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tb_css::properties::Style;
use tb_css::selector::Pseudo;
use tb_css::styler::Styler;
use tb_css::types::text::{Content, ContentItem, CounterStyle, ListStyle, Quotes};
use tb_css::types::{Display, paint::Image};
use tb_dom::{Document, NodeId, names};

/// The texts that were made from counters and quotes.
#[derive(Default)]
pub struct Generated {
    texts: HashMap<(NodeId, Part, u8), String>,
    /// Asked for by those that have no text yet.
    used: std::cell::Cell<bool>,
}

struct Counter {
    name: Rc<str>,
    value: i32,
    /// Depth of the element that made it.
    depth: usize,
}

impl Generated {
    pub fn is_used(&self) -> bool {
        self.used.get()
    }
    pub fn text(&self, node: NodeId, part: Part, item: usize) -> String {
        self.used.set(true);
        self.texts.get(&(node, part, item as u8)).cloned().unwrap_or_default()
    }

    /// Goes through the document and returns the elements for which something changed.
    pub fn compute(&mut self, doc: &Document, styler: &Styler) -> HashSet<NodeId> {
        let mut walk = Walk { doc, styler, counters: Vec::new(), quotes: 0, out: HashMap::new() };
        // Elements with their depth; `true` for the way back.
        let mut stack: Vec<(NodeId, usize, bool)> = doc.document_element().map(|e| (e, 1, false)).into_iter().collect();
        while let Some((node, depth, leaving)) = stack.pop() {
            if leaving {
                walk.pseudo(node, Pseudo::After, Part::After, depth + 1);
                walk.counters.retain(|c| c.depth <= depth);
                continue;
            }
            let Some(style) = styler.style(node) else { continue };
            if style.boxes.display == Display::None {
                continue;
            }
            // Counters of earlier siblings go on, those inside of them do not.
            walk.counters.retain(|c| c.depth <= depth);
            walk.element(node, style, depth);
            walk.pseudo(node, Pseudo::Before, Part::Before, depth + 1);
            stack.push((node, depth, true));
            let first = stack.len();
            stack.extend(doc.element_children(node).map(|c| (c, depth + 1, false)));
            stack[first..].reverse();
        }
        let new = walk.out;
        let mut changed: HashSet<NodeId> = HashSet::new();
        changed.extend(new.iter().filter(|(k, v)| self.texts.get(k) != Some(v)).map(|(k, _)| k.0));
        changed.extend(self.texts.keys().filter(|k| !new.contains_key(k)).map(|k| k.0));
        self.texts = new;
        changed
    }
}

struct Walk<'a> {
    doc: &'a Document,
    styler: &'a Styler,
    counters: Vec<Counter>,
    quotes: usize,
    out: HashMap<(NodeId, Part, u8), String>,
}

impl Walk<'_> {
    fn reset(&mut self, name: &Rc<str>, value: i32, depth: usize) {
        // A sibling's counter of the same name is replaced.
        let own = |c: &Counter| c.name == *name && c.depth == depth;
        self.counters.retain(|c| !own(c));
        self.counters.push(Counter { name: name.clone(), value, depth });
    }
    fn change(&mut self, name: &Rc<str>, depth: usize, f: impl Fn(i32) -> i32) {
        match self.counters.iter_mut().rev().find(|c| c.name == *name) {
            Some(c) => c.value = f(c.value),
            None => self.reset(name, f(0), depth),
        }
    }
    fn styles(&mut self, s: &Style, depth: usize, list: Option<i32>) {
        let b = &s.boxes;
        for (n, v) in b.counter_reset.0.iter() {
            self.reset(n, *v, depth);
        }
        let mut explicit = false;
        for (n, v) in b.counter_increment.0.iter() {
            explicit |= &**n == "list-item";
            self.change(n, depth, |x| x.saturating_add(*v));
        }
        if let Some(by) = list
            && !explicit
        {
            self.change(&"list-item".into(), depth, |x| x.saturating_add(by));
        }
        for (n, v) in b.counter_set.0.iter() {
            self.change(n, depth, |_| *v);
        }
    }

    fn element(&mut self, node: NodeId, s: &Style, depth: usize) {
        let e = self.doc.element(node);
        let number = |n| e.and_then(|e| e.attribute(n)).and_then(|v| v.trim().parse::<i32>().ok());
        let name = e.map_or(names::EMPTY, |e| e.name);
        let is_item = s.boxes.display == Display::ListItem;
        let mut by = 1;
        if is_item && let Some(list) = self.doc.parent_element(node) {
            let reversed = self.doc.has_attribute(list, names::REVERSED);
            by = if reversed { -1 } else { 1 };
        }
        self.styles(s, depth, is_item.then_some(by));
        if name == names::OL {
            let start = number(names::START).unwrap_or_else(|| {
                if !self.doc.has_attribute(node, names::REVERSED) {
                    return 1;
                }
                self.doc
                    .element_children(node)
                    .filter(|c| self.doc.element(*c).is_some_and(|e| e.name == names::LI))
                    .count() as i32
            });
            let before = if self.doc.has_attribute(node, names::REVERSED) { start + 1 } else { start - 1 };
            self.reset(&"list-item".into(), before, depth);
        }
        if is_item {
            if name == names::LI
                && let Some(v) = number(names::VALUE)
            {
                self.change(&"list-item".into(), depth, |_| v);
            }
            if s.text.list_image == Image::None
                && let ListStyle::Counter(c) = &s.text.list_type
                && !c.suffix().is_empty()
                && c.suffix() != " "
            {
                let text = format!("{}{}", c.format(self.value("list-item")), c.suffix());
                self.out.insert((node, Part::Marker, 0), text);
            }
            if let Some(m) = self.styler.generated(node, Pseudo::Marker) {
                self.content(node, Part::Marker, &m.clone());
            }
        }
    }

    fn value(&self, name: &str) -> i32 {
        self.counters.iter().rev().find(|c| *c.name == *name).map_or(0, |c| c.value)
    }

    fn pseudo(&mut self, node: NodeId, pseudo: Pseudo, part: Part, depth: usize) {
        let Some(s) = self.styler.generated(node, pseudo).cloned() else { return };
        self.styles(&s, depth, None);
        self.content(node, part, &s);
    }

    fn content(&mut self, node: NodeId, part: Part, s: &Style) {
        let Content::Items(items) = &s.boxes.content else { return };
        for (i, item) in items.iter().enumerate() {
            let text = match item {
                ContentItem::Counter(name, None, style) => style.format(self.value(name)),
                ContentItem::Counter(name, Some(between), style) => {
                    let all = self.counters.iter().filter(|c| c.name == *name);
                    let all: Vec<String> = all.map(|c| style.format(c.value)).collect();
                    if all.is_empty() { CounterStyle::format(*style, 0) } else { all.join(between) }
                }
                ContentItem::OpenQuote => {
                    self.quotes += 1;
                    quote(&s.text.quotes, self.quotes - 1, true)
                }
                ContentItem::CloseQuote => {
                    self.quotes = self.quotes.saturating_sub(1);
                    quote(&s.text.quotes, self.quotes, false)
                }
                ContentItem::NoOpenQuote => {
                    self.quotes += 1;
                    continue;
                }
                ContentItem::NoCloseQuote => {
                    self.quotes = self.quotes.saturating_sub(1);
                    continue;
                }
                ContentItem::Text(_) | ContentItem::Image(_) => continue,
            };
            self.out.insert((node, part, i as u8), text);
        }
    }
}

fn quote(q: &Quotes, level: usize, open: bool) -> String {
    match q {
        Quotes::Auto => match (level, open) {
            (0, true) => "\u{201c}".into(),
            (0, false) => "\u{201d}".into(),
            (_, true) => "\u{2018}".into(),
            (_, false) => "\u{2019}".into(),
        },
        Quotes::List(l) if l.is_empty() => String::new(),
        Quotes::List(l) => {
            let p = &l[level.min(l.len() - 1)];
            if open { p.0.to_string() } else { p.1.to_string() }
        }
    }
}
