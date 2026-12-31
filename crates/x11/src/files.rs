//! Asking the user for files, with programs that desktops bring along.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::rc::Rc;
use std::time::UNIX_EPOCH;
use tinybrowser::{File, mime};

/// Lets the user choose. Returns nothing if there is no way to ask. This takes as long as the
/// user needs.
pub fn ask(multiple: bool, accept: &str) -> Option<Vec<PathBuf>> {
    let kinds: Vec<&str> = accept.split(',').map(str::trim).filter(|k| !k.is_empty()).collect();
    // Only names can be shown, not types.
    let patterns: Option<Vec<String>> = kinds.iter().map(|k| k.strip_prefix('.').map(|k| format!("*.{k}"))).collect();
    let patterns = patterns.filter(|p| !p.is_empty()).map(|p| p.join(" "));

    let mut zenity = Command::new("zenity");
    zenity.args(["--file-selection", "--separator=\n"]);
    if multiple {
        zenity.arg("--multiple");
    }
    if let Some(p) = &patterns {
        zenity.arg(format!("--file-filter={p}")).arg("--file-filter=*");
    }
    let mut kdialog = Command::new("kdialog");
    if multiple {
        kdialog.args(["--multiple", "--separate-output"]);
    }
    kdialog.args(["--getopenfilename", "."]);
    if let Some(p) = patterns {
        kdialog.arg(p);
    }
    let Output { stdout, .. } = zenity.output().or_else(|_| kdialog.output()).ok()?;
    let text = String::from_utf8(stdout).ok()?;
    Some(text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
}

/// Reads files for a page. Those that cannot be read are left out.
pub fn read(paths: &[PathBuf]) -> Vec<File> {
    let one = |p: &Path| {
        let bytes: Rc<[u8]> = std::fs::read(p).ok()?.into();
        let modified = p.metadata().and_then(|m| m.modified()).ok()?;
        let modified = modified.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64);
        let name = p.file_name()?.to_string_lossy().into_owned();
        Some(File { kind: mime::of_path(&name).to_string(), name, bytes, modified })
    };
    paths.iter().filter_map(|p| one(p)).collect()
}
