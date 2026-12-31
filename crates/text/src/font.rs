//! Font files: tables, characters, widths and outlines.

use crate::cff::Cff;
use crate::data::*;
use crate::otl::Layout;
use crate::shape::Plans;
use crate::var::{self, Axis, Scalars};
use crate::{glyf, woff};
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use tb_gfx::Path;

/// Four letters that name tables, axes, features and languages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Tag(pub u32);

impl Tag {
    pub const fn new(s: &[u8; 4]) -> Tag {
        Tag(u32::from_be_bytes(*s))
    }
    /// Accepts one to four printable characters.
    pub fn parse(s: &str) -> Option<Tag> {
        let b = s.as_bytes();
        if b.is_empty() || b.len() > 4 || !b.iter().all(|c| (0x20..0x7f).contains(c)) {
            return None;
        }
        let mut t = [b' '; 4];
        t[..b.len()].copy_from_slice(b);
        Some(Tag::new(&t))
    }
}
impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", String::from_utf8_lossy(&self.0.to_be_bytes()))
    }
}

macro_rules! tables {
    ($($name:ident $tag:literal),*) => {
        #[derive(Clone, Copy, Debug)]
        pub enum Table { $($name),* }
        const TAGS: &[Tag] = &[$(Tag::new($tag)),*];
    };
}
tables!(
    Cmap b"cmap", Head b"head", Hhea b"hhea", Hmtx b"hmtx", Maxp b"maxp", Name b"name", Os2 b"OS/2", Post b"post",
    Glyf b"glyf", Loca b"loca", Cff b"CFF ", Cff2 b"CFF2", Gsub b"GSUB", Gpos b"GPOS", Gdef b"GDEF", Kern b"kern",
    Fvar b"fvar", Avar b"avar", Gvar b"gvar", Hvar b"HVAR", Mvar b"MVAR", Colr b"COLR", Cpal b"CPAL", Cbdt b"CBDT",
    Cblc b"CBLC", Sbix b"sbix"
);
const TABLES: usize = 26;

/// A parsed font file. The same file can serve many faces of a variable font.
pub struct Font {
    data: Arc<[u8]>,
    tables: [(u32, u32); TABLES],
    pub units: f32,
    pub glyph_count: u16,
    pub(crate) long_loca: bool,
    h_metrics: u16,
    chars: CharMap,
    pub axes: Vec<Axis>,
    cff: Option<Cff>,
    pub(crate) gsub: Layout,
    pub(crate) gpos: Layout,
}

impl fmt::Debug for Font {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Font({:?}, {} glyphs)", self.info().family, self.glyph_count)
    }
}

/// The number of fonts in a file, and where each begins.
pub(crate) fn collection(head: &[u8]) -> Vec<u32> {
    if head.starts_with(b"ttcf") {
        (0..u32(head, 8).min(256) as usize).map(|i| u32(head, 12 + i * 4)).collect()
    } else {
        vec![0]
    }
}

impl Font {
    /// Reads a font. `index` selects one of a collection.
    pub fn parse(data: impl Into<Arc<[u8]>>, index: u32) -> Option<Font> {
        let mut data: Arc<[u8]> = data.into();
        if data.starts_with(b"wOFF") || data.starts_with(b"wOF2") {
            data = woff::unpack(&data)?.into();
        }
        let start = *collection(&data).get(index as usize)? as usize;
        if !matches!(u32(&data, start), 0x10000 | 0x4f54544f | 0x74727565) {
            return None;
        }
        let mut tables = [(0, 0); TABLES];
        for i in 0..u16(&data, start + 4) as usize {
            let at = start + 12 + i * 16;
            if let Some(t) = TAGS.iter().position(|t| t.0 == u32(&data, at)) {
                let (from, len) = (u32(&data, at + 8), u32(&data, at + 12));
                if from as usize <= data.len() {
                    tables[t] = (from, len.min(data.len() as u32 - from));
                }
            }
        }
        let mut font = Font {
            data,
            tables,
            units: 1000.0,
            glyph_count: 0,
            long_loca: false,
            h_metrics: 0,
            chars: CharMap::default(),
            axes: Vec::new(),
            cff: None,
            gsub: Layout::default(),
            gpos: Layout::default(),
        };
        let head = font.table(Table::Head);
        let units = u16(head, 18);
        font.long_loca = u16(head, 50) != 0;
        if units != 0 {
            font.units = units as f32;
        }
        font.glyph_count = u16(font.table(Table::Maxp), 4);
        font.h_metrics = u16(font.table(Table::Hhea), 34);
        font.chars = CharMap::new(font.table(Table::Cmap));
        font.axes = var::axes(font.table(Table::Fvar));
        let cff = [Table::Cff2, Table::Cff].map(|t| font.table(t)).into_iter().find(|t| !t.is_empty());
        font.cff = cff.and_then(Cff::parse);
        if font.glyph_count == 0 {
            font.glyph_count = font.cff.as_ref().map_or(0, |c| c.glyph_count() as u16);
        }
        font.gsub = Layout::new(font.table(Table::Gsub), 7);
        font.gpos = Layout::new(font.table(Table::Gpos), 9);
        Some(font)
    }

    /// A font without characters, for systems that have none.
    pub(crate) fn empty() -> Arc<Font> {
        let table = |size: usize, values: &[(usize, i16)]| {
            let mut t = vec![0; size];
            values.iter().for_each(|(at, v)| t[*at..at + 2].copy_from_slice(&v.to_be_bytes()));
            t
        };
        let head = table(54, &[(18, 1000)]);
        let hhea = table(36, &[(4, 800), (6, -200), (34, 1)]);
        let maxp = table(6, &[(0, 1), (4, 1)]);
        let hmtx = table(4, &[(0, 500)]);
        let tables = [(b"head", head), (b"hhea", hhea), (b"maxp", maxp), (b"hmtx", hmtx)];
        let tables = tables.map(|(tag, t)| (u32::from_be_bytes(*tag), t)).to_vec();
        Arc::new(Font::parse(woff::assemble(0x10000, tables), 0).expect("a valid font"))
    }

    #[inline]
    pub fn table(&self, t: Table) -> &[u8] {
        let (at, len) = self.tables[t as usize];
        &self.data[at as usize..(at + len) as usize]
    }

    /// The glyph for a character; 0 if there is none.
    #[inline]
    pub fn glyph(&self, c: u32) -> u16 {
        if c < 0x10000 {
            let page =
                self.chars.pages[c as usize >> 8].get_or_init(|| self.chars.page(self.table(Table::Cmap), c >> 8));
            page.as_ref().map_or(0, |p| p[c as usize & 255])
        } else {
            self.chars.find(self.table(Table::Cmap), c)
        }
    }

    /// The glyph for a character with a variation selector, if the font has a
    /// special one or lists the combination.
    pub fn glyph_variant(&self, c: u32, selector: u32) -> Option<u16> {
        let at = self.chars.variants;
        if at == 0 {
            return None;
        }
        let t = from(self.table(Table::Cmap), at);
        let i = search(u32(t, 6).min(256) as usize, selector, |i| u24(t, 10 + i * 11))?;
        let record = 10 + i * 11;
        if let Some(d) = offset32(t, record + 7)
            && let Some(k) = search(u32(d, 0) as usize, c, |i| u24(d, 4 + i * 5))
        {
            return Some(u16(d, 7 + k * 5));
        }
        let d = offset32(t, record + 3)?;
        let count = u32(d, 0).min(1 << 16) as usize;
        let k = partition(count, |i| u24(d, 4 + i * 4) <= c).checked_sub(1)?;
        (c - u24(d, 4 + k * 4) <= u8(d, 7 + k * 4) as u32).then(|| self.glyph(c))
    }

    pub(crate) fn h_metrics(&self, glyph: u16) -> (u16, i16) {
        let t = self.table(Table::Hmtx);
        let n = self.h_metrics;
        if glyph < n {
            (u16(t, glyph as usize * 4), i16(t, glyph as usize * 4 + 2))
        } else if n > 0 {
            let bearing = i16(t, n as usize * 4 + (glyph - n) as usize * 2);
            (u16(t, (n as usize - 1) * 4), bearing)
        } else {
            (0, 0)
        }
    }

    pub fn has_outlines(&self) -> bool {
        self.cff.is_some() || !self.table(Table::Glyf).is_empty()
    }

    pub fn info(&self) -> FontInfo {
        let t = |t| self.table(t);
        FontInfo::new(t(Table::Name), t(Table::Os2), t(Table::Head), t(Table::Post), t(Table::Fvar))
    }
}

fn partition(count: usize, pred: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if pred(mid) { lo = mid + 1 } else { hi = mid }
    }
    lo
}

type Page = OnceLock<Option<Box<[u16; 256]>>>;

/// The table from characters to glyphs, with the used parts unpacked.
pub(crate) struct CharMap {
    at: usize,
    symbol: bool,
    variants: usize,
    pages: Box<[Page]>,
}

impl Default for CharMap {
    fn default() -> Self {
        Self { at: 0, symbol: false, variants: 0, pages: (0..256).map(|_| Page::new()).collect() }
    }
}

impl CharMap {
    pub fn new(d: &[u8]) -> Self {
        let mut map = Self::default();
        let mut best = 0;
        for i in 0..u16(d, 2) as usize {
            let at = 4 + i * 8;
            let (platform, encoding, offset) = (u16(d, at), u16(d, at + 2), u32(d, at + 4) as usize);
            let format = u16(d, offset);
            if format == 14 {
                map.variants = offset;
                continue;
            }
            if !matches!(format, 0 | 4 | 6 | 10 | 12 | 13) {
                continue;
            }
            let score = match (platform, encoding) {
                (3, 10) | (0, 4 | 6) => 5,
                (0, 0..=3) => 4,
                (3, 1) => 4,
                (3, 0) => 3,
                (1, 0) => 1,
                _ => 0,
            };
            if score > best {
                best = score;
                map.at = offset;
                map.symbol = (platform, encoding) == (3, 0);
            }
        }
        map
    }

    fn page(&self, d: &[u8], page: u32) -> Option<Box<[u16; 256]>> {
        let mut out = Box::new([0; 256]);
        let mut any = false;
        for (i, g) in out.iter_mut().enumerate() {
            *g = self.find(d, page << 8 | i as u32);
            any |= *g != 0;
        }
        any.then_some(out)
    }

    pub fn find(&self, d: &[u8], c: u32) -> u16 {
        if self.at == 0 {
            return 0;
        }
        let t = from(d, self.at);
        let g = Self::lookup(t, c);
        if g == 0 && self.symbol && c < 0x100 { Self::lookup(t, 0xf000 + c) } else { g }
    }

    fn lookup(t: &[u8], c: u32) -> u16 {
        match u16(t, 0) {
            0 if c < 256 => u8(t, 6 + c as usize) as u16,
            4 if c < 0x10000 => {
                let n = u16(t, 6) as usize / 2;
                let i = partition(n, |i| (u16(t, 14 + i * 2) as u32) < c);
                let start = u16(t, 16 + n * 2 + i * 2) as u32;
                if i >= n || c < start {
                    return 0;
                }
                let delta = u16(t, 16 + n * 4 + i * 2);
                let at = 16 + n * 6 + i * 2;
                let range = u16(t, at) as usize;
                if range == 0 {
                    return (c as u16).wrapping_add(delta);
                }
                match u16(t, at + range + (c - start) as usize * 2) {
                    0 => 0,
                    g => g.wrapping_add(delta),
                }
            }
            6 => match c.checked_sub(u16(t, 6) as u32) {
                Some(i) if i < u16(t, 8) as u32 => u16(t, 10 + i as usize * 2),
                _ => 0,
            },
            10 => match c.checked_sub(u32(t, 12)) {
                Some(i) if i < u32(t, 16) => u16(t, 20 + i as usize * 2),
                _ => 0,
            },
            format @ (12 | 13) => {
                let n = (u32(t, 12) as usize).min(t.len() / 12);
                let i = partition(n, |i| u32(t, 20 + i * 12) < c);
                let start = u32(t, 16 + i * 12);
                if i >= n || c < start {
                    return 0;
                }
                let glyph = u32(t, 24 + i * 12);
                if format == 12 { glyph.wrapping_add(c - start) as u16 } else { glyph as u16 }
            }
            _ => 0,
        }
    }
}

/// What is needed to choose a font.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontInfo {
    /// The usual name in English.
    pub family: String,
    /// All names of the family, in small letters.
    pub names: Vec<String>,
    pub weight: (f32, f32),
    /// Width in percent.
    pub stretch: (f32, f32),
    pub italic: bool,
    /// The range of slants a variable font can produce, in degrees clockwise.
    pub slant: (f32, f32),
    pub monospace: bool,
    pub variable: bool,
}

impl FontInfo {
    /// The tables that [`FontInfo::new`] needs.
    pub(crate) const TABLES: [Tag; 5] =
        [Tag::new(b"name"), Tag::new(b"OS/2"), Tag::new(b"head"), Tag::new(b"post"), Tag::new(b"fvar")];

    pub(crate) fn new(name: &[u8], os2: &[u8], head: &[u8], post: &[u8], fvar: &[u8]) -> Self {
        let mut info = Self::default();
        let strings = from(name, u16(name, 4) as usize);
        let mut best = 0;
        for i in 0..u16(name, 2) as usize {
            let at = 6 + i * 12;
            let [platform, _, language, id, len, offset] = std::array::from_fn(|k| u16(name, at + k * 2));
            // The names of the typographic family and of the family of four.
            if !matches!(id, 1 | 16) {
                continue;
            }
            let bytes = slice(strings, offset as usize, len as usize);
            let text: String = if platform == 1 {
                bytes.iter().filter(|b| b.is_ascii()).map(|&b| b as char).collect()
            } else {
                let units = bytes.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]));
                char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect()
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let lower = text.to_lowercase();
            if !info.names.contains(&lower) {
                info.names.push(lower);
            }
            let english = platform == 3 && language == 0x409 || platform == 1 && language == 0 || platform == 0;
            let score = 1 + i32::from(id == 16) + if english { 4 } else { 0 } + i32::from(platform == 3);
            if score > best {
                best = score;
                info.family = text.to_string();
            }
        }
        let weight = match u16(os2, 4) {
            0 if u16(head, 44) & 1 != 0 => 700.0,
            0 => 400.0,
            w @ 1..=9 => w as f32 * 100.0,
            w => w.min(1000) as f32,
        };
        info.weight = (weight, weight);
        let stretch = match u16(os2, 6) {
            1 => 50.0,
            2 => 62.5,
            3 => 75.0,
            4 => 87.5,
            6 => 112.5,
            7 => 125.0,
            8 => 150.0,
            9 => 200.0,
            _ => 100.0,
        };
        info.stretch = (stretch, stretch);
        let selection = if os2.len() > 63 { u16(os2, 62) } else { 0 };
        info.italic = selection & 0x201 != 0 || (os2.is_empty() && u16(head, 44) & 2 != 0);
        info.monospace = u32(post, 12) != 0;
        for a in var::axes(fvar) {
            info.variable = true;
            match &a.tag.0.to_be_bytes() {
                b"wght" => info.weight = (a.min, a.max),
                b"wdth" => info.stretch = (a.min, a.max),
                b"slnt" => info.slant = (-a.max, -a.min),
                _ => {}
            }
        }
        info
    }
}

/// Measures of a font as multiples of its size, with y pointing down from the
/// baseline for the positions of lines.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub cap_height: f32,
    pub underline_position: f32,
    pub underline_thickness: f32,
    pub strikeout_position: f32,
    pub strikeout_thickness: f32,
    /// How the square of a letter is divided by the baseline.
    pub em: (f32, f32),
}

/// A font with everything decided: position on the axes of a variable font, and
/// whether bold and slanted shapes have to be imitated.
pub struct Face {
    pub font: Arc<Font>,
    /// Differs for all faces of the process.
    pub id: u32,
    pub coords: Vec<f32>,
    pub embolden: bool,
    /// Horizontal shift per unit of height.
    pub slant: f32,
    pub metrics: Metrics,
    widths: Scalars,
    outlines: Scalars,
    pub(crate) positions: Scalars,
    /// Widths of a variable font once they have been worked out, as bits.
    known: OnceLock<Box<[AtomicU32]>>,
    pub(crate) plans: Plans,
}

impl fmt::Debug for Face {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Face({}, {:?}, {:?})", self.id, self.font.info().family, self.coords)
    }
}

const UNKNOWN: u32 = u32::MAX;

impl Face {
    pub fn new(font: Arc<Font>, settings: &[(Tag, f32)], embolden: bool, slant: f32) -> Arc<Face> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let coords = var::normalize(&font.axes, font.table(Table::Avar), settings);
        let coords = if coords.iter().all(|&c| c == 0.0) { Vec::new() } else { coords };
        let scalars = |store: &[u8]| if coords.is_empty() { Scalars::default() } else { Scalars::new(store, &coords) };
        let cff_store = font.cff.as_ref().map_or(&[][..], |c| c.store(font.table(Table::Cff2)));
        let gdef = font.table(Table::Gdef);
        let positions = if u16(gdef, 2) >= 3 { offset32(gdef, 14).unwrap_or(&[]) } else { &[] };
        // Without a position CFF2 still needs to know how many deltas there are.
        let outlines = if cff_store.is_empty() { Scalars::default() } else { Scalars::new(cff_store, &coords) };
        let mut face = Face {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            embolden,
            slant,
            metrics: Metrics::default(),
            widths: scalars(var::store_of(font.table(Table::Hvar))),
            outlines,
            positions: scalars(positions),
            known: OnceLock::new(),
            plans: Plans::default(),
            coords,
            font,
        };
        face.metrics = face.measure();
        Arc::new(face)
    }

    fn measure(&self) -> Metrics {
        let font = &*self.font;
        let (hhea, os2, post) = (font.table(Table::Hhea), font.table(Table::Os2), font.table(Table::Post));
        let mvar = font.table(Table::Mvar);
        let store = offset16(mvar, 10).unwrap_or(&[]);
        let scalars = if self.coords.is_empty() { Scalars::default() } else { Scalars::new(store, &self.coords) };
        let value = |t: &[u8], at: usize, tag: &[u8; 4]| {
            let mut v = i16(t, at) as f32;
            if !scalars.is_empty() {
                let size = u16(mvar, 6) as usize;
                let record = |i: usize| 12 + i * size;
                let key = u32::from_be_bytes(*tag);
                if let Some(i) = search(u16(mvar, 8) as usize, key, |i| u32(mvar, record(i))) {
                    v += scalars.delta(store, u16(mvar, record(i) + 4), u16(mvar, record(i) + 6));
                }
            }
            v / font.units
        };
        let typo = [(68, b"hasc"), (70, b"hdsc"), (72, b"hlgp")].map(|(at, tag)| value(os2, at, tag));
        let [mut ascent, mut descent, mut line_gap] =
            [(4, b"hasc"), (6, b"hdsc"), (8, b"hlgp")].map(|(at, tag)| value(hhea, at, tag));
        if u16(os2, 62) & 128 != 0 || (ascent == 0.0 && descent == 0.0 && (typo[0] != 0.0 || typo[1] != 0.0)) {
            [ascent, descent, line_gap] = typo;
        } else if ascent == 0.0 && descent == 0.0 {
            ascent = u16(os2, 74) as f32 / font.units;
            descent = -(u16(os2, 76) as f32) / font.units;
        }
        let version = if os2.is_empty() { 0 } else { u16(os2, 0) };
        let height = |c: char| -self.outline(font.glyph(c as u32)).tight_bounds().y / font.units;
        let mut x_height = if version >= 2 { value(os2, 86, b"xhgt") } else { 0.0 };
        let mut cap_height = if version >= 2 { value(os2, 88, b"cpht") } else { 0.0 };
        if x_height <= 0.0 {
            x_height = height('x');
        }
        if cap_height <= 0.0 {
            cap_height = height('H');
        }
        Metrics {
            ascent,
            descent: -descent,
            line_gap,
            x_height: if x_height > 0.0 { x_height } else { 0.5 },
            cap_height: if cap_height > 0.0 { cap_height } else { ascent },
            underline_position: -value(post, 8, b"undo"),
            underline_thickness: value(post, 10, b"unds"),
            strikeout_position: -value(os2, 28, b"stro"),
            strikeout_thickness: value(os2, 26, b"strs"),
            em: if typo[0] - typo[1] > 0.0 { (typo[0], -typo[1]) } else { (ascent, -descent) },
        }
    }

    /// The width of an average character and that of the widest one, for a size.
    pub fn widths(&self, size: f32) -> (f32, f32) {
        let (os2, head) = (self.font.table(Table::Os2), self.font.table(Table::Head));
        let k = size / self.font.units;
        let widest = (i16(head, 40) - i16(head, 36)) as f32;
        let average = match i16(os2, 2) {
            0 => self.advance(self.font.glyph('x' as u32)),
            v => v as f32,
        };
        (average * k, widest * k)
    }

    /// The width of a glyph in font units.
    #[inline]
    pub fn advance(&self, glyph: u16) -> f32 {
        if self.coords.is_empty() {
            return self.font.h_metrics(glyph).0 as f32;
        }
        let known = self.known.get_or_init(|| (0..self.font.glyph_count).map(|_| AtomicU32::new(UNKNOWN)).collect());
        let Some(slot) = known.get(glyph as usize) else { return 0.0 };
        match slot.load(Ordering::Relaxed) {
            UNKNOWN => {
                let v = self.varied_advance(glyph);
                slot.store(v.to_bits(), Ordering::Relaxed);
                v
            }
            bits => f32::from_bits(bits),
        }
    }

    fn varied_advance(&self, glyph: u16) -> f32 {
        let hvar = self.font.table(Table::Hvar);
        if hvar.is_empty() {
            return glyf::outline(&self.font, glyph, &self.coords).1;
        }
        let (outer, inner) = var::map_index(offset32(hvar, 8), glyph as u32);
        let width = self.font.h_metrics(glyph).0 as f32;
        (width + self.widths.delta(var::store_of(hvar), outer, inner)).round()
    }

    /// The outline in font units with the y axis pointing down.
    pub fn outline(&self, glyph: u16) -> Path {
        let font = &*self.font;
        let path = match &font.cff {
            Some(cff) => {
                let table = font.table(if cff.v2 { Table::Cff2 } else { Table::Cff });
                cff.outline(table, glyph, &self.outlines, font.units)
            }
            None => glyf::outline(font, glyph, &self.coords).0,
        };
        path.transform(&tb_gfx::Transform::new(1.0, 0.0, self.slant, -1.0, 0.0, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(Tag::parse("kern"), Some(Tag::new(b"kern")));
        assert_eq!(Tag::parse("ab"), Some(Tag::new(b"ab  ")));
        assert_eq!(Tag::parse("toolong"), None);
        assert_eq!(format!("{:?}", Tag::new(b"wght")), "wght");
    }
}
