//! Loading with the program `curl`, which nearly every system brings along.
//!
//! The engine does not encrypt connections itself: that is best left to something which gets
//! fixes together with the system. Where there is no better way, this one works.

use crate::http::{read_head, redirect};
use crate::load::{Loader, Queue, Reply, Request, Response, add};
use std::io::{BufReader, Error, Read, Result, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// Loads `https:` and `http:` addresses by running `curl`.
///
/// ```
/// use tb_net::{Curl, Network};
///
/// let net = Network::default().or(Curl::default());
/// ```
pub struct Curl {
    program: PathBuf,
    queue: Arc<Mutex<Queue>>,
}

impl Default for Curl {
    fn default() -> Curl {
        Curl::new("curl")
    }
}

impl Curl {
    pub fn new(program: impl Into<PathBuf>) -> Curl {
        Curl { program: program.into(), queue: Arc::default() }
    }
}

/// How many of them run at the same time.
const MAX_THREADS: usize = 8;
/// More than this does not fit into a line of the settings.
const MAX_LINE: usize = 1 << 20;

impl Loader for Curl {
    fn load(&self, request: Request, reply: Reply) {
        if !matches!(request.url.scheme(), "http" | "https") {
            return reply.fail(format!("\"{}:\" cannot be loaded", request.url.scheme()));
        }
        let program = self.program.clone();
        add(&self.queue, MAX_THREADS, request, reply, move || {
            let program = program.clone();
            move |request, mut reply: Reply| match run(&program, request, &mut reply) {
                Ok(()) => reply.end(),
                Err(e) => reply.fail(e.to_string()),
            }
        });
    }
}

/// A line of the settings.
fn set(out: &mut Vec<u8>, name: &str, value: &[u8]) {
    out.extend(name.as_bytes());
    out.extend(b" = \"");
    for b in value {
        match b {
            b'"' | b'\\' => out.extend([b'\\', *b]),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            0x0b => out.extend(b"\\v"),
            _ => out.push(*b),
        }
    }
    out.extend(b"\"\n");
}

/// A file that nobody else can read, for as long as it is needed.
struct Secret(PathBuf);

impl Secret {
    fn new(bytes: &[u8]) -> Result<Secret> {
        use std::hash::{BuildHasher, Hasher, RandomState};
        let name = format!("tinybrowser-{:016x}", RandomState::new().build_hasher().finish());
        let path = std::env::temp_dir().join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        let out = Secret(path);
        file.write_all(bytes)?;
        Ok(out)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        drop(std::fs::remove_file(&self.0));
    }
}

/// What `curl` should do. This goes through a pipe, so that other users of the computer do not
/// see headers and content in the list of programs.
fn settings(r: &Request) -> Result<(Vec<u8>, Option<Secret>)> {
    let mut out = b"silent\nshow-error\ninclude\ncompressed\nno-buffer\ngloboff\nsuppress-connect-headers\n".to_vec();
    out.extend(b"connect-timeout = 20\nspeed-time = 120\nspeed-limit = 1\nmax-redirs = 20\n");
    out.extend(b"proto = \"=http,https\"\nproto-redir = \"=http,https\"\n");
    if r.follow {
        out.extend(b"location\n");
    }
    let mut url = r.url.clone();
    url.set("hash", "");
    set(&mut out, "url", url.to_string().as_bytes());
    let has = |name: &str| r.headers.iter().any(|h| h.0.eq_ignore_ascii_case(name));
    for (name, value) in &r.headers {
        // It says itself which kinds of compression it knows.
        let is_valid = !name.contains(['\r', '\n', ':', ' ']) && !value.contains(['\r', '\n']);
        if is_valid && !name.eq_ignore_ascii_case("accept-encoding") {
            let line = if value.is_empty() { format!("{name};") } else { format!("{name}: {value}") };
            set(&mut out, "header", line.as_bytes());
        }
    }
    if !has("user-agent") {
        set(&mut out, "user-agent", b"tinybrowser");
    }
    let mut secret = None;
    let sends = !r.body.is_empty() || matches!(&r.method[..], "POST" | "PUT" | "PATCH");
    if sends {
        if !has("content-type") {
            set(&mut out, "header", b"content-type:");
        }
        if r.body.len() <= MAX_LINE && !r.body.contains(&0) {
            set(&mut out, "data-raw", &r.body);
        } else {
            let file = Secret::new(&r.body)?;
            set(&mut out, "data-binary", format!("@{}", file.0.display()).as_bytes());
            secret = Some(file);
        }
    }
    match &r.method[..] {
        "HEAD" => out.extend(b"head\n"),
        "GET" if !sends => {}
        "POST" => {}
        m => set(&mut out, "request", m.as_bytes()),
    }
    Ok((out, secret))
}

/// Ends the program if it is not needed any more.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

fn run(program: &PathBuf, request: Request, reply: &mut Reply) -> Result<()> {
    let (settings, _secret) = settings(&request)?;
    let mut c = Command::new(program);
    // The settings of the user could change what comes out.
    c.args(["-q", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c
        .spawn()
        .map_err(|e| Error::other(format!("{} cannot be loaded without the program curl ({e})", request.url)))?;
    let mut child = Running(child);
    if let Some(mut to) = child.0.stdin.take() {
        // If this fails, the program tells why.
        drop(to.write_all(&settings));
    }
    let Some(out) = child.0.stdout.take() else { return Err(Error::other("There is no answer")) };
    let mut out = BufReader::with_capacity(1 << 16, out);
    let mut url = request.url.clone();
    loop {
        let Ok((status, reason, mut headers)) = read_head(&mut out) else { return finish(child) };
        let to = headers.iter().find(|h| h.0 == "location").map(|h| h.1.clone());
        if request.follow
            && matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(to) = to
        {
            // Another head follows.
            url = redirect(&url, &to).ok_or_else(|| Error::other("The new URL is not valid"))?;
            continue;
        }
        if headers.iter().any(|h| h.0 == "content-encoding") {
            // It has been unpacked.
            headers.retain(|h| h.0 != "content-encoding" && h.0 != "content-length");
        }
        reply.head(Response { status, reason, headers, url: url.to_string() });
        break;
    }
    let mut buffer = vec![0; 1 << 16];
    loop {
        if reply.is_cancelled() {
            return Err(Error::other("The request was cancelled"));
        }
        match out.read(&mut buffer)? {
            0 => return finish(child),
            n => reply.data(buffer[..n].to_vec()),
        }
    }
}

/// Finds out whether everything went well.
fn finish(mut child: Running) -> Result<()> {
    let mut text = String::new();
    if let Some(mut e) = child.0.stderr.take() {
        drop(e.read_to_string(&mut text));
    }
    if child.0.wait()?.success() {
        return Ok(());
    }
    // `curl: (6) Could not resolve host: x`
    let why = text.trim().rsplit_once(") ").map_or(text.trim(), |t| t.1);
    Err(Error::other(if why.is_empty() { "The connection failed" } else { why }.to_string()))
}
