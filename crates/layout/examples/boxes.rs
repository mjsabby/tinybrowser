//! Prints where the elements of pages are: `boxes page.html…`. With `--lines` also the
//! text of each line, with `--time` only how long it takes. `--font file` writes the font that tests use.

#[path = "../tests/common/mod.rs"]
mod common;

fn main() {
    let mut lines = false;
    let mut time = false;
    let mut args = std::env::args().skip(1);
    while let Some(file) = args.next() {
        match &file[..] {
            "--font" => {
                let to = args.next().expect("a file");
                std::fs::write(&to, tb_text::box_font()).expect("the font can be written");
            }
            "--lines" => lines = true,
            "--time" => time = true,
            _ => page(&file, lines, time),
        }
    }
}

fn page(file: &str, lines: bool, time: bool) {
    let source = std::fs::read_to_string(file).expect("a readable file");
    let started = std::time::Instant::now();
    let page = common::Page::new(&source);
    if time {
        println!("{file}: {:?}", started.elapsed());
        return;
    }
    println!("# {file}");
    for (node, name, [x, y, w, h]) in page.areas() {
        println!("{name} {x:.2} {y:.2} {w:.2} {h:.2}");
        if lines {
            page.lines(node).iter().for_each(|l| println!("    {l}"));
        }
    }
}
