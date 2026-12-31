//! After changes of a document the result has to be the same as if everything was new.

mod common;

use common::Page;
use tb_dom::{Atom, Document, Namespace, NodeId, names};

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

const STYLES: [&str; 34] = [
    "",
    "display:flex",
    "display:grid;grid-template-columns:1fr 2fr",
    "display:inline-block;width:50px",
    "display:none",
    "display:contents",
    "display:inline",
    "display:flow-root",
    "display:table-cell",
    "display:list-item",
    "position:absolute;top:10px;left:20%",
    "position:relative;left:5px;bottom:10%",
    "position:fixed;right:0",
    "width:50%;height:40px",
    "height:100%",
    "min-height:50%;max-width:200px",
    "margin:10px 20px",
    "margin:-5px auto;width:100px",
    "padding:5px 10%",
    "border:3px solid",
    "font-size:24px",
    "line-height:2",
    "white-space:pre",
    "text-align:center",
    "direction:rtl",
    "vertical-align:top",
    "overflow:hidden",
    "color:red",
    "opacity:.5;transform:translate(5px,3px)",
    "transform:none",
    "float:none;order:3",
    "flex:1;align-self:center",
    "container-type:inline-size",
    "aspect-ratio:2/1",
];
const TAGS: [&str; 14] =
    ["div", "p", "span", "b", "ul", "li", "table", "tr", "td", "h1", "button", "section", "br", "canvas"];
const TEXTS: [&str; 7] = ["", " ", "a", "some words here", "longwordwithoutspaces", "two\nlines ", " x"];

fn change(doc: &mut Document, r: &mut Random) {
    let body = doc.body().expect("a body");
    let elements: Vec<NodeId> = doc.descendants(body).filter(|n| doc.element(*n).is_some()).collect();
    let some = |r: &mut Random| if elements.is_empty() { body } else { elements[r.below(elements.len())] };
    let node = some(r);
    match r.below(10) {
        0..=2 => {
            let text = r.pick(&STYLES);
            doc.set_attribute(node, names::STYLE, text);
        }
        3 => {
            let class = r.pick(&["one", "two", "one two", ""]);
            doc.set_attribute(node, names::CLASS, class);
        }
        4 if elements.len() > 4 => {
            doc.remove(node);
        }
        5 => {
            let texts: Vec<NodeId> =
                doc.descendants(body).filter(|n| matches!(doc.node(*n).data, tb_dom::Data::Text(_))).collect();
            if !texts.is_empty() {
                let text = r.pick(&TEXTS);
                doc.set_text(texts[r.below(texts.len())], text);
            }
        }
        6 => {
            let to = some(r);
            if !doc.contains(node, to) && node != to {
                doc.remove(node);
                let before = doc.children(to).next();
                let _ = doc.insert(to, node, if r.below(2) == 0 { before } else { None });
            }
        }
        7 => {
            let text = doc.create_text(r.pick(&TEXTS));
            let children: Vec<NodeId> = doc.children(node).collect();
            let before = if children.is_empty() { None } else { Some(children[r.below(children.len())]) };
            let _ = doc.insert(node, text, before);
        }
        _ => {
            let new = doc.create_element(Atom::new(r.pick(&TAGS)), Namespace::Html);
            let text = doc.create_text(r.pick(&TEXTS));
            let _ = doc.append(new, text);
            let _ = doc.append(node, new);
        }
    }
}

const PAGE: &str = "<!DOCTYPE html><html><head><title>t</title><style>
    body { font: 16px Boxes; margin: 8px; width: 600px } .one { margin: 10px; width: 80% } .two > * { padding: 4px }
    .one ~ .two { font-size: 20px } @container (min-width: 300px) { .one { border: 1px solid } }
    li:nth-child(odd) { height: 30px } b::before { content: 'x' } p:empty { height: 9px }
    </style></head><body><div class='one'>text <b>bold</b> text</div><ul><li>one</li><li>two</li></ul>
    <table><tbody><tr><td>a</td><td>b</td></tr></tbody></table><p>paragraph with <span>a <i>nested</i> element</span></p>
    </body></html>";

/// Changes a page again and again; every now and then the result is compared with a new page.
fn run(seed: u64, steps: usize) {
    let mut r = Random(seed * 0x9E37_79B9 + 1);
    let mut page = Page::new(PAGE);
    let mut log = Vec::new();
    for step in 0..steps {
        if std::env::var_os("TRACE").is_some() {
            println!("{seed} {step}");
        }
        for _ in 0..1 + r.below(3) {
            change(&mut page.doc, &mut r);
        }
        if std::env::var_os("SHOW").is_some() {
            eprintln!("{}{seed} {step} {:?}", page.boxes(), page.doc.changes());
        }
        page.update();
        let html = page.doc.outer_html(page.doc.document_element().expect("a root"));
        log.push(html);
        let mut copy = Document::new();
        let root = copy.create(page.doc.node(Document::ROOT).data.clone());
        let _ = root;
        for c in page.doc.children(Document::ROOT).collect::<Vec<_>>() {
            let c = copy_into(&page.doc, c, &mut copy);
            let _ = copy.append(Document::ROOT, c);
        }
        let new = Page::of(copy);
        let (a, b) = (page.areas(), new.areas());
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            if x.2.iter().zip(&y.2).any(|(p, q)| (p - q).abs() > 0.02) {
                for (a, b) in page.boxes().lines().zip(new.boxes().lines()) {
                    if a != b {
                        eprintln!("changed {a}\nnew     {b}");
                    }
                }
                let before = log.len().checked_sub(2).map_or("", |i| &log[i]);
                panic!(
                    "seed {seed}, step {step}: {} is at {:?} and not at {:?}\nbefore: {before}\nafter: {}",
                    x.1,
                    x.2,
                    y.2,
                    log[log.len() - 1]
                );
            }
        }
    }
}

fn copy_into(from: &Document, node: NodeId, to: &mut Document) -> NodeId {
    let new = to.create(from.node(node).data.clone());
    for c in from.children(node) {
        let c = copy_into(from, c, to);
        let _ = to.append(new, c);
    }
    new
}

/// `FROM=1000 SEEDS=3000` tries others; `SHOW=1` prints the boxes and changes of every step.
#[test]
fn changes_give_the_same_as_new_pages() {
    let count: u64 = std::env::var("SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
    let from: u64 = std::env::var("FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    std::thread::scope(|s| {
        for t in 0..4 {
            s.spawn(move || (from..count).filter(|i| i % 4 == t).for_each(|i| run(i, 25)));
        }
    });
}
