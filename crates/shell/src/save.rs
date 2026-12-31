//! Files that pages give to the user.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The folder of the user for such files.
pub fn folder() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let folder = home.map(|h| Path::new(&h).join("Downloads")).filter(|f| f.is_dir());
    folder.unwrap_or_else(|| PathBuf::from("."))
}

/// A name that a page has chosen can contain anything; what is returned stays in its folder.
fn clean(name: &str) -> String {
    let bad = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    let name: String = name.chars().map(|c| if bad(c) { '_' } else { c }).take(120).collect();
    let name = name.trim_matches([' ', '.']).to_string();
    if name.is_empty() { "download".into() } else { name }
}

/// Writes a file, next to those that are there already. Returns its path.
pub fn save(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let name = clean(name);
    let (stem, extension) = match name.rsplit_once('.').filter(|n| !n.0.is_empty()) {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name, String::new()),
    };
    for n in 0..10_000 {
        let number = if n == 0 { String::new() } else { format!(" ({n})") };
        let path = folder.join(format!("{stem}{number}{extension}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => return f.write_all(bytes).map(|()| path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean("data 1.csv"), "data 1.csv");
        assert_eq!(clean("../../.bashrc"), "_.._.bashrc");
        assert_eq!(clean("C:\\a\n"), "C__a_");
        assert_eq!(clean(".."), "download");
        let folder = std::env::temp_dir().join(format!("tb-save-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let names: Vec<PathBuf> = (0..3).map(|_| save(&folder, "/a.b.csv", b"x").unwrap()).collect();
        let expected = ["_a.b.csv", "_a.b (1).csv", "_a.b (2).csv"].map(|n| folder.join(n));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(names, expected);
    }
}
