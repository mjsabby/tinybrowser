//! The protocol between programs and the X server, as far as a window needs it.
//!
//! Everything is written in the byte order that has the lowest byte first, which servers
//! translate if they have to.

use std::collections::VecDeque;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// Something that the server or another thread has sent.
pub enum Message {
    Event(Vec<u8>),
    Reply(Vec<u8>),
    Error(Vec<u8>),
    /// A view wants to be run.
    Wake,
    /// The user has chosen files.
    Chosen(Vec<std::path::PathBuf>),
    /// The server has gone.
    Closed,
}

enum Stream {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Stream {
    fn copy(&self) -> Result<Stream> {
        Ok(match self {
            Stream::Unix(s) => Stream::Unix(s.try_clone()?),
            Stream::Tcp(s) => Stream::Tcp(s.try_clone()?),
        })
    }
    fn read_exact(&mut self, b: &mut [u8]) -> Result<()> {
        match self {
            Stream::Unix(s) => s.read_exact(b),
            Stream::Tcp(s) => s.read_exact(b),
        }
    }
    fn write_all(&mut self, b: &[u8]) -> Result<()> {
        match self {
            Stream::Unix(s) => s.write_all(b),
            Stream::Tcp(s) => s.write_all(b),
        }
    }
    fn close(&self) {
        let how = std::net::Shutdown::Both;
        drop(match self {
            Stream::Unix(s) => s.shutdown(how),
            Stream::Tcp(s) => s.shutdown(how),
        });
    }
}

pub fn u16_at(b: &[u8], i: usize) -> u16 {
    b.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
pub fn i16_at(b: &[u8], i: usize) -> i16 {
    u16_at(b, i) as i16
}
pub fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The length with what is added to get to a multiple of four.
fn padded(n: usize) -> usize {
    n.div_ceil(4) * 4
}

/// How a server stores pixels.
#[derive(Clone, Copy, Debug)]
pub struct Visual {
    pub id: u32,
    pub depth: u8,
    pub red: u32,
    pub green: u32,
    pub blue: u32,
}

/// The first screen of a server.
#[derive(Debug)]
pub struct Screen {
    pub root: u32,
    pub width: u16,
    pub height: u16,
    pub root_visual: u32,
    /// Those with 32 bits for each pixel.
    pub visuals: Vec<Visual>,
}

pub struct Connection {
    stream: Stream,
    out: Vec<u8>,
    /// Counts requests, as the server does.
    sent: u16,
    messages: Receiver<Message>,
    sender: Sender<Message>,
    /// What has arrived while waiting for something else.
    waiting: VecDeque<Message>,
    next_id: u32,
    id_step: u32,
    /// The longest request in bytes.
    pub max_length: usize,
    /// Whether the server has the highest byte of a pixel first.
    pub is_big_endian: bool,
    pub min_keycode: u8,
    pub max_keycode: u8,
    pub screen: Screen,
}

/// The parts of a name such as `host:0.1`: the host and the number.
fn parse_display(name: &str) -> Option<(&str, u16)> {
    let (host, rest) = name.rsplit_once(':')?;
    Some((host, rest.split('.').next()?.parse().ok()?))
}

fn open(display: &str) -> Result<(Stream, String, u16)> {
    let bad = || Error::new(ErrorKind::InvalidInput, format!("DISPLAY is `{display}`, which is not a display"));
    let (host, number) = parse_display(display).ok_or_else(bad)?;
    let host_name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    if host.is_empty() || host == "unix" {
        let path = format!("/tmp/.X11-unix/X{number}");
        let abstract_socket = || -> Result<UnixStream> {
            #[cfg(target_os = "linux")]
            {
                use std::os::linux::net::SocketAddrExt;
                use std::os::unix::net::SocketAddr;
                UnixStream::connect_addr(&SocketAddr::from_abstract_name(&path)?)
            }
            #[cfg(not(target_os = "linux"))]
            Err(ErrorKind::NotFound.into())
        };
        let s = UnixStream::connect(&path).or_else(|e| abstract_socket().map_err(|_| e))?;
        return Ok((Stream::Unix(s), host_name, number));
    }
    let s = TcpStream::connect((host.trim_matches(['[', ']']), 6000 + number))?;
    s.set_nodelay(true)?;
    Ok((Stream::Tcp(s), host.to_string(), number))
}

/// Finds the secret for a display in the user's file.
fn cookie(file: &[u8], host: &str, number: u16) -> Option<Vec<u8>> {
    const NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";
    let mut rest = file;
    let mut second = None;
    // Here, numbers have the highest byte first.
    fn take<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
        let n = u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize;
        let out = b.get(2..2 + n)?;
        *b = &b[2 + n..];
        Some(out)
    }
    while rest.len() > 2 {
        let family = u16::from_be_bytes([rest[0], rest[1]]);
        rest = &rest[2..];
        let (address, display, name, data) = (take(&mut rest)?, take(&mut rest)?, take(&mut rest)?, take(&mut rest)?);
        let is_display = display.is_empty() || display == number.to_string().as_bytes();
        if name != NAME || !is_display {
            continue;
        }
        const LOCAL: u16 = 256;
        const WILD: u16 = 65535;
        if family == WILD || family == LOCAL && address == host.as_bytes() {
            return Some(data.to_vec());
        }
        second.get_or_insert_with(|| data.to_vec());
    }
    second
}

impl Connection {
    /// Connects to a display such as `:0`.
    pub fn new(display: &str) -> Result<Connection> {
        let (mut stream, host, number) = open(display)?;
        let file = std::env::var_os("XAUTHORITY").map(std::path::PathBuf::from);
        let file = file.or_else(|| Some(std::path::Path::new(&std::env::var_os("HOME")?).join(".Xauthority")));
        let secret = file.and_then(|f| cookie(&std::fs::read(f).ok()?, &host, number));
        let (name, data) = match &secret {
            Some(d) => (&b"MIT-MAGIC-COOKIE-1"[..], &d[..]),
            None => (&[][..], &[][..]),
        };
        let mut hello = vec![b'l', 0, 11, 0, 0, 0];
        hello.extend((name.len() as u16).to_le_bytes());
        hello.extend((data.len() as u16).to_le_bytes());
        hello.extend([0, 0]);
        for part in [name, data] {
            hello.extend(part);
            hello.resize(padded(hello.len()), 0);
        }
        stream.write_all(&hello)?;
        let mut head = [0; 8];
        stream.read_exact(&mut head)?;
        let mut b = vec![0; u16_at(&head, 6) as usize * 4];
        stream.read_exact(&mut b)?;
        if head[0] != 1 {
            let text = &b[..b.len().min(if head[0] == 0 { head[1] as usize } else { b.len() })];
            let why = String::from_utf8_lossy(text).trim_matches(['\0', '\n']).to_string();
            return Err(Error::new(ErrorKind::PermissionDenied, format!("The X server refuses: {why}")));
        }
        let screen = screen(&b).ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
        let mask = u32_at(&b, 8);
        let (sender, messages) = channel();
        let (mut from, to) = (stream.copy()?, sender.clone());
        std::thread::Builder::new().name("x11".into()).spawn(move || {
            while let Ok(m) = read_message(&mut from) {
                if to.send(m).is_err() {
                    return;
                }
            }
            drop(to.send(Message::Closed));
        })?;
        let mut c = Connection {
            stream,
            out: Vec::new(),
            sent: 0,
            messages,
            sender,
            waiting: VecDeque::new(),
            next_id: u32_at(&b, 4),
            id_step: mask & mask.wrapping_neg(),
            max_length: u16_at(&b, 18) as usize * 4,
            is_big_endian: b[22] == 1,
            min_keycode: b[26],
            max_keycode: b[27],
            screen,
        };
        if let Some((code, _)) = c.extension("BIG-REQUESTS") {
            c.request(code, 0, &[]);
            if let Some(r) = c.reply() {
                c.max_length = u32_at(&r, 8) as usize * 4;
            }
        }
        Ok(c)
    }

    /// Something to send messages of one's own with.
    pub fn sender(&self) -> Sender<Message> {
        self.sender.clone()
    }

    pub fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += self.id_step;
        id
    }

    /// Adds a request to those that will be sent. `body` is what follows the first four bytes.
    pub fn request(&mut self, code: u8, detail: u8, body: &[u8]) {
        self.request_with(code, detail, body.len(), |out| out.extend(body));
    }

    /// Adds a request with a body of a length that something writes.
    pub fn request_with(&mut self, code: u8, detail: u8, length: usize, write: impl FnOnce(&mut Vec<u8>)) {
        let words = padded(length) / 4 + 1;
        self.out.extend([code, detail]);
        if let Ok(n) = u16::try_from(words) {
            self.out.extend(n.to_le_bytes());
        } else {
            self.out.extend([0, 0]);
            self.out.extend((words as u32 + 1).to_le_bytes());
        }
        let start = self.out.len();
        write(&mut self.out);
        self.out.resize(start + padded(length), 0);
        self.sent = self.sent.wrapping_add(1);
        if self.out.len() > 1 << 20 {
            self.flush();
        }
    }

    /// Sends everything. If the server has gone, that is noticed by the thread that reads.
    pub fn flush(&mut self) {
        drop(self.stream.write_all(&self.out));
        self.out.clear();
    }

    /// Waits for the answer to the latest request.
    pub fn reply(&mut self) -> Option<Vec<u8>> {
        self.flush();
        let sent = self.sent;
        loop {
            match self.messages.recv_timeout(Duration::from_secs(10)).ok()? {
                Message::Reply(r) if u16_at(&r, 2) == sent => return Some(r),
                Message::Error(e) if u16_at(&e, 2) == sent => return None,
                Message::Closed => {
                    self.waiting.push_back(Message::Closed);
                    return None;
                }
                Message::Reply(_) => {}
                m => self.waiting.push_back(m),
            }
        }
    }

    /// The next message, if there is one within a time.
    pub fn next(&mut self, wait: Duration) -> Option<Message> {
        if let Some(m) = self.waiting.pop_front() {
            return Some(m);
        }
        self.flush();
        match self.messages.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Message::Closed),
        }
    }

    // ---- requests with answers ----

    pub fn atom(&mut self, name: &str) -> u32 {
        let mut b = (name.len() as u16).to_le_bytes().to_vec();
        b.extend([0, 0]);
        b.extend(name.as_bytes());
        self.request(16, 0, &b);
        self.reply().map_or(0, |r| u32_at(&r, 8))
    }

    /// The codes for the requests and the first event of an extension.
    pub fn extension(&mut self, name: &str) -> Option<(u8, u8)> {
        let mut b = (name.len() as u16).to_le_bytes().to_vec();
        b.extend([0, 0]);
        b.extend(name.as_bytes());
        self.request(98, 0, &b);
        self.reply().filter(|r| r[8] != 0).map(|r| (r[9], r[10]))
    }

    /// The type and the content of a property.
    pub fn property(&mut self, window: u32, name: u32, delete: bool) -> Option<(u32, Vec<u8>)> {
        self.request(20, delete as u8, &words(&[window, name, 0, 0, u32::MAX / 4]));
        let r = self.reply()?;
        let size = u32_at(&r, 16) as usize * (r[1] as usize / 8);
        Some((u32_at(&r, 8), r.get(32..32 + size)?.to_vec()))
    }

    pub fn set_property(&mut self, window: u32, name: u32, kind: u32, format: u8, data: &[u8]) {
        let mut b = words(&[window, name, kind, format as u32]);
        b.extend((data.len() as u32 / (format as u32 / 8)).to_le_bytes());
        b.extend(data);
        self.request(18, 0, &b);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.flush();
        // The thread that reads ends then.
        self.stream.close();
    }
}

/// Numbers as they are sent.
pub fn words(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn read_message(from: &mut Stream) -> Result<Message> {
    let mut b = vec![0; 32];
    from.read_exact(&mut b)?;
    const GENERIC: u8 = 35;
    if b[0] == 1 || b[0] & 0x7f == GENERIC {
        let n = u32_at(&b, 4) as usize * 4;
        b.resize(32 + n, 0);
        from.read_exact(&mut b[32..])?;
    }
    Ok(match b[0] {
        0 => Message::Error(b),
        1 => Message::Reply(b),
        _ => Message::Event(b),
    })
}

/// Reads what the server says about itself.
fn screen(b: &[u8]) -> Option<Screen> {
    if b.len() < 32 || b[20] == 0 {
        return None;
    }
    let formats = 32 + padded(u16_at(b, 16) as usize);
    let count = b[21] as usize;
    let has_32_bits =
        |depth: u8| (0..count).any(|i| b.get(formats + i * 8..).is_some_and(|f| f[0] == depth && f[1] == 32));
    let s = b.get(formats + count * 8..).filter(|s| s.len() >= 40)?;
    let mut visuals = Vec::new();
    let mut at = 40;
    for _ in 0..s[39] {
        let depth = *s.get(at)?;
        let n = u16_at(s, at + 2) as usize;
        at += 8;
        for _ in 0..n {
            let v = s.get(at..at + 24)?;
            const TRUE_COLOR: u8 = 4;
            if v[4] == TRUE_COLOR && has_32_bits(depth) {
                let (red, green, blue) = (u32_at(v, 8), u32_at(v, 12), u32_at(v, 16));
                visuals.push(Visual { id: u32_at(v, 0), depth, red, green, blue });
            }
            at += 24;
        }
    }
    let (width, height) = (u16_at(s, 20), u16_at(s, 22));
    Some(Screen { root: u32_at(s, 0), width, height, root_visual: u32_at(s, 32), visuals })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays() {
        assert_eq!(parse_display(":0"), Some(("", 0)));
        assert_eq!(parse_display("localhost:10.0"), Some(("localhost", 10)));
        assert_eq!(parse_display("x"), None);
    }

    #[test]
    fn cookies() {
        let mut file = Vec::new();
        let mut add = |family: u16, address: &str, display: &str, data: &[u8]| {
            file.extend(family.to_be_bytes());
            for part in [address.as_bytes(), display.as_bytes(), b"MIT-MAGIC-COOKIE-1", data] {
                file.extend((part.len() as u16).to_be_bytes());
                file.extend(part);
            }
        };
        add(256, "other", "0", b"1");
        add(256, "me", "1", b"2");
        add(256, "me", "0", b"3");
        add(65535, "", "", b"4");
        assert_eq!(cookie(&file, "me", 0).as_deref(), Some(&b"3"[..]));
        assert_eq!(cookie(&file, "me", 1).as_deref(), Some(&b"2"[..]));
        assert_eq!(cookie(&file, "you", 7).as_deref(), Some(&b"4"[..]));
        assert_eq!(cookie(&file[..20], "me", 0), None);
    }
}
