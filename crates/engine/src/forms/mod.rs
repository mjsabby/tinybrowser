//! Controls of forms: their values, which of them can be entered, and whether they are valid.

pub(crate) mod dates;
pub(crate) mod edit;
pub(crate) mod look;

use dates::Dates;
use edit::Edit;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tb_css::selector::is_disabled;
use tb_css::styler::Damage;
use tb_dom::{Atom, Document, Element, Namespace, NodeId, names, state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Search,
    Tel,
    Url,
    Email,
    Password,
    Number,
    Range,
    Color,
    Date,
    Time,
    DateTime,
    Month,
    Week,
    Checkbox,
    Radio,
    File,
    Hidden,
    Button,
    Submit,
    Reset,
    Image,
    Area,
    Select,
}

const TYPES: &[(&str, Kind)] = &[
    ("text", Kind::Text),
    ("search", Kind::Search),
    ("tel", Kind::Tel),
    ("url", Kind::Url),
    ("email", Kind::Email),
    ("password", Kind::Password),
    ("number", Kind::Number),
    ("range", Kind::Range),
    ("color", Kind::Color),
    ("date", Kind::Date),
    ("time", Kind::Time),
    ("datetime-local", Kind::DateTime),
    ("month", Kind::Month),
    ("week", Kind::Week),
    ("checkbox", Kind::Checkbox),
    ("radio", Kind::Radio),
    ("file", Kind::File),
    ("hidden", Kind::Hidden),
    ("button", Kind::Button),
    ("submit", Kind::Submit),
    ("reset", Kind::Reset),
    ("image", Kind::Image),
];

impl Kind {
    pub fn of(doc: &Document, node: NodeId) -> Option<Kind> {
        Kind::of_element(doc.element(node)?)
    }
    pub fn of_element(e: &Element) -> Option<Kind> {
        if e.namespace != Namespace::Html {
            return None;
        }
        match e.name {
            names::TEXTAREA => Some(Kind::Area),
            names::SELECT => Some(Kind::Select),
            names::INPUT => {
                let t = e.attribute(names::TYPE).map_or("", |t| &**t);
                Some(TYPES.iter().find(|k| k.0.eq_ignore_ascii_case(t)).map_or(Kind::Text, |k| k.1))
            }
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Area => "textarea",
            Kind::Select => "select",
            k => TYPES.iter().find(|t| t.1 == k).map_or("text", |t| t.0),
        }
    }
    /// Whether characters are entered one after the other.
    pub fn is_text(self) -> bool {
        use Kind::*;
        matches!(self, Text | Search | Tel | Url | Email | Password | Number | Area)
    }
    pub fn is_date(self) -> bool {
        matches!(self, Kind::Date | Kind::Time | Kind::DateTime | Kind::Month | Kind::Week)
    }
    pub fn is_button(self) -> bool {
        matches!(self, Kind::Button | Kind::Submit | Kind::Reset | Kind::Image)
    }
    pub fn is_check(self) -> bool {
        matches!(self, Kind::Checkbox | Kind::Radio)
    }
    /// Whether the value is kept apart from the attribute.
    fn has_value(self) -> bool {
        use Kind::*;
        self.is_text() || self.is_date() || matches!(self, Range | Color)
    }
}

/// A file that the user has chosen, or that a script has made.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub name: String,
    /// Such as `text/csv`.
    pub kind: String,
    pub bytes: Rc<[u8]>,
    /// Milliseconds since 1970.
    pub modified: f64,
}

impl File {
    /// Reads a file that the user has chosen.
    pub fn read(path: &std::path::Path) -> std::io::Result<File> {
        let bytes: Rc<[u8]> = std::fs::read(path)?.into();
        let modified = path.metadata()?.modified()?;
        let modified = modified.duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(File { kind: tb_net::mime::of_path(&name).to_string(), name, bytes, modified })
    }
}

#[derive(Default)]
pub(crate) struct Control {
    /// The value once it is not that of the document any more.
    value: Option<Rc<str>>,
    pub edit: Edit,
    pub dates: Dates,
    pub files: Vec<File>,
    pub custom_error: String,
    /// The user has left the control or has tried to send the form.
    touched: bool,
    /// What the user has typed is no number or date.
    bad: bool,
    /// How far the text or the options are scrolled.
    pub scroll: (f32, f32),
    /// Options that have been seen already.
    known: HashSet<NodeId>,
    /// The option that the keyboard moves from, in lists.
    pub active: Option<NodeId>,
    blocks: RefCell<Vec<look::Laid>>,
}

/// What a form sends.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entry {
    Text(String),
    File(File),
}

#[derive(Default)]
pub(crate) struct Forms {
    controls: HashMap<NodeId, Control>,
    /// Checkboxes, radio buttons and options whose state has been changed.
    changed: HashSet<NodeId>,
    /// Forms whose validity has to be found out again.
    stale: HashSet<NodeId>,
    /// Select elements whose options have been changed.
    touched: HashSet<NodeId>,
    groups: RefCell<Groups>,
}

/// Radio buttons that belong together, for one state of the document.
#[derive(Default)]
struct Groups {
    version: u64,
    root: Option<NodeId>,
    /// By the form and the name.
    all: HashMap<(Option<NodeId>, Rc<str>), Group>,
}

#[derive(Clone, Default)]
struct Group {
    nodes: Rc<[NodeId]>,
    is_required: bool,
}

pub(crate) mod flaw {
    pub const VALUE_MISSING: u16 = 1;
    pub const TYPE_MISMATCH: u16 = 2;
    pub const PATTERN_MISMATCH: u16 = 4;
    pub const TOO_LONG: u16 = 8;
    pub const TOO_SHORT: u16 = 16;
    pub const RANGE_UNDERFLOW: u16 = 32;
    pub const RANGE_OVERFLOW: u16 = 64;
    pub const STEP_MISMATCH: u16 = 128;
    pub const BAD_INPUT: u16 = 256;
    pub const CUSTOM: u16 = 512;
}

/// Reads a number as HTML writes it.
pub(crate) fn number(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let start = usize::from(b.first() == Some(&b'-'));
    let ok = b.get(start).is_some_and(|c| c.is_ascii_digit() || *c == b'.') && !s.ends_with('.');
    let known = |c: &u8| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-');
    if !ok || !b.iter().all(known) { None } else { s.parse::<f64>().ok().filter(|v| v.is_finite()) }
}

/// Writes a number as scripts do.
pub(crate) fn write_number(v: f64) -> String {
    tb_js::numconv::number_to_string(v)
}

fn is_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s.bytes().skip(1).all(|c| c.is_ascii_hexdigit())
}

fn attribute(doc: &Document, node: NodeId, name: Atom) -> &str {
    doc.attribute(node, name).map_or("", |v| v)
}

/// Options in a list, also those in groups.
pub(crate) fn options(doc: &Document, select: NodeId) -> Vec<NodeId> {
    let is = |n: &NodeId| doc.is_element(*n, names::OPTION);
    let mut out = Vec::new();
    for n in doc.element_children(select) {
        if is(&n) {
            out.push(n);
        } else if doc.is_element(n, names::OPTGROUP) {
            out.extend(doc.element_children(n).filter(is));
        }
    }
    out
}

pub(crate) fn select_of(doc: &Document, option: NodeId) -> Option<NodeId> {
    doc.ancestors(option).take(2).find(|n| doc.is_element(*n, names::SELECT))
}

/// Text without needless white space.
pub(crate) fn squash(s: &str) -> String {
    s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn option_text(doc: &Document, option: NodeId) -> String {
    squash(&doc.text_content(option))
}

pub(crate) fn option_label(doc: &Document, option: NodeId) -> String {
    match doc.attribute(option, Atom::new("label")) {
        Some(l) if !l.is_empty() => l.to_string(),
        _ => option_text(doc, option),
    }
}

pub(crate) fn option_value(doc: &Document, option: NodeId) -> String {
    doc.attribute(option, names::VALUE).map_or_else(|| option_text(doc, option), |v| v.to_string())
}

pub(crate) fn is_multiple(doc: &Document, select: NodeId) -> bool {
    doc.has_attribute(select, names::MULTIPLE)
}

/// How many rows a list shows at once; one means that it opens a list.
pub(crate) fn rows(doc: &Document, select: NodeId) -> usize {
    let size = attribute(doc, select, names::SIZE).trim().parse::<usize>().unwrap_or(0);
    match size {
        0 if is_multiple(doc, select) => 4,
        0 => 1,
        n => n,
    }
}

/// The form that a control belongs to.
pub(crate) fn form_of(doc: &Document, node: NodeId) -> Option<NodeId> {
    let e = doc.element(node)?;
    if let Some(id) = e.attribute(names::FORM) {
        return doc.by_id(id).filter(|f| doc.is_element(*f, names::FORM));
    }
    if e.name == names::OPTION {
        return form_of(doc, select_of(doc, node)?);
    }
    doc.ancestors(node).find(|n| doc.is_element(*n, names::FORM))
}

/// All controls of a form in the order of the document.
pub(crate) fn controls_of(doc: &Document, form: NodeId) -> Vec<NodeId> {
    let is_control = |n: &NodeId| {
        let Some(e) = doc.element(*n).filter(|e| e.namespace == Namespace::Html) else { return false };
        use names::*;
        matches!(e.name, INPUT | SELECT | TEXTAREA | BUTTON | OUTPUT | FIELDSET | OBJECT)
    };
    doc.descendants(doc.root_of(form)).filter(is_control).filter(|n| form_of(doc, *n) == Some(form)).collect()
}

impl Forms {
    pub fn get(&self, node: NodeId) -> Option<&Control> {
        self.controls.get(&node)
    }
    pub fn control(&mut self, node: NodeId) -> &mut Control {
        self.controls.entry(node).or_default()
    }
    pub fn remove(&mut self, node: NodeId) {
        self.controls.remove(&node);
        self.changed.remove(&node);
        self.stale.remove(&node);
        self.touched.remove(&node);
    }

    // ---- changes of the document -----------------------------------------------------------

    pub fn inserted(&mut self, doc: &mut Document, node: NodeId) {
        match Kind::of(doc, node) {
            Some(k) if k.is_check() => {
                if !self.changed.contains(&node) {
                    doc.set_state(node, state::CHECKED, doc.has_attribute(node, names::CHECKED));
                }
                if doc.has_state(node, state::CHECKED) {
                    self.uncheck_others(doc, node);
                }
            }
            Some(Kind::Select) => self.options_changed(doc, node),
            _ => {}
        }
        self.refresh(doc, node);
    }

    /// The text of a `textarea` is another one.
    pub fn default_changed(&mut self, doc: &mut Document, node: NodeId) {
        self.refresh(doc, node);
    }

    pub fn options_changed(&mut self, doc: &mut Document, select: NodeId) {
        let all = options(doc, select);
        let single = !is_multiple(doc, select);
        let mut last = None;
        for &o in &all {
            let is_new = self.control(select).known.insert(o);
            if is_new && !self.changed.contains(&o) && doc.has_attribute(o, names::SELECTED) {
                doc.set_state(o, state::CHECKED, true);
                last = Some(o);
            }
        }
        self.control(select).known = all.iter().copied().collect();
        if single {
            let chosen = last.or_else(|| all.iter().copied().rfind(|o| doc.has_state(*o, state::CHECKED)));
            let first = || all.iter().copied().find(|o| !is_disabled(doc, *o));
            let chosen = chosen.or_else(|| if rows(doc, select) == 1 { first() } else { None });
            for o in all {
                doc.set_state(o, state::CHECKED, Some(o) == chosen);
            }
        }
        self.refresh(doc, select);
    }

    /// Returns what has to be done for an element whose attribute has changed.
    pub fn attribute_changed(&mut self, doc: &mut Document, node: NodeId, name: Atom) -> Option<(NodeId, Damage)> {
        let Some(k) = Kind::of(doc, node) else {
            // An option.
            let select = select_of(doc, node)?;
            if name == names::SELECTED && !self.changed.contains(&node) {
                let on = doc.has_attribute(node, names::SELECTED);
                self.set_selected(doc, node, on);
                self.changed.remove(&node);
            }
            self.touched.insert(select);
            return Some((select, Damage::Boxes));
        };
        match name {
            names::TYPE => {
                // The value goes with it if both kinds have one.
                if let Some(c) = self.controls.get_mut(&node) {
                    c.value = c.value.take().filter(|_| k.has_value()).map(|v| sanitize(doc, node, k, &v).into());
                    (c.edit, c.dates) = Default::default();
                }
            }
            names::CHECKED if k.is_check() && !self.changed.contains(&node) => {
                let on = doc.has_attribute(node, names::CHECKED);
                doc.set_state(node, state::CHECKED, on);
                if on {
                    self.uncheck_others(doc, node);
                }
            }
            names::NAME if k == Kind::Radio && doc.has_state(node, state::CHECKED) => self.uncheck_others(doc, node),
            names::MULTIPLE | names::SIZE if k == Kind::Select => self.options_changed(doc, node),
            _ => {}
        }
        self.refresh(doc, node);
        match name {
            names::TYPE | names::MULTIPLE | names::SIZE => Some((node, Damage::Boxes)),
            names::VALUE if k.is_button() => Some((node, Damage::Boxes)),
            names::ROWS | names::COLS => Some((node, Damage::Layout)),
            _ => Some((node, Damage::Paint)),
        }
    }

    pub fn progress_changed(&mut self, doc: &mut Document, node: NodeId) {
        let unknown = !doc.has_attribute(node, names::VALUE);
        doc.set_state(node, state::INDETERMINATE, unknown);
    }

    /// Fonts have changed: all texts are measured again.
    pub fn forget_texts(&self) {
        for c in self.controls.values() {
            c.blocks.borrow_mut().clear();
        }
    }

    // ---- values ----------------------------------------------------------------------------

    /// The value that the document gives a control.
    fn default_value(&self, doc: &Document, node: NodeId, k: Kind) -> String {
        match k {
            Kind::Area => {
                let t = doc.text_content(node);
                if t.contains('\r') { t.replace("\r\n", "\n").replace('\r', "\n") } else { t }
            }
            k => sanitize(doc, node, k, attribute(doc, node, names::VALUE)),
        }
    }

    pub fn value(&self, doc: &Document, node: NodeId) -> String {
        let Some(k) = Kind::of(doc, node) else { return String::new() };
        let own = self.controls.get(&node);
        match k {
            Kind::Select => {
                let chosen = options(doc, node).into_iter().find(|o| doc.has_state(*o, state::CHECKED));
                chosen.map_or(String::new(), |o| option_value(doc, o))
            }
            Kind::File => {
                let first = own.and_then(|c| c.files.first());
                first.map_or(String::new(), |f| format!("C:\\fakepath\\{}", f.name))
            }
            Kind::Checkbox | Kind::Radio => {
                doc.attribute(node, names::VALUE).map_or_else(|| "on".to_string(), |v| v.to_string())
            }
            k if k.has_value() => match own.and_then(|c| c.value.as_ref()) {
                Some(v) => v.to_string(),
                None => self.default_value(doc, node, k),
            },
            _ => attribute(doc, node, names::VALUE).to_string(),
        }
    }

    /// Sets the value of a control as scripts do. Returns whether it is another one now.
    pub fn set_value(&mut self, doc: &mut Document, node: NodeId, value: &str) -> bool {
        let Some(k) = Kind::of(doc, node) else { return false };
        match k {
            Kind::Select => {
                let all = options(doc, node);
                let hit = all.iter().copied().find(|o| option_value(doc, *o) == value);
                for o in all {
                    self.changed.insert(o);
                    doc.set_state(o, state::CHECKED, Some(o) == hit);
                }
            }
            Kind::File => {
                if value.is_empty() {
                    self.control(node).files.clear();
                }
            }
            k if k.has_value() => {
                let old = self.value(doc, node);
                let new = sanitize(doc, node, k, value);
                let c = self.control(node);
                c.value = Some(new[..].into());
                c.bad = false;
                if old == new {
                    return false;
                }
                c.dates = Dates::default();
                c.edit = Edit::at(new.len());
                c.scroll = (0.0, 0.0);
            }
            _ => {
                doc.set_attribute(node, names::VALUE, value);
                return true;
            }
        }
        self.refresh(doc, node);
        true
    }

    /// Takes what the user has entered, as it is.
    pub fn enter(&mut self, doc: &mut Document, node: NodeId, value: &str) {
        let k = Kind::of(doc, node);
        let bad = k == Some(Kind::Number) && !value.is_empty() && number(value).is_none();
        let c = self.control(node);
        c.value = Some(value.into());
        c.bad = bad;
        self.refresh(doc, node);
    }

    /// The value for scripts: that of a field for numbers is empty as long as it is none.
    pub fn clean_value(&self, doc: &Document, node: NodeId) -> String {
        let v = self.value(doc, node);
        if self.controls.get(&node).is_some_and(|c| c.bad) { String::new() } else { v }
    }

    /// Tells that the user has entered something that is no value.
    pub fn set_bad(&mut self, doc: &mut Document, node: NodeId, bad: bool) {
        self.control(node).bad = bad;
        self.refresh(doc, node);
    }

    pub fn set_files(&mut self, doc: &mut Document, node: NodeId, files: Vec<File>) {
        self.control(node).files = files;
        self.refresh(doc, node);
    }

    // ---- choices ---------------------------------------------------------------------------

    /// Radio buttons that belong together.
    pub fn group(&self, doc: &Document, node: NodeId) -> Rc<[NodeId]> {
        self.whole_group(doc, node).nodes
    }

    fn whole_group(&self, doc: &Document, node: NodeId) -> Group {
        let is_required = |n: NodeId| doc.has_attribute(n, names::REQUIRED);
        let key = |n: NodeId| {
            let name = doc.attribute(n, names::NAME).filter(|n| !n.is_empty())?;
            Some((form_of(doc, n), name.clone()))
        };
        let Some(own) = key(node) else { return Group { nodes: [node].into(), is_required: is_required(node) } };
        let mut groups = self.groups.borrow_mut();
        let root = Some(doc.root_of(node));
        if (groups.version, groups.root) != (doc.version, root) {
            let mut lists: HashMap<_, Vec<NodeId>> = HashMap::new();
            for n in root.into_iter().flat_map(|r| doc.descendants(r)) {
                if Kind::of(doc, n) == Some(Kind::Radio)
                    && let Some(k) = key(n)
                {
                    lists.entry(k).or_default().push(n);
                }
            }
            let group = |l: Vec<NodeId>| Group { is_required: l.iter().any(|n| is_required(*n)), nodes: l.into() };
            let all = lists.into_iter().map(|(k, l)| (k, group(l))).collect();
            *groups = Groups { version: doc.version, root, all };
        }
        groups.all.get(&own).cloned().unwrap_or_default()
    }

    fn uncheck_others(&mut self, doc: &mut Document, node: NodeId) {
        if Kind::of(doc, node) == Some(Kind::Radio) {
            for &n in self.group(doc, node).iter() {
                if n != node {
                    doc.set_state(n, state::CHECKED, false);
                }
            }
        }
    }

    pub fn set_checked(&mut self, doc: &mut Document, node: NodeId, on: bool) {
        self.changed.insert(node);
        doc.set_state(node, state::CHECKED, on);
        if on {
            self.uncheck_others(doc, node);
        }
        let is_radio = Kind::of(doc, node) == Some(Kind::Radio);
        let all = if is_radio { self.group(doc, node) } else { [node].into() };
        for n in all.iter() {
            self.refresh(doc, *n);
        }
    }

    /// Chooses an option or takes it back.
    pub fn set_selected(&mut self, doc: &mut Document, option: NodeId, on: bool) {
        self.changed.insert(option);
        doc.set_state(option, state::CHECKED, on);
        let Some(select) = select_of(doc, option) else { return };
        if !is_multiple(doc, select) {
            let all = options(doc, select);
            if on {
                for o in all.into_iter().filter(|o| *o != option) {
                    doc.set_state(o, state::CHECKED, false);
                }
            } else if rows(doc, select) == 1
                && !all.iter().any(|o| doc.has_state(*o, state::CHECKED))
                && let Some(first) = all.iter().copied().find(|o| !is_disabled(doc, *o))
            {
                doc.set_state(first, state::CHECKED, true);
            }
        }
        self.refresh(doc, select);
    }

    /// Everything as the document says.
    pub fn reset(&mut self, doc: &mut Document, form: NodeId) {
        for n in controls_of(doc, form) {
            let Some(k) = Kind::of(doc, n) else { continue };
            if k == Kind::Select {
                for o in options(doc, n) {
                    self.changed.remove(&o);
                    doc.set_state(o, state::CHECKED, false);
                }
                self.control(n).known.clear();
                self.options_changed(doc, n);
            } else if k.is_check() {
                self.changed.remove(&n);
                let on = doc.has_attribute(n, names::CHECKED);
                doc.set_state(n, state::CHECKED, on);
            }
            if let Some(c) = self.controls.get_mut(&n) {
                (c.value, c.touched, c.bad) = (None, false, false);
                (c.edit, c.dates) = Default::default();
                c.files.clear();
            }
            doc.set_state(n, state::USER_INVALID, false);
            self.refresh(doc, n);
        }
    }

    /// What a form consists of when it is sent.
    pub fn entries(&self, doc: &Document, form: NodeId, submitter: Option<NodeId>) -> Vec<(String, Entry)> {
        let mut out = Vec::new();
        for n in controls_of(doc, form) {
            let name = attribute(doc, n, names::NAME).to_string();
            if name.is_empty() || is_disabled(doc, n) || doc.ancestors(n).any(|a| doc.is_element(a, names::DATALIST)) {
                continue;
            }
            let Some(k) = Kind::of(doc, n) else {
                if doc.is_element(n, names::BUTTON) && submitter == Some(n) {
                    out.push((name, Entry::Text(attribute(doc, n, names::VALUE).to_string())));
                }
                continue;
            };
            match k {
                Kind::Select => {
                    for o in options(doc, n) {
                        if doc.has_state(o, state::CHECKED) && !is_disabled(doc, o) {
                            out.push((name.clone(), Entry::Text(option_value(doc, o))));
                        }
                    }
                }
                Kind::File => {
                    let files = self.controls.get(&n).map_or(&[][..], |c| &c.files);
                    if files.is_empty() {
                        let kind = "application/octet-stream".to_string();
                        let none = File { name: String::new(), kind, bytes: [].into(), modified: 0.0 };
                        out.push((name, Entry::File(none)));
                    } else {
                        out.extend(files.iter().map(|f| (name.clone(), Entry::File(f.clone()))));
                    }
                }
                k if k.is_check() && !doc.has_state(n, state::CHECKED) => {}
                k if k.is_button() && submitter != Some(n) => {}
                _ => out.push((name, Entry::Text(self.clean_value(doc, n)))),
            }
        }
        out
    }

    /// Gives a copy of an element the state of the original.
    pub fn copy(&mut self, doc: &mut Document, from: NodeId, to: NodeId) {
        if let Some(c) = self.controls.get(&from)
            && (c.value.is_some() || !c.files.is_empty())
        {
            let copy = Control { value: c.value.clone(), files: c.files.clone(), ..Control::default() };
            self.controls.insert(to, copy);
        }
        if self.changed.contains(&from) {
            self.changed.insert(to);
        }
        if self.changed.contains(&from) || Kind::of(doc, from).is_some_and(Kind::is_check) {
            let on = doc.has_state(from, state::CHECKED);
            doc.set_state(to, state::CHECKED, on);
        }
    }

    /// Brings a control outside of the document up to date, of whose changes nobody tells.
    pub fn sync(&mut self, doc: &mut Document, node: NodeId) {
        if doc.node(node).connected {
            return;
        }
        match Kind::of(doc, node) {
            Some(Kind::Select) => self.options_changed(doc, node),
            Some(k) if k.is_check() && !self.changed.contains(&node) => {
                let on = doc.has_attribute(node, names::CHECKED);
                doc.set_state(node, state::CHECKED, on);
            }
            _ => {}
        }
    }

    /// Chooses one option of a list or none.
    pub fn select_only(&mut self, doc: &mut Document, select: NodeId, index: Option<usize>) {
        for (i, o) in options(doc, select).into_iter().enumerate() {
            self.changed.insert(o);
            doc.set_state(o, state::CHECKED, Some(i) == index);
        }
        self.refresh(doc, select);
    }

    // ---- validity --------------------------------------------------------------------------

    /// Whether a control can be invalid at all.
    pub fn validates(&self, doc: &Document, node: NodeId) -> bool {
        let Some(e) = doc.element(node) else { return false };
        let fits = match Kind::of_element(e) {
            Some(k) => !matches!(k, Kind::Hidden | Kind::Reset | Kind::Button) && !e.has_attribute(names::READONLY),
            None => {
                let is_submit = || !matches!(attribute(doc, node, names::TYPE), "button" | "reset");
                e.is_html(names::BUTTON) && is_submit()
            }
        };
        fits && !is_disabled(doc, node) && !doc.ancestors(node).any(|a| doc.is_element(a, names::DATALIST))
    }

    /// What is wrong with the value of a control.
    pub fn flaws(&self, doc: &Document, node: NodeId) -> u16 {
        use flaw::*;
        let own = self.controls.get(&node);
        let mut out = 0;
        if own.is_some_and(|c| !c.custom_error.is_empty()) {
            out |= CUSTOM;
        }
        let Some(k) = Kind::of(doc, node) else { return out };
        if own.is_some_and(|c| c.bad) {
            return out | BAD_INPUT;
        }
        let is_required = doc.has_attribute(node, names::REQUIRED);
        let checked = |n: NodeId| doc.has_state(n, state::CHECKED);
        match k {
            Kind::Checkbox if is_required && !checked(node) => return out | VALUE_MISSING,
            Kind::Radio => {
                let group = self.whole_group(doc, node);
                let is_missing = group.is_required && !group.nodes.iter().any(|n| checked(*n));
                return if is_missing { out | VALUE_MISSING } else { out };
            }
            Kind::File if is_required && own.is_none_or(|c| c.files.is_empty()) => return out | VALUE_MISSING,
            Kind::Checkbox | Kind::File => return out,
            k if k.is_button() || k == Kind::Hidden => return out,
            _ => {}
        }
        let value = self.value(doc, node);
        if value.is_empty() {
            let can = !matches!(k, Kind::Range | Kind::Color);
            return if is_required && can { out | VALUE_MISSING } else { out };
        }
        let one_by_one = |f: &dyn Fn(&str) -> bool| {
            if k == Kind::Email && doc.has_attribute(node, names::MULTIPLE) {
                value.split(',').all(|v| f(v.trim()))
            } else {
                f(&value)
            }
        };
        match k {
            Kind::Email if !one_by_one(&is_email) => out |= TYPE_MISMATCH,
            Kind::Url if tb_net::Url::parse(&value).is_none() => out |= TYPE_MISMATCH,
            _ => {}
        }
        if k.is_text() && k != Kind::Number {
            if k != Kind::Area
                && let Some(p) = doc.attribute(node, Atom::new("pattern"))
            {
                let whole = format!("^(?:{p})$");
                if !one_by_one(&|v| tb_js::regex_test(&whole, "v", v).unwrap_or(true)) {
                    out |= PATTERN_MISMATCH;
                }
            }
            // Only what the user has entered can have the wrong length.
            if own.is_some_and(|c| c.edit.is_entered) {
                let len = value.encode_utf16().count();
                let limit = |name| attribute(doc, node, name).trim().parse::<usize>().ok();
                if limit(names::MAXLENGTH).is_some_and(|m| len > m) {
                    out |= TOO_LONG;
                }
                if limit(names::MINLENGTH).is_some_and(|m| len < m) {
                    out |= TOO_SHORT;
                }
            }
        }
        if let Some(v) = to_number(k, &value) {
            let limit = |name| to_number(k, attribute(doc, node, name));
            let (min, max) = (limit(names::MIN), limit(names::MAX));
            // Times go round the clock.
            let turned = k == Kind::Time && min.zip(max).is_some_and(|(a, b)| a > b);
            if turned {
                if max.is_some_and(|m| v > m) && min.is_some_and(|m| v < m) {
                    out |= RANGE_UNDERFLOW | RANGE_OVERFLOW;
                }
            } else {
                if min.is_some_and(|m| v < m) {
                    out |= RANGE_UNDERFLOW;
                }
                if max.is_some_and(|m| v > m) {
                    out |= RANGE_OVERFLOW;
                }
            }
            if let Some(step) = step_of(doc, node, k) {
                let steps = (v - step_base(doc, node, k)) / step;
                if (steps - steps.round()).abs() > 1e-7 * steps.abs().max(1.0) {
                    out |= STEP_MISMATCH;
                }
            }
        }
        out
    }

    /// What to tell the user about an invalid value.
    pub fn message(&self, doc: &Document, node: NodeId) -> String {
        use flaw::*;
        if !self.validates(doc, node) {
            return String::new();
        }
        let f = self.flaws(doc, node);
        let k = Kind::of(doc, node).unwrap_or(Kind::Text);
        let limit = |name| attribute(doc, node, name).to_string();
        let len = self.value(doc, node).encode_utf16().count();
        match f {
            0 => String::new(),
            f if f & CUSTOM != 0 => self.controls.get(&node).map_or(String::new(), |c| c.custom_error.clone()),
            f if f & BAD_INPUT != 0 && k == Kind::Number => "Please enter a number.".into(),
            f if f & BAD_INPUT != 0 => {
                "Please enter a valid value. The field is incomplete or has an invalid date.".into()
            }
            f if f & VALUE_MISSING != 0 => match k {
                Kind::Checkbox => "Please check this box if you want to proceed.".into(),
                Kind::Radio => "Please select one of these options.".into(),
                Kind::Select => "Please select an item in the list.".into(),
                Kind::File => "Please select a file.".into(),
                _ => "Please fill out this field.".into(),
            },
            f if f & TYPE_MISMATCH != 0 && k == Kind::Email => "Please enter an email address.".into(),
            f if f & TYPE_MISMATCH != 0 => "Please enter a URL.".into(),
            f if f & PATTERN_MISMATCH != 0 => "Please match the requested format.".into(),
            f if f & TOO_LONG != 0 => format!(
                "Please shorten this text to {} characters or less (you are currently using {len} characters).",
                limit(names::MAXLENGTH)
            ),
            f if f & TOO_SHORT != 0 => format!(
                "Please lengthen this text to {} characters or more (you are currently using {len} characters).",
                limit(names::MINLENGTH)
            ),
            f if f & RANGE_UNDERFLOW != 0 => {
                format!("Value must be greater than or equal to {}.", limit(names::MIN))
            }
            f if f & RANGE_OVERFLOW != 0 => format!("Value must be less than or equal to {}.", limit(names::MAX)),
            _ => {
                let v = to_number(k, &self.value(doc, node)).unwrap_or(0.0);
                let (base, step) = (step_base(doc, node, k), step_of(doc, node, k).unwrap_or(1.0));
                let low = base + ((v - base) / step).floor() * step;
                let write = |v| from_number(k, v).unwrap_or_default();
                format!(
                    "Please enter a valid value. The two nearest valid values are {} and {}.",
                    write(low),
                    write(low + step)
                )
            }
        }
    }

    /// The states of a control that follow from its value.
    pub fn refresh(&mut self, doc: &mut Document, node: NodeId) {
        let Some(k) = Kind::of(doc, node) else { return };
        let validates = self.validates(doc, node);
        let invalid = validates && self.flaws(doc, node) != 0;
        let touched = self.controls.get(&node).is_some_and(|c| c.touched);
        doc.set_state(node, state::VALIDATES, validates);
        doc.set_state(node, state::INVALID, invalid);
        doc.set_state(node, state::USER_INVALID, invalid && touched);
        if k.is_text() {
            let shown = doc.has_attribute(node, names::PLACEHOLDER) && self.value(doc, node).is_empty();
            doc.set_state(node, state::PLACEHOLDER_SHOWN, shown);
        }
        if let Some(f) = form_of(doc, node) {
            self.stale.insert(f);
        }
    }

    /// Marks the forms with invalid controls.
    pub fn settle(&mut self, doc: &mut Document) {
        for s in std::mem::take(&mut self.touched) {
            self.refresh(doc, s);
        }
        for f in std::mem::take(&mut self.stale) {
            if !doc.is_element(f, names::FORM) {
                continue;
            }
            let invalid = controls_of(doc, f).into_iter().any(|n| doc.has_state(n, state::INVALID));
            doc.set_state(f, state::VALIDATES, true);
            doc.set_state(f, state::INVALID, invalid);
        }
    }

    /// From now on it can be seen whether the value is valid.
    pub fn touch(&mut self, doc: &mut Document, node: NodeId) {
        self.control(node).touched = true;
        self.refresh(doc, node);
    }

    /// Goes some steps up or down. Returns whether the value is another one.
    pub fn step(&mut self, doc: &mut Document, node: NodeId, by: f64) -> bool {
        let Some(k) = Kind::of(doc, node) else { return false };
        let step = step_of(doc, node, k).unwrap_or(match k {
            Kind::Date => 86_400_000.0,
            Kind::Time | Kind::DateTime => 60_000.0,
            Kind::Week => 7.0 * 86_400_000.0,
            _ => 1.0,
        });
        let limit = |name| to_number(k, attribute(doc, node, name));
        let (mut min, mut max) = (limit(names::MIN), limit(names::MAX));
        if k == Kind::Range {
            (min, max) = (min.or(Some(0.0)), max.or(Some(100.0)));
        }
        if min.zip(max).is_some_and(|(a, b)| a > b) {
            return false;
        }
        let old = self.value(doc, node);
        let start = to_number(k, &old).unwrap_or(0.0);
        let base = step_base(doc, node, k);
        let steps = (start - base) / step;
        let on_step = (steps - steps.round()).abs() < 1e-7 * steps.abs().max(1.0);
        // The first step goes to the next value that fits.
        let mut v = if on_step {
            base + (steps.round() + by) * step
        } else if by > 0.0 {
            base + (steps.ceil() + by - 1.0) * step
        } else {
            base + (steps.floor() + by + 1.0) * step
        };
        if let Some(m) = min.filter(|m| v < *m) {
            v = base + ((m - base) / step).ceil() * step;
        }
        if let Some(m) = max.filter(|m| v > *m) {
            v = base + ((m - base) / step).floor() * step;
        }
        if by > 0.0 && v < start || by < 0.0 && v > start {
            return false;
        }
        // Without the errors of adding up tenths.
        let digits = decimals(step).max(decimals(base));
        let v = if digits <= 12 { format!("{v:.digits$}").parse().unwrap_or(v) } else { v };
        let Some(new) = from_number(k, v).filter(|n| *n != old) else { return false };
        self.set_value(doc, node, &new)
    }
}

/// How many digits a number has behind the point.
fn decimals(v: f64) -> usize {
    let s = format!("{v}");
    s.split_once('.').map_or(0, |p| p.1.len())
}

/// The value as a number, for kinds that have an order.
pub(crate) fn to_number(k: Kind, value: &str) -> Option<f64> {
    match k {
        Kind::Number | Kind::Range => number(value),
        k if k.is_date() => dates::parse(k, value),
        _ => None,
    }
}

pub(crate) fn from_number(k: Kind, v: f64) -> Option<String> {
    match k {
        Kind::Number | Kind::Range => Some(write_number(v)),
        k if k.is_date() => dates::format(k, v),
        _ => None,
    }
}

/// The distance between valid values, or `None` if all are.
fn step_of(doc: &Document, node: NodeId, k: Kind) -> Option<f64> {
    let (unit, default) = match k {
        Kind::Number | Kind::Range | Kind::Month => (1.0, 1.0),
        Kind::Date => (86_400_000.0, 1.0),
        Kind::Week => (604_800_000.0, 1.0),
        Kind::Time | Kind::DateTime => (1000.0, 60.0),
        _ => return None,
    };
    let text = attribute(doc, node, names::STEP);
    if text.eq_ignore_ascii_case("any") {
        return None;
    }
    Some(number(text).filter(|v| *v > 0.0).unwrap_or(default) * unit)
}

fn step_base(doc: &Document, node: NodeId, k: Kind) -> f64 {
    let read = |name| to_number(k, attribute(doc, node, name));
    let zero = if k == Kind::Week { -259_200_000.0 } else { 0.0 };
    read(names::MIN).or_else(|| read(names::VALUE)).unwrap_or(zero)
}

/// The nearest value that a control can have.
fn sanitize(doc: &Document, node: NodeId, k: Kind, value: &str) -> String {
    let single = |v: &str| v.replace(['\n', '\r'], "");
    match k {
        Kind::Text | Kind::Search | Kind::Tel | Kind::Password => single(value),
        Kind::Url | Kind::Email => single(value).trim().to_string(),
        Kind::Area => value.replace("\r\n", "\n").replace('\r', "\n"),
        Kind::Number => {
            if number(value).is_some() {
                value.to_string()
            } else {
                String::new()
            }
        }
        Kind::Color => {
            let v = value.trim();
            if is_color(v) { v.to_ascii_lowercase() } else { "#000000".to_string() }
        }
        Kind::Range => {
            let limit = |name| number(attribute(doc, node, name));
            let min = limit(names::MIN).unwrap_or(0.0);
            let max = limit(names::MAX).unwrap_or(100.0);
            let v = number(value).unwrap_or(if max < min { min } else { min + (max - min) / 2.0 });
            let v = v.min(max).max(min);
            let Some(step) = step_of(doc, node, k) else { return write_number(v) };
            let base = step_base(doc, node, k);
            let digits = decimals(step).max(decimals(base)).min(12);
            let mut out = base + ((v - base) / step + 1e-9).round() * step;
            if out > max.max(min) + 1e-9 {
                out -= step;
            }
            write_number(format!("{:.digits$}", out.max(min)).parse().unwrap_or(v))
        }
        k if k.is_date() => match dates::parse(k, value) {
            Some(_) => value.to_string(),
            None => String::new(),
        },
        _ => value.to_string(),
    }
}

fn is_email(s: &str) -> bool {
    let Some((name, host)) = s.split_once('@') else { return false };
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let known = |c: u8| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c);
    !name.is_empty() && name.bytes().all(known) && host.split('.').all(label)
}
