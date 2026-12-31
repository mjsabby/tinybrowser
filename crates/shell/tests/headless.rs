//! Runs the program without a window.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let f = std::env::temp_dir().join(format!("tb-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&f).unwrap();
        Folder(f)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn run(args: &[&str], input: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tb"));
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

const PAGE: &str = "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>Test</title>\
    <style>body { margin: 0; background: #00f } div { height: 1000px; width: 10px; background: #f00 }</style></head>\
    <body><div></div><script>console.log('hi'); console.warn('careful')</script></body></html>";

#[test]
fn scripts() {
    let f = Folder::new("scripts");
    let page = f.file("a b.html");
    std::fs::write(&page, PAGE).unwrap();
    std::fs::write(f.file("data.json"), "[1, 2, 3]").unwrap();
    let sum = "fetch('data.json').then((r) => r.json()).then((l) => l.reduce((a, b) => a + b))";
    let out = run(&["--eval", "document.title", "--eval", sum, &page], "");
    assert_eq!(text(&out.stdout), "\"Test\"\n6\n");
    assert_eq!(text(&out.stderr), "hi\nwarning: careful\n");
    assert!(out.status.success());

    let out = run(&["--eval", "missing", "--size=200x100", "--eval", "innerWidth", "-"], PAGE);
    assert_eq!(text(&out.stdout), "200\n");
    assert!(text(&out.stderr).contains("tb: ReferenceError: missing is not defined"));
    assert_eq!(out.status.code(), Some(1));

    let out = run(&["--headless", &f.file("nothing.html")], "");
    assert!(text(&out.stderr).contains("There is no file"));
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(run(&["--wrong"], "").status.code(), Some(2));
    assert!(text(&run(&["--help"], "").stdout).contains("--screenshot"));
}

#[test]
fn pictures() {
    let f = Folder::new("pictures");
    let read = |name: &str| tb_image::decode(&std::fs::read(f.file(name)).unwrap()).unwrap();
    let args = ["--size", "100x50", "--scale", "2", "--screenshot"];
    for (name, more, width, height) in
        [("a.png", &[][..], 200, 100), ("b.png", &["--full"], 200, 2000), ("c.jpg", &["--full"], 200, 2000)]
    {
        let file = f.file(name);
        let out = run(&[&args[..], &[&file], more, &["-"]].concat(), PAGE);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let picture = read(name);
        assert_eq!((picture.width, picture.height), (width, height), "{name}");
    }
    let out = run(&["--screenshot", &f.file("a.gif"), "-"], PAGE);
    assert!(text(&out.stderr).contains("only .png and .jpg"));
}

#[test]
fn downloads() {
    let f = Folder::new("downloads");
    let page = "<!DOCTYPE html><html lang=en><head><title>a</title></head><body>\
        <a id=a download='../a.csv' href='data:text/csv,1,2'>a</a><script>a.click()</script></body></html>";
    let out = run(&["--headless", "--downloads", &f.file(""), "-"], page);
    assert!(text(&out.stderr).contains("saved: "), "{}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(f.file("a.csv")).unwrap(), "1,2");
}
