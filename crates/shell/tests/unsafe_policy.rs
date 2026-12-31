//! Checks what the project promises about its code: `unsafe` only where it is allowed, and
//! nothing from elsewhere.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the project exists")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(folder).expect("a folder").flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Folders and files that may contain `unsafe`.
fn allowed() -> Vec<String> {
    let text = read(&root().join("tools/unsafe-allowlist.txt"));
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

/// The code without comments and texts.
fn code(source: &str) -> String {
    let b = source.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let rest = &source.as_bytes()[i..];
        let end = |s: &str, from: usize| source[i + from..].find(s).map_or(b.len(), |n| i + from + n + s.len());
        let is_name = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        if rest.starts_with(b"//") {
            i = end("\n", 0);
            out.push('\n');
        } else if rest.starts_with(b"/*") {
            i = end("*/", 2);
        } else if (rest.starts_with(b"r\"") || rest.starts_with(b"r#\"")) && (i == 0 || !is_name(b[i - 1])) {
            i = if rest[1] == b'"' { end("\"", 2) } else { end("\"#", 3) };
        } else if rest[0] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if rest[0] == b'\'' && (rest.get(1) == Some(&b'\\') || rest.get(2) == Some(&b'\'')) {
            i += if rest[1] == b'\\' { 3 } else { 2 };
            while i < b.len() && b[i] != b'\'' {
                i += 1;
            }
            i += 1;
        } else {
            out.push(if rest[0].is_ascii() { rest[0] as char } else { '?' });
            i += 1;
        }
    }
    out
}

fn has_unsafe(source: &str) -> bool {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    code(source).split(|c| !is_name(c)).any(|w| w == "unsafe")
}

#[test]
fn unsafe_code_is_only_where_it_is_allowed() {
    assert!(has_unsafe("fn f() { let a = '\"'; unsafe { g() } }"));
    assert!(!has_unsafe("// unsafe\nfn f() { \"unsafe \\\" unsafe\"; r#\"unsafe\"#; unsafe_code }"));

    let (root, allowed) = (root(), allowed());
    let mut all = Vec::new();
    files(&root.join("crates"), &mut all);
    assert!(all.len() > 100, "the files have not been found");
    let mut used = vec![false; allowed.len()];
    for f in all {
        let name = f.strip_prefix(&root).expect("is inside").to_string_lossy().replace('\\', "/");
        if !has_unsafe(&read(&f)) {
            continue;
        }
        match allowed.iter().position(|a| name.starts_with(a.as_str())) {
            Some(i) => used[i] = true,
            None => panic!("{name} contains unsafe code, but is not in tools/unsafe-allowlist.txt"),
        }
    }
    let not_used: Vec<_> = allowed.iter().zip(used).filter(|a| !a.1).map(|a| a.0).collect();
    assert!(not_used.is_empty(), "these do not need to be in tools/unsafe-allowlist.txt: {not_used:?}");
}

#[test]
fn crates_forbid_unsafe_code() {
    let (root, allowed) = (root(), allowed());
    assert!(read(&root.join("Cargo.toml")).contains("unsafe_code = \"forbid\""));
    for e in std::fs::read_dir(root.join("crates")).expect("a folder").flatten() {
        let folder = format!("crates/{}/", e.file_name().to_string_lossy());
        let manifest = read(&e.path().join("Cargo.toml"));
        let forbids = manifest.contains("[lints]\nworkspace = true");
        assert!(forbids || allowed.iter().any(|a| a.starts_with(&folder)), "{folder} does not take over the lints");
    }
}

#[test]
fn nothing_comes_from_elsewhere() {
    let lock = read(&root().join("Cargo.lock"));
    assert!(lock.contains("name = \"tinybrowser\""));
    assert!(!lock.contains("source = "), "there is a dependency from outside of the project");
}
