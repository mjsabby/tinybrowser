//! Loads things from a small server and from other places.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;
use std::sync::{Arc, OnceLock};
use tb_net::{Content, Curl, Loader, Message, Network, Reply, Request, Response, Url};

const GZIP: &[u8] =
    &[31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 203, 72, 205, 201, 201, 87, 200, 64, 39, 1, 227, 81, 61, 141, 23, 0, 0, 0];
const BROTLI: &[u8] = &[27, 22, 0, 248, 141, 148, 110, 222, 68, 85, 134, 150, 108, 32, 111, 33, 79, 28, 224, 56];
const DEFLATE: &[u8] = &[120, 156, 203, 72, 205, 201, 201, 87, 200, 64, 39, 1, 104, 3, 8, 177];

fn answer(head: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {head}\r\ncontent-length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body);
    out
}

/// Starts a server that knows a few paths, and returns its address.
fn server() -> &'static str {
    static ADDRESS: OnceLock<String> = OnceLock::new();
    ADDRESS.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in listener.incoming() {
                std::thread::spawn(|| {
                    let mut s = BufReader::new(s.unwrap());
                    loop {
                        let (mut first, mut line, mut all, mut length) = (String::new(), String::new(), String::new(), 0);
                        if s.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        while s.read_line(&mut line).unwrap() > 2 {
                            all.push_str(&line);
                            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                                length = n.trim().parse().unwrap();
                            }
                            line.clear();
                        }
                        let mut body = vec![0; length];
                        s.read_exact(&mut body).unwrap();
                        let path = first.split(' ').nth(1).unwrap();
                        let out = match path {
                            "/plain" => answer("200 OK\r\nX-A: b", b"text"),
                            "/chunked" => b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabc\r\n0a;x=y\r\n0123456789\r\n0\r\n\r\n".to_vec(),
                            "/gzip" => answer("200 OK\r\ncontent-encoding: gzip", GZIP),
                            "/br" => answer("200 OK\r\ncontent-encoding: br", BROTLI),
                            "/deflate" => answer("200 OK\r\ncontent-encoding: deflate", DEFLATE),
                            "/early" => [b"HTTP/1.1 103 Early Hints\r\nlink: x\r\n\r\n".to_vec(), answer("200 OK", b"late")].concat(),
                            "/moved" => answer("302 Found\r\nlocation: echo?x=1", b"elsewhere"),
                            "/https" => answer("301 Moved\r\nlocation: https://secret.example/x", b""),
                            "/file" => answer("301 Moved\r\nlocation: file:///etc/hostname", b""),
                            "/loop" => answer("302 Found\r\nlocation: loop", b""),
                            "/missing" => answer("404 Not Found", b"no"),
                            "/cut" => b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc".to_vec(),
                            "/until-end" => b"HTTP/1.1 200 OK\r\n\r\nall of it".to_vec(),
                            p if p.starts_with("/echo") => {
                                let own: String = all.split_inclusive('\n').filter(|l| l.starts_with("x-")).collect();
                                let body = String::from_utf8(body).unwrap();
                                answer("200 OK", format!("{first}{own}{body}").as_bytes())
                            }
                            _ => panic!("{path}"),
                        };
                        s.get_mut().write_all(&out).unwrap();
                        if matches!(path, "/cut" | "/until-end") {
                            return;
                        }
                    }
                });
            }
        });
        address
    })
}

fn load(net: &dyn Loader, request: Request) -> Result<(Response, String), String> {
    let (to, from) = channel();
    net.load(request, Reply::new(7, to, Arc::new(|| {}), Arc::new(AtomicBool::new(false))));
    let (mut head, mut body) = (None, Vec::new());
    for (id, m) in from {
        assert_eq!(id, 7);
        match m {
            Message::Head(h) => head = Some(h),
            Message::Data(d) => body.extend(d),
            Message::End => return Ok((head.unwrap(), String::from_utf8(body).unwrap())),
            Message::Failed(why) => return Err(why),
        }
    }
    panic!("no end")
}

fn get(net: &dyn Loader, url: &str) -> Result<(Response, String), String> {
    load(net, Request::get(Url::parse(url).unwrap()))
}

#[test]
fn http() {
    check(&Network::default());
    check_early(&Network::default());
    // Wine does not know early answers.
    #[cfg(windows)]
    check(&tb_win32::WinHttp::default());
    if std::process::Command::new("curl").arg("--version").output().is_ok() {
        check(&Curl::default());
        check_early(&Curl::default());
        // More than fits on a line of its settings, and zeros.
        let url = Url::parse(&format!("{}/echo", server())).unwrap();
        let headers = vec![("x-quote".into(), "\"\\".into()), ("content-type".into(), "text/plain".into())];
        for body in [vec![b'a'; 3 << 20], b"a\0b\n\"\\\t@".to_vec(), b"@/etc/hostname".to_vec()] {
            let request = Request {
                method: "PUT".into(),
                body: body.clone(),
                headers: headers.clone(),
                ..Request::get(url.clone())
            };
            let text = load(&Curl::default(), request).unwrap().1;
            assert_eq!(
                text.strip_prefix("PUT /echo HTTP/1.1\r\nx-quote: \"\\\r\n").map(|t| t.as_bytes()),
                Some(&body[..])
            );
        }
    }
    let why = get(&Curl::new("no-such-program"), &format!("{}/plain", server())).unwrap_err();
    assert!(why.contains("without the program curl"), "{why}");
}

#[test]
fn from_http_to_others() {
    struct Told;
    impl Loader for Told {
        fn load(&self, request: Request, reply: Reply) {
            reply.content(&request.url, Content::new("text/plain", request.url.to_string()));
        }
    }
    let url = format!("{}/https", server());
    assert!(get(&Network::default(), &url).unwrap_err().contains("https://secret.example/x"));
    let net = Network::with_files().or(Told);
    assert_eq!(get(&net, &url).unwrap().1, "https://secret.example/x");
    // A server must not be able to make a page read files.
    assert!(get(&net, &format!("{}/file", server())).is_err());
    assert!(get(&Curl::default(), &format!("{}/file", server())).is_err());
}

fn check_early(net: &dyn Loader) {
    assert_eq!(get(net, &format!("{}/early", server())).unwrap().1, "late");
}

fn check(net: &dyn Loader) {
    let body = |path: &str| get(net, &format!("{}{path}", server())).unwrap().1;
    let (head, text) = get(net, &format!("{}/plain", server())).unwrap();
    assert_eq!((head.status, &head.reason[..], head.header("x-a"), &text[..]), (200, "OK", Some("b"), "text"));
    assert_eq!(body("/chunked"), "abc0123456789");
    for packed in ["/gzip", "/br", "/deflate"] {
        assert_eq!(body(packed), "hello hello hello hello");
    }
    assert_eq!(body("/until-end"), "all of it");
    assert_eq!(get(net, &format!("{}/missing", server())).unwrap().0.status, 404);
    assert!(get(net, &format!("{}/cut", server())).is_err());
    assert!(get(net, &format!("{}/loop", server())).is_err());

    // Forms are sent on without their content.
    let url = Url::parse(&format!("{}/moved#here", server())).unwrap();
    let request = Request { method: "POST".into(), body: b"data".to_vec(), ..Request::get(url.clone()) };
    let (head, text) = load(net, request.clone()).unwrap();
    assert_eq!(text, "GET /echo?x=1 HTTP/1.1\r\n");
    assert_eq!(head.url, format!("{}/echo?x=1#here", server()));
    assert_eq!(load(net, Request { follow: false, ..request.clone() }).unwrap().0.status, 302);
    let request = Request { url: url.join("/echo").unwrap(), ..request };
    assert_eq!(load(net, request).unwrap().1, "POST /echo HTTP/1.1\r\ndata");
}

#[test]
fn other_places() {
    let mut net = Network::default();
    let (head, text) = get(&net, "data:text/html;charset=utf-8;base64,aGk/").unwrap();
    assert_eq!((head.header("content-type"), &text[..]), (Some("text/html;charset=utf-8"), "hi?"));
    assert_eq!(get(&net, "data:,a%20b?c").unwrap().1, "a b?c");
    assert!(get(&net, "https://example.org/").unwrap_err().contains("https:"));

    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = Url::from_file_path(&here.join("Cargo.toml")).unwrap().to_string();
    assert!(get(&net, &manifest).is_err());
    net.files = Some(vec![here.join("src")]);
    assert!(get(&net, &manifest).is_err());
    assert!(get(&net, &manifest.replace("Cargo.toml", "src/../Cargo.toml")).is_err());
    assert!(get(&net, &manifest.replace("Cargo.toml", "src/url.rs")).unwrap().1.contains("pub struct Url"));
    net.files = Some(Vec::new());
    assert!(get(&net, &manifest).unwrap().1.contains("tb-net"));

    let net = net.provide(|u| (u.scheme() == "app").then(|| Content::new("text/plain", u.path())));
    assert_eq!(get(&net, "app://x/a/../b").unwrap().1, "/b");
}
