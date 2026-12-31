//! How large controls are and what they look like.

use super::{Control, Forms, Kind, dates, edit, is_multiple, number, option_label, options, rows, to_number};
use std::rc::Rc;
use tb_css::color::SystemColor;
use tb_css::properties::Style;
use tb_css::selector::{Pseudo, is_disabled};
use tb_css::types::{Appearance, Auto, Direction, FieldSizing, TextAlign, WhiteSpaceCollapse, WrapMode};
use tb_dom::{Atom, Document, NodeId, names, state};
use tb_gfx::path::FillRule;
use tb_gfx::{Color, Path, RRect, Rect, Stroke, pt};
use tb_layout::caret::TextBlock;
use tb_layout::tree::{Baseline, Inner};
use tb_layout::{BoxId, Fonts, Natural};
use tb_paint::scene::{Shape, State};
use tb_paint::{Lines, Painter};

/// A text that has been laid out, with everything that it depends on.
pub(crate) struct Laid {
    text: String,
    font: usize,
    options: usize,
    width: u32,
    version: u32,
    block: Rc<TextBlock>,
}

/// Where the text of a field is.
pub(crate) struct Field {
    pub block: Rc<TextBlock>,
    /// The start of the text relative to the content of the box.
    pub x: f32,
    pub y: f32,
    pub is_password: bool,
}

/// The space next to the text for the arrow of a list, in all.
const ARROW: f32 = 20.0;
/// The place for the picture in fields for dates.
pub(crate) const ICON: f32 = 22.0;

/// What the page knows about the controls.
pub(crate) struct Look<'a> {
    pub focus: Option<NodeId>,
    /// Whether the caret is to be seen at the moment.
    pub caret: bool,
    pub language: &'a str,
}

fn language_of(doc: &Document, node: NodeId) -> Atom {
    doc.language(node).map_or(names::EMPTY, |l| Atom::new(l))
}

fn is_native(style: &Style) -> bool {
    style.boxes.appearance != Appearance::None
}

/// Whether a list is always open.
pub(crate) fn is_list(doc: &Document, node: NodeId) -> bool {
    is_multiple(doc, node) || rows(doc, node) > 1
}

pub(crate) fn dots(text: &str) -> String {
    text.chars().map(|_| '•').collect()
}

/// The heights of a row in a list and of its text.
fn row_height(fonts: &Fonts, style: &Style, language: Atom) -> f32 {
    let line = fonts.get(style, language).line_height().f();
    line.max(style.font_size() * 1.2) + 1.0
}

impl Forms {
    pub fn inner(&self, doc: &Document, node: NodeId) -> Inner {
        match Kind::of(doc, node) {
            Some(k) if k.is_button() => Inner::Text(match doc.attribute(node, names::VALUE) {
                Some(v) => v.to_string(),
                None => match k {
                    Kind::Submit => "Submit".into(),
                    Kind::Reset => "Reset".into(),
                    Kind::Image => doc.attribute(node, names::ALT).map_or(String::new(), |a| a.to_string()),
                    _ => String::new(),
                },
            }),
            _ => Inner::Replaced,
        }
    }

    /// The text of a field as the user sees it.
    fn shown(&self, doc: &Document, node: NodeId, k: Kind, language: &str) -> String {
        let value = self.value(doc, node);
        match k {
            Kind::Password => dots(&value),
            k if k.is_date() => self.date_text(doc, node, language).0,
            _ => value,
        }
    }

    /// The order of the parts of a field for dates.
    pub fn date_order(&self, doc: &Document, node: NodeId, language: &str) -> Vec<(dates::Part, &'static str)> {
        let k = Kind::of(doc, node).unwrap_or(Kind::Date);
        // Seconds are shown if there are any.
        let step = doc.attribute(node, names::STEP).and_then(|s| number(s)).unwrap_or(60.0);
        let has = |v: Option<f64>| v.is_some_and(|v| v % 60_000.0 != 0.0);
        let seconds = step % 60.0 != 0.0 || has(to_number(k, &self.value(doc, node)));
        dates::order(k, language, seconds)
    }

    pub fn date_text(&self, doc: &Document, node: NodeId, language: &str) -> (String, Vec<dates::Shown>) {
        let k = Kind::of(doc, node).unwrap_or(Kind::Date);
        let order = self.date_order(doc, node, language);
        let empty = dates::Dates::default();
        self.get(node).map_or(&empty, |c| &c.dates).text(k, &self.value(doc, node), &order)
    }

    fn laid(
        &self,
        node: NodeId,
        doc: &Document,
        fonts: &Fonts,
        text: &str,
        style: &Rc<Style>,
        width: Option<f32>,
    ) -> Rc<TextBlock> {
        let (font, options) = (Rc::as_ptr(&style.font) as usize, Rc::as_ptr(&style.text) as usize);
        let w = width.unwrap_or(-1.0);
        let version = fonts.version();
        let same = |l: &Laid| {
            l.font == font && l.options == options && l.width == w.to_bits() && l.version == version && l.text == text
        };
        let control = self.get(node);
        if let Some(l) = control.and_then(|c| c.blocks.borrow().iter().find(|l| same(l)).map(|l| l.block.clone())) {
            return l;
        }
        let block = match width {
            Some(w) => TextBlock::new(fonts, doc, text, style, language_of(doc, node), w),
            None => {
                // One line, whose place is up to those who paint it.
                let mut s = (**style).clone();
                let t = Rc::make_mut(&mut s.text);
                (t.align, t.wrap, t.collapse) = (TextAlign::Left, WrapMode::Nowrap, WhiteSpaceCollapse::Preserve);
                TextBlock::new(fonts, doc, text, &s, language_of(doc, node), 60_000.0)
            }
        };
        let block = Rc::new(block);
        if let Some(c) = control {
            let mut all = c.blocks.borrow_mut();
            if all.len() > 3 {
                all.remove(0);
            }
            all.push(Laid { text: text.into(), font, options, width: w.to_bits(), version, block: block.clone() });
        }
        block
    }

    pub fn natural(&self, doc: &Document, fonts: &Fonts, node: NodeId, style: &Style) -> Natural {
        let Some(k) = Kind::of(doc, node) else { return Natural::default() };
        let language = language_of(doc, node);
        let info = fonts.get(style, language);
        let line = info.line_height().f();
        let exact = |w: f32, h: f32| Natural { width: Some(w), height: Some(h), ratio: None, baseline: None };
        let ascent = info.heights.ascent.f();
        let above = ((line - ascent - info.heights.descent.f()) / 2.0).floor();
        let middle = Some(Baseline::FromMiddle(above + ascent - line / 2.0));
        let attribute = |name| doc.attribute(node, name).and_then(|v| v.trim().parse::<u32>().ok()).filter(|v| *v > 0);
        let measure = |text: &str| -> f32 { tb_text::shape_simple(text, &info.text).iter().map(|r| r.width).sum() };
        let (average, widest) = info.text.fonts.primary().widths(style.font_size());
        match k {
            k if k.is_date() => {
                let order = self.date_order(doc, node, "en-US");
                let full = match k {
                    Kind::Date => "2000-12-28",
                    Kind::Month => "2000-12",
                    Kind::Week => "2000-W48",
                    Kind::Time => "22:58",
                    _ => "2000-12-28T22:58",
                };
                let width = |value| measure(&dates::Dates::default().text(k, value, &order).0);
                let w = width(full).max(width("")).ceil() + ICON;
                Natural { baseline: middle, ..exact(w, line) }
            }
            Kind::Area => {
                let (cols, rows) = (attribute(names::COLS).unwrap_or(20), attribute(names::ROWS).unwrap_or(2));
                if style.boxes.field_sizing == FieldSizing::Content {
                    let text = Rc::new(style.clone());
                    let w = style.boxes.width.length().and_then(|l| l.px());
                    let block = self.laid(node, doc, fonts, &self.value(doc, node), &text, w.or(None));
                    return exact(block.width().ceil() + 1.0, block.height());
                }
                exact((average * cols as f32 + 15.0).ceil(), line * rows as f32)
            }
            k if k.is_text() => {
                let size = attribute(names::SIZE).unwrap_or(20) as f32;
                let w = if style.boxes.field_sizing == FieldSizing::Content {
                    let text = self.shown(doc, node, k, "en-US");
                    let hint = doc.attribute(node, names::PLACEHOLDER).map_or("", |p| p);
                    measure(if text.is_empty() { hint } else { &text }).ceil() + 1.0
                } else {
                    // Rounded in the same way as in other browsers.
                    let average = average.max(average.round());
                    (average * (size - 1.0) + widest.round()).ceil()
                };
                Natural { baseline: middle, ..exact(w, line) }
            }
            Kind::Checkbox | Kind::Radio if is_native(style) => exact(13.0, 13.0),
            Kind::Checkbox | Kind::Radio => exact(0.0, 0.0),
            Kind::Range => exact(129.0, 16.0),
            Kind::Color => Natural { baseline: Some(Baseline::FromTop(19.0)), ..exact(44.0, 23.0) },
            Kind::File => Natural { baseline: middle, ..exact(253.0, line + 6.0) },
            Kind::Select if is_list(doc, node) => {
                let (rows, width) = self.list_rows(doc, node, &measure);
                let shown = if rows.is_empty() { 4 } else { rows.len().min(4) };
                let shown = if attribute(names::SIZE).is_some() || !is_multiple(doc, node) {
                    super::rows(doc, node)
                } else {
                    shown.max(4)
                };
                exact(width + 4.0, row_height(fonts, style, language) * shown as f32)
            }
            Kind::Select => {
                let widest = if style.boxes.field_sizing == FieldSizing::Content {
                    measure(&self.chosen(doc, node))
                } else {
                    options(doc, node).iter().map(|o| measure(&option_label(doc, *o))).fold(0.0, f32::max)
                };
                let (w, h) = if is_native(style) { (ARROW, 2.0) } else { (0.0, 0.0) };
                Natural { baseline: middle, ..exact(widest.ceil() + w, line + h) }
            }
            _ => Natural::default(),
        }
    }

    /// Everything in a list with its indent, and the width that it needs.
    fn list_rows(&self, doc: &Document, node: NodeId, measure: &dyn Fn(&str) -> f32) -> (Vec<(NodeId, bool)>, f32) {
        let rows = list_rows(doc, node);
        let width = |r: &(NodeId, bool)| {
            let indent = if doc.is_element(doc.parent(r.0).unwrap_or(r.0), names::OPTGROUP) { 18.0 } else { 0.0 };
            measure(&row_label(doc, r.0)) + indent
        };
        let widest = rows.iter().map(width).fold(0.0, f32::max);
        (rows, widest)
    }

    /// The label of the option that is shown in a closed list.
    pub fn chosen(&self, doc: &Document, node: NodeId) -> String {
        let chosen = options(doc, node).into_iter().find(|o| doc.has_state(*o, state::CHECKED));
        chosen.map_or(String::new(), |o| option_label(doc, o))
    }

    /// The text of a field and its place in content of the given size.
    pub fn field(
        &self,
        doc: &Document,
        fonts: &Fonts,
        node: NodeId,
        style: &Rc<Style>,
        (w, h): (f32, f32),
        language: &str,
    ) -> Option<Field> {
        let k = Kind::of(doc, node).filter(|k| k.is_text() || k.is_date())?;
        let text = self.shown(doc, node, k, language);
        let scroll = self.get(node).map_or((0.0, 0.0), |c| c.scroll);
        if k == Kind::Area {
            let block = self.laid(node, doc, fonts, &text, style, Some(w));
            return Some(Field { block, x: -scroll.0, y: -scroll.1, is_password: false });
        }
        let block = self.laid(node, doc, fonts, &text, style, None);
        let y = ((h - block.height()) / 2.0).floor();
        let x = aligned(style, w, block.width()) - scroll.0;
        Some(Field { block, x, y, is_password: k == Kind::Password })
    }

    /// Scrolls a field so that the caret can be seen.
    pub fn reveal(
        &mut self,
        doc: &Document,
        fonts: &Fonts,
        node: NodeId,
        style: &Rc<Style>,
        size: (f32, f32),
        language: &str,
    ) {
        let Some(f) = self.field(doc, fonts, node, style, size, language) else { return };
        let is_area = Kind::of(doc, node) == Some(Kind::Area);
        let value = self.value(doc, node);
        let c = self.control(node);
        let at = if f.is_password { edit::count_to(&value, c.edit.focus) * '•'.len_utf8() } else { c.edit.focus };
        let (x, y, h) = f.block.caret(at, c.edit.later);
        if is_area {
            c.scroll.1 = c.scroll.1.min(y).max(y + h - size.1).clamp(0.0, (f.block.height() - size.1).max(0.0));
            return;
        }
        let most = (f.block.width() + 1.0 - size.0).max(0.0);
        let free = aligned(style, size.0, f.block.width());
        c.scroll.0 = c.scroll.0.min(x + free).max(x + free + 1.0 - size.0).clamp(0.0, most);
    }
}

/// Where a line starts in the space that there is.
fn aligned(style: &Style, space: f32, width: f32) -> f32 {
    let rtl = style.text.direction == Direction::Rtl;
    let free = (space - width).max(0.0);
    match style.text.align {
        TextAlign::Center => free / 2.0,
        TextAlign::Right => free,
        TextAlign::End if !rtl => free,
        TextAlign::Start if rtl => free,
        _ => 0.0,
    }
}

/// Everything that is a row of its own in a list: options, and groups with the flag set.
pub(crate) fn list_rows(doc: &Document, select: NodeId) -> Vec<(NodeId, bool)> {
    let mut out = Vec::new();
    for n in doc.element_children(select) {
        if doc.is_element(n, names::OPTION) {
            out.push((n, false));
        } else if doc.is_element(n, names::OPTGROUP) {
            out.push((n, true));
            out.extend(doc.element_children(n).filter(|o| doc.is_element(*o, names::OPTION)).map(|o| (o, false)));
        }
    }
    out
}

pub(crate) fn row_label(doc: &Document, row: NodeId) -> String {
    if doc.is_element(row, names::OPTGROUP) {
        return doc.attribute(row, Atom::new("label")).map_or(String::new(), |l| l.to_string());
    }
    option_label(doc, row)
}

// ---- painting ------------------------------------------------------------------------------

/// The colours of controls that are drawn by the browser.
pub(crate) struct Colors {
    pub accent: Color,
    border: Color,
    pub fill: Color,
    track: Color,
    track_border: Color,
    /// On top of the accent.
    mark: Color,
}

fn brighter(c: Color, by: f32) -> Color {
    let to = if by > 0.0 { 1.0 } else { 0.0 };
    let mix = |v: f32| v + (to - v) * by.abs();
    Color::new(mix(c.r), mix(c.g), mix(c.b), c.a)
}

impl Colors {
    pub fn new(p: &Painter, style: &Style, hover: bool, pressed: bool, disabled: bool) -> Colors {
        let dark = p.is_dark(style);
        let own = match &style.ink.accent_color {
            Auto::Set(c) => Some(style.paint(c)),
            Auto::Auto => None,
        };
        let pick = |light: [u32; 3], night: [u32; 3]| {
            let set = if dark { night } else { light };
            Color::hex(set[if pressed { 2 } else { usize::from(hover) }])
        };
        let mut out = Colors {
            accent: match own {
                Some(c) => brighter(
                    c,
                    if pressed {
                        0.2
                    } else if hover {
                        -0.15
                    } else {
                        0.0
                    },
                ),
                None => pick([0x0075ff, 0x005cc8, 0x3793ff], [0x99c8ff, 0xd1e6ff, 0x61a9ff]),
            },
            border: pick([0x767676, 0x4f4f4f, 0x8d8d8d], [0x858585, 0xacacac, 0x6e6e6e]),
            fill: Color::hex(if dark { 0x3b3b3b } else { 0xffffff }),
            track: pick([0xefefef, 0xe5e5e5, 0xf5f5f5], [0x3b3b3b, 0x545454, 0x2c2c2c]),
            track_border: Color::hex(if dark { 0x858585 } else { 0x767676 }).with_alpha(0.5),
            mark: Color::hex(if dark && own.is_none() { 0x3b3b3b } else { 0xffffff }),
        };
        if own.is_some_and(|c| luminance(c) > 0.5) {
            out.mark = Color::BLACK;
        }
        if disabled {
            let grey = Color::hex(if dark { 0x757575 } else { 0xcbcbcb });
            (out.accent, out.track_border) = (grey, grey);
            out.border = Color::hex(0x767676).with_alpha(0.3);
            out.fill = out.fill.with_alpha(0.6);
        }
        out
    }
}

fn luminance(c: Color) -> f32 {
    let [r, g, b, _] = c.to_rgba8().map(|v| v as f32 / 255.0);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn circle(r: Rect) -> RRect {
    RRect::uniform(r, r.w.min(r.h) / 2.0)
}

fn outline(p: &mut Painter, r: RRect, width: f32, color: Color) {
    let half = width / 2.0;
    let mut path = Path::default();
    path.rounded_rect(&r.inset(half, half, half, half));
    p.out.stroke(&path, &Stroke { width, ..Stroke::default() }, color.into());
}

/// Paints a part that a style sheet describes: its background, border and round corners.
fn part(p: &mut Painter, s: &Style, r: Rect) {
    let k = p.scale();
    if s.boxes.appearance != Appearance::None && s.edge.top_left.0.is_zero() && s.border_widths()[0] == 2.0 {
        let shape = RRect::uniform(r, 2.0 * k);
        p.out.round(shape, s.paint(&s.background.color).into());
        let w = k.round().max(1.0);
        return p.ring(&shape, &shape.inset(w, w, w, w), s.paint(&s.edge.top_color));
    }
    let radius = s.edge.top_left.0.resolve(r.w / k) * k;
    let shape = RRect::uniform(r, radius.min(r.w / 2.0).min(r.h / 2.0));
    p.out.round(shape, s.paint(&s.background.color).into());
    let w = s.border_widths()[0] * k;
    if w > 0.0 {
        outline(p, shape, w, s.paint(&s.edge.top_color));
    }
}

/// The part of the range that a value makes, between 0 and 1.
fn share(doc: &Document, node: NodeId, value: f64) -> f32 {
    let limit = |name, default| doc.attribute(node, name).and_then(|v| number(v)).unwrap_or(default);
    let (min, max) = (limit(names::MIN, 0.0), limit(names::MAX, 100.0));
    if max <= min { 0.0 } else { ((value - min) / (max - min)).clamp(0.0, 1.0) as f32 }
}

/// Whether a slider goes from right to left.
fn is_rtl(style: &Style) -> bool {
    style.text.direction == Direction::Rtl
}

/// The width of the thumb of a slider, in CSS pixels.
pub(crate) fn thumb_width(styler: &tb_css::styler::Styler, node: NodeId) -> f32 {
    let own = styler.generated(node, Pseudo::SliderThumb);
    own.and_then(|s| s.boxes.width.length()?.px()).unwrap_or(16.0)
}

impl Forms {
    /// Where the thumb of a slider is, between 0 at the left and 1 at the right.
    pub fn slider_part(&self, doc: &Document, styler: &tb_css::styler::Styler, node: NodeId) -> f32 {
        let at = share(doc, node, number(&self.value(doc, node)).unwrap_or(0.0));
        if styler.style(node).is_some_and(|s| is_rtl(s)) { 1.0 - at } else { at }
    }

    /// Draws a control into its area.
    pub fn paint(&self, look: &Look, p: &mut Painter, id: BoxId, area: Rect) {
        let geo = p.geo;
        let doc = geo.doc;
        let n = geo.layout.tree.get(id);
        let (node, style) = (n.node, &n.style);
        let Some(k) = Kind::of(doc, node) else { return self.paint_bar(p, id, area) };
        let has = |s| doc.has_state(node, s);
        let disabled = is_disabled(doc, node);
        let colors = Colors::new(p, style, has(state::HOVER), has(state::ACTIVE) && !disabled, disabled);
        let unit = p.scale();
        match k {
            k if k.is_text() || k.is_date() => self.paint_field(look, p, id, area, k),
            Kind::Checkbox | Kind::Radio if is_native(style) => {
                let size = area.w.min(area.h);
                let r = Rect::new(area.x + (area.w - size) / 2.0, area.y + (area.h - size) / 2.0, size, size);
                let shape =
                    if k == Kind::Radio { circle(r) } else { RRect::uniform(r, 2.0 * unit * size / (13.0 * unit)) };
                let on = has(state::CHECKED) || has(state::INDETERMINATE);
                if k == Kind::Radio {
                    p.out.round(shape, colors.fill.into());
                    outline(p, shape, unit.max(1.0), if on { colors.accent } else { colors.border });
                    if on {
                        p.out.round(circle(r.inflate(-size * 0.23, -size * 0.23)), colors.accent.into());
                    }
                    return;
                }
                if !on {
                    p.out.round(shape, colors.fill.into());
                    return outline(p, shape, unit.max(1.0), colors.border);
                }
                p.out.round(shape, colors.accent.into());
                if has(state::INDETERMINATE) {
                    let h = (size * 0.16).round().max(1.0);
                    let bar = Rect::new(r.x + size * 0.2, (r.y + (size - h) / 2.0).round(), size * 0.6, h);
                    return p.out.rect(bar, colors.mark.into());
                }
                let mut path = Path::default();
                path.move_to(pt(r.x + size * 0.2, r.y + size * 0.5));
                path.line_to(pt(r.x + size * 0.4, r.y + size * 0.7));
                path.line_to(pt(r.x + size * 0.8, r.y + size * 0.2));
                p.out.stroke(&path, &Stroke { width: size * 0.16, ..Stroke::default() }, colors.mark.into());
            }
            Kind::Range => {
                let value = number(&self.value(doc, node)).unwrap_or(0.0);
                let mut at = share(doc, node, value);
                if is_rtl(style) {
                    at = 1.0 - at;
                }
                let thumb_w = thumb_width(p.styler, node) * unit;
                let track = p.styler.generated(node, Pseudo::SliderTrack);
                let thumb = p.styler.generated(node, Pseudo::SliderThumb);
                let x = area.x + thumb_w / 2.0 + (area.w - thumb_w) * at;
                let size = |s: &Style, h: f32| s.boxes.height.length().and_then(|l| l.px()).map_or(h, |h| h * unit);
                match &track {
                    Some(s) => {
                        let h = size(s, 8.0 * unit);
                        part(p, s, tb_paint::snap(Rect::new(area.x, area.y + (area.h - h) / 2.0, area.w, h)));
                    }
                    None if is_native(style) => {
                        let h = 8.0 * unit;
                        let r = Rect::new(area.x + unit, (area.y + (area.h - h) / 2.0).round(), area.w - 2.0 * unit, h);
                        let (from, to) = if is_rtl(style) { (x, area.right()) } else { (area.x, x) };
                        let done = Rect::new(from, r.y, to - from, h);
                        self.paint_track(p, r, done, &colors, colors.accent, false);
                    }
                    None => {}
                }
                match &thumb {
                    Some(s) => {
                        let h = size(s, 16.0 * unit);
                        part(p, s, Rect::new(x - thumb_w / 2.0, area.y + (area.h - h) / 2.0, thumb_w, h));
                    }
                    None if is_native(style) => {
                        let r = Rect::new(x - thumb_w / 2.0, area.y + (area.h - thumb_w) / 2.0, thumb_w, thumb_w);
                        p.out.round(circle(r), colors.accent.into());
                    }
                    None => {}
                }
            }
            Kind::Color => {
                let value = self.value(doc, node);
                let hex = u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(0);
                let r = area.inflate(-2.0 * unit, -4.0 * unit);
                p.out.rect(r, Color::hex(0x777777).into());
                p.out.rect(r.inflate(-unit, -unit), Color::hex(hex).into());
            }
            Kind::File => self.paint_file(p, id, area),
            Kind::Select if is_list(doc, node) => self.paint_list(look, p, id, area),
            Kind::Select => {
                let native = is_native(style);
                let label = self.chosen(doc, node);
                let (left, right) = if native { (4.0 * unit, 16.0 * unit) } else { (0.0, 0.0) };
                let (left, right) = if is_rtl(style) { (right, left) } else { (left, right) };
                let inner = Rect::new(area.x + left, area.y, area.w - left - right, area.h);
                self.paint_line(p, id, &label, style, inner);
                if native {
                    let color = if disabled { colors.border } else { style.color() };
                    // At the edge, whatever the padding is.
                    let padding = p.paddings(id);
                    let (left, right) = (area.x - padding[3], area.right() + padding[1]);
                    let x = if is_rtl(style) { left + 8.0 * unit } else { right - 8.0 * unit };
                    p.unclipped(id, |p| arrow(p, x, area.y + area.h / 2.0, unit, color));
                }
            }
            _ => {}
        }
    }

    /// A single line of text in the middle of an area, cut off at its sides.
    fn paint_line(&self, p: &mut Painter, id: BoxId, text: &str, style: &Rc<Style>, area: Rect) {
        let geo = p.geo;
        let node = geo.layout.tree.get(id).node;
        let block = self.laid(node, geo.doc, &geo.layout.fonts, text, style, None);
        let k = p.scale();
        let y = area.y + ((area.h / k - block.height()) / 2.0).floor() * k;
        let x = area.x + aligned(style, area.w / k, block.width()) * k;
        self.paint_block(p, id, &block, (x, y), area, Vec::new());
    }

    fn paint_block(
        &self,
        p: &mut Painter,
        id: BoxId,
        block: &TextBlock,
        at: (f32, f32),
        clip: Rect,
        selection: Vec<(u32, u32)>,
    ) {
        let geo = p.geo;
        let n = geo.layout.tree.get(id);
        let state = p.out.state();
        let clip = p.out.clip(state.clip, &state.transform, Shape::Rect(clip));
        p.out.set(State { clip, ..state });
        p.lines(&Lines {
            node: n.node,
            id,
            inline: block.inline(),
            fragment: &block.fragment,
            style: block.style(),
            font: geo.layout.fonts.get(block.style(), n.language),
            at: pt(at.0, at.1),
            within: None,
            is_layer: &|_| false,
            selection,
            decorations: Rc::new([]),
            is_selectable: false,
        });
        p.out.set(state);
    }

    fn paint_field(&self, look: &Look, p: &mut Painter, id: BoxId, area: Rect, kind: Kind) {
        let geo = p.geo;
        let doc = geo.doc;
        let n = geo.layout.tree.get(id);
        let (node, style) = (n.node, &n.style);
        let k = p.scale();
        let mut area = area;
        if kind.is_date() {
            let icon = ICON.min(area.w / k) * k;
            let x = if is_rtl(style) { area.x } else { area.right() - icon };
            icon_of(p, kind, x + icon / 2.0 + 3.0 * k, area.y + area.h / 2.0, k, style.color());
            if is_rtl(style) {
                area.x += icon;
            }
            area.w -= icon;
        }
        let size = (area.w / k, area.h / k);
        let Some(f) = self.field(doc, &geo.layout.fonts, node, style, size, look.language) else { return };
        let focused = look.focus == Some(node);
        let at = (area.x + f.x * k, area.y + f.y * k);
        // The caret can stand right at the edge.
        let clip = area.inflate(k, 0.0);
        if doc.has_state(node, state::PLACEHOLDER_SHOWN) {
            let own = p.styler.generated(node, Pseudo::Placeholder).cloned().unwrap_or_else(|| style.clone());
            let text = doc.attribute(node, names::PLACEHOLDER).cloned().unwrap_or_default();
            let width = (kind == Kind::Area).then_some(size.0);
            let block = self.laid(node, doc, &geo.layout.fonts, &text, &own, width);
            let x = if width.is_some() { 0.0 } else { aligned(style, size.0, block.width()) };
            let y = if width.is_some() { 0.0 } else { ((size.1 - block.height()) / 2.0).floor() };
            self.paint_block(p, id, &block, (area.x + x * k, area.y + y * k), clip, Vec::new());
        }
        let mut selection = Vec::new();
        let mut caret = None;
        if kind.is_date() {
            if focused {
                let places = self.date_text(doc, node, look.language).1;
                let active = self.get(node).map_or(0, |c| c.dates.active);
                selection.extend(places.get(active).map(|s| (s.start as u32, s.end as u32)));
            }
        } else if let Some(c) = self.get(node).filter(|_| focused) {
            let value = self.value(doc, node);
            let at = |o: usize| if f.is_password { edit::count_to(&value, o) * '•'.len_utf8() } else { o };
            let (from, to) = c.edit.range();
            if from < to {
                selection.push((at(from) as u32, at(to) as u32));
            } else if look.caret {
                caret = Some(f.block.caret(at(c.edit.focus), c.edit.later));
            }
        }
        self.paint_block(p, id, &f.block, at, clip, selection);
        if let Some(c) = self.get(node).and_then(|c| c.edit.composing).filter(|c| focused && c.0 < c.1) {
            let color = style.color();
            for a in tb_layout::caret::areas(f.block.inline(), &f.block.fragment, c.0, c.1) {
                let r = a.rect().scale(k).translate(at.0, at.1);
                p.out.rect(tb_paint::snap(Rect::new(r.x, r.bottom() - 2.0 * k, r.w, k)), color.into());
            }
        }
        if let Some((x, y, h)) = caret {
            let color = match &style.ink.caret_color {
                Auto::Set(c) => style.paint(c),
                Auto::Auto => style.color(),
            };
            let x = (at.0 + x * k).round().min((area.right() - k).round());
            let r = Rect::new(x, (at.1 + y * k).round(), k.round().max(1.0), (h * k).round());
            p.out.rect(r.intersect(&clip), color.into());
        }
        if kind == Kind::Area {
            let all = f.block.height();
            if all > size.1 + 0.5 {
                self.paint_handle(p, style, area, -f.y / all, size.1 / all);
            }
        }
    }

    /// Shows how far something is scrolled.
    fn paint_handle(&self, p: &mut Painter, style: &Style, area: Rect, from: f32, part: f32) {
        let k = p.scale();
        let color = if p.is_dark(style) { Color::WHITE } else { Color::BLACK };
        let h = (area.h * part).max(16.0 * k).min(area.h);
        let y = area.y + (area.h - h) * (from / (1.0 - part)).clamp(0.0, 1.0);
        let r = tb_paint::snap(Rect::new(area.right() - 5.0 * k, y, 4.0 * k, h));
        p.out.round(circle(r), color.with_alpha(0.32).into());
    }

    /// A bar with a border, of which a part is filled. The border lies on top of the filled
    /// part or around it.
    fn paint_track(&self, p: &mut Painter, r: Rect, done: Rect, colors: &Colors, accent: Color, is_around: bool) {
        let w = p.scale().round().max(1.0);
        let shape = circle(r);
        let border = colors.track_border;
        p.out.round(shape, colors.track.into());
        if is_around {
            p.ring(&shape, &shape.inset(w, w, w, w), border);
        }
        if done.w > 0.0 {
            let state = p.out.state();
            let clip = p.out.clip(state.clip, &state.transform, Shape::Rect(done));
            p.out.set(State { clip, ..state });
            p.out.round(if is_around { shape.inset(w, w, w, w) } else { shape }, accent.into());
            p.out.set(state);
        }
        if !is_around {
            p.ring(&shape, &shape.inset(w, w, w, w), border);
        }
    }

    /// Bars that show progress or a value within a range.
    fn paint_bar(&self, p: &mut Painter, id: BoxId, area: Rect) {
        let geo = p.geo;
        let doc = geo.doc;
        let n = geo.layout.tree.get(id);
        let Some(e) = doc.element(n.node) else { return };
        let read = |name| e.attribute(name).and_then(|v| number(v.trim()));
        let is_meter = e.name == names::METER;
        let max = read(names::MAX).filter(|m| is_meter || *m > 0.0).unwrap_or(1.0);
        let min = if is_meter { read(names::MIN).unwrap_or(0.0) } else { 0.0 };
        let max = max.max(min);
        let value = read(names::VALUE).unwrap_or(0.0).clamp(min, max);
        let share = if max > min { ((value - min) / (max - min)) as f32 } else { 0.0 };
        let mut colors = Colors::new(p, &n.style, false, false, false);
        let accent = if is_meter {
            let low = read(names::LOW).unwrap_or(min).clamp(min, max);
            let high = read(names::HIGH).unwrap_or(max).clamp(low, max);
            let best = read(names::OPTIMUM).unwrap_or((min + max) / 2.0).clamp(min, max);
            let zone = |v: f64| {
                if v < low {
                    0
                } else if v > high {
                    2
                } else {
                    1i32
                }
            };
            let away = if best == low || best == high || zone(best) == 1 && low == min && high == max {
                0
            } else {
                (zone(value) - zone(best)).abs()
            };
            Color::hex([0x107c10, 0xffb900, 0xd83b01][away as usize])
        } else {
            colors.accent
        };
        let track = p.styler.generated(n.node, Pseudo::ProgressBar);
        let done = p.styler.generated(n.node, Pseudo::ProgressValue);
        let rtl = is_rtl(&n.style);
        let indeterminate = !is_meter && e.attribute(names::VALUE).is_none();
        let share = if indeterminate { 0.2 } else { share };
        if track.is_some() || done.is_some() || !is_native(&n.style) {
            if let Some(s) = &track {
                part(p, s, area);
            }
            let w = area.w * share;
            let r = Rect::new(if rtl { area.right() - w } else { area.x }, area.y, w, area.h);
            match &done {
                Some(s) => part(p, s, r),
                None => p.out.rect(r, colors.accent.into()),
            }
            return;
        }
        let h = (area.h / 2.0).round();
        let r = Rect::new(area.x, (area.y + (area.h - h) / 2.0).round(), area.w, h);
        let w = area.w * share;
        let done = Rect::new(if rtl { area.right() - w } else { area.x }, r.y, w, h);
        if is_meter {
            colors.track_border = colors.track_border.with_alpha(0.3);
        }
        self.paint_track(p, r, done, &colors, accent, is_meter);
    }

    fn paint_file(&self, p: &mut Painter, id: BoxId, area: Rect) {
        let geo = p.geo;
        let doc = geo.doc;
        let n = geo.layout.tree.get(id);
        let (node, style) = (n.node, &n.style);
        let k = p.scale();
        let own = p.styler.generated(node, Pseudo::FileButton).cloned().unwrap_or_else(|| style.clone());
        let files = self.get(node).map_or(&[][..], |c| &c.files);
        let multiple = is_multiple(doc, node);
        let label = if multiple { "Choose Files" } else { "Choose File" };
        let block = self.laid(node, doc, &geo.layout.fonts, label, &own, None);
        let side = |l: &tb_css::length::Length| l.resolve(0.0);
        let [t, r, b, l] = own.border_widths();
        let (left, right) = (l + side(&own.boxes.padding_left), r + side(&own.boxes.padding_right));
        let (top, bottom) = (t + side(&own.boxes.padding_top), b + side(&own.boxes.padding_bottom));
        let (w, h) = (block.width() + left + right, (block.height() + top + bottom).min(area.h / k));
        let y = ((area.h / k - h) / 2.0).floor();
        let button = tb_paint::snap(Rect::new(area.x, area.y + y * k, w * k, h * k));
        part(p, &own, button);
        self.paint_block(p, id, &block, (area.x + left * k, area.y + (y + top) * k), button, Vec::new());
        let gap = own.boxes.margin_right.get().map_or(4.0, |m| m.resolve(0.0));
        let text = match files {
            [] => "No file chosen".to_string(),
            [f] => f.name.clone(),
            all => format!("{} files", all.len()),
        };
        let x = area.x + (w + gap) * k;
        self.paint_line(p, id, &text, style, Rect::new(x, area.y, (area.right() - x).max(0.0), area.h));
    }

    /// The height of a row in a list, in CSS pixels.
    pub fn row_height(&self, doc: &Document, fonts: &Fonts, node: NodeId, style: &Style) -> f32 {
        row_height(fonts, style, language_of(doc, node))
    }

    fn paint_list(&self, look: &Look, p: &mut Painter, id: BoxId, area: Rect) {
        let geo = p.geo;
        let doc = geo.doc;
        let n = geo.layout.tree.get(id);
        let (node, style) = (n.node, &n.style);
        let k = p.scale();
        let h = self.row_height(doc, &geo.layout.fonts, node, style);
        let scroll = self.get(node).map_or(0.0, |c: &Control| c.scroll.1);
        let rows = list_rows(doc, node);
        let state = p.out.state();
        let clip = p.out.clip(state.clip, &state.transform, Shape::Rect(area));
        p.out.set(State { clip, ..state });
        let focused = look.focus == Some(node);
        for (i, (row, is_group)) in rows.iter().enumerate() {
            let y = i as f32 * h - scroll;
            if y + h < 0.0 || y > area.h / k {
                continue;
            }
            let r = tb_paint::snap(Rect::new(area.x, area.y + y * k, area.w, h * k));
            let on = doc.has_state(*row, state::CHECKED) && !is_group;
            let mut own = (**style).clone();
            if on {
                let behind = if focused { SystemColor::SelectedItem } else { SystemColor::ButtonFace };
                let behind = if focused { p.system_color(style, behind) } else { Color::hex(0xcecece) };
                p.out.rect(r, behind.into());
                if focused {
                    let c = p.system_color(style, SystemColor::SelectedItemText);
                    Rc::make_mut(&mut own.ink).color = tb_css::color::CssColor::new(c);
                }
            }
            if *is_group {
                Rc::make_mut(&mut own.font).weight = tb_css::types::text::FontWeight::Number(700.0);
            }
            if is_disabled(doc, *row) {
                let c = own.color().fade(0.4);
                Rc::make_mut(&mut own.ink).color = tb_css::color::CssColor::new(c);
            }
            let inner = doc.parent(*row).is_some_and(|q| q != node);
            let left = if inner { 20.0 } else { 2.0 };
            let line = Rect::new(r.x + left * k, r.y, r.w - (left + 2.0) * k, r.h - k);
            self.paint_line(p, id, &row_label(doc, *row), &Rc::new(own), line);
        }
        p.out.set(state);
        let all = rows.len() as f32 * h;
        if all > area.h / k + 0.5 {
            self.paint_handle(p, style, area, scroll / all, area.h / k / all);
        }
    }
}

/// A small arrow that points down.
fn arrow(p: &mut Painter, x: f32, y: f32, k: f32, color: Color) {
    let mut path = Path::default();
    path.move_to(pt(x - 4.0 * k, y - 2.0 * k));
    path.line_to(pt(x, y + 2.0 * k));
    path.line_to(pt(x + 4.0 * k, y - 2.0 * k));
    p.out.stroke(&path, &Stroke { width: 2.0 * k, ..Stroke::default() }, color.into());
}

/// A calendar or a clock.
fn icon_of(p: &mut Painter, kind: Kind, x: f32, y: f32, k: f32, color: Color) {
    let stroke = Stroke { width: 1.2 * k, ..Stroke::default() };
    if kind == Kind::Time {
        let r = Rect::new(x - 5.5 * k, y - 5.5 * k, 11.0 * k, 11.0 * k);
        let mut round = Path::default();
        round.rounded_rect(&circle(r));
        p.out.stroke(&round, &stroke, color.into());
        let mut hands = Path::default();
        hands.move_to(pt(x, y - 3.5 * k));
        hands.line_to(pt(x, y));
        hands.line_to(pt(x + 2.5 * k, y + 1.5 * k));
        return p.out.stroke(&hands, &stroke, color.into());
    }
    let (x, y) = ((x - 5.0 * k).round(), (y - 5.0 * k).round());
    let r = Rect::new(x, y, 10.0 * k, 10.0 * k);
    outline(p, RRect::uniform(r, 1.0 * k), k, color);
    p.out.rect(Rect::new(x, y, 10.0 * k, 3.0 * k), color.into());
    let mut dots = Path::default();
    dots.rect(Rect::new(x + 2.0 * k, y - 1.0 * k, k, k));
    dots.rect(Rect::new(x + 7.0 * k, y - 1.0 * k, k, k));
    dots.rect(Rect::new(x + 5.5 * k, y + 5.5 * k, 2.5 * k, 2.5 * k));
    p.out.path(dots, FillRule::NonZero, color.into());
}
