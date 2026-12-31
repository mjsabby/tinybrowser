//! Reads an HTML file and prints it again as the parser understood it, and to the
//! error output what is wrong with it. With `--time`, only measures the time.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let time = args.iter().any(|a| a == "--time");
    for path in args.iter().filter(|a| *a != "--time") {
        let source = std::fs::read_to_string(path).expect("a text file");
        let start = std::time::Instant::now();
        let (doc, problems) = tb_dom::html::parse(&source);
        if time {
            println!("{path}: {} bytes, {} nodes in {:?}", source.len(), doc.capacity(), start.elapsed());
        } else {
            println!("{}", doc.inner_html(tb_dom::Document::ROOT));
        }
        problems.iter().for_each(|p| eprintln!("{path}:{p}"));
    }
}
