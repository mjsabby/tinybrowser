//! Turns nodes back into HTML.

use crate::{Data, Document, Namespace, NodeId, names};

/// Elements that have no content and no end tag.
pub(crate) fn is_void(name: crate::Atom) -> bool {
    use names::*;
    matches!(name, AREA | BASE | BR | COL | EMBED | HR | IMG | INPUT | LINK | META | PARAM | SOURCE | TRACK | WBR)
}

/// Elements whose text is not markup.
pub(crate) fn is_raw_text(name: crate::Atom) -> bool {
    use names::*;
    matches!(name, SCRIPT | STYLE | IFRAME)
}

fn escape(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attribute => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

impl Document {
    /// The contents of a node as HTML.
    pub fn inner_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        let id = self.element(id).and_then(|e| e.content).unwrap_or(id);
        for c in self.children(id) {
            self.write_html(c, &mut out);
        }
        out
    }

    pub fn outer_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.write_html(id, &mut out);
        out
    }

    fn write_html(&self, top: NodeId, out: &mut String) {
        // Ends of elements are written when the walk leaves them.
        let mut open: Vec<NodeId> = Vec::new();
        let mut at = Some(top);
        while let Some(id) = at {
            let node = self.node(id);
            match &node.data {
                Data::Text(t) => {
                    let raw = node.parent.and_then(|p| self.element(p)).is_some_and(|e| is_raw_text(e.name));
                    if raw { out.push_str(t) } else { escape(t, false, out) }
                }
                Data::Comment(t) => {
                    out.push_str("<!--");
                    out.push_str(t);
                    out.push_str("-->");
                }
                Data::Doctype => out.push_str("<!DOCTYPE html>"),
                Data::Element(e) => {
                    out.push('<');
                    out.push_str(e.name.as_str());
                    for a in &e.attributes {
                        out.push(' ');
                        out.push_str(a.name.as_str());
                        out.push_str("=\"");
                        escape(&a.value, true, out);
                        out.push('"');
                    }
                    out.push('>');
                    if let Some(content) = e.content {
                        out.push_str(&self.inner_html(content));
                    }
                    if !(e.namespace == Namespace::Html && is_void(e.name)) {
                        open.push(id);
                    }
                }
                _ => {}
            }
            at = self.next_in(top, id);
            while let Some(&last) = open.last() {
                if at.is_some_and(|n| self.contains(last, n)) {
                    break;
                }
                open.pop();
                if let Some(e) = self.element(last) {
                    out.push_str("</");
                    out.push_str(e.name.as_str());
                    out.push('>');
                }
            }
        }
    }
}
