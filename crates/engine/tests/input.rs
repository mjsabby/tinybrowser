//! Uses pages as `input/*.txt` say and compares what they tell with what Chromium's tell
//! (`input/*.ref`, written by `record.js`). Differences that are meant to be there stand in
//! `input/*.diff`; `RECORD=1` writes those files again.

mod driver;

use driver::Driver;
use std::path::Path;

/// The lines that only one of two texts has, each with the action it belongs to.
fn differences(theirs: &[&str], ours: &[&str]) -> String {
    let (n, m) = (theirs.len(), ours.len());
    // How many lines the rests have in common.
    let mut same = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            same[i][j] = if theirs[i] == ours[j] { same[i + 1][j + 1] + 1 } else { same[i + 1][j].max(same[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut out, mut action, mut told) = (String::new(), "", "");
    while i < n || j < m {
        if i < n && j < m && theirs[i] == ours[j] {
            if theirs[i].starts_with("> ") {
                action = theirs[i];
            }
            (i, j) = (i + 1, j + 1);
            continue;
        }
        if action != told {
            out += &format!("{action}\n");
            told = action;
        }
        if j >= m || i < n && same[i + 1][j] >= same[i][j + 1] {
            out += &format!("-{}\n", theirs[i]);
            i += 1;
        } else {
            out += &format!("+{}\n", ours[j]);
            j += 1;
        }
    }
    out
}

fn check(name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/input");
    let read = |kind: &str| std::fs::read_to_string(dir.join(format!("{name}.{kind}")));
    let mut d = Driver::new(&dir.join(format!("{name}.html")));
    d.run_all(&read("txt").expect("the actions"));
    let theirs = read("ref").expect("the recording");
    let ours: Vec<&str> = d.out.iter().flat_map(|l| l.split('\n')).collect();
    let new = differences(&theirs.lines().collect::<Vec<_>>(), &ours);
    let known = read("diff").unwrap_or_default();
    if std::env::var_os("RECORD").is_some() {
        let file = dir.join(format!("{name}.diff"));
        if new.is_empty() {
            let _ = std::fs::remove_file(file);
        } else {
            std::fs::write(file, new).expect("can be written");
        }
        return;
    }
    if new != known {
        let old: Vec<&str> = known.lines().collect();
        panic!("{name} behaves differently:\n{}", differences(&old, &new.lines().collect::<Vec<_>>()));
    }
}

macro_rules! pages {
    ($($name:ident)*) => { $(#[test] fn $name() { check(stringify!($name)); })* };
}

pages! { mouse keys forms select wheel touch drag open clip lists names }
