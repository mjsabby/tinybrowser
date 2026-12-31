//! Compiles a C program against the header and the library and runs it.

use std::path::Path;
#[cfg(unix)]
use std::{path::PathBuf, process::Command};

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Makes the library in the way in which this test was made, and returns its folder.
#[cfg(unix)]
fn library() -> PathBuf {
    let me = std::env::current_exe().expect("a program");
    let inner = me.ancestors().find(|d| d.ends_with("deps") || d.ends_with("build")).expect("cargo's folder");
    let dir = inner.parent().expect("a folder").to_path_buf();
    let profile = match dir.file_name().and_then(|n| n.to_str()) {
        Some("debug") | None => "dev",
        Some(p) => p,
    };
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.args(["build", "-q", "-p", "tb-ffi", "--profile", profile]).current_dir(here());
    assert!(c.status().expect("cargo runs").success());
    dir
}

#[test]
#[cfg(unix)]
fn c_program() {
    let dir = library();
    let to = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("c-test");
    let mut c = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()));
    c.args(["-std=gnu11", "-Wall", "-Wextra", "-Werror", "-O1", "-I"]).arg(here().join("include"));
    c.arg(here().join("tests/test.c")).arg(dir.join("libtinybrowser.a")).arg("-o").arg(&to);
    c.args(["-lpthread", "-ldl", "-lm"]);
    assert!(c.status().expect("a C compiler").success());
    let out = Command::new(&to).output().expect("runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("all is well"));
}

/// Every function in the header is there, and every function is in the header.
#[test]
fn header_is_complete() {
    let header = std::fs::read_to_string(here().join("include/tinybrowser.h")).expect("the header");
    let mut declared: Vec<String> = Vec::new();
    let code = strip_comments(&header);
    for (i, _) in code.match_indices("tb_") {
        let word: String = code[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let is_start = !code[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        if is_start && code[i + word.len()..].starts_with('(') {
            declared.push(word);
        }
    }
    let mut defined = Vec::new();
    for f in std::fs::read_dir(here().join("src")).expect("the sources") {
        let text = std::fs::read_to_string(f.expect("a file").path()).expect("text");
        for (i, k) in text.match_indices("extern \"C\" fn tb_") {
            let name = &text[i + k.len() - 3..];
            defined.push(name.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>());
        }
        // Those that a macro makes.
        let arrays = text.lines().map(str::trim).filter(|l| l.starts_with("tb_value_") && l.split(' ').count() == 3);
        defined.extend(arrays.map(|l| l.split(' ').next().unwrap_or("").to_string()));
    }
    declared.sort();
    defined.sort();
    assert_eq!(declared, defined);
}

fn strip_comments(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out += &rest[..i];
        rest = rest[i..].find("*/").map_or("", |j| &rest[i + j + 2..]);
    }
    out + rest
}
