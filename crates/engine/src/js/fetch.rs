//! What the parts written in JavaScript need for requests, files, addresses and texts.

use super::{R, node_arg, opt_node_arg, opt_text_arg, page, put, text_arg, window};
use crate::forms::{Entry, File};
use crate::resources::Purpose;
use std::collections::HashMap;
use tb_dom::NodeId;
use tb_js::{Args, ElemType, JsResult, Marker, Value, Vm};
use tb_net::{Message, Request, Url};

/// Requests of scripts that are under way: the number of the job and the function that is
/// told about it.
#[derive(Default)]
pub(crate) struct Fetches {
    all: HashMap<u32, (u64, Value)>,
    next: u32,
}

impl Fetches {
    pub fn trace(&self, m: &mut Marker) {
        for f in self.all.values() {
            m.mark(f.1);
        }
    }
}

fn bytes_arg(vm: &mut Vm, args: Args, i: usize) -> Vec<u8> {
    let v = args.get(vm, i);
    vm.buffer_source(v).map_or(Vec::new(), |b| b.to_vec())
}

pub(crate) fn bytes_value(vm: &mut Vm, bytes: Vec<u8>) -> Value {
    vm.new_typed_array(ElemType::U8, bytes)
}

/// The texts in an array.
fn texts(vm: &mut Vm, list: Value) -> JsResult<Vec<String>> {
    let len = vm.get_str(list, "length")?;
    let len = vm.to_num(len)? as u32;
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let v = vm.get(list, tb_js::PropKey::Index(i))?;
        out.push(vm.to_text(v)?);
    }
    Ok(out)
}

fn text_list<'a>(vm: &mut Vm, all: impl IntoIterator<Item = &'a str>) -> Value {
    let first = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for t in all {
        let v = vm.str(t);
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.unprotect(first);
    v
}

/// `(method, url, headers, body, follow, tell)`; headers are names and values in turn.
fn start(vm: &mut Vm, args: Args) -> R {
    let (method, url) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?);
    let Some(url) = Url::parse(&url) else { return vm.type_error(format!("Failed to parse URL from {url}")) };
    let flat = args.get(vm, 2);
    let flat = texts(vm, flat)?;
    let v = args.get(vm, 3);
    let body = if v.is_null() { None } else { Some(bytes_arg(vm, args, 3)) };
    let follow = super::bool_arg(vm, args, 4);
    let tell = args.get(vm, 5);
    let headers = flat.chunks_exact(2).map(|h| (h[0].clone(), h[1].clone())).collect();
    let p = page(vm);
    p.js.fetches.next += 1;
    let number = p.js.fetches.next;
    let request = Request { method, headers, body: body.unwrap_or_default(), follow, ..Request::get(url) };
    let job = p.res.load(request, Purpose::Fetch(number));
    p.js.fetches.all.insert(number, (job, tell));
    Ok(Value::uint(number))
}

fn stop(vm: &mut Vm, args: Args) -> R {
    let number = super::num_arg(vm, args, 0)? as u32;
    let p = page(vm);
    if let Some((job, _)) = p.js.fetches.all.remove(&number) {
        p.res.cancel(job);
    }
    Ok(Value::UNDEFINED)
}

/// Something has arrived for a request of a script.
pub(crate) fn progress(vm: &mut Vm, number: u32, m: Message) {
    let Some(&(_, tell)) = page(vm).js.fetches.all.get(&number) else { return };
    let start = vm.protect(tell);
    let mut args = Vec::new();
    let add = |vm: &mut Vm, args: &mut Vec<Value>, v: Value| {
        vm.protect(v);
        args.push(v);
    };
    let kind = match &m {
        Message::Head(_) => "head",
        Message::Data(_) => "data",
        Message::End => "end",
        Message::Failed(_) => "fail",
    };
    let v = super::name_value(vm, kind);
    add(vm, &mut args, v);
    let is_last = matches!(m, Message::End | Message::Failed(_));
    match m {
        Message::Head(h) => {
            add(vm, &mut args, Value::int(h.status as i32));
            let v = vm.str(&h.reason);
            add(vm, &mut args, v);
            let v = text_list(vm, h.headers.iter().flat_map(|h| [&h.0[..], &h.1[..]]));
            add(vm, &mut args, v);
            let v = vm.str(&h.url);
            add(vm, &mut args, v);
        }
        Message::Data(d) => {
            let v = bytes_value(vm, d);
            add(vm, &mut args, v);
        }
        Message::End => {}
        Message::Failed(why) => {
            let v = vm.str(&why);
            add(vm, &mut args, v);
        }
    }
    if is_last {
        page(vm).js.fetches.all.remove(&number);
    }
    super::call_reporting(vm, tell, Value::UNDEFINED, &args);
    vm.unprotect(start);
}

// ---- addresses -------------------------------------------------------------------------------

/// The parts of an address in the order of the properties of `URL`.
fn parts(vm: &mut Vm, url: &Url) -> Value {
    const PARTS: [&str; 11] = [
        "href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash", "origin",
    ];
    let all = PARTS.map(|p| match p {
        "username" => url.username().to_string(),
        "password" => url.password().to_string(),
        p => super::html::url_part(url, p),
    });
    text_list(vm, all.iter().map(|s| &s[..]))
}

fn parse_url(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let url = match opt_text_arg(vm, args, 1)? {
        Some(b) => Url::parse(&b).and_then(|b| b.join(&text)),
        None => Url::parse(&text),
    };
    Ok(match url {
        Some(u) => parts(vm, &u),
        None => Value::NULL,
    })
}

fn set_url(vm: &mut Vm, args: Args) -> R {
    let (url, part, v) = (text_arg(vm, args, 0)?, text_arg(vm, args, 1)?, text_arg(vm, args, 2)?);
    let Some(mut u) = Url::parse(&url) else { return Ok(Value::NULL) };
    u.set(&part, &v);
    Ok(parts(vm, &u))
}

fn decode_form(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for (k, v) in tb_net::decode_form(&text) {
        let pair = text_list(vm, [&k[..], &v[..]]);
        vm.protect(pair);
        out.push(pair);
    }
    let v = vm.new_array(out);
    vm.unprotect(slot);
    Ok(v)
}

fn encode_form(vm: &mut Vm, args: Args) -> R {
    let list = args.get(vm, 0);
    let len = vm.get_str(list, "length")?.as_num() as u32;
    let mut pairs = Vec::new();
    for i in 0..len {
        let pair = vm.get(list, tb_js::PropKey::Index(i))?;
        pairs.push(texts(vm, pair)?);
    }
    let text = tb_net::encode_form(pairs.iter().map(|p| (&p[0][..], &p[1][..])));
    Ok(vm.str(&text))
}

// ---- texts -----------------------------------------------------------------------------------

fn encode(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    Ok(bytes_value(vm, text.into_bytes()))
}

/// How many bytes at the end are the start of a character of which more has to come.
fn unfinished(bytes: &[u8]) -> usize {
    for n in 1..=3.min(bytes.len()) {
        let b = bytes[bytes.len() - n];
        let len = match b {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            0x80..=0xbf => continue,
            _ => return 0,
        };
        return if len > n && std::str::from_utf8(&bytes[bytes.len() - n..]).is_err_and(|e| e.error_len().is_none()) {
            n
        } else {
            0
        };
    }
    0
}

/// `(bytes, encoding, fatal, stream)`; returns the text and the bytes that wait for more, or
/// nothing if the bytes are no text.
fn decode(vm: &mut Vm, args: Args) -> R {
    let bytes = bytes_arg(vm, args, 0);
    let encoding = text_arg(vm, args, 1)?;
    let (fatal, stream) = (super::bool_arg(vm, args, 2), super::bool_arg(vm, args, 3));
    let (text, rest) = match &encoding[..] {
        "utf-8" => {
            let end = bytes.len() - if stream { unfinished(&bytes) } else { 0 };
            let (now, rest) = bytes.split_at(end);
            if fatal && std::str::from_utf8(now).is_err() {
                return Ok(Value::NULL);
            }
            (String::from_utf8_lossy(now).into_owned(), rest.to_vec())
        }
        "utf-16le" | "utf-16be" => {
            let big = encoding == "utf-16be";
            let mut units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|b| if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) })
                .collect();
            let mut keep = bytes.len() % 2;
            if stream && units.last().is_some_and(|u| (0xd800..0xdc00).contains(u)) {
                units.pop();
                keep += 2;
            }
            let rest = if stream { bytes[bytes.len() - keep..].to_vec() } else { Vec::new() };
            match String::from_utf16(&units) {
                Err(_) if fatal => return Ok(Value::NULL),
                Ok(s) if stream || keep == 0 => (s, rest),
                _ if fatal => return Ok(Value::NULL),
                _ => {
                    let end = if !stream && keep > 0 { "\u{fffd}" } else { "" };
                    (String::from_utf16_lossy(&units) + end, rest)
                }
            }
        }
        "windows-1252" => (tb_net::mime::decode_text(&bytes, "text/plain;charset=windows-1252"), Vec::new()),
        // One character for each byte.
        _ => (bytes.iter().map(|b| *b as char).collect(), Vec::new()),
    };
    let text = vm.str(&text);
    let slot = vm.protect(text);
    let rest = bytes_value(vm, rest);
    let v = vm.new_array(vec![text, rest]);
    vm.unprotect(slot);
    Ok(v)
}

fn concat(vm: &mut Vm, args: Args) -> R {
    let list = args.get(vm, 0);
    let len = vm.get_str(list, "length")?.as_num() as u32;
    let mut out = Vec::new();
    for i in 0..len {
        let v = vm.get(list, tb_js::PropKey::Index(i))?;
        out.extend_from_slice(vm.buffer_source(v).unwrap_or_default());
    }
    Ok(bytes_value(vm, out))
}

fn to_base64(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect();
    Ok(bytes.map_or(Value::NULL, |b| vm.str(&tb_js::to_base64(&b, false, true))))
}

fn from_base64(vm: &mut Vm, args: Args) -> R {
    let text = text_arg(vm, args, 0)?;
    let bytes = tb_js::from_base64(&text, false);
    Ok(bytes.map_or(Value::NULL, |b| vm.str(&b.iter().map(|b| *b as char).collect::<String>())))
}

fn bytes_to_base64(vm: &mut Vm, args: Args) -> R {
    let bytes = bytes_arg(vm, args, 0);
    Ok(vm.str(&tb_js::to_base64(&bytes, false, true)))
}

fn parse_transform(vm: &mut Vm, args: Args) -> R {
    use tb_css::types::Css;
    let text = text_arg(vm, args, 0)?;
    let mut p = tb_css::tokens::Parser::new(&text);
    let all = tb_css::types::paint::Transforms::parse(&mut p).and_then(|t| p.done(t));
    let Some(t) = all.map(|t| t.matrix(0.0, 0.0)) else {
        return Ok(if text.trim().is_empty() { identity(vm) } else { Value::NULL });
    };
    let v = [t.a, t.b, t.c, t.d, t.e, t.f].map(|v| Value::num(v as f64)).to_vec();
    Ok(vm.new_array(v))
}

fn identity(vm: &mut Vm) -> Value {
    vm.new_array([1, 0, 0, 1, 0, 0].map(Value::int).to_vec())
}

// ---- files -------------------------------------------------------------------------------------

fn add_blob(vm: &mut Vm, args: Args) -> R {
    let bytes = bytes_arg(vm, args, 0);
    let kind = text_arg(vm, args, 1)?;
    let p = page(vm);
    p.res.blobs.next += 1;
    let url = format!("blob:{}/{:08x}-0000-4000-8000-000000000000", p.url.origin(), p.res.blobs.next);
    p.res.blobs.all.insert(url.clone(), (kind, bytes.into()));
    Ok(vm.str(&url))
}

fn remove_blob(vm: &mut Vm, args: Args) -> R {
    let url = text_arg(vm, args, 0)?;
    page(vm).res.blobs.all.remove(&url);
    Ok(Value::UNDEFINED)
}

/// What a form would send, as pairs of names and texts or files.
fn form_entries(vm: &mut Vm, args: Args) -> R {
    let form = node_arg(vm, args, 0)?;
    let by = opt_node_arg(vm, args, 1)?;
    let p = page(vm);
    p.absorb();
    let list = p.forms.entries(&p.doc, form, by);
    let start = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for (name, e) in list {
        let slot = vm.protect(Value::UNDEFINED);
        let v = match e {
            Entry::Text(t) => vm.str(&t),
            Entry::File(f) => {
                let o = vm.new_object();
                vm.protect(Value::object(o));
                let b = bytes_value(vm, f.bytes.to_vec());
                put(vm, o, "bytes", b);
                for (k, t) in [("name", &f.name), ("type", &f.kind)] {
                    let t = vm.str(t);
                    put(vm, o, k, t);
                }
                put(vm, o, "lastModified", Value::num(f.modified));
                Value::object(o)
            }
        };
        vm.protect(v);
        let name = vm.str(&name);
        let pair = vm.new_array(vec![name, v]);
        vm.unprotect(slot);
        vm.protect(pair);
        out.push(pair);
    }
    let v = vm.new_array(out);
    vm.unprotect(start);
    Ok(v)
}

/// Makes a `Blob`.
/// What a form sends, and the type of it.
pub(crate) fn form_body(vm: &mut Vm, form: NodeId, by: Option<NodeId>, kind: &str) -> JsResult<(Vec<u8>, String)> {
    let f = window::own(vm, "$formBody")?;
    let (form, by, kind) = (super::wrap(vm, form), super::wrap_opt(vm, by), vm.str(kind));
    let made = vm.call(f, Value::UNDEFINED, &[form, by, kind])?;
    let slot = vm.protect(made);
    let bytes = vm.get_str(made, "0")?;
    let bytes = vm.buffer_source(bytes).map(|b| b.to_vec()).unwrap_or_default();
    let kind = vm.get_str(made, "1").and_then(|k| vm.to_text(k))?;
    vm.unprotect(slot);
    Ok((bytes, kind))
}

pub(crate) fn make_blob(vm: &mut Vm, bytes: Vec<u8>, kind: &str) -> R {
    let f = window::own(vm, "$makeBlob")?;
    let slot = vm.protect(f);
    let b = bytes_value(vm, bytes);
    vm.protect(b);
    let kind = vm.str(kind);
    let r = vm.call(f, Value::UNDEFINED, &[b, kind]);
    vm.unprotect(slot);
    r
}

/// The bytes of a `Blob`.
pub(crate) fn blob_bytes(vm: &mut Vm, blob: Value) -> JsResult<Option<Vec<u8>>> {
    let f = window::own(vm, "$blobBytes")?;
    let v = vm.call(f, Value::UNDEFINED, &[blob])?;
    Ok(vm.buffer_source(v).map(|b| b.to_vec()))
}

/// Makes a `File`.
pub(crate) fn make_file(vm: &mut Vm, file: &File) -> R {
    let f = window::own(vm, "$makeFile")?;
    let slot = vm.protect(f);
    let b = bytes_value(vm, file.bytes.to_vec());
    vm.protect(b);
    let name = vm.str(&file.name);
    vm.protect(name);
    let kind = vm.str(&file.kind);
    let r = vm.call(f, Value::UNDEFINED, &[b, name, kind, Value::num(file.modified)]);
    vm.unprotect(slot);
    r
}

fn list_of(vm: &mut Vm, files: &[File]) -> R {
    let slot = vm.protect(Value::UNDEFINED);
    let mut out = Vec::new();
    for f in files {
        let v = make_file(vm, f)?;
        vm.protect(v);
        out.push(v);
    }
    let v = vm.new_array(out);
    vm.set_protected(slot, v);
    let item = vm.native("item", 1, |vm, args| {
        let i = super::num_arg(vm, args, 0)?;
        let v = vm.get(args.this(vm), tb_js::PropKey::Index(i as u32))?;
        Ok(if v.is_undefined() { Value::NULL } else { v })
    });
    if let Some(o) = v.as_object() {
        let key = vm.heap.key("item");
        vm.heap.define(o, key, Value::object(item), tb_js::attr::HIDDEN);
    }
    vm.unprotect(slot);
    Ok(v)
}

/// The files that a control has, as scripts see them.
pub(crate) fn file_list(vm: &mut Vm, node: NodeId) -> R {
    let files = page(vm).forms.get(node).map_or(Vec::new(), |c| c.files.clone());
    // The same list as long as the files are the same.
    let known = page(vm).js.file_lists.get(&node);
    if let Some((old, v)) = known
        && *old == files
    {
        return Ok(*v);
    }
    let v = list_of(vm, &files)?;
    page(vm).js.file_lists.insert(node, (files, v));
    Ok(v)
}

/// Reads files that a script gives to a control.
pub(crate) fn read_files(vm: &mut Vm, list: Value) -> JsResult<Vec<File>> {
    let len = vm.get_str(list, "length")?;
    let len = vm.to_num(len)? as u32;
    let mut out = Vec::new();
    for i in 0..len {
        let f = vm.get(list, tb_js::PropKey::Index(i))?;
        let Some(bytes) = blob_bytes(vm, f)? else { continue };
        let mut text = |name| {
            let v = vm.get_str(f, name)?;
            vm.to_text(v)
        };
        let (name, kind) = (text("name")?, text("type")?);
        let modified = vm.get_str(f, "lastModified")?.as_num();
        out.push(File { name, kind, bytes: bytes.into(), modified });
    }
    Ok(out)
}

pub(crate) fn set_files(vm: &mut Vm, node: NodeId, list: Value) -> JsResult<()> {
    let files = if list.is_null() { Vec::new() } else { read_files(vm, list)? };
    let p = page(vm);
    p.forms.set_files(&mut p.doc, node, files);
    p.control_changed(node);
    Ok(())
}

pub(crate) fn install(vm: &mut Vm) {
    let list: [(&'static str, u8, tb_js::NativeFn); 18] = [
        ("fetch", 6, start),
        ("stopFetch", 1, stop),
        ("parseUrl", 1, parse_url),
        ("setUrl", 3, set_url),
        ("decodeForm", 1, decode_form),
        ("encodeForm", 1, encode_form),
        ("encode", 1, encode),
        ("decode", 4, decode),
        ("concat", 1, concat),
        ("toBase64", 1, to_base64),
        ("fromBase64", 1, from_base64),
        ("bytesToBase64", 1, bytes_to_base64),
        ("parseTransform", 1, parse_transform),
        ("addBlob", 2, add_blob),
        ("removeBlob", 1, remove_blob),
        ("formEntries", 2, form_entries),
        ("report", 1, |vm, args| {
            let e = args.get(vm, 0);
            super::report(vm, tb_js::Throw(e));
            Ok(Value::UNDEFINED)
        }),
        ("blobBytes", 1, |vm, args| {
            let b = args.get(vm, 0);
            let bytes = blob_bytes(vm, b)?;
            Ok(bytes.map_or(Value::NULL, |b| bytes_value(vm, b)))
        }),
    ];
    for (name, len, f) in list {
        window::internal_fn(vm, name, len, f);
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    window::internal(vm, "cores", Value::num(cores as f64));
}
