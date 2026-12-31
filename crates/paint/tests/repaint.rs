//! Painting only what has changed gives the same picture as painting everything.

mod common;

use common::Shot;
use std::path::Path;
use tb_dom::{Document, NodeId, names};
use tb_gfx::pt;
use tb_layout::BoxId;

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

const STYLES: [&str; 26] = [
    "",
    "background:red",
    "background:linear-gradient(red,blue)",
    "opacity:.5",
    "filter:blur(4px)",
    "filter:drop-shadow(5px 5px 3px)",
    "transform:rotate(20deg)",
    "transform:scale(1.3)",
    "position:relative;z-index:3;left:12px",
    "position:relative;z-index:-1",
    "position:absolute;right:30px;top:40px",
    "position:fixed;left:200px;top:200px",
    "display:none",
    "visibility:hidden",
    "color:green",
    "font-size:22px",
    "border:3px dashed blue",
    "border-radius:20px;overflow:hidden",
    "outline:4px solid orange",
    "box-shadow:0 5px 15px",
    "clip-path:circle(30%)",
    "mask-image:linear-gradient(black,transparent)",
    "mix-blend-mode:multiply",
    "backdrop-filter:blur(3px)",
    "text-decoration:underline;text-shadow:3px 3px 4px",
    "width:70px",
];

fn compare(name: &str, first: u64, count: u64) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let source = std::fs::read_to_string(folder.join(format!("{name}.html"))).unwrap();
    for seed in first..first + count {
        let mut random = Random(seed * 7919 + 1);
        let mut shot = Shot::new(&source);
        shot.files.folder = folder.clone();
        let area = shot.area();
        let stride = area.width() as usize;
        let mut scene = shot.scene();
        let mut pixels = vec![0u32; area.area()];
        scene.render(&mut pixels, stride, area, 1);
        for step in 0..6 {
            let all: Vec<NodeId> = shot.page.doc.descendants(shot.page.doc.body().unwrap()).collect();
            let elements: Vec<NodeId> = all.into_iter().filter(|n| shot.page.doc.element(*n).is_some()).collect();
            let node = elements[random.below(elements.len())];
            if random.below(6) == 0 {
                shot.scroll.insert(Document::ROOT, (0.0, random.below(60) as f32));
            }
            let style = STYLES[random.below(STYLES.len())];
            shot.page.doc.set_attribute(node, names::STYLE, style);
            shot.page.update();
            let new = shot.scene();
            // Different numbers of threads must not make a difference either.
            for r in new.differences(&scene) {
                let r = r.intersect(&area);
                if !r.is_empty() {
                    new.render(&mut pixels, stride, r, 1 + random.below(4));
                }
            }
            let mut whole = vec![0u32; area.area()];
            new.render(&mut whole, stride, area, 1);
            if let Some(i) = (0..whole.len()).find(|i| {
                let (a, b) = (pixels[*i].to_le_bytes(), whole[*i].to_le_bytes());
                a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 1)
            }) {
                let tag = shot.page.doc.element(node).unwrap().name;
                panic!(
                    "{name} seed {seed} step {step}: {tag:?} {style:?} at {},{}: {:x} instead of {:x}, areas {:?}",
                    i % stride,
                    i / stride,
                    pixels[i],
                    whole[i],
                    new.differences(&scene)
                );
            }
            scene = new;
        }
    }
}

fn count() -> u64 {
    std::env::var("SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(8)
}

#[test]
fn stacking() {
    compare("stacking", 1, count());
}
#[test]
fn backgrounds() {
    compare("backgrounds", 100, count());
}
#[test]
fn text() {
    compare("text", 200, count());
}
#[test]
fn drawings() {
    compare("svg", 300, count());
}

#[test]
fn finds_what_is_at_a_point() {
    let mut shot = Shot::new(
        "<!DOCTYPE html><html lang=\"en\"><head><title>t</title><style>body{margin:0;font:16px Boxes}
        div{width:100px;height:100px} #b{margin-top:-50px;margin-left:50px;position:relative;border-radius:50%}
        #c{position:absolute;left:0;top:200px;overflow:hidden} #d{width:300px}
        #e{position:absolute;left:300px;top:0;transform:rotate(45deg)} #f{pointer-events:none;position:absolute;top:0}
        </style></head><body><div id=\"a\">text <b id=\"t\">bold</b></div><div id=\"b\"></div>
        <div id=\"c\"><div id=\"d\"></div></div><div id=\"e\"></div><div id=\"f\"></div>
        <svg id=\"g\" width=\"100\" height=\"100\" style=\"position:absolute;left:500px;top:0\">
        <circle id=\"h\" cx=\"50\" cy=\"50\" r=\"40\"/></svg></body></html>",
    );
    let scene = shot.scene();
    let doc = &shot.page.doc;
    let at = |x: f32, y: f32| {
        let t = scene.hits(pt(x, y)).next()?;
        assert!(t.id != BoxId::VIEW);
        doc.element(t.node)?.id().map(|i| &**i)
    };
    assert_eq!(at(10.0, 40.0), Some("a"));
    assert_eq!(at(10.0, 24.0), Some("t"));
    assert_eq!(at(100.0, 100.0), Some("b"));
    // Outside of the round corner.
    assert_eq!(at(55.0, 55.0), Some("a"));
    assert_eq!(at(50.0, 250.0), Some("d"));
    assert_eq!(at(150.0, 250.0), None);
    // The corner of the square that is turned.
    assert_eq!(at(350.0, -15.0 + 100.0 + 20.0), Some("e"));
    assert_eq!(at(303.0, 3.0), None);
    assert_eq!(at(550.0, 50.0), Some("h"));
    assert_eq!(at(505.0, 5.0), Some("g"));
}
