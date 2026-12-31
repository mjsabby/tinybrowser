//! Finding fonts: those installed on the system and those of web pages, chosen by the
//! rules of CSS, with replacements for characters a font does not have.

use crate::data::*;
use crate::font::{CharMap, Face, Font, FontInfo, Tag, collection};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tb_unicode::Script;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Generic {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
    Emoji,
    Math,
}

impl Generic {
    pub fn from_name(name: &str) -> Option<Generic> {
        Some(match name {
            "serif" | "ui-serif" => Generic::Serif,
            "sans-serif" | "ui-sans-serif" | "ui-rounded" => Generic::SansSerif,
            "monospace" | "ui-monospace" => Generic::Monospace,
            "cursive" => Generic::Cursive,
            "fantasy" => Generic::Fantasy,
            "system-ui" => Generic::SystemUi,
            "emoji" => Generic::Emoji,
            "math" => Generic::Math,
            _ => return None,
        })
    }

    /// Fonts to try, in small letters. A list serves several systems.
    fn fonts(self) -> &'static [&'static str] {
        const SANS: &[&str] = if cfg!(windows) {
            &["arial", "segoe ui"]
        } else if cfg!(target_os = "android") {
            &["roboto", "noto sans"]
        } else if cfg!(target_vendor = "apple") {
            &["helvetica", "helvetica neue", "arial"]
        } else {
            // As in other browsers, where it stands for Arial.
            &["arial", "liberation sans", "arimo", "noto sans", "dejavu sans", "roboto", "open sans", "freesans"]
        };
        const SYSTEM: &[&str] = if cfg!(windows) {
            &["segoe ui variable", "segoe ui", "arial"]
        } else if cfg!(target_vendor = "apple") {
            &[".sf ui", ".sf ui text", "system font", ".applesystemuifont", "helvetica neue", "helvetica"]
        } else if cfg!(target_os = "android") {
            SANS
        } else {
            &["noto sans", "cantarell", "ubuntu", "inter", "dejavu sans", "liberation sans", "roboto", "open sans"]
        };
        const SERIF: &[&str] =
            &["times new roman", "liberation serif", "noto serif", "dejavu serif", "droid serif", "times", "freeserif"];
        const MONO: &[&str] = if cfg!(windows) {
            &["consolas", "courier new", "cascadia mono"]
        } else if cfg!(target_vendor = "apple") {
            &["menlo", "courier"]
        } else {
            &[
                "dejavu sans mono",
                "noto sans mono",
                "liberation mono",
                "roboto mono",
                "droid sans mono",
                "ubuntu mono",
                "jetbrains mono",
                "cutive mono",
                "freemono",
            ]
        };
        match self {
            Generic::Serif => SERIF,
            Generic::SansSerif | Generic::Fantasy => SANS,
            Generic::Monospace => MONO,
            Generic::Cursive => &["comic sans ms", "snell roundhand", "dancing script", "comic neue", "z003"],
            Generic::SystemUi => SYSTEM,
            Generic::Emoji => EMOJI,
            Generic::Math => {
                &["cambria math", "noto sans math", "stix two math", "dejavu math tex gyre", "dejavu sans"]
            }
        }
    }
}

const EMOJI: &[&str] = &["noto color emoji", "segoe ui emoji", "apple color emoji", "twemoji mozilla", "noto emoji"];

/// Fonts made to have the same widths as others.
fn same_widths(name: &str) -> &'static [&'static str] {
    match name {
        "arial" | "helvetica" | "helvetica neue" => &["liberation sans", "arimo", "arial", "helvetica", "nimbus sans"],
        "times new roman" | "times" => &["liberation serif", "tinos", "times new roman", "times", "nimbus roman"],
        "courier new" | "courier" => &["liberation mono", "cousine", "courier new", "courier", "nimbus mono ps"],
        "calibri" => &["carlito"],
        "cambria" => &["caladea"],
        _ => &[],
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// In small letters.
    Named(Arc<str>),
    Generic(Generic),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Slope {
    #[default]
    Normal,
    Italic,
    /// Leaning to the right by some degrees.
    Oblique(f32),
}

/// What kind of font is wanted.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub families: Vec<Family>,
    /// 1 to 1000.
    pub weight: f32,
    /// Width in percent.
    pub stretch: f32,
    pub slope: Slope,
    /// Positions on the axes of variable fonts.
    pub settings: Vec<(Tag, f32)>,
    /// The size to optimise shapes for, if fonts can.
    pub optical_size: Option<f32>,
    /// Whether missing bold and slanted fonts may be imitated.
    pub fake_bold: bool,
    pub fake_slant: bool,
    /// The language of the text, such as `zh-Hant`.
    pub language: Arc<str>,
}

impl Default for Query {
    fn default() -> Query {
        Query {
            families: Vec::new(),
            weight: 400.0,
            stretch: 100.0,
            slope: Slope::Normal,
            settings: Vec::new(),
            optical_size: None,
            fake_bold: true,
            fake_slant: true,
            language: "".into(),
        }
    }
}

type Key = (Vec<Family>, [u32; 5], u8, Vec<(Tag, u32)>, Arc<str>);

impl Query {
    fn key(&self) -> Key {
        let (slope, angle) = match self.slope {
            Slope::Normal => (0, 0.0),
            Slope::Italic => (1, 0.0),
            Slope::Oblique(a) => (2, a),
        };
        let numbers = [self.weight, self.stretch, angle, self.optical_size.unwrap_or(-1.0), slope as f32];
        let flags = self.fake_bold as u8 | (self.fake_slant as u8) << 1;
        let settings = self.settings.iter().map(|(t, v)| (*t, v.to_bits())).collect();
        (self.families.clone(), numbers.map(f32::to_bits), flags, settings, self.language.clone())
    }
}

enum Source {
    File { path: PathBuf, index: u32 },
    Memory,
}

/// A font that can be chosen. The file is read when it is needed.
struct Entry {
    id: u32,
    info: FontInfo,
    /// Differs from that of the file for web fonts.
    ranges: Vec<(u32, u32)>,
    source: Source,
    font: OnceLock<Option<Arc<Font>>>,
    /// Only the table of characters.
    chars: OnceLock<(Vec<u8>, CharMap)>,
}

impl Entry {
    fn new(info: FontInfo, ranges: Vec<(u32, u32)>, source: Source, font: OnceLock<Option<Arc<Font>>>) -> Arc<Entry> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Arc::new(Entry { id, info, ranges, source, font, chars: OnceLock::new() })
    }

    fn font(&self) -> Option<&Arc<Font>> {
        let load = || match &self.source {
            Source::File { path, index } => Font::parse(std::fs::read(path).ok()?, *index).map(Arc::new),
            Source::Memory => None,
        };
        self.font.get_or_init(load).as_ref()
    }

    /// Whether the font has a glyph, without reading all of the file.
    fn has(&self, c: u32) -> bool {
        if let Some(f) = self.font.get() {
            return f.as_ref().is_some_and(|f| f.glyph(c) != 0);
        }
        let (table, map) = self.chars.get_or_init(|| {
            let Source::File { path, index } = &self.source else { return Default::default() };
            let table = Header::open(path)
                .and_then(|mut h| {
                    let start = *h.starts.get(*index as usize)?;
                    h.tables(start, &[Tag::new(b"cmap")])?.pop()
                })
                .unwrap_or_default();
            let map = CharMap::new(&table);
            (table, map)
        });
        map.find(table, c) != 0
    }

    fn in_range(&self, c: u32) -> bool {
        self.ranges.is_empty() || self.ranges.iter().any(|r| (r.0..=r.1).contains(&c))
    }
}

/// Reads single tables of a font file.
struct Header {
    file: std::fs::File,
    starts: Vec<u32>,
}

impl Header {
    fn open(path: &Path) -> Option<Header> {
        let mut h = Header { file: std::fs::File::open(path).ok()?, starts: Vec::new() };
        let mut head = h.read(0, 12)?;
        if head.starts_with(b"ttcf") {
            head.extend(h.read(12, u32(&head, 8).min(256) as usize * 4)?);
        } else if !matches!(u32(&head, 0), 0x10000 | 0x4f54544f | 0x74727565) {
            return None;
        }
        h.starts = collection(&head);
        Some(h)
    }

    fn read(&mut self, at: u32, len: usize) -> Option<Vec<u8>> {
        self.file.seek(SeekFrom::Start(at as u64)).ok()?;
        let mut out = Vec::new();
        self.file.by_ref().take(len as u64).read_to_end(&mut out).ok()?;
        (out.len() == len).then_some(out)
    }

    fn tables(&mut self, start: u32, tags: &[Tag]) -> Option<Vec<Vec<u8>>> {
        let count = u16(&self.read(start, 6)?, 4) as usize;
        let dir = self.read(start + 12, count * 16)?;
        let table = |t: &Tag| {
            let Some(i) = (0..count).find(|i| u32(&dir, i * 16) == t.0) else { return Vec::new() };
            self.read(u32(&dir, i * 16 + 8), u32(&dir, i * 16 + 12) as usize).unwrap_or_default()
        };
        Some(tags.iter().map(table).collect())
    }
}

/// All fonts of the system.
struct System {
    entries: Vec<Arc<Entry>>,
    by_name: HashMap<String, Vec<usize>>,
}

static DIRECTORIES: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

/// Sets where to look for fonts instead of the usual places. Has an effect only before
/// the first text is laid out.
pub fn set_font_directories(paths: Vec<PathBuf>) {
    *DIRECTORIES.lock().unwrap() = Some(paths);
}

fn directories() -> Vec<PathBuf> {
    if let Some(d) = DIRECTORIES.lock().unwrap().clone() {
        return d;
    }
    let in_folder = |var: &str, rest: &str| std::env::var_os(var).map(|h| Path::new(&h).join(rest));
    let fixed: &[&str] = if cfg!(target_os = "android") {
        &["/system/fonts", "/product/fonts", "/system_ext/fonts"]
    } else if cfg!(target_vendor = "apple") {
        &["/System/Library/Fonts", "/Library/Fonts", "/System/Library/AssetsV2"]
    } else if cfg!(windows) {
        &[]
    } else {
        &["/usr/share/fonts", "/usr/local/share/fonts"]
    };
    let mut all: Vec<PathBuf> = fixed.iter().map(PathBuf::from).collect();
    if cfg!(windows) {
        all.push(in_folder("SystemRoot", "Fonts").unwrap_or_else(|| "C:\\Windows\\Fonts".into()));
        all.extend(in_folder("LOCALAPPDATA", "Microsoft\\Windows\\Fonts"));
    } else if cfg!(target_vendor = "apple") {
        all.extend(in_folder("HOME", "Library/Fonts"));
    } else if cfg!(not(target_os = "android")) {
        all.extend(in_folder("HOME", ".fonts"));
        all.extend(in_folder("XDG_DATA_HOME", "fonts").or_else(|| in_folder("HOME", ".local/share/fonts")));
    }
    all
}

fn system() -> &'static System {
    static SYSTEM: OnceLock<System> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let mut files = Vec::new();
        for d in directories() {
            list_fonts(&d, 0, &mut files);
        }
        files.sort();
        // Reading headers waits for the disk; a few threads make it quicker.
        let threads = 4;
        let entries: Vec<Arc<Entry>> = std::thread::scope(|s| {
            let part = files.len().div_ceil(threads).max(1);
            let work = |files: &[PathBuf]| files.iter().flat_map(|f| read_infos(f)).collect::<Vec<_>>();
            let handles: Vec<_> = files.chunks(part).map(|c| s.spawn(move || work(c))).collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            for n in &e.info.names {
                by_name.entry(n.clone()).or_default().push(i);
            }
        }
        System { entries, by_name }
    })
}

fn list_fonts(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(extension.as_str(), "ttf" | "otf" | "ttc" | "otc") {
            out.push(path);
        } else if depth < 6 && path.is_dir() {
            list_fonts(&path, depth + 1, out);
        }
    }
}

fn read_infos(path: &Path) -> Vec<Arc<Entry>> {
    let Some(mut h) = Header::open(path) else { return Vec::new() };
    let mut out = Vec::new();
    for (i, start) in h.starts.clone().into_iter().enumerate() {
        let Some(t) = h.tables(start, &FontInfo::TABLES) else { continue };
        let info = FontInfo::new(&t[0], &t[1], &t[2], &t[3], &t[4]);
        if !info.names.is_empty() {
            let source = Source::File { path: path.to_path_buf(), index: i as u32 };
            out.push(Entry::new(info, Vec::new(), source, OnceLock::new()));
        }
    }
    out
}

/// Names of all font families of the system.
pub fn system_families() -> Vec<String> {
    let mut all: Vec<String> = system().entries.iter().map(|e| e.info.family.clone()).collect();
    all.sort();
    all.dedup();
    all
}

/// How badly a font fits, by the rules of CSS: first the width, then the slope, then
/// the weight counts. Smaller is better.
fn badness(info: &FontInfo, q: &Query) -> [f32; 3] {
    const FAR: f32 = 10_000.0;
    let distance = |range: (f32, f32), want: f32, prefer_less: bool| {
        if want < range.0 {
            range.0 - want + if prefer_less { FAR } else { 0.0 }
        } else if want > range.1 {
            want - range.1 + if prefer_less { 0.0 } else { FAR }
        } else {
            0.0
        }
    };
    let stretch = distance(info.stretch, q.stretch, q.stretch <= 100.0);
    let slanted = info.slant.1 >= 5.0;
    let slope = match q.slope {
        Slope::Normal => match (info.italic, info.slant) {
            (false, _) => 0.0,
            (true, (0.0, 0.0)) => 2.0,
            (true, _) => 1.0,
        },
        Slope::Italic | Slope::Oblique(_) => match (info.italic, slanted) {
            (true, _) => 0.0,
            (false, true) => 1.0,
            (false, false) => 2.0,
        },
    };
    let w = q.weight;
    let weight = if (400.0..=500.0).contains(&w) && info.weight.0 > w {
        // Up to 500 first, then lighter ones, then bolder ones.
        if info.weight.0 <= 500.0 { info.weight.0 - w } else { info.weight.0 - w + 2.0 * FAR }
    } else if (400.0..=500.0).contains(&w) && info.weight.1 < w {
        w - info.weight.1 + FAR
    } else {
        distance(info.weight, w, w < 400.0)
    };
    [stretch, slope, weight]
}

/// Weights, widths and slopes a web page says a font is for.
#[derive(Clone, Debug, Default)]
pub struct WebFont {
    /// In small letters.
    pub family: String,
    pub weight: Option<(f32, f32)>,
    pub stretch: Option<(f32, f32)>,
    pub slope: Option<Slope>,
    /// Characters to use the font for; empty for all.
    pub ranges: Vec<(u32, u32)>,
}

struct Shared {
    web: HashMap<String, Vec<Arc<Entry>>>,
    sets: HashMap<Key, Arc<FontSet>>,
    faces: HashMap<(u32, Vec<u32>, bool, u32), Arc<Face>>,
}

/// The fonts one page can use.
#[derive(Clone)]
pub struct FontDb(Arc<Mutex<Shared>>);

impl Default for FontDb {
    fn default() -> Self {
        Self::new()
    }
}

impl FontDb {
    pub fn new() -> FontDb {
        FontDb(Arc::new(Mutex::new(Shared { web: HashMap::new(), sets: HashMap::new(), faces: HashMap::new() })))
    }

    /// Adds a font from a file's contents. Returns false if it cannot be used.
    pub fn add(&self, font: &WebFont, data: Vec<u8>) -> bool {
        let Some(parsed) = Font::parse(data, 0).map(Arc::new) else { return false };
        let mut info = parsed.info();
        info.weight = font.weight.unwrap_or(info.weight);
        info.stretch = font.stretch.unwrap_or(info.stretch);
        match font.slope {
            Some(Slope::Normal) => info.italic = false,
            Some(Slope::Italic) => info.italic = true,
            Some(Slope::Oblique(a)) => info.italic = a != 0.0,
            None => {}
        }
        let entry = Entry::new(info, font.ranges.clone(), Source::Memory, OnceLock::from(Some(parsed)));
        let mut s = self.0.lock().unwrap();
        s.web.entry(font.family.clone()).or_default().push(entry);
        s.sets.clear();
        true
    }

    /// Adds a font of the system under another name. Returns false if there is none with
    /// this full name.
    pub fn add_local(&self, font: &WebFont, name: &str) -> bool {
        let system = system();
        let Some(found) = system.by_name.get(&name.to_lowercase()[..]) else { return false };
        let mut s = self.0.lock().unwrap();
        for e in found.iter().map(|i| &system.entries[*i]) {
            let Source::File { path, index } = &e.source else { continue };
            let source = Source::File { path: path.clone(), index: *index };
            let entry = Entry::new(e.info.clone(), font.ranges.clone(), source, OnceLock::new());
            s.web.entry(font.family.clone()).or_default().push(entry);
        }
        s.sets.clear();
        true
    }

    /// Removes the fonts added.
    pub fn clear(&self) {
        let mut s = self.0.lock().unwrap();
        s.web.clear();
        s.sets.clear();
        s.faces.clear();
    }

    pub fn find(&self, q: &Query) -> Arc<FontSet> {
        let mut s = self.0.lock().unwrap();
        let key = q.key();
        if let Some(set) = s.sets.get(&key) {
            return set.clone();
        }
        let mut candidates: Vec<Arc<Entry>> = Vec::new();
        let mut color = None;
        for f in &q.families {
            let found: Vec<Arc<Entry>> = match f {
                Family::Named(name) => match s.web.get(&**name) {
                    Some(all) => best(all.iter(), q),
                    None => by_name(name, q),
                },
                Family::Generic(g) => {
                    if *g == Generic::Emoji {
                        color = Some(true);
                    }
                    g.fonts().iter().map(|n| by_name(n, q)).find(|v| !v.is_empty()).unwrap_or_default()
                }
            };
            candidates.extend(found);
        }
        // Whatever is there when nothing suits.
        if candidates.iter().all(|e| e.font().is_none()) {
            let names = Generic::SansSerif.fonts().iter().chain(Generic::Serif.fonts());
            candidates.extend(names.map(|n| by_name(n, q)).find(|v| !v.is_empty()).unwrap_or_default());
            if candidates.is_empty() {
                let all = &system().entries;
                candidates.extend(all.iter().find(|e| e.has('a' as u32)).or(all.first()).cloned());
            }
        }
        let set = Arc::new(FontSet::new(Arc::downgrade(&self.0), q.clone(), candidates, color, &mut s));
        s.sets.insert(key, set.clone());
        set
    }
}

fn by_name(name: &str, q: &Query) -> Vec<Arc<Entry>> {
    let system = system();
    let get = |n: &str| system.by_name.get(n).map(|v| best(v.iter().map(|&i| &system.entries[i]), q));
    get(name).or_else(|| same_widths(name).iter().find_map(|n| get(n))).unwrap_or_default()
}

/// The fonts of a family that fit best: one, or several for different characters.
fn best<'a>(all: impl Iterator<Item = &'a Arc<Entry>> + Clone, q: &Query) -> Vec<Arc<Entry>> {
    let order = |a: &[f32; 3], b: &[f32; 3]| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
    let Some(least) = all.clone().map(|e| badness(&e.info, q)).min_by(order) else { return Vec::new() };
    let mut out: Vec<Arc<Entry>> = all.filter(|e| badness(&e.info, q) == least).cloned().collect();
    // Later ones override earlier ones; without ranges one is enough.
    out.reverse();
    if let Some(i) = out.iter().position(|e| e.ranges.is_empty()) {
        out.truncate(i + 1);
    }
    out
}

impl Shared {
    fn face(&mut self, e: &Entry, q: &Query) -> Option<Arc<Face>> {
        let font = e.font()?;
        let (mut embolden, mut slant) = (false, 0.0);
        let mut settings: Vec<(Tag, f32)> = Vec::new();
        for a in &font.axes {
            let v = match &a.tag.0.to_be_bytes() {
                b"wght" => q.weight.clamp(e.info.weight.0, e.info.weight.1),
                b"wdth" => q.stretch.clamp(e.info.stretch.0, e.info.stretch.1),
                b"opsz" => match q.optical_size {
                    Some(s) => s,
                    None => continue,
                },
                b"slnt" => match q.slope {
                    Slope::Oblique(angle) => -angle,
                    Slope::Italic if !e.info.italic => a.min,
                    _ => continue,
                },
                b"ital" if q.slope == Slope::Italic => 1.0,
                _ => continue,
            };
            settings.push((a.tag, v.clamp(a.min, a.max)));
        }
        if q.fake_bold && q.weight >= 600.0 && e.info.weight.1 < 600.0 {
            embolden = true;
        }
        let leans = settings.iter().any(|(t, v)| (*t == Tag::new(b"slnt") || *t == Tag::new(b"ital")) && *v != 0.0);
        if q.fake_slant && q.slope != Slope::Normal && !e.info.italic && !leans {
            slant = match q.slope {
                Slope::Oblique(a) => a.clamp(-60.0, 60.0).to_radians().tan(),
                _ => 0.25,
            };
        }
        for s in &q.settings {
            settings.retain(|o| o.0 != s.0);
            if font.axes.iter().any(|a| a.tag == s.0) {
                settings.push(*s);
            }
        }
        settings.sort_by_key(|s| s.0.0);
        let key = settings.iter().flat_map(|(t, v)| [t.0, v.to_bits()]).collect();
        let make = || Face::new(font.clone(), &settings, embolden, slant);
        Some(self.faces.entry((e.id, key, embolden, slant.to_bits())).or_insert_with(make).clone())
    }
}

/// The fonts for a piece of text, in order of preference.
pub struct FontSet {
    db: Weak<Mutex<Shared>>,
    query: Query,
    candidates: Vec<(Arc<Entry>, Option<Arc<Face>>)>,
    primary: Arc<Face>,
    /// Whether emoji are wanted in colour by default.
    color: Option<bool>,
    /// Whether the first font has all of ASCII and nothing stands in the way of using it.
    pub(crate) ascii: bool,
    others: Mutex<HashMap<(u32, bool), Option<Arc<Face>>>>,
}

impl std::fmt::Debug for FontSet {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "FontSet({:?})", self.primary)
    }
}

impl FontSet {
    fn new(
        db: Weak<Mutex<Shared>>,
        query: Query,
        entries: Vec<Arc<Entry>>,
        color: Option<bool>,
        s: &mut Shared,
    ) -> FontSet {
        let candidates: Vec<_> = entries
            .into_iter()
            .map(|e| {
                let face = s.face(&e, &query);
                (e, face)
            })
            .collect();
        // The first font that could show a space decides about the height of lines.
        let usable = candidates.iter().filter(|c| c.0.in_range(' ' as u32)).chain(&candidates);
        let primary = usable.filter_map(|c| c.1.clone()).next();
        let primary = primary.unwrap_or_else(|| Face::new(Font::empty(), &[], false, 0.0));
        let ascii = candidates.first().is_some_and(|(e, f)| {
            f.as_ref().is_some_and(|f| (0x20..0x7f).all(|c| e.in_range(c) && f.font.glyph(c) != 0))
        });
        FontSet { db, query, candidates, primary, color, ascii, others: Mutex::default() }
    }

    /// The font that decides about measures such as the height of lines.
    pub fn primary(&self) -> &Arc<Face> {
        &self.primary
    }

    /// The font for a character with the marks that belong to it.
    pub fn face_for(&self, cluster: &str) -> Arc<Face> {
        let Some(first) = cluster.chars().next().map(u32::from) else { return self.primary.clone() };
        let color = wants_color(cluster).or(if tb_unicode::is_emoji(first) { self.color } else { None });
        let fits = |c: &&(Arc<Entry>, Option<Arc<Face>>)| {
            c.0.in_range(first) && c.1.as_ref().is_some_and(|f| supports(f, cluster) && color != Some(!f.has_color()))
        };
        if let Some((_, Some(f))) = self.candidates.iter().find(fits) {
            return f.clone();
        }
        let color = color == Some(true);
        let mut others = self.others.lock().unwrap();
        let found = others.entry((first, color)).or_insert_with(|| self.fallback(cluster, first, color)).clone();
        drop(others);
        let has_first = |c: &&(Arc<Entry>, Option<Arc<Face>>)| {
            c.0.in_range(first) && c.1.as_ref().is_some_and(|f| f.font.glyph(first) != 0)
        };
        found
            .or_else(|| self.candidates.iter().find(has_first).and_then(|c| c.1.clone()))
            .unwrap_or_else(|| self.primary.clone())
    }

    /// Looks through the fonts of the system.
    fn fallback(&self, cluster: &str, first: u32, color: bool) -> Option<Arc<Face>> {
        let system = system();
        let q = &self.query;
        let has =
            |e: &Arc<Entry>| cluster.chars().all(|c| tb_unicode::is_default_ignorable(c as u32) || e.has(c as u32));
        let mut names: Vec<&str> = Vec::new();
        if color {
            names.extend(EMOJI);
        }
        names.extend(preferred(tb_unicode::script(first), &q.language));
        names.extend(["segoe ui symbol", "noto sans symbols", "noto sans symbols 2", "noto sans symbols2"]);
        names.extend(["dejavu sans", "noto sans math", "apple symbols"]);
        if !color {
            names.extend(EMOJI);
        }
        let in_family = |name: &str| by_name(name, q).into_iter().find(|e| has(e));
        let entry = names.iter().find_map(|n| in_family(n)).or_else(|| {
            // Any font will do, but preferably an upright one of usual weight.
            // Unifont has almost everything, but made of coarse squares.
            let score = |e: &Entry| {
                let coarse = e.info.names[0].starts_with("unifont");
                (e.info.weight.0 - 400.0).abs()
                    + if e.info.italic { 1000.0 } else { 0.0 }
                    + if coarse { 2000.0 } else { 0.0 }
            };
            let found = system.entries.iter().filter(|e| has(e)).min_by(|a, b| score(a).total_cmp(&score(b)))?;
            in_family(&found.info.names[0]).or(Some(found.clone()))
        });
        let entry = match entry {
            Some(e) => e,
            None if cluster.chars().nth(1).is_some() => {
                // At least the main character.
                return self.fallback(cluster.chars().next()?.encode_utf8(&mut [0; 4]), first, color);
            }
            None => return None,
        };
        self.db.upgrade()?.lock().unwrap().face(&entry, q)
    }
}

/// Whether a font can show a character and its marks, composed or not.
fn supports(f: &Face, cluster: &str) -> bool {
    let has = |c: u32| f.font.glyph(c) != 0 || tb_unicode::is_default_ignorable(c);
    let mut chars = cluster.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => f.glyph_or_similar(c as u32) != 0 || tb_unicode::is_default_ignorable(c as u32),
        _ => {
            cluster.chars().all(|c| has(c as u32)) || {
                use tb_unicode::NormalizationForm::{Nfc, Nfd};
                let all = |form| tb_unicode::normalize(cluster.chars().map(u32::from), form).into_iter().all(has);
                all(Nfc) || all(Nfd)
            }
        }
    }
}

/// Whether a cluster is an emoji that should have colours, or a symbol that should not.
fn wants_color(cluster: &str) -> Option<bool> {
    let first = cluster.chars().next()? as u32;
    if first < 0x80 && cluster.len() == 1 || !tb_unicode::is_emoji(first) {
        return None;
    }
    let mut rest = cluster.chars().skip(1);
    match rest.next() {
        Some('\u{fe0f}') => return Some(true),
        Some('\u{fe0e}') => return Some(false),
        // Tones of skin, sequences, flags.
        Some('\u{1f3fb}'..='\u{1f3ff}' | '\u{200d}' | '\u{1f1e6}'..='\u{1f1ff}') => return Some(true),
        _ => {}
    }
    Some(tb_unicode::is_emoji_presentation(first))
}

/// Fonts known to have the characters of a script.
fn preferred(script: Script, language: &str) -> &'static [&'static str] {
    let l = language.to_ascii_lowercase();
    match script {
        Script::Hiragana | Script::Katakana => JAPANESE,
        Script::Hangul => KOREAN,
        Script::Bopomofo => CHINESE_T,
        Script::Han if l.starts_with("ja") => JAPANESE,
        Script::Han if l.starts_with("ko") => KOREAN,
        Script::Han if ["zh-hant", "zh-tw", "zh-hk", "zh-mo"].iter().any(|p| l.starts_with(p)) => CHINESE_T,
        Script::Han => CHINESE_S,
        Script::Arabic => &["noto sans arabic", "noto naskh arabic", "segoe ui", "geeza pro", "dejavu sans", "tahoma"],
        Script::Hebrew => &["noto sans hebrew", "segoe ui", "arial hebrew", "liberation sans", "dejavu sans"],
        Script::Thai => &["noto sans thai", "leelawadee ui", "thonburi", "loma", "tahoma"],
        Script::Devanagari => &["noto sans devanagari", "nirmala ui", "kohinoor devanagari", "mangal"],
        Script::Bengali => &["noto sans bengali", "nirmala ui", "kohinoor bangla", "vrinda"],
        Script::Tamil => &["noto sans tamil", "nirmala ui", "tamil sangam mn", "latha"],
        Script::Telugu => &["noto sans telugu", "nirmala ui", "kohinoor telugu", "gautami"],
        Script::Armenian | Script::Georgian => &["noto sans armenian", "noto sans georgian", "sylfaen", "dejavu sans"],
        Script::Ethiopic => &["noto sans ethiopic", "ebrima", "kefa"],
        Script::Khmer => &["noto sans khmer", "leelawadee ui", "khmer sangam mn"],
        Script::Lao => &["noto sans lao", "leelawadee ui", "lao sangam mn"],
        Script::Myanmar => &["noto sans myanmar", "myanmar text", "myanmar sangam mn"],
        _ => Generic::SansSerif.fonts(),
    }
}

const JAPANESE: &[&str] = &[
    "noto sans cjk jp",
    "noto sans jp",
    "yu gothic",
    "meiryo",
    "hiragino sans",
    "hiragino kaku gothic pron",
    "source han sans jp",
    "ipapgothic",
    "ipagothic",
    "ms gothic",
];
const KOREAN: &[&str] =
    &["noto sans cjk kr", "noto sans kr", "malgun gothic", "apple sd gothic neo", "source han sans kr", "nanumgothic"];
const CHINESE_S: &[&str] = &[
    "noto sans cjk sc",
    "noto sans sc",
    "microsoft yahei",
    "pingfang sc",
    "source han sans cn",
    "wenquanyi zen hei",
    "wenquanyi micro hei",
    "simsun",
];
const CHINESE_T: &[&str] =
    &["noto sans cjk tc", "noto sans tc", "microsoft jhenghei", "pingfang tc", "source han sans tw", "pmingliu"];

#[cfg(test)]
mod tests {
    use super::*;

    fn info(weight: (f32, f32), stretch: f32, italic: bool) -> FontInfo {
        FontInfo { weight, stretch: (stretch, stretch), italic, ..FontInfo::default() }
    }

    fn pick(all: &[FontInfo], q: Query) -> usize {
        let least = |a: &usize, b: &usize| badness(&all[*a], &q).partial_cmp(&badness(&all[*b], &q)).unwrap();
        (0..all.len()).min_by(least).unwrap()
    }

    #[test]
    fn matching() {
        let w = |w: f32| info((w, w), 100.0, false);
        let all = [w(100.0), w(300.0), w(400.0), w(500.0), w(700.0), w(900.0)];
        let q = |weight: f32| Query { weight, ..Query::default() };
        assert_eq!(
            [50.0, 200.0, 350.0, 400.0, 450.0, 600.0, 800.0, 950.0].map(|w| pick(&all, q(w))),
            [0, 0, 1, 2, 3, 4, 5, 5]
        );
        // Without 400 and 500, lighter ones come before bolder ones.
        assert_eq!(pick(&[w(300.0), w(600.0)], q(450.0)), 0);
        assert_eq!(pick(&[w(500.0), w(300.0)], q(400.0)), 0);
        assert_eq!(pick(&[w(400.0), w(300.0)], q(500.0)), 0);
        // The width counts more than slope and weight.
        let all =
            [info((400.0, 400.0), 75.0, true), info((700.0, 700.0), 100.0, false), info((400.0, 400.0), 100.0, true)];
        assert_eq!(pick(&all, Query { stretch: 90.0, ..Query::default() }), 0);
        assert_eq!(pick(&all, Query { slope: Slope::Italic, ..Query::default() }), 2);
        assert_eq!(pick(&all, Query::default()), 1);
        assert_eq!(pick(&[w(700.0), info((100.0, 900.0), 100.0, false)], q(650.0)), 1);
    }

    #[test]
    fn colors() {
        assert_eq!(wants_color("1"), None);
        assert_eq!(wants_color("1\u{fe0f}\u{20e3}"), Some(true));
        assert_eq!(wants_color("\u{2764}"), Some(false));
        assert_eq!(wants_color("\u{2764}\u{fe0f}"), Some(true));
        assert_eq!(wants_color("\u{1f600}"), Some(true));
        assert_eq!(wants_color("\u{1f600}\u{fe0e}"), Some(false));
        assert_eq!(wants_color("é"), None);
    }

    #[test]
    fn without_fonts() {
        let db = FontDb::new();
        assert!(!db.add(&WebFont::default(), b"nonsense".to_vec()));
        let empty = Face::new(Font::empty(), &[], false, 0.0);
        assert!(empty.metrics.ascent > 0.0 && empty.metrics.descent > 0.0);
        assert_eq!((empty.font.glyph(65), empty.advance(0)), (0, 500.0));
    }
}
