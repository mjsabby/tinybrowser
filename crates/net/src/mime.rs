//! Kinds of content.

/// The kind and the parameters of a value such as `text/html; charset=utf-8`.
pub fn parse(s: &str) -> (String, Vec<(String, String)>) {
    let mut parts = s.split(';');
    let kind = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let parameter = |p: &str| {
        let (name, value) = p.split_once('=')?;
        Some((name.trim().to_ascii_lowercase(), value.trim().trim_matches('"').to_string()))
    };
    (kind, parts.filter_map(parameter).collect())
}

/// Guesses the kind of a file by its name.
pub fn of_path(path: &str) -> &'static str {
    let ending = path.rsplit(['/', '\\']).next().and_then(|n| n.rsplit_once('.')).map_or("", |n| n.1);
    match &ending.to_ascii_lowercase()[..] {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" | "map" => "application/json",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "txt" | "md" | "log" => "text/plain",
        "xml" => "text/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Text from bytes in the encoding of a header or of a mark at the start. Only UTF-8 and
/// UTF-16 are known, and Latin 1 with the additions of Windows.
pub fn decode_text(bytes: &[u8], content_type: &str) -> String {
    let wide = |b: &[u8], get: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| get([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => return String::from_utf8_lossy(rest).into_owned(),
        [0xff, 0xfe, rest @ ..] => return wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return wide(rest, u16::from_be_bytes),
        _ => {}
    }
    let charset = parse(content_type).1.into_iter().find(|p| p.0 == "charset").map(|p| p.1.to_ascii_lowercase());
    match charset.as_deref() {
        Some("utf-16" | "utf-16le") => wide(bytes, u16::from_le_bytes),
        Some("utf-16be") => wide(bytes, u16::from_be_bytes),
        Some("iso-8859-1" | "latin1" | "windows-1252" | "us-ascii" | "ascii") => {
            bytes.iter().map(|b| latin(*b)).collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn latin(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039, 0x152, 0x8d, 0x17d,
        0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d,
        0x17e, 0x178,
    ];
    match b {
        0x80..=0x9f => char::from_u32(HIGH[b as usize - 0x80] as u32).unwrap_or('\u{fffd}'),
        _ => b as char,
    }
}
