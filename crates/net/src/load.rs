//! Requests and the loader that comes with the engine.

use crate::http;
use crate::mime;
use crate::url::{Url, percent_decode};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether to go on to where an answer refers to.
    pub follow: bool,
}

impl Request {
    pub fn get(url: Url) -> Request {
        Request { method: "GET".into(), url, headers: Vec::new(), body: Vec::new(), follow: true }
    }

    /// Changes it to what an answer refers to. Loaders do this up to [`MAX_REDIRECTS`] times if
    /// `follow` is set.
    pub fn redirect(&mut self, status: u16, to: &str) -> Result<(), String> {
        let url = redirect(&self.url, to).ok_or("The new URL is not valid")?;
        if !matches!(url.scheme(), "http" | "https") {
            // Or a server could make a page read files.
            return Err(format!("The server refers to {url}, which is not allowed"));
        }
        if status == 303 && self.method != "HEAD" || matches!(status, 301 | 302) && self.method == "POST" {
            self.method = "GET".into();
            self.body.clear();
            self.headers.retain(|h| !h.0.to_ascii_lowercase().starts_with("content-"));
        }
        if url.origin() != self.url.origin() {
            // This was not meant for the other server.
            self.headers.retain(|h| !h.0.eq_ignore_ascii_case("authorization"));
        }
        self.url = url;
        Ok(())
    }
}

/// More redirections than this are taken for an endless loop.
pub const MAX_REDIRECTS: u32 = 20;

/// Whether an answer with this status refers to another place if it has a `location`.
pub fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Where an answer refers to. The part after `#` stays.
pub fn redirect(from: &Url, to: &str) -> Option<Url> {
    let mut url = from.join(to)?;
    if url.fragment().is_none()
        && let Some(f) = from.fragment()
    {
        url.set("hash", f);
    }
    Some(url)
}

/// The start of an answer; the content follows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    /// Where the content comes from in the end.
    pub url: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| &h.1[..])
    }
}

/// What a loader reports about a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Head(Response),
    Data(Vec<u8>),
    End,
    Failed(String),
}

/// The way back from a loader. Can be used on any thread.
pub struct Reply {
    id: u64,
    to: Sender<(u64, Message)>,
    wake: Arc<dyn Fn() + Send + Sync>,
    cancelled: Arc<AtomicBool>,
    done: bool,
}

impl Reply {
    /// Messages arrive together with `id`; `wake` is called after each one.
    pub fn new(
        id: u64,
        to: Sender<(u64, Message)>,
        wake: Arc<dyn Fn() + Send + Sync>,
        cancelled: Arc<AtomicBool>,
    ) -> Reply {
        Reply { id, to, wake, cancelled, done: false }
    }
    /// Whether nobody is waiting for the answer any more.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    fn send(&self, m: Message) {
        if !self.is_cancelled() && self.to.send((self.id, m)).is_ok() {
            (self.wake)();
        }
    }
    pub fn head(&mut self, r: Response) {
        self.send(Message::Head(r));
    }
    pub fn data(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.send(Message::Data(bytes));
        }
    }
    pub fn end(mut self) {
        self.done = true;
        self.send(Message::End);
    }
    pub fn fail(mut self, why: impl Into<String>) {
        self.done = true;
        self.send(Message::Failed(why.into()));
    }
    /// Answers with content that is there already.
    pub fn content(mut self, url: &Url, c: Content) {
        let mut headers =
            vec![("content-type".to_string(), c.kind), ("content-length".into(), c.bytes.len().to_string())];
        headers.extend(c.headers);
        self.head(Response { status: 200, reason: "OK".into(), headers, url: url.to_string() });
        self.data(c.bytes);
        self.end();
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if !self.done {
            self.send(Message::Failed("The request was dropped".into()));
        }
    }
}

/// Content that an application provides.
#[derive(Clone, Debug, Default)]
pub struct Content {
    pub kind: String,
    pub bytes: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Content {
    pub fn new(kind: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Content {
        Content { kind: kind.into(), bytes: bytes.into(), headers: Vec::new() }
    }
}

pub trait Loader: Send + Sync {
    /// Starts to load something. This must not take long; the answer comes later.
    fn load(&self, request: Request, reply: Reply);
}

type Provider = dyn Fn(&Url) -> Option<Content> + Send + Sync;

/// The loader that comes with the engine.
pub struct Network {
    /// Folders from which files may be read. Everything if there are none in the list,
    /// nothing if there is no list.
    pub files: Option<Vec<PathBuf>>,
    /// Asked first for every URL.
    pub provider: Option<Arc<Provider>>,
    /// Takes over what the engine cannot load itself, such as `https:`.
    pub fallback: Option<Arc<dyn Loader>>,
    pool: Pool,
}

impl Default for Network {
    fn default() -> Network {
        // This many connections are open at the same time.
        Network { files: None, provider: None, fallback: None, pool: Pool::new(12) }
    }
}

impl Network {
    /// Loads files from anywhere.
    pub fn with_files() -> Network {
        Network { files: Some(Vec::new()), ..Network::default() }
    }

    /// Sets [`Network::provider`].
    pub fn provide(self, f: impl Fn(&Url) -> Option<Content> + Send + Sync + 'static) -> Network {
        Network { provider: Some(Arc::new(f)), ..self }
    }

    /// Sets [`Network::fallback`].
    pub fn or(self, loader: impl Loader + 'static) -> Network {
        Network { fallback: Some(Arc::new(loader)), ..self }
    }

    fn read_file(&self, url: &Url) -> Result<Content, String> {
        let path = url.to_file_path().ok_or("This is not the name of a file")?;
        let folders = self.files.as_ref().ok_or("Reading files is not allowed")?;
        let real = path.canonicalize().map_err(|e| e.to_string())?;
        let is_in = |f: &PathBuf| f.canonicalize().is_ok_and(|f| real.starts_with(f));
        if !folders.is_empty() && !folders.iter().any(is_in) {
            return Err("Reading files in this folder is not allowed".into());
        }
        let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
        Ok(Content::new(mime::of_path(&path.to_string_lossy()), bytes))
    }
}

/// The content of a `data:` URL.
pub fn read_data(url: &Url) -> Option<Content> {
    let mut all = url.path().to_string();
    if let Some(q) = url.query() {
        all = format!("{all}?{q}");
    }
    let (kind, data) = all.split_once(',')?;
    let (kind, is_base64) = match kind.trim_end().strip_suffix("base64").and_then(|k| k.trim_end().strip_suffix(';')) {
        Some(k) => (k, true),
        None => (kind, false),
    };
    let mut bytes = percent_decode(data);
    if is_base64 {
        bytes = decode_base64(&bytes)?;
    }
    let kind = if kind.is_empty() { "text/plain;charset=US-ASCII" } else { kind };
    Some(Content::new(kind, bytes))
}

fn decode_base64(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

impl Loader for Network {
    fn load(&self, request: Request, reply: Reply) {
        let url = &request.url;
        if let Some(c) = self.provider.as_ref().and_then(|p| p(url)) {
            return reply.content(url, c);
        }
        match url.scheme() {
            "data" => match read_data(url) {
                Some(c) => reply.content(url, c),
                None => reply.fail("The data in the URL is not valid"),
            },
            "file" => match self.read_file(url) {
                Ok(c) => reply.content(url, c),
                Err(e) => reply.fail(e),
            },
            "http" => {
                let fallback = self.fallback.clone();
                self.pool.add(request, reply, move || {
                    let mut open = http::Connections::default();
                    move |request, reply| {
                        // The server can refer to something that has to be loaded in another way.
                        let Some((request, reply)) = http::run(&mut open, request, reply) else { return };
                        match &fallback {
                            Some(f) => f.load(request, reply),
                            None => reply.fail(format!("The server refers to {}, which cannot be loaded", request.url)),
                        }
                    }
                });
            }
            s => match &self.fallback {
                Some(f) => f.load(request, reply),
                None => {
                    let why = format!("URLs with \"{s}:\" cannot be loaded without help of the application");
                    reply.fail(why);
                }
            },
        }
    }
}

/// Threads that load one thing after another, for loaders that have to wait. They end when there
/// is nothing left to do.
pub struct Pool {
    queue: Arc<Mutex<Queue>>,
    max_threads: usize,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(Request, Reply)>,
    threads: usize,
}

impl Pool {
    pub fn new(max_threads: usize) -> Pool {
        Pool { queue: Arc::default(), max_threads }
    }

    /// Lets a thread load something. `start` makes what a new one works with, such as open
    /// connections.
    pub fn add<W: FnMut(Request, Reply)>(
        &self,
        request: Request,
        reply: Reply,
        start: impl FnOnce() -> W + Send + 'static,
    ) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.waiting.push_back((request, reply));
        if q.threads < self.max_threads {
            q.threads += 1;
            let queue = self.queue.clone();
            std::thread::spawn(move || work(&queue, start()));
        }
    }
}

fn work(queue: &Mutex<Queue>, mut load: impl FnMut(Request, Reply)) {
    loop {
        let next = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            let next = q.waiting.pop_front();
            if next.is_none() {
                q.threads -= 1;
            }
            next
        };
        let Some((request, reply)) = next else { return };
        if !reply.is_cancelled() {
            load(request, reply);
        }
    }
}
