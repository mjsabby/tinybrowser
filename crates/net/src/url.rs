//! URLs as browsers understand them: <https://url.spec.whatwg.org>.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

/// An absolute URL in its normal form.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Url {
    scheme: String,
    username: String,
    password: String,
    host: Option<String>,
    port: Option<u16>,
    /// Begins with a slash, unless it is opaque as in `data:…`.
    path: String,
    opaque: bool,
    query: Option<String>,
    fragment: Option<String>,
}

fn default_port(scheme: &str) -> Option<u16> {
    Some(match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        "ftp" => 21,
        _ => return None,
    })
}

fn is_special(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

/// Which characters are escaped where.
#[derive(Clone, Copy, PartialEq)]
enum Set {
    Control,
    Fragment,
    Query,
    SpecialQuery,
    Path,
    UserInfo,
    Component,
    Form,
}

fn escapes(b: u8, set: Set) -> bool {
    if !(0x20..0x7f).contains(&b) {
        return true;
    }
    let c = b as char;
    let query = || matches!(c, ' ' | '"' | '#' | '<' | '>');
    let path = || query() || matches!(c, '?' | '^' | '`' | '{' | '}');
    let user = || path() || matches!(c, '/' | ':' | ';' | '=' | '@' | '[' | '\\' | ']' | '|');
    let component = || user() || matches!(c, '$' | '%' | '&' | '+' | ',');
    match set {
        Set::Control => false,
        Set::Fragment => matches!(c, ' ' | '"' | '<' | '>' | '`'),
        Set::Query => query(),
        Set::SpecialQuery => query() || c == '\'',
        Set::Path => path(),
        Set::UserInfo => user(),
        Set::Component => component(),
        Set::Form => component() || matches!(c, '!' | '\'' | '(' | ')' | '~'),
    }
}

fn escape(s: &str, set: Set, out: &mut String) {
    for b in s.bytes() {
        if escapes(b, set) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
}

fn escaped(s: &str, set: Set) -> String {
    let mut out = String::with_capacity(s.len());
    escape(s, set, &mut out);
    out
}

/// Escapes a text for use as a part of a URL.
pub fn encode_component(s: &str) -> String {
    escaped(s, Set::Component)
}

/// Turns `%41` into the byte that it stands for.
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let digit = |i: usize| (*b.get(i)? as char).to_digit(16);
    while i < b.len() {
        match (b[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// The pairs in a query such as `a=1&b=2`.
pub fn decode_form(s: &str) -> Vec<(String, String)> {
    let text = |s: &str| String::from_utf8_lossy(&percent_decode(&s.replace('+', " "))).into_owned();
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (name, value) = p.split_once('=').unwrap_or((p, ""));
            (text(name), text(value))
        })
        .collect()
}

pub fn encode_form<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        for (i, s) in [name, value].into_iter().enumerate() {
            if i == 1 {
                out.push('=');
            }
            for (i, part) in s.split(' ').enumerate() {
                if i > 0 {
                    out.push('+');
                }
                escape(part, Set::Form, &mut out);
            }
        }
    }
    out
}

/// Splits off the scheme, which is returned in small letters.
fn split_scheme(s: &str) -> Option<(String, &str)> {
    let (scheme, rest) = s.split_once(':')?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    ok.then(|| (scheme.to_ascii_lowercase(), rest))
}

/// Whether a part of a path is a drive of Windows, such as `C:`.
fn is_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && matches!(b[1], b':' | b'|')
}
fn starts_with_drive(s: &str) -> bool {
    s.get(..2).is_some_and(is_drive) && s[2..].chars().next().is_none_or(|c| matches!(c, '/' | '\\' | '?' | '#'))
}

fn parse_ipv4(s: &str) -> Option<Result<Ipv4Addr, ()>> {
    let s = s.strip_suffix('.').unwrap_or(s);
    let last = s.rsplit('.').next()?;
    let number = |p: &str| -> Option<u64> {
        let (digits, radix) = match p.strip_prefix("0x").or(p.strip_prefix("0X")) {
            Some("") => return Some(0),
            Some(h) => (h, 16),
            None if p.len() > 1 && p.starts_with('0') => (&p[1..], 8),
            None => (p, 10),
        };
        digits.chars().all(|c| c.is_digit(radix)).then(|| u64::from_str_radix(digits, radix).ok())?
    };
    let is_number = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) || number(last).is_some();
    if last.is_empty() || !is_number {
        return None;
    }
    let parts: Vec<Option<u64>> = s.split('.').map(|p| if p.is_empty() { None } else { number(p) }).collect();
    let parse = || {
        if parts.len() > 4 {
            return None;
        }
        let mut all = Vec::new();
        for p in &parts {
            all.push((*p)?);
        }
        let last = all.pop()?;
        if all.iter().any(|v| *v > 255) || last >= 256u64.pow(4 - all.len() as u32) {
            return None;
        }
        let high: u64 = all.iter().enumerate().map(|(i, v)| v << (8 * (3 - i))).sum();
        Some(Ipv4Addr::from((high + last) as u32))
    };
    Some(parse().ok_or(()))
}

fn write_ipv6(a: &Ipv6Addr) -> String {
    let s = a.segments();
    // The longest run of zeros is left out, the first one of the same length.
    let mut best = (0, 0);
    let mut i = 0;
    while i < 8 {
        let n = s[i..].iter().take_while(|v| **v == 0).count();
        if n > best.1 && n > 1 {
            best = (i, n);
        }
        i += n.max(1);
    }
    let join = |p: &[u16]| p.iter().map(|v| format!("{v:x}")).collect::<Vec<_>>().join(":");
    if best.1 == 0 { join(&s) } else { format!("{}::{}", join(&s[..best.0]), join(&s[best.0 + best.1..])) }
}

/// The ASCII form of a label with other characters.
fn punycode(label: &str) -> Option<String> {
    let chars: Vec<u32> = label.chars().map(u32::from).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128u32, 0u32, 72u32, basic);
    while (done as usize) < chars.len() {
        let next = *chars.iter().filter(|c| **c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for &c in &chars {
            if c < n {
                delta += 1;
            }
            if c != n {
                continue;
            }
            let mut q = delta;
            let mut k = 36;
            loop {
                let t = if k <= bias {
                    1
                } else if k >= bias + 26 {
                    26
                } else {
                    k - bias
                };
                let digit = |d: u32| char::from(if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 });
                if q < t {
                    out.push(digit(q));
                    break;
                }
                out.push(digit(t + (q - t) % (36 - t)));
                q = (q - t) / (36 - t);
                k += 36;
            }
            let mut d = if done == basic { delta / 700 } else { delta / 2 };
            d += d / (done + 1);
            let mut k = 0;
            while d > 455 {
                d /= 35;
                k += 36;
            }
            bias = k + 36 * d / (d + 38);
            delta = 0;
            done += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(format!("xn--{out}"))
}

fn parse_host(s: &str, special: bool) -> Option<String> {
    if let Some(rest) = s.strip_prefix('[') {
        let a: Ipv6Addr = rest.strip_suffix(']')?.parse().ok()?;
        return Some(format!("[{}]", write_ipv6(&a)));
    }
    let forbidden = |c: char| {
        matches!(
            c,
            '\0' | '\t' | '\n' | '\r' | ' ' | '#' | '/' | ':' | '<' | '>' | '?' | '@' | '[' | '\\' | ']' | '^' | '|'
        )
    };
    if !special {
        return (!s.contains(forbidden)).then(|| escaped(s, Set::Control));
    }
    let decoded = String::from_utf8(percent_decode(s)).ok()?;
    let mut labels = Vec::new();
    for l in decoded.replace(['\u{3002}', '\u{ff0e}', '\u{ff61}'], ".").split('.') {
        // Invisible characters do not count.
        // Wide letters are the same as others.
        let narrow = |c: char| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from((c as u32 - 0xfee0) as u8),
            _ => c,
        };
        let l: String = l
            .chars()
            .map(narrow)
            .collect::<String>()
            .to_lowercase()
            .chars()
            .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}'))
            .collect();
        labels.push(if l.is_ascii() { l } else { punycode(&l)? });
    }
    let host = labels.join(".");
    if host.is_empty() || host.contains(|c: char| forbidden(c) || c.is_ascii_control() || c == '%') {
        return None;
    }
    match parse_ipv4(&host) {
        Some(Ok(a)) => Some(a.to_string()),
        Some(Err(())) => None,
        None => Some(host),
    }
}

impl Url {
    /// Parses an absolute URL.
    pub fn parse(s: &str) -> Option<Url> {
        Url::new(s, None)
    }

    /// Parses a URL that can be relative to this one.
    pub fn join(&self, s: &str) -> Option<Url> {
        Url::new(s, Some(self))
    }

    pub fn new(s: &str, base: Option<&Url>) -> Option<Url> {
        let s = s.trim_matches(|c: char| c <= ' ');
        let clean: String;
        let s = if s.contains(['\t', '\n', '\r']) {
            clean = s.replace(['\t', '\n', '\r'], "");
            &clean
        } else {
            s
        };
        let (s, fragment) = match s.split_once('#') {
            Some((s, f)) => (s, Some(escaped(f, Set::Fragment))),
            None => (s, None),
        };
        let mut url = match split_scheme(s) {
            Some((scheme, rest)) => Url::with_scheme(scheme, rest, base)?,
            None => {
                let base = base?;
                if base.opaque {
                    // Only the fragment can be replaced.
                    if !s.is_empty() || fragment.is_none() {
                        return None;
                    }
                    base.clone()
                } else {
                    Url::relative(s, base)?
                }
            }
        };
        url.fragment = fragment;
        Some(url)
    }

    fn empty(scheme: String) -> Url {
        Url {
            scheme,
            username: String::new(),
            password: String::new(),
            host: None,
            port: None,
            path: String::new(),
            opaque: false,
            query: None,
            fragment: None,
        }
    }

    fn with_scheme(scheme: String, rest: &str, base: Option<&Url>) -> Option<Url> {
        let mut url = Url::empty(scheme);
        if url.scheme == "file" {
            return Url::file(rest, base.filter(|b| b.scheme == "file"));
        }
        let slash = |c: char| matches!(c, '/' | '\\');
        if is_special(&url.scheme) {
            if let Some(b) = base.filter(|b| b.scheme == url.scheme && !rest.starts_with("//")) {
                return Url::relative(rest, b);
            }
            url.authority(rest.trim_start_matches(slash))?;
        } else if let Some(rest) = rest.strip_prefix("//") {
            url.authority(rest)?;
        } else if rest.starts_with('/') {
            url.path_and_query(rest, "");
        } else {
            let (path, query) = split_query(rest);
            url.opaque = true;
            url.path = escaped(path, Set::Control);
            url.query = query.map(|q| escaped(q, Set::Query));
            // Spaces at the end would get lost.
            if url.path.ends_with(' ') {
                url.path.pop();
                url.path.push_str("%20");
            }
        }
        Some(url)
    }

    fn relative(s: &str, base: &Url) -> Option<Url> {
        if base.scheme == "file" {
            return Url::file(s, Some(base));
        }
        let special = base.is_special();
        let is_slash = |c: Option<char>| c == Some('/') || special && c == Some('\\');
        let mut chars = s.chars();
        let (first, second) = (chars.next(), chars.next());
        let mut url = Url { fragment: None, ..base.clone() };
        if is_slash(first) && is_slash(second) {
            url = Url::empty(base.scheme.clone());
            let rest = if special { s.trim_start_matches(['/', '\\']) } else { &s[2..] };
            url.authority(rest)?;
            return Some(url);
        }
        match first {
            None => return Some(url),
            Some('?') => url.query = Some(escaped(&s[1..], url.query_set())),
            c if is_slash(c) => url.path_and_query(s, ""),
            _ => {
                let folder = base.path.rfind('/').map_or("", |i| &base.path[..i]);
                url.path_and_query(s, folder);
            }
        }
        Some(url)
    }

    fn file(s: &str, base: Option<&Url>) -> Option<Url> {
        let mut url = Url::empty("file".into());
        url.host = Some(String::new());
        let is_slash = |c: Option<char>| matches!(c, Some('/' | '\\'));
        let mut chars = s.chars();
        let (first, second) = (chars.next(), chars.next());
        if is_slash(first) && is_slash(second) {
            let rest = &s[2..];
            let end = rest.find(['/', '\\', '?']).unwrap_or(rest.len());
            let host = &rest[..end];
            if is_drive(host) {
                // `file://C:/` has no host.
                url.path_and_query(rest, "");
                return Some(url);
            }
            if !host.is_empty() {
                let host = parse_host(host, true)?;
                url.host = Some(if host == "localhost" { String::new() } else { host });
            }
            url.path_and_query(&rest[end..], "");
            return Some(url);
        }
        if let Some(b) = base {
            url.host = b.host.clone();
        }
        if is_slash(first) {
            // The drive stays the same.
            let drive = base.and_then(|b| b.path.split('/').nth(1)).filter(|d| is_drive(d));
            let folder = match drive {
                Some(d) if !starts_with_drive(&s[1..]) => format!("/{d}"),
                _ => String::new(),
            };
            url.path_and_query(s, &folder);
            return Some(url);
        }
        let Some(b) = base else {
            url.path_and_query(s, "");
            return Some(url);
        };
        match first {
            None => (url.path, url.query) = (b.path.clone(), b.query.clone()),
            Some('?') => (url.path, url.query) = (b.path.clone(), Some(escaped(&s[1..], Set::SpecialQuery))),
            _ if starts_with_drive(s) => url.path_and_query(s, ""),
            _ => {
                let folder = b.path.rfind('/').map_or("", |i| &b.path[..i]);
                url.path_and_query(s, folder);
            }
        }
        Some(url)
    }

    fn authority(&mut self, s: &str) -> Option<()> {
        let special = self.is_special();
        let end = s.find(|c| matches!(c, '/' | '?') || special && c == '\\').unwrap_or(s.len());
        let (all, rest) = s.split_at(end);
        let host = match all.rsplit_once('@') {
            Some((user, host)) => {
                let (name, password) = user.split_once(':').unwrap_or((user, ""));
                (self.username, self.password) = (escaped(name, Set::UserInfo), escaped(password, Set::UserInfo));
                if host.is_empty() {
                    return None;
                }
                host
            }
            None => all,
        };
        let after = host.rfind(']').unwrap_or(0);
        let (host, port) = match host[after..].find(':') {
            Some(i) => (&host[..after + i], &host[after + i + 1..]),
            None => (host, ""),
        };
        if host.is_empty() && (special || !port.is_empty() || !self.username.is_empty()) {
            return None;
        }
        self.host = Some(if host.is_empty() { String::new() } else { parse_host(host, special)? });
        self.set_port(port)?;
        self.path_and_query(rest, "");
        Some(())
    }

    fn set_port(&mut self, port: &str) -> Option<()> {
        self.port = None;
        if !port.is_empty() {
            if !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let p: u16 = port
                .trim_start_matches('0')
                .parse()
                .or(if port.trim_matches('0').is_empty() { Ok(0) } else { Err(()) })
                .ok()?;
            self.port = Some(p).filter(|p| default_port(&self.scheme) != Some(*p));
        }
        Some(())
    }

    fn query_set(&self) -> Set {
        if self.is_special() { Set::SpecialQuery } else { Set::Query }
    }

    /// Takes over a path and a query. `folder` is what the path is relative to.
    fn path_and_query(&mut self, s: &str, folder: &str) {
        let (path, query) = split_query(s);
        self.query = query.map(|q| escaped(q, self.query_set()));
        self.set_path(path, folder);
    }

    fn set_path(&mut self, path: &str, folder: &str) {
        let special = self.is_special();
        let is_file = self.scheme == "file";
        let is_slash = |c: char| c == '/' || special && c == '\\';
        let mut parts: Vec<String> = folder.split('/').skip(1).map(String::from).collect();
        if path.is_empty() && folder.is_empty() && !special && self.host.is_some() {
            // `scheme://host` stays without a path.
            self.path = String::new();
            return;
        }
        let path = path.strip_prefix(is_slash).unwrap_or(path);
        let mut all = path.split(is_slash).peekable();
        while let Some(p) = all.next() {
            let is_last = all.peek().is_none();
            let dots = p.replace("%2e", ".").replace("%2E", ".");
            match &dots[..] {
                ".." => {
                    if !(is_file && parts.len() == 1 && is_drive(&parts[0])) {
                        parts.pop();
                    }
                    if is_last {
                        parts.push(String::new());
                    }
                }
                "." if is_last => parts.push(String::new()),
                "." => {}
                _ => {
                    let mut part = escaped(p, Set::Path);
                    if is_file && parts.is_empty() && is_drive(&part) {
                        part.replace_range(1..2, ":");
                    }
                    parts.push(part);
                }
            }
        }
        self.path = parts.iter().fold(String::new(), |s, p| s + "/" + p);
    }

    pub fn is_special(&self) -> bool {
        is_special(&self.scheme)
    }
    pub fn scheme(&self) -> &str {
        &self.scheme
    }
    pub fn username(&self) -> &str {
        &self.username
    }
    pub fn password(&self) -> &str {
        &self.password
    }
    /// The host without the port; empty if there is none.
    pub fn hostname(&self) -> &str {
        self.host.as_deref().unwrap_or("")
    }
    pub fn port(&self) -> Option<u16> {
        self.port
    }
    pub fn port_or_default(&self) -> Option<u16> {
        self.port.or(default_port(&self.scheme))
    }
    /// The host with the port unless that is the usual one.
    pub fn host(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.hostname()),
            None => self.hostname().to_string(),
        }
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }
    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }
    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }
    pub fn origin(&self) -> String {
        match &self.scheme[..] {
            "http" | "https" | "ws" | "wss" | "ftp" => format!("{}://{}", self.scheme, self.host()),
            "blob" => Url::parse(&self.path).map_or("null".into(), |u| u.origin()),
            _ => "null".into(),
        }
    }
    pub fn without_fragment(&self) -> Url {
        Url { fragment: None, ..self.clone() }
    }

    /// Changes a part as the property of the same name in scripts does. Values that do not
    /// fit are ignored.
    pub fn set(&mut self, part: &str, value: &str) {
        let clean = value.replace(['\t', '\n', '\r'], "");
        let value = &clean[..];
        let has_host = self.host.as_deref().is_some_and(|h| !h.is_empty()) && self.scheme != "file";
        match part {
            "protocol" => {
                let name = value.split(':').next().unwrap_or("");
                if let Some((scheme, _)) = split_scheme(&format!("{name}:"))
                    && is_special(&scheme) == self.is_special()
                    && !(scheme == "file" && (!self.username.is_empty() || self.port.is_some()))
                    && !(self.scheme == "file" && self.hostname().is_empty())
                {
                    self.scheme = scheme;
                    self.port = self.port.filter(|p| default_port(&self.scheme) != Some(*p));
                }
            }
            "username" if has_host => self.username = escaped(value, Set::UserInfo),
            "password" if has_host => self.password = escaped(value, Set::UserInfo),
            "host" | "hostname" if !self.opaque => {
                let end = value.find(|c| matches!(c, '/' | '?' | '#') || self.is_special() && c == '\\');
                let value = &value[..end.unwrap_or(value.len())];
                let after = value.rfind(']').unwrap_or(0);
                let (host, port) = match value[after..].find(':') {
                    Some(i) => (&value[..after + i], Some(&value[after + i + 1..])),
                    None => (value, None),
                };
                if host.is_empty() && (self.is_special() && self.scheme != "file" || port.is_some()) {
                    return;
                }
                if (part == "hostname" || self.scheme == "file") && port.is_some() {
                    return;
                }
                let new = if host.is_empty() { Some(String::new()) } else { parse_host(host, self.is_special()) };
                if let Some(h) = new {
                    self.host = Some(h);
                    if let Some(p) = port.filter(|p| !p.is_empty()) {
                        let digits = p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len());
                        let old = self.port;
                        if digits == 0 || self.set_port(&p[..digits]).is_none() {
                            self.port = old;
                        }
                    }
                }
            }
            "port" if has_host => {
                let digits = value.find(|c: char| !c.is_ascii_digit()).unwrap_or(value.len());
                let old = self.port;
                if digits == 0 && !value.is_empty() || self.set_port(&value[..digits]).is_none() {
                    self.port = old;
                }
            }
            "pathname" if !self.opaque => {
                let value = value.replace('?', "%3F").replace('#', "%23");
                self.path = "/".into();
                self.set_path(&value, "");
            }
            "search" => {
                let value = value.strip_prefix('?').unwrap_or(value);
                self.query = (!value.is_empty()).then(|| escaped(value, self.query_set()));
            }
            "hash" => {
                let value = value.strip_prefix('#').unwrap_or(value);
                self.fragment = (!value.is_empty()).then(|| escaped(value, Set::Fragment));
            }
            _ => {}
        }
    }

    /// The file that a `file:` URL refers to.
    pub fn to_file_path(&self) -> Option<std::path::PathBuf> {
        if self.scheme != "file" {
            return None;
        }
        let path = String::from_utf8(percent_decode(&self.path)).ok()?;
        if cfg!(windows) {
            let path = path.strip_prefix('/').filter(|p| starts_with_drive(p)).unwrap_or(&path).replace('/', "\\");
            let host = self.hostname();
            return Some(if host.is_empty() { path.into() } else { format!("\\\\{host}{path}").into() });
        }
        Some(path.into())
    }

    /// The URL of a file, relative ones being in the current folder.
    pub fn from_file_path(path: &std::path::Path) -> Option<Url> {
        let path = std::path::absolute(path).ok()?;
        let text = path.to_str()?.replace('\\', "/").replace('%', "%25").replace('#', "%23").replace('?', "%3F");
        // Paths of the kind `\\?\C:\` are not for people.
        let text = text.strip_prefix("//%3F/").unwrap_or(&text);
        Url::parse(&if text.starts_with("//") {
            format!("file:{text}")
        } else {
            format!("file:///{}", text.trim_start_matches('/'))
        })
    }
}

fn split_query(s: &str) -> (&str, Option<&str>) {
    match s.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (s, None),
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.scheme)?;
        if let Some(h) = &self.host {
            f.write_str("//")?;
            if !self.username.is_empty() || !self.password.is_empty() {
                f.write_str(&self.username)?;
                if !self.password.is_empty() {
                    write!(f, ":{}", self.password)?;
                }
                f.write_str("@")?;
            }
            f.write_str(h)?;
            if let Some(p) = self.port {
                write!(f, ":{p}")?;
            }
        } else if !self.opaque && self.path.starts_with("//") {
            // Else the path would look like a host.
            f.write_str("/.")?;
        }
        f.write_str(&self.path)?;
        if let Some(q) = &self.query {
            write!(f, "?{q}")?;
        }
        if let Some(h) = &self.fragment {
            write!(f, "#{h}")?;
        }
        Ok(())
    }
}
