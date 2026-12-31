//! HTTP/1.1 without encryption.

use crate::load::{MAX_REDIRECTS, Reply, Request, Response, is_redirect};
use crate::url::Url;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use tb_image::inflate;

/// Connections that stay open for more requests to the same host.
#[derive(Default)]
pub struct Connections(Vec<(String, BufReader<TcpStream>)>);

const CONNECT: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(120);
const MAX_HEADERS: usize = 256 * 1024;

fn other(s: &str) -> io::Error {
    io::Error::other(s.to_string())
}

/// Loads something and reports it. Returns what has to be loaded in another way.
pub fn run(open: &mut Connections, mut request: Request, mut reply: Reply) -> Option<(Request, Reply)> {
    for _ in 0..=MAX_REDIRECTS {
        match exchange(open, &request, &mut reply) {
            Err(e) => {
                reply.fail(e.to_string());
                return None;
            }
            Ok(None) => {
                reply.end();
                return None;
            }
            Ok(Some((status, to))) => {
                if let Err(why) = request.redirect(status, &to) {
                    reply.fail(why);
                    return None;
                }
                if request.url.scheme() != "http" {
                    return Some((request, reply));
                }
            }
        }
    }
    reply.fail("There are too many redirections");
    None
}

fn connect(url: &Url) -> io::Result<TcpStream> {
    let host = url.hostname().trim_matches(['[', ']']);
    let mut last = other("The host is not known");
    for a in (host, url.port_or_default().unwrap_or(80)).to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, CONNECT) {
            Ok(s) => {
                s.set_read_timeout(Some(IDLE))?;
                s.set_write_timeout(Some(IDLE))?;
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn write_request(s: &mut TcpStream, r: &Request) -> io::Result<()> {
    let mut path = r.url.path().to_string();
    if let Some(q) = r.url.query() {
        path = format!("{path}?{q}");
    }
    let mut out = format!("{} {} HTTP/1.1\r\nhost: {}\r\n", r.method, path, r.url.host());
    let has = |name: &str| r.headers.iter().any(|h| h.0.eq_ignore_ascii_case(name));
    for (name, value) in &r.headers {
        // Line breaks would start another header.
        if !name.contains(['\r', '\n', ':', ' ']) && !value.contains(['\r', '\n']) {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    for (name, value) in [("accept", "*/*"), ("accept-encoding", ENCODINGS), ("user-agent", "tinybrowser")] {
        if !has(name) {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    if !r.body.is_empty() || matches!(&r.method[..], "POST" | "PUT" | "PATCH") {
        out.push_str(&format!("content-length: {}\r\n", r.body.len()));
    }
    out.push_str("\r\n");
    s.write_all(out.as_bytes())?;
    s.write_all(&r.body)
}

fn read_line(s: &mut impl BufRead, left: &mut usize) -> io::Result<String> {
    let mut line = Vec::new();
    s.take(*left as u64).read_until(b'\n', &mut line)?;
    *left -= line.len();
    if line.pop() != Some(b'\n') {
        return Err(if *left == 0 { other("The headers are too long") } else { io::ErrorKind::UnexpectedEof.into() });
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(String::from_utf8(line).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect()))
}

/// Reads the start of an answer: the status with its reason, and the headers.
pub fn read_head(s: &mut impl BufRead) -> io::Result<(u16, String, Vec<(String, String)>)> {
    let mut left = MAX_HEADERS;
    loop {
        let line = read_line(s, &mut left)?;
        let mut parts = line.splitn(3, ' ');
        let ok = parts.next().is_some_and(|v| v.starts_with("HTTP/"));
        let status: Option<u16> = parts.next().and_then(|s| s.parse().ok());
        let Some(status) = status.filter(|_| ok) else { return Err(other("The answer is not HTTP")) };
        let reason = parts.next().unwrap_or("").to_string();
        let mut headers = Vec::new();
        loop {
            let line = read_line(s, &mut left)?;
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
            }
        }
        // Those before the real answer do not matter.
        if status >= 200 {
            return Ok((status, reason, headers));
        }
    }
}

/// Sends a request and reports the answer. Returns where to go instead, if anywhere.
fn exchange(open: &mut Connections, request: &Request, reply: &mut Reply) -> io::Result<Option<(u16, String)>> {
    let host = request.url.host();
    let kept = open.0.iter().position(|c| c.0 == host).map(|i| open.0.swap_remove(i).1);
    let mut head = None;
    let mut stream = None;
    if let Some(mut s) = kept {
        // The server can have closed it in the meantime.
        if write_request(s.get_mut(), request).is_ok()
            && let Ok(h) = read_head(&mut s)
        {
            (head, stream) = (Some(h), Some(s));
        }
    }
    let (mut stream, (status, reason, headers)) = match stream.zip(head) {
        Some(l) => l,
        None => {
            let mut s = BufReader::with_capacity(32 * 1024, connect(&request.url)?);
            write_request(s.get_mut(), request)?;
            let h = read_head(&mut s)?;
            (s, h)
        }
    };
    let header = |name: &str| headers.iter().find(|h| h.0 == name).map(|h| h.1.clone());
    let chunked = header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length: Option<u64> = header("content-length").and_then(|v| v.parse().ok());
    let empty = request.method == "HEAD" || matches!(status, 204 | 304);
    let mut keep = !header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
    let redirect = header("location").filter(|_| is_redirect(status) && request.follow);
    let report = redirect.is_none();
    let mut headers = headers.clone();
    let mut unpacker = Unpacker::new(&mut headers);
    if report {
        reply.head(Response { status, reason, headers, url: request.url.to_string() });
    }
    let mut take = |reply: &mut Reply, bytes: Vec<u8>| {
        if report {
            unpacker.data(bytes, reply);
        }
    };
    if !empty {
        let mut copy = |s: &mut BufReader<TcpStream>, reply: &mut Reply, mut left: Option<u64>| -> io::Result<()> {
            while left != Some(0) {
                if reply.is_cancelled() {
                    return Err(other("The request was cancelled"));
                }
                let mut buffer = vec![0; left.unwrap_or(u64::MAX).min(64 * 1024) as usize];
                let n = s.read(&mut buffer)?;
                if n == 0 {
                    return if left.is_none() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
                }
                buffer.truncate(n);
                left = left.map(|l| l - n as u64);
                take(reply, buffer);
            }
            Ok(())
        };
        if chunked {
            loop {
                let line = read_line(&mut stream, &mut { MAX_HEADERS })?;
                let size = line.split(';').next().unwrap_or("").trim();
                let size = u64::from_str_radix(size, 16).map_err(|_| other("The answer is damaged"))?;
                if size == 0 {
                    while !read_line(&mut stream, &mut { MAX_HEADERS })?.is_empty() {}
                    break;
                }
                copy(&mut stream, reply, Some(size))?;
                read_line(&mut stream, &mut { MAX_HEADERS })?;
            }
        } else {
            keep &= length.is_some();
            copy(&mut stream, reply, length)?;
        }
    }
    if report {
        unpacker.end(reply)?;
    }
    if keep {
        open.0.push((host, stream));
        if open.0.len() > 4 {
            open.0.remove(0);
        }
    }
    Ok(redirect.map(|r| (status, r)))
}

/// Hands content on, after its compression has been undone.
pub struct Unpacker {
    /// Nothing if it is not compressed.
    encoding: Option<String>,
    all: Vec<u8>,
}

/// What [`Unpacker`] knows, as servers want to be told.
pub const ENCODINGS: &str = "gzip, deflate, br";

impl Unpacker {
    /// Looks at the headers of an answer and leaves out those that do not fit to what is handed on.
    pub fn new(headers: &mut Vec<(String, String)>) -> Unpacker {
        let encoding = headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-encoding"));
        let encoding = encoding.map(|h| h.1.to_ascii_lowercase());
        let encoding = encoding.filter(|e| matches!(&e[..], "gzip" | "x-gzip" | "deflate" | "br"));
        if encoding.is_some() {
            let is_wrong = |n: &str| ["content-encoding", "content-length"].iter().any(|w| n.eq_ignore_ascii_case(w));
            headers.retain(|h| !is_wrong(&h.0));
        }
        Unpacker { encoding, all: Vec::new() }
    }

    pub fn data(&mut self, bytes: Vec<u8>, reply: &mut Reply) {
        if self.encoding.is_some() { self.all.extend(bytes) } else { reply.data(bytes) }
    }

    /// After everything has arrived.
    pub fn end(self, reply: &mut Reply) -> io::Result<()> {
        if let Some(e) = self.encoding.filter(|_| !self.all.is_empty()) {
            reply.data(unpack(&self.all, &e).ok_or_else(|| other("The compressed content is damaged"))?);
        }
        Ok(())
    }
}

/// Undoes the compression of content.
fn unpack(bytes: &[u8], encoding: &str) -> Option<Vec<u8>> {
    const MAX: usize = 1 << 30;
    match encoding {
        "br" => tb_image::unbrotli(bytes, MAX).ok(),
        // Some servers leave out the header.
        "deflate" => inflate::inflate_zlib(bytes, MAX).ok().or_else(|| Some(inflate::inflate(bytes, MAX).ok()?.0)),
        _ => inflate::inflate_gzip(bytes, MAX).ok(),
    }
}
