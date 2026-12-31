//! Things on top of the page that the browser draws itself: the options of a select element,
//! suggestions, calendars, colours, messages about fields, and the texts of `title`.

use crate::forms::dates::{self, civil, days, month_length};
use crate::forms::look::list_rows;
use crate::forms::{self, Kind, to_number};
use crate::input::{self, Key};
use crate::page::{Page, page};
use std::rc::Rc;
use tb_css::color::SystemColor;
use tb_css::length::Length;
use tb_css::properties::Style;
use tb_css::selector::is_disabled;
use tb_css::types::text::FontFamily;
use tb_dom::{Document, Namespace, NodeId, names, state};
use tb_gfx::paint::{Gradient, Paint, Shape as Way, Stop};
use tb_gfx::{Color, Path, RRect, Rect, Stroke, pt};
use tb_js::Vm;
use tb_layout::Fonts;
use tb_layout::caret::TextBlock;
use tb_layout::fonts::FontInfo;
use tb_paint::Painter;
use tb_paint::scene::{Shape, State};

pub(crate) struct Popup {
    pub node: NodeId,
    what: What,
    /// Where it is, and the control that it belongs to, in the window.
    area: Rect,
    anchor: Rect,
    /// When it goes away by itself.
    end: Option<f64>,
    /// The mouse button that has opened it is still down.
    is_held: bool,
    /// The mouse button went down in it.
    is_pressed: bool,
}

enum What {
    List(List),
    Calendar(Calendar),
    Colors(Colors),
    Message(Text),
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Options,
    Suggestions,
    Times,
}

#[derive(PartialEq)]
struct Row {
    node: Option<NodeId>,
    label: String,
    /// What is shown at the other side.
    note: String,
    is_group: bool,
    is_inset: bool,
    is_off: bool,
}

struct List {
    source: Source,
    rows: Vec<Row>,
    row: f32,
    active: Option<usize>,
    scroll: f32,
    /// Where the handle for scrolling has been taken.
    grab: Option<f32>,
    /// Where a finger has been before.
    finger: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Level {
    Days,
    Months,
    Years,
}

struct Calendar {
    level: Level,
    /// What is shown.
    year: i64,
    month: u32,
    /// Days since 1970: the one with the focus, and the one that the field has.
    active: i64,
    chosen: Option<i64>,
    today: i64,
    hover: Option<Place>,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Before,
    Title,
    After,
    Cell(usize),
}

struct Colors {
    /// The hue, the saturation and the value, all up to 1.
    hsv: [f32; 3],
    before: String,
    /// Whether the hue is being moved, or the others.
    grab: Option<bool>,
}

/// Text that has been broken into lines.
struct Text {
    lines: Vec<String>,
    size: (f32, f32),
}

/// The text of the `title` of what is below the mouse.
#[derive(Default)]
pub(crate) struct Tip {
    text: Option<String>,
    at: (f32, f32),
    since: f64,
    shown: Option<Text>,
}

const TIP: f64 = 500.0;
const PAD: f32 = 4.0;
const CELL: (f32, f32) = (32.0, 28.0);
const HEAD: f32 = 36.0;
const NAMES: f32 = 24.0;
const SQUARE: (f32, f32) = (220.0, 140.0);
const HUE: f32 = 14.0;

impl Popup {
    pub fn end(&self) -> Option<f64> {
        self.end
    }

    pub fn covers(&self, x: f32, y: f32) -> bool {
        self.area.contains(pt(x, y))
    }

    fn is_modal(&self) -> bool {
        !matches!(self.what, What::Message(_))
    }
}

impl Tip {
    pub fn next_change(&self) -> Option<f64> {
        (self.text.is_some() && self.shown.is_none()).then_some(self.since + TIP)
    }
}

/// The style of text that does not belong to the page.
pub(crate) fn plain_style() -> Rc<Style> {
    let mut s = Style::initial();
    let f = Rc::make_mut(&mut s.font);
    f.family = Rc::new([FontFamily::Generic("system-ui")]);
    f.size = Length::Px(13.0);
    Rc::new(s)
}

fn font(fonts: &Fonts, style: &Style) -> Rc<FontInfo> {
    fonts.get(style, names::EMPTY)
}

fn width_of(text: &str, font: &FontInfo) -> f32 {
    tb_paint::shape_line(text, &font.text, false).iter().map(|r| r.width).sum()
}

/// Breaks text into lines that are not longer than a width.
fn broken(p: &Page, text: &str, width: f32) -> Text {
    let style = p.input.plain();
    let b = TextBlock::new(&p.fonts, &p.doc, text, &style, names::EMPTY, width);
    let lines = (0..b.lines()).map(|i| {
        let (from, to) = b.line(i);
        text.get(from..to.min(text.len())).unwrap_or("").trim_end().to_string()
    });
    let lines: Vec<String> = lines.collect();
    let info = font(&p.fonts, &style);
    let widest = lines.iter().map(|l| width_of(l, &info)).fold(0.0, f32::max);
    let height = lines.len() as f32 * info.line_height().f().max(16.0);
    Text { lines, size: (widest.ceil(), height) }
}

// ---- opening ----------------------------------------------------------------------------------------

/// Finds a place next to a control for something of a size. Lists can be made smaller.
fn place(p: &Page, anchor: Rect, size: (f32, f32), rtl: bool, row: Option<f32>) -> Rect {
    let (w, h) = p.viewport();
    let gap = 1.0;
    let (below, above) = (h - anchor.bottom() - gap, anchor.y - gap);
    let width = size.0.min(w - 2.0);
    let x = if rtl { anchor.right() - width } else { anchor.x };
    let x = x.min(w - width - 1.0).max(1.0);
    let mut height = size.1;
    let is_below = height <= below || height > above && below >= above;
    let space = if is_below { below } else { above };
    if height > space {
        match row {
            // Whole rows only.
            Some(r) => height = (((space - 2.0 * PAD) / r).floor().max(1.0) * r + 2.0 * PAD).min(h - 2.0),
            None => {
                let y = (anchor.bottom() + gap).min(h - height).max(0.0);
                return Rect::new(x.round(), y.round(), width, height);
            }
        }
    }
    let y = if is_below { anchor.bottom() + gap } else { anchor.y - gap - height };
    Rect::new(x.round(), y.max(0.0).round(), width, height)
}

fn rows_of(p: &Page, n: NodeId, source: Source) -> Vec<Row> {
    let d = &p.doc;
    let plain =
        |label: String| Row { node: None, label, note: String::new(), is_group: false, is_inset: false, is_off: false };
    match source {
        Source::Options => list_rows(d, n)
            .into_iter()
            .map(|(o, is_group)| Row {
                node: Some(o),
                is_group,
                is_inset: d.parent(o).is_some_and(|q| q != n),
                is_off: is_group || is_disabled(d, o),
                ..plain(crate::forms::look::row_label(d, o))
            })
            .collect(),
        Source::Suggestions => {
            let Some(list) = list_of(d, n) else { return Vec::new() };
            let typed = p.forms.value(d, n).to_lowercase();
            let fits = |s: &str| s.to_lowercase().contains(&typed);
            let options = d.descendants(list).filter(|o| d.is_element(*o, names::OPTION) && !is_disabled(d, *o));
            let mut out = Vec::new();
            for o in options {
                let (value, label) = (forms::option_value(d, o), forms::option_label(d, o));
                if value.is_empty() || !fits(&value) && !fits(&label) {
                    continue;
                }
                let note = if label == value { String::new() } else { label };
                out.push(Row { node: Some(o), note, ..plain(value) });
            }
            out
        }
        Source::Times => (0..48)
            .map(|i| Row { is_off: !allowed(p, n, &half_hour(i)), ..plain(half_hour(i)) })
            .filter(|r| !r.is_off)
            .collect(),
    }
}

fn half_hour(i: usize) -> String {
    format!("{:02}:{:02}", i / 2, i % 2 * 30)
}

/// The suggestions for a field.
fn list_of(d: &Document, n: NodeId) -> Option<NodeId> {
    d.attribute(n, names::LIST).and_then(|i| d.by_id(i)).filter(|l| d.is_element(*l, names::DATALIST))
}

/// Whether a field accepts a value as far as its limits are concerned.
fn allowed(p: &Page, n: NodeId, value: &str) -> bool {
    let Some(k) = Kind::of(&p.doc, n) else { return false };
    let limit = |name| p.doc.attribute(n, name).and_then(|v| to_number(k, v));
    let Some(v) = to_number(k, value) else { return true };
    limit(names::MIN).is_none_or(|m| v >= m) && limit(names::MAX).is_none_or(|m| v <= m)
}

fn open_list(p: &mut Page, n: NodeId, source: Source) {
    let rows = rows_of(p, n, source);
    if rows.is_empty() {
        return p.set_popup(None);
    }
    let Some(style) = p.styler.style(n).cloned() else { return };
    let row = (p.forms.row_height(&p.doc, &p.fonts, n, &style) + 4.0).max(22.0);
    let value = p.forms.value(&p.doc, n);
    let active = match source {
        Source::Options => rows.iter().position(|r| r.node.is_some_and(|o| p.doc.has_state(o, state::CHECKED))),
        Source::Suggestions => None,
        Source::Times => rows.iter().rposition(|r| r.label.as_str() <= value.get(..5).unwrap_or("")),
    };
    let mut list = List { source, rows, row, active, scroll: 0.0, grab: None, finger: None };
    let size = list_size(p, &list, &style);
    let anchor = p.bounds(n);
    let area = place(p, anchor, (size.0.max(anchor.w), size.1), style.is_rtl(), Some(row));
    show_active(&mut list, area);
    let popup = Popup { node: n, what: What::List(list), area, anchor, end: None, is_held: false, is_pressed: false };
    p.set_popup(Some(popup));
}

fn list_size(p: &Page, l: &List, style: &Style) -> (f32, f32) {
    let info = font(&p.fonts, style);
    let widest = l.rows.iter().map(|r| {
        let note = if r.note.is_empty() { 0.0 } else { width_of(&r.note, &info) + 24.0 };
        width_of(&r.label, &info) + note + if r.is_inset { 16.0 } else { 0.0 }
    });
    let most = if l.source == Source::Options { 20 } else { 10 };
    let height = l.rows.len().min(most) as f32 * l.row + 2.0 * PAD;
    (widest.fold(0.0, f32::max).ceil() + 24.0, height)
}

fn show_active(l: &mut List, area: Rect) {
    let space = area.h - 2.0 * PAD;
    if let Some(i) = l.active {
        let y = i as f32 * l.row;
        l.scroll = l.scroll.min(y).max(y + l.row - space);
    }
    l.scroll = l.scroll.min(l.rows.len() as f32 * l.row - space).max(0.0);
}

/// Opens what belongs to a control, or closes it.
pub(crate) fn toggle(vm: &mut Vm, n: NodeId) {
    if page(vm).input.popup.as_ref().is_some_and(|p| p.node == n && p.is_modal()) {
        return close(vm);
    }
    open(vm, n);
    // The button of the mouse is down if it has come to this by the mouse.
    let p = page(vm);
    let is_held = p.input.is_pressed();
    if let Some(o) = &mut p.input.popup {
        o.is_held = is_held;
    }
}

pub(crate) fn open(vm: &mut Vm, n: NodeId) {
    close(vm);
    let today = input::today(vm);
    let p = page(vm);
    p.update_layout();
    let Some(k) = Kind::of(&p.doc, n) else { return };
    if !p.is_displayed(n) || is_disabled(&p.doc, n) || p.doc.has_attribute(n, names::READONLY) {
        return;
    }
    let value = p.forms.value(&p.doc, n);
    let (what, size) = match k {
        Kind::Select if forms::rows(&p.doc, n) <= 1 && !forms::is_multiple(&p.doc, n) => {
            return open_list(p, n, Source::Options);
        }
        Kind::Time => return open_list(p, n, Source::Times),
        Kind::Date | Kind::DateTime | Kind::Month | Kind::Week => {
            let chosen = to_number(k, &value).map(|v| match k {
                Kind::Month => days(1970 + (v as i64).div_euclid(12), (v as i64).rem_euclid(12) as u32 + 1, 1),
                _ => (v / 86_400_000.0).floor() as i64,
            });
            let today = days(today.0, today.1, today.2);
            let active = chosen.unwrap_or(today);
            let (year, month, _) = civil(active);
            let level = if k == Kind::Month { Level::Months } else { Level::Days };
            let c = Calendar { level, year, month, active, chosen, today, hover: None };
            let size = (7.0 * CELL.0 + 16.0, HEAD + NAMES + 6.0 * CELL.1 + 8.0);
            (What::Calendar(c), size)
        }
        Kind::Color => {
            let hex = u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(0);
            let c = Colors { hsv: to_hsv(Color::hex(hex)), before: value, grab: None };
            (What::Colors(c), (SQUARE.0 + 16.0, SQUARE.1 + HUE + 60.0))
        }
        k if k.is_text() && list_of(&p.doc, n).is_some() => return open_list(p, n, Source::Suggestions),
        _ => return,
    };
    let anchor = p.bounds(n);
    let rtl = p.styler.style(n).is_some_and(|s| s.is_rtl());
    let area = place(p, anchor, size, rtl, None);
    p.set_popup(Some(Popup { node: n, what, area, anchor, end: None, is_held: false, is_pressed: false }));
}

/// Something has been entered: shows what it could become.
pub(crate) fn suggest(vm: &mut Vm, n: NodeId) {
    let p = page(vm);
    if p.input.focus != Some(n) || !p.doc.node(n).connected {
        return;
    }
    if list_of(&p.doc, n).is_some() {
        p.update_layout();
        open_list(p, n, Source::Suggestions);
        // There is nothing more to say if it is there already.
        let value = p.forms.value(&p.doc, n);
        if let Some(Popup { what: What::List(l), .. }) = &p.input.popup
            && l.rows.len() == 1
            && l.rows[0].label == value
        {
            p.set_popup(None);
        }
    } else if p.input.popup.as_ref().is_some_and(|o| o.node == n) {
        p.set_popup(None);
    }
}

/// Shows a text below a control for some time.
pub(crate) fn message(p: &mut Page, n: NodeId, text: String) {
    p.update_layout();
    if text.is_empty() || !p.is_displayed(n) {
        return;
    }
    let long = text.chars().count() as f64;
    let what = broken(p, &text, 280.0);
    let anchor = p.bounds(n);
    let rtl = p.styler.style(n).is_some_and(|s| s.is_rtl());
    let mut spot = anchor;
    spot.h += 6.0;
    let area = place(p, spot, (what.size.0 + 42.0, what.size.1.max(16.0) + 16.0), rtl, None);
    let end = Some(p.time() + (long * 50.0).max(5000.0));
    let what = What::Message(what);
    p.set_popup(Some(Popup { node: n, what, area, anchor, end, is_held: false, is_pressed: false }));
}

/// Closes what is open. A colour stays as it is then.
pub(crate) fn close(vm: &mut Vm) {
    let p = page(vm);
    let Some(o) = p.input.popup.take() else { return };
    p.needs_paint = true;
    if let What::Colors(c) = &o.what
        && p.doc.element(o.node).is_some()
        && p.forms.value(&p.doc, o.node) != c.before
    {
        input::tell(vm, o.node, "change");
    }
}

/// Keeps it at its control, and closes it when it is time.
pub(crate) fn go_on(vm: &mut Vm) {
    let p = page(vm);
    let now = p.now;
    if let Some(t) = p.input.tip.next_change().filter(|t| *t <= now) {
        let _ = t;
        let text = p.input.tip.text.clone().unwrap_or_default();
        let shown = broken(p, &text, 320.0);
        p.input.tip.shown = Some(shown);
        p.needs_paint = true;
    }
    let Some(o) = &p.input.popup else { return };
    let n = o.node;
    let (_, h) = p.viewport();
    let anchor = p.bounds(n);
    let is_over = o.end.is_some_and(|t| t <= now)
        || !p.doc.node(n).connected
        || !p.is_displayed(n)
        || is_disabled(&p.doc, n)
        || anchor.bottom() < 0.0
        || anchor.y > h;
    if is_over {
        return close(vm);
    }
    if let What::List(l) = &o.what
        && l.source != Source::Times
        && rows_of(p, n, l.source) != l.rows
    {
        let (held, source) = (o.is_held, l.source);
        open_list(p, n, source);
        if let Some(o) = &mut p.input.popup {
            o.is_held = held;
        }
        return;
    }
    if anchor != o.anchor {
        let (dx, dy) = (anchor.x - o.anchor.x, anchor.y - o.anchor.y);
        let o = p.input.popup.as_mut().expect("is open");
        o.anchor = anchor;
        o.area = Rect::new((o.area.x + dx).round(), (o.area.y + dy).round(), o.area.w, o.area.h);
        p.needs_paint = true;
    }
}

// ---- the mouse --------------------------------------------------------------------------------------------

/// The mouse is over another element.
pub(crate) fn hovered(p: &mut Page, to: Option<NodeId>) {
    let d = &p.doc;
    let title = to.and_then(|n| {
        [n].into_iter().chain(d.ancestors(n)).find_map(|a| {
            let e = d.element(a)?;
            if e.namespace == Namespace::Svg {
                // Drawings have elements for it.
                let t = d.element_children(a).find(|c| d.element(*c).is_some_and(|e| e.name == names::TITLE))?;
                return Some(d.text_content(t).trim().to_string());
            }
            e.attribute(names::TITLE).map(|t| t.to_string())
        })
    });
    let title = title.filter(|t| !t.is_empty());
    let t = &mut p.input.tip;
    if t.text != title {
        if t.shown.take().is_some() {
            p.needs_paint = true;
        }
        t.text = title;
    }
}

/// The mouse has come to a place. If it stays there, the title is shown.
pub(crate) fn rest(p: &mut Page, at: (f32, f32)) {
    let now = p.now;
    let is_pressed = p.input.is_pressed();
    let t = &mut p.input.tip;
    if t.shown.is_none() {
        (t.at, t.since) = (at, if is_pressed { f64::INFINITY } else { now });
    }
}

pub(crate) fn hide_tip(p: &mut Page) {
    let t = &mut p.input.tip;
    if t.shown.take().is_some() {
        p.needs_paint = true;
    }
    // It does not come back for the same element.
    t.text = None;
}

/// The mouse moves. Returns whether that is not for the page.
pub(crate) fn moved(vm: &mut Vm, x: f32, y: f32) -> bool {
    let p = page(vm);
    let Some(o) = &mut p.input.popup else { return false };
    let (n, area, pressed) = (o.node, o.area, o.is_pressed);
    let inside = o.covers(x, y);
    if !inside && !pressed {
        if let What::Calendar(c) = &mut o.what
            && c.hover.take().is_some()
        {
            p.needs_paint = true;
        }
        return false;
    }
    match &mut o.what {
        What::List(l) => {
            if let Some(g) = l.grab {
                let (_, thumb) = handle(l, area).unwrap_or_default();
                let all = l.rows.len() as f32 * l.row;
                let free = (area.h - thumb.h).max(1.0);
                l.scroll = (y - area.y - g) / free * (all - area.h + 2.0 * PAD);
                l.scroll = l.scroll.min(all - area.h + 2.0 * PAD).max(0.0);
                p.needs_paint = true;
            } else if inside
                && let Some(i) = row_at(l, area, y).filter(|i| !l.rows[*i].is_off)
                && l.active != Some(i)
            {
                l.active = Some(i);
                p.needs_paint = true;
            }
        }
        What::Calendar(c) => {
            let to = c.at(area, x, y);
            if c.hover != to {
                c.hover = to;
                p.needs_paint = true;
            }
        }
        What::Colors(c) if c.grab.is_some() => pick(vm, n, x, y),
        _ => {}
    }
    true
}

/// A finger moves in it.
pub(crate) fn dragged(vm: &mut Vm, x: f32, y: f32) {
    let p = page(vm);
    if let Some(Popup { what: What::List(l), area, .. }) = &mut p.input.popup {
        let old = l.finger.replace(y).unwrap_or(y);
        if (old - y).abs() > 0.0 {
            l.scroll += old - y;
            l.active = None;
            l.scroll = l.scroll.min(l.rows.len() as f32 * l.row - area.h + 2.0 * PAD).max(0.0);
            p.needs_paint = true;
        }
        return;
    }
    moved(vm, x, y);
}

/// A button goes down. Returns whether that is not for the page.
pub(crate) fn pressed(vm: &mut Vm, x: f32, y: f32) -> bool {
    let p = page(vm);
    let Some(o) = &mut p.input.popup else { return false };
    let (n, area) = (o.node, o.area);
    if !o.covers(x, y) {
        // The control closes its own list.
        let own = o.is_modal() && !matches!(&o.what, What::List(l) if l.source == Source::Suggestions);
        let on_control = own && o.anchor.contains(pt(x, y));
        if !on_control {
            close(vm);
        }
        return false;
    }
    o.is_pressed = true;
    match &mut o.what {
        What::List(l) => {
            if let Some((track, thumb)) = handle(l, area).filter(|h| h.0.contains(pt(x, y))) {
                let inside = y >= thumb.y && y < thumb.bottom();
                l.grab = Some(if inside { y - thumb.y } else { thumb.h / 2.0 });
                let _ = track;
                moved(vm, x, y);
            } else {
                moved(vm, x, y);
            }
        }
        What::Colors(c) => {
            let hue = y > area.y + 8.0 + SQUARE.1 + 4.0;
            if y < area.y + SQUARE.1 + HUE + 24.0 {
                c.grab = Some(hue);
                pick(vm, n, x, y);
            }
        }
        What::Message(_) => close(vm),
        What::Calendar(_) => {}
    }
    true
}

/// A button goes up. Returns whether that is not for the page.
pub(crate) fn released(vm: &mut Vm, x: f32, y: f32) -> bool {
    let p = page(vm);
    let Some(o) = &mut p.input.popup else { return false };
    let (area, inside) = (o.area, o.covers(x, y));
    let (was_held, was_pressed) = (std::mem::take(&mut o.is_held), std::mem::take(&mut o.is_pressed));
    if !inside && !was_pressed {
        return false;
    }
    if !was_pressed && !was_held {
        return true;
    }
    match &mut o.what {
        What::List(l) => {
            let dragged = l.finger.take().is_some();
            if l.grab.take().is_none()
                && inside
                && !dragged
                && let Some(i) = row_at(l, area, y).filter(|i| !l.rows[*i].is_off)
            {
                l.active = Some(i);
                take(vm);
            }
        }
        What::Calendar(c) if inside => {
            if let Some(at) = c.at(area, x, y) {
                go_in_calendar(vm, at);
            }
        }
        What::Colors(c) => c.grab = None,
        _ => {}
    }
    true
}

/// Turns the wheel over it.
pub(crate) fn wheel(vm: &mut Vm, at: (f32, f32), by: f32) -> bool {
    let p = page(vm);
    let Some(o) = &mut p.input.popup else { return false };
    if !o.covers(at.0, at.1) {
        return false;
    }
    let area = o.area;
    match &mut o.what {
        What::List(l) => {
            let old = l.scroll;
            l.scroll = (l.scroll + by).min(l.rows.len() as f32 * l.row - area.h + 2.0 * PAD).max(0.0);
            p.needs_paint |= old != l.scroll;
        }
        What::Calendar(_) if by != 0.0 => {
            go_in_calendar(vm, if by < 0.0 { Place::Before } else { Place::After });
        }
        _ => {}
    }
    true
}

// ---- lists -----------------------------------------------------------------------------------------------------

fn row_at(l: &List, area: Rect, y: f32) -> Option<usize> {
    let y = y - area.y - PAD + l.scroll;
    (y >= 0.0).then_some((y / l.row) as usize).filter(|i| *i < l.rows.len())
}

/// The track and the handle for scrolling, if there is more than fits.
fn handle(l: &List, area: Rect) -> Option<(Rect, Rect)> {
    let all = l.rows.len() as f32 * l.row + 2.0 * PAD;
    if all <= area.h + 0.5 {
        return None;
    }
    let track = Rect::new(area.right() - 10.0, area.y, 10.0, area.h);
    let h = (area.h * area.h / all).max(20.0);
    let y = area.y + (area.h - h) * l.scroll / (all - area.h);
    Some((track, Rect::new(area.right() - 8.0, y, 6.0, h)))
}

/// Uses the row that is marked.
fn take(vm: &mut Vm) {
    let Some(Popup { what: What::List(l), node, .. }) = &page(vm).input.popup else { return };
    let n = *node;
    let row = l.active.and_then(|i| l.rows.get(i));
    let (source, option, label) = (l.source, row.and_then(|r| r.node), row.map(|r| r.label.clone()));
    close(vm);
    match (source, option, label) {
        (Source::Options, Some(o), _) => input::choose(vm, n, o),
        (Source::Suggestions, _, Some(t)) => input::fill(vm, n, &t),
        (Source::Times, _, Some(t)) => input::put_value(vm, n, &t),
        _ => {}
    }
}

/// The option that is marked in the list of a select element, if that is open.
pub(crate) fn active_option(p: &Page, n: NodeId) -> Option<usize> {
    let o = p.input.popup.as_ref().filter(|o| o.node == n)?;
    let What::List(l) = &o.what else { return None };
    let node = l.active.and_then(|i| l.rows[i].node);
    Some(forms::options(&p.doc, n).iter().position(|o| Some(*o) == node).unwrap_or(0))
}

/// Marks an option.
pub(crate) fn go_to(p: &mut Page, i: usize) {
    let Some(o) = &mut p.input.popup else { return };
    let What::List(l) = &mut o.what else { return };
    let node = forms::options(&p.doc, o.node).get(i).copied();
    if let Some(at) = l.rows.iter().position(|r| r.node == node) {
        l.active = Some(at);
        show_active(l, o.area);
        p.needs_paint = true;
    }
}

// ---- keys --------------------------------------------------------------------------------------------------------

/// A key goes down. Returns whether that is not for the page.
pub(crate) fn key(vm: &mut Vm, k: &Key) -> bool {
    let p = page(vm);
    let Some(o) = &mut p.input.popup else { return false };
    let name = &k.key[..];
    if name == "Escape" && o.is_modal() {
        close(vm);
        return true;
    }
    let area = o.area;
    match &mut o.what {
        What::Message(_) => {
            if !matches!(name, "Shift" | "Control" | "Alt" | "Meta") {
                close(vm);
            }
            false
        }
        What::Colors(_) => {
            if matches!(name, "Enter" | " " | "Tab") {
                close(vm);
            }
            name != "Tab"
        }
        What::Calendar(_) => key_in_calendar(vm, name),
        What::List(l) => {
            let words = l.source == Source::Suggestions;
            let used = match name {
                "Enter" if words && l.active.is_none() => {
                    close(vm);
                    return false;
                }
                "Enter" => {
                    take(vm);
                    return true;
                }
                " " if !words => {
                    take(vm);
                    return true;
                }
                "Tab" => {
                    if words {
                        close(vm)
                    } else {
                        take(vm)
                    }
                    return false;
                }
                "ArrowUp" | "ArrowDown" if k.modifiers.alt => {
                    if words {
                        close(vm)
                    } else {
                        take(vm)
                    }
                    return true;
                }
                "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" => true,
                "Home" | "End" | "ArrowLeft" | "ArrowRight" => !words,
                _ => false,
            };
            if !used {
                return false;
            }
            let last = l.rows.len() - 1;
            let leap = ((area.h / l.row) as usize).saturating_sub(1).max(1);
            let ok = |i: &usize| !l.rows[*i].is_off;
            let at = l.active;
            let to = match name {
                "ArrowDown" | "ArrowRight" => match at {
                    Some(a) => (a + 1..=last).find(ok).or(words.then_some(0)),
                    None => (0..=last).find(ok),
                },
                "ArrowUp" | "ArrowLeft" => match at {
                    Some(a) => (0..a).rev().find(ok).or(words.then_some(last)),
                    None => (0..=last).rev().find(ok),
                },
                "Home" => (0..=last).find(ok),
                "End" => (0..=last).rev().find(ok),
                "PageDown" => (0..=(at.unwrap_or(0) + leap).min(last)).rev().find(ok),
                _ => (at.unwrap_or(0).saturating_sub(leap)..=last).find(ok),
            };
            l.active = to.or(at);
            show_active(l, area);
            p.needs_paint = true;
            true
        }
    }
}

// ---- calendars ------------------------------------------------------------------------------------------------------

/// The first day of the week in a language: 0 is Sunday.
fn first_weekday(language: &str) -> i64 {
    let (main, region) = language.split_once('-').unwrap_or((language, ""));
    match (main, region) {
        ("en", "GB" | "IE" | "NZ") => 1,
        ("en" | "ja" | "ko" | "he" | "hi" | "zh" | "th" | "id", _) | ("pt", "BR") => 0,
        ("ar" | "fa", _) => 6,
        _ => 1,
    }
}

fn weekday(day: i64) -> i64 {
    (day + 4).rem_euclid(7)
}

impl Calendar {
    /// What is at a point of the window.
    fn at(&self, area: Rect, x: f32, y: f32) -> Option<Place> {
        let (x, y) = (x - area.x - 8.0, y - area.y);
        let w = 7.0 * CELL.0;
        if !(0.0..w).contains(&x) || y < 0.0 {
            return None;
        }
        if y < HEAD {
            return Some(match x {
                x if x < 28.0 => Place::Before,
                x if x >= w - 28.0 => Place::After,
                _ => Place::Title,
            });
        }
        if self.level == Level::Days {
            let row = (y - HEAD - NAMES) / CELL.1;
            return (0.0..6.0).contains(&row).then(|| Place::Cell(row as usize * 7 + (x / CELL.0) as usize));
        }
        let row = (y - HEAD) / ((NAMES + 6.0 * CELL.1) / 4.0);
        (row < 4.0).then(|| Place::Cell(row as usize * 3 + (x / (w / 3.0)) as usize))
    }

    /// The first of the days that are shown.
    fn first(&self, language: &str) -> i64 {
        let first = days(self.year, self.month, 1);
        first - (weekday(first) - first_weekday(language)).rem_euclid(7)
    }

    fn first_year(&self) -> i64 {
        self.year.div_euclid(12) * 12
    }

    fn turn(&mut self, by: i64) {
        match self.level {
            Level::Days => {
                let m = self.year * 12 + self.month as i64 - 1 + by;
                (self.year, self.month) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
            }
            Level::Months => self.year += by,
            Level::Years => self.year += 12 * by,
        }
        self.year = self.year.clamp(1, 9999);
    }
}

/// The value of a field for a day.
fn value_for(p: &Page, n: NodeId, day: i64) -> String {
    let Some(k) = Kind::of(&p.doc, n) else { return String::new() };
    let ms = day as f64 * 86_400_000.0;
    match k {
        Kind::Month => {
            let (y, m, _) = civil(day);
            format!("{y:04}-{m:02}")
        }
        Kind::DateTime => {
            let old = p.forms.value(&p.doc, n);
            let time = old.split_once('T').map_or("00:00", |t| t.1);
            format!("{}T{time}", dates::format(Kind::Date, ms).unwrap_or_default())
        }
        _ => dates::format(k, ms).unwrap_or_default(),
    }
}

fn choose_day(vm: &mut Vm, day: i64) {
    let p = page(vm);
    let Some(n) = p.input.popup.as_ref().map(|o| o.node) else { return };
    let value = value_for(p, n, day);
    if value.is_empty() || !allowed(p, n, &value) {
        return;
    }
    close(vm);
    input::put_value(vm, n, &value);
}

fn go_in_calendar(vm: &mut Vm, to: Place) {
    let p = page(vm);
    p.needs_paint = true;
    let language = p.shared.config.language.clone();
    let Some(Popup { what: What::Calendar(c), node, .. }) = &mut p.input.popup else { return };
    let by_month = Kind::of(&p.doc, *node) == Some(Kind::Month);
    match (to, c.level) {
        (Place::Before, _) => c.turn(-1),
        (Place::After, _) => c.turn(1),
        (Place::Title, Level::Days) => c.level = Level::Months,
        (Place::Title, _) => c.level = Level::Years,
        (Place::Cell(i), Level::Days) => {
            let day = c.first(&language) + i as i64;
            choose_day(vm, day);
        }
        (Place::Cell(i), Level::Months) if by_month => {
            let day = days(c.year, i as u32 + 1, 1);
            choose_day(vm, day);
        }
        (Place::Cell(i), Level::Months) => (c.month, c.level) = (i as u32 + 1, Level::Days),
        (Place::Cell(i), Level::Years) => {
            (c.year, c.level) = ((c.first_year() + i as i64).max(1), Level::Months);
        }
    }
}

fn key_in_calendar(vm: &mut Vm, name: &str) -> bool {
    let p = page(vm);
    let Some(Popup { what: What::Calendar(c), node, .. }) = &mut p.input.popup else { return false };
    let by_month = Kind::of(&p.doc, *node) == Some(Kind::Month);
    let step = |c: &Calendar, months: i64| {
        let (y, m, d) = civil(c.active);
        let m = y * 12 + m as i64 - 1 + months;
        let (y, m) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
        days(y, m, d.min(month_length(y, m)))
    };
    let to = match (name, by_month) {
        ("ArrowLeft", false) => c.active - 1,
        ("ArrowRight", false) => c.active + 1,
        ("ArrowUp", false) => c.active - 7,
        ("ArrowDown", false) => c.active + 7,
        ("ArrowLeft", true) => step(c, -1),
        ("ArrowRight", true) => step(c, 1),
        ("ArrowUp", true) => step(c, -3),
        ("ArrowDown", true) => step(c, 3),
        ("PageUp", _) => step(c, if by_month { -12 } else { -1 }),
        ("PageDown", _) => step(c, if by_month { 12 } else { 1 }),
        ("Home", _) => c.today,
        ("Enter" | " ", _) => {
            let day = c.active;
            choose_day(vm, day);
            return true;
        }
        ("Tab", _) => {
            close(vm);
            return false;
        }
        _ => {
            // Whoever types does not want it any more.
            if name.chars().count() == 1 || name == "Backspace" || name == "Delete" {
                close(vm);
            }
            return false;
        }
    };
    c.active = to.clamp(days(1, 1, 1), days(9999, 12, 31));
    (c.year, c.month, _) = civil(c.active);
    c.level = if by_month { Level::Months } else { Level::Days };
    p.needs_paint = true;
    true
}

// ---- colours ----------------------------------------------------------------------------------------------------------

fn to_hsv(c: Color) -> [f32; 3] {
    let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == c.r {
        ((c.g - c.b) / d).rem_euclid(6.0)
    } else if max == c.g {
        (c.b - c.r) / d + 2.0
    } else {
        (c.r - c.g) / d + 4.0
    };
    [h / 6.0, if max == 0.0 { 0.0 } else { d / max }, max]
}

fn from_hsv([h, s, v]: [f32; 3]) -> Color {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    Color::new(f(5.0), f(3.0), f(1.0), 1.0)
}

/// Takes the colour at a point.
fn pick(vm: &mut Vm, n: NodeId, x: f32, y: f32) {
    let p = page(vm);
    let Some(Popup { what: What::Colors(c), area, .. }) = &mut p.input.popup else { return };
    let part = ((x - area.x - 8.0) / SQUARE.0).clamp(0.0, 1.0);
    if c.grab == Some(true) {
        c.hsv[0] = part.min(0.9999);
    } else {
        c.hsv[1] = part;
        c.hsv[2] = 1.0 - ((y - area.y - 8.0) / SQUARE.1).clamp(0.0, 1.0);
    }
    let [r, g, b, _] = from_hsv(c.hsv).to_rgba8();
    p.needs_paint = true;
    if p.forms.set_value(&mut p.doc, n, &format!("#{r:02x}{g:02x}{b:02x}")) {
        p.control_changed(n);
        input::tell(vm, n, "input");
    }
}

// ---- drawing ------------------------------------------------------------------------------------------------------------

struct Skin {
    back: Color,
    text: Color,
    faint: Color,
    border: Color,
    hover: Color,
    accent: Color,
    on_accent: Color,
}

impl Skin {
    fn new(dark: bool) -> Skin {
        let c = Color::hex;
        if dark {
            Skin {
                back: c(0x2b2b2b),
                text: c(0xe8eaed),
                faint: c(0x9aa0a6),
                border: c(0x5f6368),
                hover: c(0x3f4246),
                accent: c(0x8ab4f8),
                on_accent: c(0x202124),
            }
        } else {
            Skin {
                back: Color::WHITE,
                text: c(0x202124),
                faint: c(0x80868b),
                border: c(0xc4c7ca),
                hover: c(0xe8eaed),
                accent: c(0x1a73e8),
                on_accent: Color::WHITE,
            }
        }
    }
}

/// How text is placed in an area.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Start,
    Middle,
    End,
}

/// One line of text in an area of the window, in the middle between top and bottom.
fn line(p: &mut Painter, text: &str, r: Rect, side: Side, color: Color, style: &Style) {
    let info = font(&p.geo.layout.fonts, style);
    let (k, w) = (p.scale(), if side == Side::Start { 0.0 } else { width_of(text, &info) });
    let x = match side {
        Side::Start => r.x,
        Side::Middle => r.x + (r.w - w) / 2.0,
        Side::End => r.right() - w,
    };
    let (up, down) = (info.heights.ascent.f(), info.heights.descent.f());
    let y = r.y + ((r.h - up - down) / 2.0).round() + up;
    p.label(text, pt((x * k).round(), (y * k).round()), color, style, &info);
}

fn scaled(r: Rect, k: f32) -> Rect {
    tb_paint::snap(Rect::new(r.x * k, r.y * k, r.w * k, r.h * k))
}

pub(crate) fn paint(page: &Page, p: &mut Painter) {
    input::paint_carried(page, p);
    if let Some(o) = &page.input.popup {
        let style = page.styler.style(o.node).cloned().unwrap_or_else(|| page.input.plain());
        let skin = Skin::new(p.is_dark(&style));
        match &o.what {
            What::List(l) => paint_list(page, p, o, l, &skin, &style),
            What::Calendar(c) => paint_calendar(page, p, o, c, &skin),
            What::Colors(c) => paint_colors(page, p, o, c, &skin),
            What::Message(t) => {
                panel(p, o.area, 6.0, &skin);
                let k = p.scale();
                let c = pt((o.area.x + 18.0) * k, (o.area.y + 16.0) * k);
                let badge = Rect::new(c.x - 8.0 * k, c.y - 8.0 * k, 16.0 * k, 16.0 * k);
                p.out.round(RRect::uniform(badge, 3.0 * k), Color::hex(0xff8800).into());
                p.out.rect(Rect::new(c.x - k, c.y - 5.0 * k, 2.0 * k, 6.0 * k), Color::WHITE.into());
                p.out.rect(Rect::new(c.x - k, c.y + 3.0 * k, 2.0 * k, 2.0 * k), Color::WHITE.into());
                paint_text(page, p, t, (o.area.x + 34.0, o.area.y + 8.0), skin.text);
            }
        }
    }
    if let Some(t) = &page.input.tip.shown {
        let (w, h) = page.viewport();
        let size = (t.size.0 + 16.0, t.size.1 + 8.0);
        let (x, y) = page.input.tip.at;
        let below = y + 20.0 + size.1 <= h;
        let top = if below { y + 20.0 } else { (y - size.1 - 6.0).max(0.0) };
        let r = Rect::new(x.min(w - size.0 - 1.0).max(0.0).round(), top.round(), size.0, size.1);
        let skin = Skin::new(p.styler.device().dark);
        panel(p, r, 4.0, &skin);
        paint_text(page, p, t, (r.x + 8.0, r.y + 4.0), skin.text);
    }
}

fn panel(p: &mut Painter, r: Rect, radius: f32, skin: &Skin) {
    let k = p.scale();
    p.panel(scaled(r, k), radius * k, skin.back, skin.border);
}

fn paint_text(page: &Page, p: &mut Painter, t: &Text, at: (f32, f32), color: Color) {
    let style = page.input.plain();
    let h = t.size.1 / t.lines.len().max(1) as f32;
    for (i, text) in t.lines.iter().enumerate() {
        line(p, text, Rect::new(at.0, at.1 + i as f32 * h, t.size.0, h), Side::Start, color, &style);
    }
}

fn paint_list(page: &Page, p: &mut Painter, o: &Popup, l: &List, skin: &Skin, style: &Rc<Style>) {
    let k = p.scale();
    let field = p.system_color(style, SystemColor::Field);
    let own = style.paint(&style.background.color);
    let is_native = own.a < 0.99 || l.source != Source::Options;
    let back = if is_native { field } else { own };
    let skin = Skin { back, border: skin.border, ..*skin };
    let text = if is_native { skin.text } else { style.color() };
    panel(p, o.area, 4.0, &skin);
    let state = p.out.state();
    let inner = o.area.inflate(-1.0, -PAD);
    let clip = p.out.clip(state.clip, &state.transform, Shape::Rect(scaled(inner, k)));
    p.out.set(State { clip, ..state });
    let rtl = style.is_rtl();
    let mut bold = (**style).clone();
    Rc::make_mut(&mut bold.font).weight = tb_css::types::text::FontWeight::Number(700.0);
    let chosen = p.system_color(style, SystemColor::SelectedItem);
    let on_chosen = p.system_color(style, SystemColor::SelectedItemText);
    for (i, row) in l.rows.iter().enumerate() {
        let r = Rect::new(o.area.x, o.area.y + PAD + i as f32 * l.row - l.scroll, o.area.w, l.row);
        if r.bottom() < inner.y || r.y > inner.bottom() {
            continue;
        }
        let mut color = text;
        let of_option = row.node.and_then(|n| page.styler.style(n)).filter(|_| l.source == Source::Options);
        if let Some(s) = of_option {
            let b = s.paint(&s.background.color);
            if b.a > 0.0 && !row.is_group {
                p.out.rect(scaled(r, k), b.into());
                color = s.color();
            }
        }
        if l.active == Some(i) {
            p.out.rect(scaled(r, k), chosen.into());
            color = on_chosen;
        } else if row.is_off && !row.is_group {
            color = color.fade(0.4);
        }
        let inset = if row.is_inset { 16.0 } else { 0.0 };
        let mut at = Rect::new(r.x + 8.0 + inset, r.y, r.w - 16.0 - inset, r.h);
        let sides = if rtl { (Side::End, Side::Start) } else { (Side::Start, Side::End) };
        if rtl {
            at.x -= inset;
        }
        line(p, &row.label, at, sides.0, color, if row.is_group { &bold } else { style });
        if !row.note.is_empty() {
            let faint = if l.active == Some(i) { color } else { skin.faint };
            line(p, &row.note, at, sides.1, faint, style);
        }
    }
    p.out.set(state);
    if let Some((_, thumb)) = handle(l, o.area) {
        let r = Rect::new(thumb.x * k, thumb.y * k, thumb.w * k, thumb.h * k);
        p.out.round(RRect::uniform(r, r.w / 2.0), skin.faint.with_alpha(0.6).into());
    }
}

fn arrow(p: &mut Painter, x: f32, y: f32, to: f32, color: Color) {
    let k = p.scale();
    let mut path = Path::default();
    path.move_to(pt((x - 2.5 * to) * k, (y - 5.0) * k));
    path.line_to(pt((x + 2.5 * to) * k, y * k));
    path.line_to(pt((x - 2.5 * to) * k, (y + 5.0) * k));
    p.out.stroke(&path, &Stroke { width: 1.6 * k, ..Stroke::default() }, color.into());
}

fn paint_calendar(page: &Page, p: &mut Painter, o: &Popup, c: &Calendar, skin: &Skin) {
    let k = p.scale();
    let style = page.input.plain();
    let language = &page.shared.config.language;
    let names = tb_js::date_names(language);
    panel(p, o.area, 6.0, skin);
    let (x, y, w) = (o.area.x + 8.0, o.area.y, 7.0 * CELL.0);
    let title = match c.level {
        Level::Days => format!("{} {}", names.months[c.month as usize - 1], c.year),
        Level::Months => c.year.to_string(),
        Level::Years => format!("{} – {}", c.first_year().max(1), c.first_year() + 11),
    };
    if let Some(at @ (Place::Before | Place::After | Place::Title)) = c.hover {
        let r = match at {
            Place::Before => Rect::new(x, y + 5.0, 28.0, 26.0),
            Place::After => Rect::new(x + w - 28.0, y + 5.0, 28.0, 26.0),
            _ => Rect::new(x + 32.0, y + 5.0, w - 64.0, 26.0),
        };
        p.out.round(RRect::uniform(scaled(r, k), 4.0 * k), skin.hover.into());
    }
    arrow(p, x + 14.0, y + 18.0, -1.0, skin.text);
    arrow(p, x + w - 14.0, y + 18.0, 1.0, skin.text);
    line(p, &title, Rect::new(x, y, w, HEAD), Side::Middle, skin.text, &style);
    let cell = |p: &mut Painter,
                i: usize,
                r: Rect,
                text: &str,
                (on, is_now, is_active, is_off): (bool, bool, bool, bool),
                outside: bool| {
        let r = r.inflate(-1.0, -1.0);
        let shape = RRect::uniform(scaled(r, k), 4.0 * k);
        let mut color = if outside || is_off { skin.faint } else { skin.text };
        if is_off {
            color = color.fade(0.5);
        }
        if on {
            p.out.round(shape, skin.accent.into());
            color = skin.on_accent;
        } else if c.hover == Some(Place::Cell(i)) && !is_off {
            p.out.round(shape, skin.hover.into());
        }
        if (is_now || is_active) && !on {
            let half = shape.inset(k / 2.0, k / 2.0, k / 2.0, k / 2.0);
            let mut path = Path::default();
            path.rounded_rect(&half);
            let c = if is_active { skin.accent } else { skin.faint };
            p.out.stroke(&path, &Stroke { width: k, ..Stroke::default() }, c.into());
        }
        line(p, text, r, Side::Middle, color, &style);
    };
    if c.level != Level::Days {
        let size = (w / 3.0, (NAMES + 6.0 * CELL.1) / 4.0);
        for i in 0..12 {
            let r = Rect::new(x + (i % 3) as f32 * size.0, y + HEAD + (i / 3) as f32 * size.1, size.0, size.1);
            let year = c.first_year() + i as i64;
            let same = |d: i64| match c.level {
                Level::Months => civil(d).0 == c.year && civil(d).1 == i as u32 + 1,
                _ => civil(d).0 == year,
            };
            let is_months = c.level == Level::Months;
            let text = if is_months { names.months_short[i].to_string() } else { year.to_string() };
            let by_month = Kind::of(&page.doc, o.node) == Some(Kind::Month);
            let off = is_months && by_month && {
                let v = value_for(page, o.node, days(c.year, i as u32 + 1, 1));
                !allowed(page, o.node, &v)
            };
            let marks = (c.chosen.is_some_and(same), same(c.today), by_month && is_months && same(c.active), off);
            if is_months || year > 0 {
                cell(p, i, r, &text, marks, false);
            }
        }
        return;
    }
    let first = c.first(language);
    for i in 0..7 {
        let name = names.days_short[weekday(first + i) as usize];
        let short: String = name.chars().take(3).collect();
        let r = Rect::new(x + i as f32 * CELL.0, y + HEAD, CELL.0, NAMES);
        line(p, short.trim_end_matches('.'), r, Side::Middle, skin.faint, &style);
    }
    let by_week = Kind::of(&page.doc, o.node) == Some(Kind::Week);
    for i in 0..42usize {
        let day = first + i as i64;
        let (year, month, date) = civil(day);
        if year < 1 {
            continue;
        }
        let r = Rect::new(x + (i % 7) as f32 * CELL.0, y + HEAD + NAMES + (i / 7) as f32 * CELL.1, CELL.0, CELL.1);
        let same = |a: i64| if by_week { (a + 3).div_euclid(7) == (day + 3).div_euclid(7) } else { a == day };
        let off = !allowed(page, o.node, &value_for(page, o.node, day));
        let marks = (c.chosen.is_some_and(same), c.today == day, c.active == day, off);
        cell(p, i, r, &date.to_string(), marks, month != c.month);
    }
}

fn paint_colors(page: &Page, p: &mut Painter, o: &Popup, c: &Colors, skin: &Skin) {
    let k = p.scale();
    panel(p, o.area, 6.0, skin);
    let r = scaled(Rect::new(o.area.x + 8.0, o.area.y + 8.0, SQUARE.0, SQUARE.1), k);
    let along = |from, to, stops: Vec<Color>| {
        let last = (stops.len() - 1).max(1) as f32;
        let stops = stops.into_iter().enumerate().map(|(i, color)| Stop { at: i as f32 / last, color }).collect();
        Paint::Gradient(Gradient::new(Way::Linear { from, to }, stops).into())
    };
    let pure = from_hsv([c.hsv[0], 1.0, 1.0]);
    let corner = pt(r.x, r.y);
    p.out.rect(r, along(corner, pt(r.right(), r.y), vec![Color::WHITE, pure]));
    p.out.rect(r, along(corner, pt(r.x, r.bottom()), vec![Color::BLACK.with_alpha(0.0), Color::BLACK]));
    let hue = scaled(Rect::new(o.area.x + 8.0, o.area.y + 18.0 + SQUARE.1, SQUARE.0, HUE), k);
    let all = (0..=6).map(|i| from_hsv([i as f32 / 6.0, 1.0, 1.0])).collect();
    p.out.rect(hue, along(pt(hue.x, hue.y), pt(hue.right(), hue.y), all));
    let mut ring = |x: f32, y: f32| {
        for (r, w, color) in [(6.0, 3.0, Color::BLACK.with_alpha(0.4)), (6.0, 1.6, Color::WHITE)] {
            let mut path = Path::default();
            path.rounded_rect(&RRect::uniform(Rect::new(x - r * k, y - r * k, 2.0 * r * k, 2.0 * r * k), r * k));
            p.out.stroke(&path, &Stroke { width: w * k, ..Stroke::default() }, color.into());
        }
    };
    ring(r.x + r.w * c.hsv[1], r.y + r.h * (1.0 - c.hsv[2]));
    ring(hue.x + hue.w * c.hsv[0], hue.y + hue.h / 2.0);
    let color = from_hsv(c.hsv);
    let y = o.area.y + SQUARE.1 + HUE + 28.0;
    let sample = scaled(Rect::new(o.area.x + 8.0, y, 40.0, 22.0), k);
    p.out.round(RRect::uniform(sample, 3.0 * k), color.into());
    let [r, g, b, _] = color.to_rgba8();
    let text = format!("#{r:02x}{g:02x}{b:02x}    {r}, {g}, {b}");
    let style = page.input.plain();
    line(p, &text, Rect::new(o.area.x + 58.0, y, 160.0, 22.0), Side::Start, skin.text, &style);
}
