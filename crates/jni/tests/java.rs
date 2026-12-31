//! Compiles a Java program against the classes for Android that do not need Android, and runs it
//! with the library. Skipped where there is no Java.

use std::path::{Path, PathBuf};
use std::process::Command;

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Makes the library in the way in which this test was made, and returns its folder.
fn library() -> PathBuf {
    let me = std::env::current_exe().expect("a program");
    let inner = me.ancestors().find(|d| d.ends_with("deps") || d.ends_with("build")).expect("cargo's folder");
    let dir = inner.parent().expect("a folder").to_path_buf();
    let profile = match dir.file_name().and_then(|n| n.to_str()) {
        Some("debug") | None => "dev",
        Some(p) => p,
    };
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.args(["build", "-q", "-p", "tb-jni", "--profile", profile]).current_dir(here());
    assert!(c.status().expect("cargo runs").success());
    dir
}

#[test]
fn java_program() {
    if Command::new("javac").arg("-version").output().is_err() {
        println!("skipped: there is no javac");
        return;
    }
    let to = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("java");
    let source = here().join("../../platforms/android/tinybrowser/src/main/java/org/tinybrowser");
    let mut c = Command::new("javac");
    c.args(["-encoding", "UTF-8", "--release", "8", "-Xlint:all,-options,-serial", "-Werror", "-d"]).arg(&to);
    for f in std::fs::read_dir(source).expect("the classes") {
        let path = f.expect("a file").path();
        let text = std::fs::read_to_string(&path).expect("text");
        if !text.contains("import android.") {
            c.arg(path);
        }
    }
    let out = c.arg(here().join("tests/EngineTest.java")).output().expect("javac");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut path = std::ffi::OsString::from("-Djava.library.path=");
    path.push(library());
    let mut c = Command::new("java");
    c.arg("-Xcheck:jni").arg(path).arg("-cp").arg(&to).arg("EngineTest");
    let out = c.output().expect("java");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("all is well") && !text.contains("WARNING"), "{text}");
}
