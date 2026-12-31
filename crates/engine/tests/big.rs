//! Pages with many of the same thing. None of them may take a time that grows with the square of
//! their size, which would be many times the limit.

use std::fmt::Write;
use std::time::{Duration, Instant};
use tinybrowser::{Config, View};

const N: usize = 6000;

fn many(f: impl Fn(&mut String, usize)) -> String {
    let mut s = String::new();
    for i in 0..N {
        f(&mut s, i);
    }
    s
}

/// Shows a page and returns how long that takes.
fn load(html: &str) -> Duration {
    let start = Instant::now();
    let mut view = View::new(Config { manual_time: true, ..Config::default() });
    view.load_html(&format!("<!DOCTYPE html><title>Big</title>{html}"), "about:blank");
    assert!(view.settle(Duration::from_secs(60)), "it does not finish");
    view.picture();
    start.elapsed()
}

#[test]
fn time_grows_with_the_size() {
    let script = |s: &str| format!("<div id=d></div><script>const n = {N}; {s}</script>");
    let pages = [
        ("options", format!("<select>{}</select>", many(|s, i| write!(s, "<option value={i}>{i}").unwrap()))),
        (
            "chosen options",
            format!("<select multiple>{}</select>", many(|s, i| write!(s, "<option selected>{i}").unwrap())),
        ),
        (
            "radio buttons",
            format!("<form>{}</form>", many(|s, i| write!(s, "<input type=radio name=a{} checked>", i / 5).unwrap())),
        ),
        ("a sheet", format!("<style>{}</style><p>a", many(|s, i| write!(s, ".c{i} {{ width: {i}px }}").unwrap()))),
        ("boxes in a word", format!("<p>{}", many(|s, _| s.push_str("<b>a</b>")))),
        ("rows", format!("<table>{}</table>", many(|s, i| write!(s, "<tr><td>{i}<td>a").unwrap()))),
        (
            "lists in a loop",
            script(
                "for (let i = 0; i < n; i++) d.append(document.createElement('i'));
                for (let i = 0; i < d.children.length; i++) d.children[i].title = i;",
            ),
        ),
        (
            "controls",
            script(
                "const f = document.createElement('form'); d.append(f);
                for (let i = 0; i < n; i++) { const c = document.createElement('input'); c.name = 'c' + i; f.append(c); }
                for (let i = 0; i < f.elements.length; i++) f.elements[i].required = true;",
            ),
        ),
        (
            "options one by one",
            script(
                "const s = document.createElement('select'); d.append(s);
                for (let i = 0; i < n; i++) s.add(new Option('o' + i, i)); s.value = n - 1;
                for (let i = 0; i < s.options.length; i++) s.options[i].label = i;",
            ),
        ),
        (
            "custom elements",
            script(
                "customElements.define('x-a', class extends HTMLElement { connectedCallback() { this.textContent = 'a' } });
                d.innerHTML = '<x-a></x-a>'.repeat(n);",
            ),
        ),
        (
            "animations",
            script(
                "for (let i = 0; i < n; i++) {
                    const e = document.createElement('i'); d.append(e); e.animate({ opacity: [0, 1] }, 50);
                }",
            ),
        ),
        (
            "a map as a queue",
            script(
                "const m = new Map();
                for (let i = 0; i < n * 20; i++) { m.set(i, i); if (m.size > 5) m.delete(m.keys().next().value); }",
            ),
        ),
    ];
    // The first one also waits for what is only done once, such as looking for fonts.
    load("<p>a");
    for (name, html) in pages {
        let time = load(&html);
        assert!(time < Duration::from_secs(4), "{name}: {time:?}");
    }
}
