//! The HTML parser.
//!
//! It expects valid documents, in which the tags may be left out that the standard says
//! are optional. What is not valid gets a message with its position and is read in the
//! simplest way instead of the way old browsers did.

use crate::serialize::{is_raw_text, is_void};
use crate::{Atom, Data, Document, Namespace, NodeId, names};
use std::rc::Rc;

/// Something wrong in the markup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    /// Both start at 1.
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

/// Reads HTML into a document, stopping after every script so that it can run.
pub struct Parser {
    source: Rc<str>,
    at: usize,
    /// Elements whose end has not come yet.
    open: Vec<NodeId>,
    /// What everything goes into.
    root: NodeId,
    /// The element whose contents are read, for a fragment.
    context: Option<(Atom, Namespace)>,
    seen_head: bool,
    /// Whether the current element belongs to SVG or MathML, where capitals matter.
    foreign: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// Reads all of a document without running scripts.
pub fn parse(source: &str) -> (Document, Vec<Diagnostic>) {
    let mut doc = Document::new();
    let mut p = Parser::new(source);
    while p.run(&mut doc).is_some() {}
    (doc, p.diagnostics)
}

/// Reads the contents of an element into a new fragment.
pub fn parse_fragment(
    doc: &mut Document,
    source: &str,
    context: Atom,
    namespace: Namespace,
) -> (NodeId, Vec<Diagnostic>) {
    let root = doc.create(Data::Fragment);
    let mut p = Parser::new(source);
    (p.root, p.context) = (root, Some((context, namespace)));
    while p.run(doc).is_some() {}
    (root, p.diagnostics)
}

struct Tag {
    name: Atom,
    attributes: Vec<(Atom, Rc<str>)>,
    self_closing: bool,
}

/// Elements that end an open paragraph.
fn ends_paragraph(name: Atom) -> bool {
    use names::*;
    matches!(
        name,
        ADDRESS
            | ARTICLE
            | ASIDE
            | BLOCKQUOTE
            | DETAILS
            | DIALOG
            | DIV
            | DL
            | FIELDSET
            | FIGCAPTION
            | FIGURE
            | FOOTER
            | FORM
            | H1
            | H2
            | H3
            | H4
            | H5
            | H6
            | HEADER
            | HGROUP
            | HR
            | MAIN
            | MENU
            | NAV
            | OL
            | P
            | PRE
            | SEARCH
            | SECTION
            | TABLE
            | UL
            | SUMMARY
    )
}

/// Elements whose end tag can be left out.
fn end_is_optional(name: Atom) -> bool {
    use names::*;
    matches!(
        name,
        LI | P
            | DT
            | DD
            | OPTION
            | OPTGROUP
            | RT
            | RP
            | THEAD
            | TBODY
            | TFOOT
            | TR
            | TD
            | TH
            | COLGROUP
            | BODY
            | HTML
            | HEAD
            | CAPTION
    )
}

fn is_head_content(name: Atom) -> bool {
    use names::*;
    matches!(name, TITLE | META | LINK | BASE | STYLE | SCRIPT | TEMPLATE | NOSCRIPT)
}

impl Parser {
    pub fn new(source: &str) -> Parser {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let source: Rc<str> = if source.contains(['\r', '\0']) {
            source.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{fffd}").into()
        } else {
            source.into()
        };
        Parser {
            source,
            at: 0,
            open: Vec::new(),
            root: Document::ROOT,
            context: None,
            seen_head: false,
            foreign: false,
            diagnostics: Vec::new(),
        }
    }

    /// Line and column of the current position.
    pub fn position(&self) -> (usize, usize) {
        self.position_of(self.at)
    }
    fn position_of(&self, at: usize) -> (usize, usize) {
        let before = &self.source[..at];
        let line = before.rfind('\n').map_or(0, |i| i + 1);
        (before.matches('\n').count() + 1, before[line..].chars().count() + 1)
    }

    fn report(&mut self, at: usize, message: impl Into<String>) {
        if self.diagnostics.len() < 100 {
            let (line, column) = self.position_of(at);
            self.diagnostics.push(Diagnostic { message: message.into(), line, column });
        }
    }

    /// Goes on to the end of the next script and returns it, or to the end of the
    /// document, for which it returns `None`.
    pub fn run(&mut self, doc: &mut Document) -> Option<NodeId> {
        let source = self.source.clone();
        let s: &str = &source;
        while self.at < s.len() {
            let from = self.at;
            let rest = &s[from..];
            if !rest.starts_with('<') {
                let end = rest.find('<').map_or(s.len(), |i| from + i);
                self.at = end;
                self.text(doc, &s[from..end], from);
                continue;
            }
            match rest.as_bytes().get(1) {
                Some(b'a'..=b'z' | b'A'..=b'Z') => {
                    let Some(tag) = self.tag(s, from + 1) else { break };
                    if let Some(script) = self.start(doc, tag, from) {
                        return Some(script);
                    }
                }
                Some(b'/') if rest[2..].starts_with(|c: char| c.is_ascii_alphabetic()) => {
                    let Some(tag) = self.tag(s, from + 2) else { break };
                    self.end(doc, tag.name, from);
                }
                Some(b'!') if rest.starts_with("<!--") => {
                    let end = rest[4..].find("-->").map(|i| from + 4 + i);
                    if end.is_none() {
                        self.report(from, "comment without end");
                    }
                    let text = &s[from + 4..end.unwrap_or(s.len())];
                    let c = doc.create(Data::Comment(text.into()));
                    let parent = self.current();
                    let _ = doc.append(parent, c);
                    self.at = end.map_or(s.len(), |e| e + 3);
                }
                Some(b'!') if rest[2..].get(..7).is_some_and(|d| d.eq_ignore_ascii_case("doctype")) => {
                    let end = rest.find('>').unwrap_or(rest.len());
                    if !rest[9..end].trim().eq_ignore_ascii_case("html") {
                        self.report(from, "the document type should be <!DOCTYPE html>");
                    }
                    let d = doc.create(Data::Doctype);
                    let _ = doc.append(Document::ROOT, d);
                    self.at = (from + end + 1).min(s.len());
                }
                Some(b'!') if rest.starts_with("<![CDATA[") => {
                    let end = rest.find("]]>").unwrap_or(rest.len());
                    self.plain_text(doc, &rest[9..end]);
                    self.at = (from + end + 3).min(s.len());
                }
                _ => {
                    self.report(from, "a < that is not part of a tag should be written as &lt;");
                    let end = rest[1..].find('<').map_or(s.len(), |i| from + 1 + i);
                    self.at = end;
                    self.text(doc, &s[from..end], from);
                }
            }
        }
        self.at = s.len();
        self.finish(doc);
        None
    }

    fn finish(&mut self, doc: &mut Document) {
        while let Some(id) = self.open.pop() {
            let name = doc.element(id).map_or(names::EMPTY, |e| e.name);
            if !end_is_optional(name) {
                self.report(self.source.len(), format!("<{name}> has no end tag"));
            }
        }
        if self.context.is_none() {
            self.ensure_html(doc);
            let root = doc.document_element().unwrap_or(Document::ROOT);
            for name in [names::HEAD, names::BODY] {
                if !doc.children(root).any(|c| doc.is_element(c, name)) {
                    let e = doc.create_element(name, Namespace::Html);
                    let _ = doc.append(root, e);
                }
            }
            self.open.clear();
        }
    }

    // ---- reading tags ------------------------------------------------------------

    /// Reads a tag from its name on. `None` if it does not end.
    fn tag(&mut self, s: &str, from: usize) -> Option<Tag> {
        let b = s.as_bytes();
        let end_of_name = |mut i: usize| {
            while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c' | b'/' | b'>' | b'=') {
                i += 1;
            }
            i
        };
        let skip_space = |mut i: usize| {
            while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c') {
                i += 1;
            }
            i
        };
        let foreign = |p: &Parser, name: &str| p.is_foreign_name(name);
        let mut i = end_of_name(from);
        let name = &s[from..i];
        let name = if foreign(self, name) { Atom::new(name) } else { Atom::new(&name.to_ascii_lowercase()) };
        let mut tag = Tag { name, attributes: Vec::new(), self_closing: false };
        loop {
            i = skip_space(i);
            match b.get(i) {
                None => {
                    self.report(from, format!("the tag <{name}> does not end"));
                    self.at = s.len();
                    return None;
                }
                Some(b'>') => {
                    self.at = i + 1;
                    return Some(tag);
                }
                Some(b'/') => {
                    tag.self_closing = b.get(i + 1) == Some(&b'>');
                    i += 1;
                    continue;
                }
                _ => {}
            }
            let start = i;
            i = end_of_name(if b[i] == b'=' { i + 1 } else { i });
            let raw = &s[start..i];
            let attribute = if raw.bytes().any(|b| b.is_ascii_uppercase()) && !self.in_foreign_or(name) {
                raw.to_ascii_lowercase()
            } else {
                raw.to_string()
            };
            let after = skip_space(i);
            let mut value: Rc<str> = "".into();
            if b.get(after) == Some(&b'=') {
                i = skip_space(after + 1);
                let (text, end) = match b.get(i) {
                    Some(&q @ (b'"' | b'\'')) => {
                        let Some(len) = s[i + 1..].find(q as char) else {
                            self.report(start, format!("the value of {attribute} has no closing quote"));
                            self.at = s.len();
                            return None;
                        };
                        (&s[i + 1..i + 1 + len], i + len + 2)
                    }
                    _ => {
                        let mut e = i;
                        while e < b.len() && !matches!(b[e], b' ' | b'\t' | b'\n' | b'\x0c' | b'>') {
                            e += 1;
                        }
                        if e == i {
                            self.report(start, format!("{attribute} has no value after the ="));
                        }
                        (&s[i..e], e)
                    }
                };
                value = self.decode(text, text.as_ptr() as usize - s.as_ptr() as usize).into();
                i = end;
            }
            let attribute = Atom::new(&attribute);
            if tag.attributes.iter().any(|a| a.0 == attribute) {
                self.report(start, format!("{attribute} is given twice"));
            } else {
                tag.attributes.push((attribute, value));
            }
        }
    }

    /// Whether a name keeps its capital letters, as in SVG.
    fn is_foreign_name(&self, name: &str) -> bool {
        name.bytes().any(|b| b.is_ascii_uppercase())
            && Atom::find(name).is_some_and(|a| {
                use names::*;
                matches!(a, CLIP_PATH_EL | FOREIGN_OBJECT | LINEAR_GRADIENT | RADIAL_GRADIENT | TEXT_PATH)
            })
            || name.starts_with("fe") && name.bytes().any(|b| b.is_ascii_uppercase())
    }
    fn in_foreign_or(&self, name: Atom) -> bool {
        self.foreign || name == names::SVG || name == names::MATH
    }

    /// Replaces references like `&amp;` by their characters.
    fn decode(&mut self, s: &str, at: usize) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let place = at + (s.len() - rest.len());
            let len = rest[1..].bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'#').count();
            let name = &rest[1..1 + len];
            let ends = rest.as_bytes().get(1 + len) == Some(&b';');
            let found = if !ends {
                None
            } else if let Some(n) = name.strip_prefix('#') {
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16),
                    None => n.parse(),
                };
                code.ok().filter(|c| *c != 0).and_then(char::from_u32).map(String::from)
            } else {
                entity(name).map(String::from)
            };
            match found {
                Some(t) => {
                    out.push_str(&t);
                    rest = &rest[len + 2..];
                }
                None => {
                    if len > 0 && (ends || name.starts_with('#') || entity(name).is_some()) {
                        self.report(place, format!("&{name} is not a complete character reference"));
                    }
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    // ---- building the tree ---------------------------------------------------------

    fn current(&self) -> NodeId {
        self.open.last().copied().unwrap_or(self.root)
    }
    fn name_at(&self, doc: &Document, i: usize) -> Atom {
        doc.element(self.open[i]).map_or(names::EMPTY, |e| e.name)
    }
    /// The name of the innermost open element or of the context.
    fn current_name(&self, doc: &Document) -> Atom {
        match self.open.last() {
            Some(id) => doc.element(*id).map_or(names::EMPTY, |e| e.name),
            None => self.context.map_or(names::EMPTY, |c| c.0),
        }
    }
    fn current_namespace(&self, doc: &Document) -> Namespace {
        let (name, ns) = match self.open.last().and_then(|id| doc.element(*id)) {
            Some(e) => (e.name, e.namespace),
            None => self.context.unwrap_or((names::DIV, Namespace::Html)),
        };
        // Within these, SVG goes back to HTML.
        if ns == Namespace::Svg && matches!(name, names::FOREIGN_OBJECT | names::DESC | names::TITLE) {
            Namespace::Html
        } else {
            ns
        }
    }

    fn add(&mut self, doc: &mut Document, name: Atom, namespace: Namespace) -> NodeId {
        self.add_with(doc, name, namespace, Vec::new())
    }

    /// Adds an element that has its attributes from the start, so that nobody sees it without.
    fn add_with(
        &mut self,
        doc: &mut Document,
        name: Atom,
        namespace: Namespace,
        attributes: Vec<(Atom, Rc<str>)>,
    ) -> NodeId {
        let e = doc.create_element(name, namespace);
        for (name, value) in attributes {
            doc.set_attribute(e, name, value);
        }
        let parent = self.current();
        let parent = doc.element(parent).and_then(|e| e.content).unwrap_or(parent);
        let _ = doc.append(parent, e);
        self.open.push(e);
        e
    }

    fn ensure_html(&mut self, doc: &mut Document) {
        if self.context.is_none() && doc.document_element().is_none() {
            self.add(doc, names::HTML, Namespace::Html);
        }
    }

    /// Makes sure that content has a place: opens the body unless something is open.
    fn ensure_body(&mut self, doc: &mut Document) {
        if self.context.is_some() {
            return;
        }
        self.ensure_html(doc);
        if self.open.last().is_some_and(|id| doc.is_element(*id, names::HEAD)) {
            self.open.pop();
        }
        if self.open.is_empty() {
            // After the end of the document: goes on in the body.
            self.open.extend(doc.document_element());
        }
        if self.open.len() == 1 {
            if !self.seen_head {
                self.seen_head = true;
                self.add(doc, names::HEAD, Namespace::Html);
                self.open.pop();
            }
            match doc.body() {
                Some(b) => self.open.push(b),
                None => {
                    self.add(doc, names::BODY, Namespace::Html);
                }
            }
        }
    }

    fn text(&mut self, doc: &mut Document, raw: &str, at: usize) {
        let blank = raw.bytes().all(|b| b.is_ascii_whitespace());
        if blank && self.context.is_none() {
            let place = self.current_name(doc);
            if matches!(place, names::EMPTY | names::HTML) && doc.body().is_some() {
                self.ensure_body(doc);
            } else if matches!(place, names::EMPTY | names::HTML) {
                // White space between head and body is kept, before them it is not.
                if self.seen_head && place == names::HTML {
                    self.plain_text(doc, raw);
                }
                return;
            }
        }
        if !blank && self.context.is_none() {
            let place = self.current_name(doc);
            if matches!(place, names::EMPTY | names::HTML | names::HEAD) {
                self.ensure_body(doc);
            }
        }
        if !blank
            && matches!(
                self.current_name(doc),
                names::TABLE | names::TBODY | names::THEAD | names::TFOOT | names::TR | names::COLGROUP
            )
        {
            self.report(at, "text is not allowed directly in a table");
        }
        let text = self.decode(raw, at);
        self.plain_text(doc, &text);
    }

    fn plain_text(&mut self, doc: &mut Document, text: &str) {
        // The first line break in these is not part of the text.
        let text = if matches!(self.current_name(doc), names::PRE | names::TEXTAREA)
            && doc.node(self.current()).first_child.is_none()
        {
            text.strip_prefix('\n').unwrap_or(text)
        } else {
            text
        };
        if text.is_empty() {
            return;
        }
        let parent = self.current();
        let parent = doc.element(parent).and_then(|e| e.content).unwrap_or(parent);
        if let Some(last) = doc.node(parent).last_child
            && let Some(t) = doc.node(last).text()
        {
            let joined = [t, text].concat();
            return doc.set_text(last, joined);
        }
        let t = doc.create_text(text);
        let _ = doc.append(parent, t);
    }

    /// Whether an element is open, not looking beyond elements that limit the search.
    fn find_open(&self, doc: &Document, names: &[Atom], limits: &[Atom]) -> Option<usize> {
        for i in (0..self.open.len()).rev() {
            let e = doc.element(self.open[i])?;
            if e.namespace == Namespace::Html {
                if names.contains(&e.name) {
                    return Some(i);
                }
                if limits.contains(&e.name) || e.name == names::TEMPLATE {
                    return None;
                }
            }
        }
        None
    }

    /// Closes an element and all within it.
    fn close(&mut self, doc: &Document, i: usize, at: usize) {
        while self.open.len() > i {
            let last = self.open.len() - 1;
            let name = self.name_at(doc, last);
            if last > i && !end_is_optional(name) {
                self.report(at, format!("<{name}> is still open here"));
            }
            self.open.pop();
        }
    }

    fn close_open(&mut self, doc: &Document, names: &[Atom], limits: &[Atom], at: usize) {
        if let Some(i) = self.find_open(doc, names, limits) {
            self.close(doc, i, at);
        }
    }

    /// Ends elements and starts others as needed for a tag to be in the right place.
    fn prepare(&mut self, doc: &mut Document, name: Atom, at: usize) {
        use names::*;
        const LIMIT: &[Atom] = &[TABLE];
        if ends_paragraph(name) {
            self.close_open(doc, &[P], &[BUTTON, TD, TH, CAPTION, DIALOG, OBJECT, TABLE], at);
        }
        match name {
            LI => self.close_open(doc, &[LI], &[UL, OL, MENU, TABLE, DIALOG], at),
            DT | DD => self.close_open(doc, &[DT, DD], &[DL, TABLE, DIALOG], at),
            OPTION => self.close_open(doc, &[OPTION], &[SELECT, DATALIST, OPTGROUP], at),
            OPTGROUP | HR => {
                self.close_open(doc, &[OPTION], &[SELECT], at);
                self.close_open(doc, &[OPTGROUP], &[SELECT], at);
            }
            RT | RP => self.close_open(doc, &[RT, RP], &[RUBY], at),
            _ => {}
        }
        if matches!(name, CAPTION | COLGROUP | COL | THEAD | TBODY | TFOOT | TR | TD | TH) {
            let outer: &[Atom] = match name {
                TD | TH => &[TD, TH],
                TR => &[TR],
                COL => &[CAPTION],
                _ => &[THEAD, TBODY, TFOOT, COLGROUP, CAPTION],
            };
            self.close_open(doc, outer, LIMIT, at);
            if name == TR {
                self.close_open(doc, &[CAPTION, COLGROUP], LIMIT, at);
            }
            let within = self.current_name(doc);
            match name {
                COL if within == TABLE => {
                    self.add(doc, COLGROUP, Namespace::Html);
                }
                TR if within == TABLE => {
                    self.add(doc, TBODY, Namespace::Html);
                }
                TD | TH if within != TR => {
                    self.report(at, format!("<{name}> should be in a <tr>"));
                    if within == TABLE {
                        self.add(doc, TBODY, Namespace::Html);
                    }
                    if matches!(self.current_name(doc), TBODY | THEAD | TFOOT) {
                        self.add(doc, TR, Namespace::Html);
                    }
                }
                CAPTION | COLGROUP | THEAD | TBODY | TFOOT if within != TABLE => {
                    self.report(at, format!("<{name}> should be in a <table>"));
                }
                _ => {}
            }
        } else if matches!(self.current_name(doc), TABLE | THEAD | TBODY | TFOOT | TR)
            && !matches!(name, SCRIPT | TEMPLATE | STYLE)
        {
            let within = self.current_name(doc);
            self.report(at, format!("<{name}> is not allowed directly in <{within}>"));
        }
        let nested: &[Atom] = match name {
            A => &[A],
            BUTTON => &[BUTTON],
            FORM => &[FORM],
            _ => &[],
        };
        if !nested.is_empty() && self.find_open(doc, nested, &[]).is_some() {
            self.report(at, format!("<{name}> cannot be within another one"));
        }
    }

    /// Handles a start tag. Returns scripts, which are complete then.
    fn start(&mut self, doc: &mut Document, tag: Tag, at: usize) -> Option<NodeId> {
        let name = tag.name;
        let mut ns = self.current_namespace(doc);
        if ns == Namespace::Html {
            if self.context.is_none() {
                match name {
                    names::HTML | names::BODY if self.has(doc, name) => {
                        self.report(at, format!("<{name}> is given twice"));
                        return None;
                    }
                    names::HTML => {}
                    names::HEAD => {
                        self.ensure_html(doc);
                        if self.seen_head {
                            self.report(at, "<head> is not at the beginning");
                            return None;
                        }
                        self.seen_head = true;
                    }
                    names::BODY => {
                        self.ensure_html(doc);
                        if self.current_name(doc) == names::HEAD {
                            self.open.pop();
                        }
                        if !self.seen_head {
                            self.seen_head = true;
                            self.add(doc, names::HEAD, Namespace::Html);
                            self.open.pop();
                        }
                    }
                    _ if is_head_content(name) && doc.body().is_none() => {
                        self.ensure_html(doc);
                        if self.current_name(doc) == names::HTML {
                            // Between the head and the body it still belongs to the head.
                            match doc.head() {
                                Some(h) => self.open.push(h),
                                None => {
                                    self.seen_head = true;
                                    self.add(doc, names::HEAD, Namespace::Html);
                                }
                            }
                        }
                    }
                    _ => {
                        if matches!(self.current_name(doc), names::EMPTY | names::HTML | names::HEAD) {
                            self.ensure_body(doc);
                        }
                    }
                }
            }
            self.prepare(doc, name, at);
            match name {
                names::SVG => ns = Namespace::Svg,
                names::MATH => ns = Namespace::MathMl,
                _ => {}
            }
        }
        let e = self.add_with(doc, name, ns, tag.attributes);
        self.foreign = self.current_namespace(doc) != Namespace::Html;
        if ns != Namespace::Html {
            if tag.self_closing {
                self.pop(doc);
            }
            return None;
        }
        if tag.self_closing && !is_void(name) {
            self.report(at, format!("<{name}> needs an end tag; the / has no effect"));
        }
        if is_void(name) {
            self.pop(doc);
        } else if is_raw_text(name) || matches!(name, names::TITLE | names::TEXTAREA) {
            self.raw_text(doc, name, !is_raw_text(name));
            if name == names::SCRIPT {
                return Some(e);
            }
        }
        None
    }

    fn has(&self, doc: &Document, name: Atom) -> bool {
        if name == names::HTML { doc.document_element().is_some() } else { doc.body().is_some() }
    }

    fn pop(&mut self, doc: &Document) {
        self.open.pop();
        self.foreign = self.current_namespace(doc) != Namespace::Html;
    }

    /// Takes everything up to the end tag as text.
    fn raw_text(&mut self, doc: &mut Document, name: Atom, references: bool) {
        let source = self.source.clone();
        let rest = &source[self.at..];
        let mut from = 0;
        let end = loop {
            let Some(i) = rest[from..].find("</").map(|i| from + i) else { break None };
            let after = &rest[i + 2..];
            if after.get(..name.as_str().len()).is_some_and(|n| n.eq_ignore_ascii_case(name.as_str()))
                && after[name.as_str().len()..].starts_with(['>', ' ', '\t', '\n', '\x0c', '/'])
            {
                break Some(i);
            }
            from = i + 2;
        };
        let text = &rest[..end.unwrap_or(rest.len())];
        if references {
            let text = self.decode(text, self.at);
            self.plain_text(doc, &text);
        } else {
            self.plain_text(doc, text);
        }
        match end {
            Some(i) => {
                let close = rest[i..].find('>').map_or(rest.len(), |k| i + k + 1);
                self.at += close;
            }
            None => {
                self.report(self.at, format!("<{name}> has no end tag"));
                self.at = source.len();
            }
        }
        self.pop(doc);
    }

    fn end(&mut self, doc: &mut Document, name: Atom, at: usize) {
        if is_void(name) && self.current_namespace(doc) == Namespace::Html {
            return self.report(at, format!("<{name}> has no end tag"));
        }
        match name {
            names::BODY | names::HTML if self.context.is_none() => {
                // What follows would still go into the body.
                let keep = usize::from(name == names::BODY);
                if let Some(i) = (0..self.open.len()).find(|i| self.name_at(doc, *i) == name) {
                    self.close(doc, i.max(keep), at);
                }
                return;
            }
            _ => {}
        }
        let limit: &[Atom] = if matches!(name, names::TABLE | names::TEMPLATE) { &[] } else { &[names::TABLE] };
        let found = (0..self.open.len()).rev().map(|i| (i, self.name_at(doc, i))).take_while(|(i, n)| {
            // Cells cannot be left by the end of something outside the table.
            *i + 1 == self.open.len() || !limit.contains(n) || *n == name
        });
        let found = found.into_iter().find(|(_, n)| *n == name).map(|f| f.0);
        match found {
            Some(i) => self.close(doc, i, at),
            None => self.report(at, format!("</{name}> does not belong to an open element")),
        }
        self.foreign = self.current_namespace(doc) != Namespace::Html;
    }
}

/// The characters of a named reference.
fn entity(name: &str) -> Option<&'static str> {
    static LINES: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();
    let lines =
        LINES.get_or_init(|| include_str!("entities.txt").split('\n').filter_map(|l| l.split_once(' ')).collect());
    match name {
        "Tab" => Some("\t"),
        "NewLine" => Some("\n"),
        _ => lines.binary_search_by(|l| l.0.cmp(name)).ok().map(|i| lines[i].1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(s: &str) -> (String, Vec<String>) {
        let (doc, d) = parse(s);
        (doc.inner_html(Document::ROOT), d.iter().map(|d| d.to_string()).collect())
    }
    fn good(s: &str) -> String {
        let (out, problems) = html(s);
        assert_eq!(problems, [""; 0], "{s}");
        out
    }

    #[test]
    fn optional_tags() {
        assert_eq!(good(""), "<html><head></head><body></body></html>");
        assert_eq!(
            good("<!doctype html><title>x &lt; y</title><p>one<p>two"),
            "<!DOCTYPE html><html><head><title>x &lt; y</title></head><body><p>one</p><p>two</p></body></html>"
        );
        assert_eq!(
            good(
                "<html lang=en>\n<head>\n<meta charset=utf-8>\n</head>\n<body class='a b'>\n<ul><li>1<li>2</ul>\n</body>\n</html>\n"
            ),
            "<html lang=\"en\"><head>\n<meta charset=\"utf-8\">\n</head>\n<body class=\"a b\">\n<ul><li>1</li><li>2</li></ul>\n\n\n</body></html>"
        );
        assert_eq!(
            good(
                "<table><caption>c<colgroup><col><col><thead><tr><th>a<th>b<tbody><tr><td>1<td>2<tr><td>3<td>4</table>x"
            ),
            "<html><head></head><body><table><caption>c</caption><colgroup><col><col></colgroup><thead><tr><th>a</th>\
             <th>b</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></tbody></table>x\
             </body></html>"
        );
        assert_eq!(
            good(
                "<dl><dt>a<dd>b<dt>c</dl><select><optgroup label=x><option>1<option>2<optgroup label=y><option>3</select>"
            ),
            "<html><head></head><body><dl><dt>a</dt><dd>b</dd><dt>c</dt></dl><select><optgroup label=\"x\"><option>1\
             </option><option>2</option></optgroup><optgroup label=\"y\"><option>3</option></optgroup></select></body></html>"
        );
        // Lists and tables within others.
        assert_eq!(
            good("<ul><li>a<ul><li>b</ul><li>c</ul><table><tr><td><table><tr><td>x</table><td>y</table>"),
            "<html><head></head><body><ul><li>a<ul><li>b</li></ul></li><li>c</li></ul><table><tbody><tr><td><table>\
             <tbody><tr><td>x</td></tr></tbody></table></td><td>y</td></tr></tbody></table></body></html>"
        );
    }

    #[test]
    fn references() {
        assert_eq!(good("&amp;&lt;&copy;&#65;&#x1F600;&nbsp;&NotEqualTilde; a & b"), {
            "<html><head></head><body>&amp;&lt;©A😀&nbsp;≂̸ a &amp; b</body></html>"
        });
        let (out, problems) = html("<a href='?a=1&copy=2&amp;b'>&bogus;</a>");
        assert!(out.contains("href=\"?a=1&amp;copy=2&amp;b\""), "{out}");
        assert_eq!(
            problems,
            ["1:14: &copy is not a complete character reference", "1:29: &bogus is not a complete character reference"]
        );
    }

    #[test]
    fn raw_text_and_svg() {
        assert_eq!(
            good("<style>a>b{}</style><script>if(a<b)'</p>'</script><textarea>\n<b>&amp;</textarea><pre>\n\nx</pre>"),
            "<html><head><style>a>b{}</style><script>if(a<b)'</p>'</script></head><body><textarea>&lt;b&gt;&amp;</textarea>\
             <pre>\nx</pre></body></html>"
        );
        let s = "<svg viewBox=\"0 0 1 1\"><linearGradient id=\"g\"><stop offset=\"0\"/></linearGradient><path d=\"M0 0\"/>\
                 <foreignObject><p>a</p><br></foreignObject></svg>";
        let (doc, d) = parse(s);
        assert_eq!(d, []);
        let body = doc.body().unwrap();
        assert_eq!(
            doc.inner_html(body),
            s.replace("/>", "></x>").replace("0\"></x>", "0\"></stop>").replace("M0 0\"></stop>", "M0 0\"></path>")
        );
        let svg = doc.node(body).first_child.unwrap();
        assert_eq!(doc.element(svg).unwrap().namespace, Namespace::Svg);
        let p = doc.descendants(svg).find(|n| doc.is_element(*n, names::P));
        assert!(p.is_some());
        assert!(doc.attribute(svg, names::VIEW_BOX).is_some());
    }

    #[test]
    fn problems() {
        let p = |s: &str| html(s).1;
        assert_eq!(p("<div>\n<b>x</div>"), ["2:5: <b> is still open here"]);
        assert_eq!(p("<div>"), ["1:6: <div> has no end tag"]);
        assert_eq!(p("</div>"), ["1:1: </div> does not belong to an open element"]);
        assert_eq!(p("<br/><div/></div>"), ["1:6: <div> needs an end tag; the / has no effect"]);
        assert_eq!(p("<p a=1 a=2>"), ["1:8: a is given twice"]);
        assert_eq!(p("a < b"), ["1:3: a < that is not part of a tag should be written as &lt;"]);
        assert_eq!(p("<a href='x>"), ["1:4: the value of href has no closing quote"]);
        assert_eq!(p("<!--x"), ["1:1: comment without end"]);
        assert_eq!(p("<table>x</table>"), ["1:8: text is not allowed directly in a table"]);
        assert_eq!(p("<a><a></a></a>"), ["1:4: <a> cannot be within another one"]);
    }

    #[test]
    fn fragments() {
        let mut doc = Document::new();
        let mut f = |context, s: &str| {
            let (f, d) = parse_fragment(&mut doc, s, context, Namespace::Html);
            assert_eq!(d, [], "{s}");
            doc.inner_html(f)
        };
        assert_eq!(f(names::DIV, "a<b>c</b> "), "a<b>c</b> ");
        assert_eq!(f(names::TBODY, "<tr><td>1<tr><td>2"), "<tr><td>1</td></tr><tr><td>2</td></tr>");
        assert_eq!(f(names::TABLE, "<tr><td>1"), "<tbody><tr><td>1</td></tr></tbody>");
        assert_eq!(f(names::TR, "<td>1<td>2"), "<td>1</td><td>2</td>");
        assert_eq!(f(names::UL, " <li>a <li>b"), " <li>a </li><li>b</li>");
        assert_eq!(
            f(names::DIV, "<template><tr><td>x</td></tr></template>"),
            "<template><tr><td>x</td></tr></template>"
        );
    }

    #[test]
    fn scripts_stop_the_parser() {
        let mut doc = Document::new();
        let mut p = Parser::new("<body><p>a</p><script>1</script><p>b</p><script src=x></script>");
        let s = p.run(&mut doc).unwrap();
        assert_eq!(doc.text_content(s), "1");
        assert_eq!(doc.children(doc.body().unwrap()).count(), 2);
        assert!(p.run(&mut doc).is_some());
        assert!(p.run(&mut doc).is_none());
        assert_eq!(doc.children(doc.body().unwrap()).count(), 4);
    }
}
