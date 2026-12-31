//! Asking the user for files.

use crate::sys::{self, Handle, OpenFile};
use std::path::PathBuf;
use std::ptr::{null, null_mut};

/// Shows the window of the system for that. Other windows of the program go on in the meantime.
pub fn ask(window: Handle, multiple: bool, accept: &str) -> Vec<PathBuf> {
    // Only names can be shown, not types.
    let one = |k: &str| k.trim().strip_prefix('.').map(|k| format!("*.{k}"));
    let patterns: Option<Vec<String>> = accept.split(',').filter(|k| !k.trim().is_empty()).map(one).collect();
    let patterns = patterns.unwrap_or_default().join(";");
    let mut filter: Vec<u16> = Vec::new();
    for part in [&patterns, &patterns, "*.*", "*.*"].iter().skip(if patterns.is_empty() { 2 } else { 0 }) {
        filter.extend(sys::wide(part));
    }
    filter.push(0);
    let mut out = vec![0u16; 1 << 16];
    const MULTIPLE: u32 = 0x200;
    // In the way of the explorer, an existing file and folder, the current folder stays as it is,
    // and nothing about writing.
    const FLAGS: u32 = 0x8_0000 | 0x1000 | 0x800 | 0x8 | 0x4;
    let mut o = OpenFile {
        size: size_of::<OpenFile>() as u32,
        owner: window,
        instance: null_mut(),
        filter: filter.as_ptr(),
        custom_filter: null_mut(),
        max_custom_filter: 0,
        filter_index: 1,
        file: out.as_mut_ptr(),
        max_file: out.len() as u32,
        file_title: null_mut(),
        max_file_title: 0,
        initial_folder: null(),
        title: null(),
        flags: if multiple { FLAGS | MULTIPLE } else { FLAGS },
        file_offset: 0,
        file_extension: 0,
        default_extension: null(),
        data: 0,
        hook: null_mut(),
        template: null(),
        reserved: null_mut(),
        reserved2: 0,
        flags_ex: 0,
    };
    // SAFETY: Everything that it refers to lives until it returns.
    if unsafe { sys::GetOpenFileNameW(&mut o) } == 0 {
        return Vec::new();
    }
    paths(&out)
}

/// Either one path, or a folder and the names of files in it.
fn paths(out: &[u16]) -> Vec<PathBuf> {
    let parts: Vec<String> = out.split(|c| *c == 0).take_while(|p| !p.is_empty()).map(sys::from_wide).collect();
    match &parts[..] {
        [] => Vec::new(),
        [one] => vec![one.into()],
        [folder, names @ ..] => names.iter().map(|n| PathBuf::from(folder).join(n)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let out = |s: &str| paths(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(out("C:\\a.txt\0\0\0"), [PathBuf::from("C:\\a.txt")]);
        assert_eq!(out("C:\\d\0a.txt\0b.txt\0\0"), [PathBuf::from("C:\\d\\a.txt"), PathBuf::from("C:\\d\\b.txt")]);
        assert!(out("\0\0").is_empty());
    }
}
