//! Compares URLs with those of Node, recorded in `urls.txt`.

use tb_net::{Url, decode_form, encode_form};

fn plain(s: &str) -> String {
    s.replace("\\t", "\t").replace("\\n", "\n").replace("\\\\", "\\")
}

#[test]
fn urls_are_like_in_node() {
    let mut wrong = 0;
    let text = include_str!("urls.txt");
    for line in text.lines() {
        let p: Vec<&str> = line.split(" | ").collect();
        let (got, want) = if p[0] == "&" {
            let pairs = decode_form(p[1]);
            let list: Vec<String> = pairs.iter().map(|(a, b)| format!("[\\\"{a}\\\",\\\"{b}\\\"]")).collect();
            let all = format!("[{}] | {}", list.join(","), encode_form(pairs.iter().map(|(a, b)| (&a[..], &b[..]))));
            (all.replace("\\\"", "\""), p[2..].join(" | ").replace("\\\\\"", "\"").replace("\\\"", "\""))
        } else if let Some(name) = p[0].strip_prefix('=') {
            let mut u = Url::parse(p[1]).unwrap();
            u.set(name, &plain(p[2]));
            (u.to_string(), p[3].to_string())
        } else {
            let base = (p[0] != "-").then(|| Url::parse(p[0]).unwrap());
            let u = Url::new(&plain(p[1]), base.as_ref());
            let (text, origin) = u.map_or(("fail".into(), String::new()), |u| (u.to_string(), u.origin()));
            (format!("{text} | {origin}"), p[2..].join(" | "))
        };
        if got != want {
            wrong += 1;
            println!("{line}\n    got  {got}\n    want {want}");
        }
    }
    assert_eq!(wrong, 0, "of {} lines", text.lines().count());
}
