//! Compares positions with those that Chromium finds for the same pages. `record.js` writes
//! what is expected; the pages in `random.txt` were made by `tools/layout_fuzz.js`.

mod common;

use common::Page;

/// Elements that have areas in Chromium for no good reason.
const IGNORED: [&str; 4] = ["br", "col", "colgroup", "source"];

fn compare(name: &str, source: &str, expected: &str) -> usize {
    let page = Page::new(source);
    let mut bad = 0;
    let areas = page.areas();
    let expected: Vec<&str> = expected.trim().lines().collect();
    assert_eq!(areas.len(), expected.len(), "{name}: another number of elements");
    for ((_, tag, own), line) in areas.iter().zip(expected) {
        let mut parts = line.split(' ');
        assert_eq!(parts.next(), Some(&tag[..]), "{name}: another element");
        let theirs: Vec<f32> = parts.map(|v| v.parse().expect("a number")).collect();
        // What has no size can be on either side of a line break.
        let empty = own[2] * own[3] == 0.0 && theirs[2] * theirs[3] == 0.0;
        let same = empty || own.iter().zip(&theirs).all(|(a, b)| (a - b).abs() <= 0.06);
        if !same && !IGNORED.contains(&tag.split('#').next().unwrap_or_default()) {
            eprintln!("{name}: {tag} is at {own:?} instead of {theirs:?}");
            bad += 1;
        }
    }
    bad
}

#[test]
fn pages() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pages");
    let mut bad = 0;
    let mut count = 0;
    for entry in std::fs::read_dir(dir).expect("the pages") {
        let path = entry.expect("a file").path();
        if path.extension().is_some_and(|e| e == "html") {
            let read = |p: &std::path::Path| std::fs::read_to_string(p).expect("a readable file");
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            bad += compare(&name, &read(&path), &read(&path.with_extension("txt")));
            count += 1;
        }
    }
    assert!(count >= 6);
    assert_eq!(bad, 0, "elements are somewhere else");
}

#[test]
fn random_pages() {
    let all = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/random.txt")).expect("the pages");
    let head = "<!DOCTYPE html><html><head><title>t</title><style>body { font: 16px Boxes; margin: 8px; \
                width: 600px }</style></head><body>";
    let mut bad = 0;
    let mut count = 0;
    for (i, page) in all.split("\n\n").filter(|p| !p.trim().is_empty()).enumerate() {
        let (body, expected) = page.trim().split_once('\n').expect("a page and its elements");
        let expected = format!("html 0 0 0 0\nhead 0 0 0 0\ntitle 0 0 0 0\nstyle 0 0 0 0\n{expected}");
        let source = format!("{head}{body}</body></html>");
        let page = Page::new(&source);
        // The root is not in the file.
        let root = page.areas()[0].2;
        let expected =
            expected.replacen("html 0 0 0 0", &format!("html {} {} {} {}", root[0], root[1], root[2], root[3]), 1);
        let n = compare(&format!("page {}", i + 1), &source, &expected);
        if n > 0 {
            eprintln!("    {body}");
        }
        bad += usize::from(n > 0);
        count += 1;
    }
    assert!(count >= 100);
    assert_eq!(bad, 0, "pages are different");
}
