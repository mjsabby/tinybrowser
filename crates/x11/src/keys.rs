//! What keys mean.

use crate::keysyms::KEYSYMS;
use crate::wire::{Connection, u32_at};
use tb_unicode::{NormalizationForm, normalize};
use tinybrowser::Modifiers;

/// Bits of the state of the keyboard in events.
const SHIFT: u16 = 1;
const LOCK: u16 = 2;
const CONTROL: u16 = 4;

/// The keyboard of the server.
#[derive(Default)]
pub struct Keyboard {
    first: u8,
    /// Symbols for each key.
    width: usize,
    symbols: Vec<u32>,
    /// Which bits of the state stand for these keys.
    alt: u16,
    meta: u16,
    num_lock: u16,
    /// The key for a third character.
    level3: u16,
    /// An accent that waits for its letter.
    dead: Option<u32>,
}

/// What a key does.
pub struct Meaning {
    /// As in `KeyboardEvent.key`.
    pub key: String,
    /// What it writes, if anything.
    pub text: String,
}

impl Keyboard {
    pub fn read(c: &mut Connection) -> Keyboard {
        let mut k = Keyboard { first: c.min_keycode, ..Keyboard::default() };
        c.request(101, 0, &[c.min_keycode, c.max_keycode - c.min_keycode + 1, 0, 0]);
        if let Some(r) = c.reply() {
            k.width = r[1] as usize;
            k.symbols = r[32..].chunks_exact(4).map(|b| u32_at(b, 0)).collect();
        }
        c.request(119, 0, &[]);
        if let Some(r) = c.reply() {
            let n = r[1] as usize;
            for (bit, keys) in r[32..].chunks_exact(n.max(1)).take(8).enumerate() {
                let bit = 1 << bit;
                let symbols: Vec<u32> =
                    keys.iter().filter(|c| **c != 0).flat_map(|c| k.symbols_of(*c).to_vec()).collect();
                for s in symbols {
                    match s {
                        0xffe9 | 0xffea if bit > CONTROL => k.alt |= bit,
                        0xffeb | 0xffec if bit > CONTROL => k.meta |= bit,
                        0xff7f => k.num_lock |= bit,
                        0xfe03 | 0xff7e => k.level3 |= bit,
                        _ => {}
                    }
                }
            }
        }
        // A bit can only have one meaning.
        k.meta &= !k.alt;
        k.level3 &= !k.alt;
        k
    }

    fn symbols_of(&self, code: u8) -> &[u32] {
        let i = code.saturating_sub(self.first) as usize * self.width;
        self.symbols.get(i..i + self.width).unwrap_or(&[])
    }

    pub fn modifiers(&self, state: u16) -> Modifiers {
        let has = |bits: u16| state & bits != 0;
        Modifiers { shift: has(SHIFT), control: has(CONTROL), alt: has(self.alt), meta: has(self.meta) }
    }

    /// The symbol that a key stands for in a state.
    fn symbol(&self, code: u8, state: u16) -> u32 {
        let all = self.symbols_of(code);
        // The second language comes after two symbols of the first, and third and fourth ones
        // come after those.
        let group = (state >> 13 & 3) as usize;
        let group = if group == 1 && all.get(2..4).is_some_and(|g| g != [0, 0]) { 2 } else { 0 };
        let get = |i: usize| all.get(i).copied().unwrap_or(0);
        let base = if self.level3 != 0 && state & self.level3 != 0 && get(group + 4) != 0 { group + 4 } else { group };
        let shift = (state & SHIFT != 0) as usize;
        let (low, high) = (get(base), get(base + 1));
        let is_pad = |s: u32| (0xff80..=0xffbd).contains(&s);
        if is_pad(high) || is_pad(low) {
            let numbers = (state & self.num_lock != 0) != (shift == 1);
            return if numbers && high != 0 { high } else { low };
        }
        let s = if shift == 1 && high != 0 { high } else { low };
        if state & LOCK == 0 {
            return s;
        }
        // Capitals only change letters.
        let Some(c) = character(s) else { return s };
        let other = if c.is_lowercase() { c.to_uppercase().next() } else { c.to_lowercase().next() };
        other.filter(|o| c.is_alphabetic() && *o != c).map_or(s, |o| o as u32 | 0x0100_0000)
    }

    /// What a key does when it goes down (or up, where accents do not count).
    pub fn meaning(&mut self, code: u8, state: u16, down: bool) -> Meaning {
        let s = self.symbol(code, state);
        if let Some(name) = name(s) {
            if down && !is_modifier(s) {
                self.dead = None;
            }
            return Meaning { key: name.into(), text: String::new() };
        }
        if let Some(accent) = accent(s) {
            if down {
                // The same one twice writes it.
                if self.dead == Some(accent) {
                    self.dead = None;
                    let c = spacing(accent).to_string();
                    return Meaning { key: c.clone(), text: c };
                }
                self.dead = Some(accent);
            }
            return Meaning { key: "Dead".into(), text: String::new() };
        }
        let Some(c) = character(s) else { return Meaning { key: "Unidentified".into(), text: String::new() } };
        let mut key = c.to_string();
        if down && let Some(accent) = self.dead.take() {
            let both = normalize([c as u32, accent], NormalizationForm::Nfc);
            key = match both[..] {
                _ if c == ' ' => spacing(accent).to_string(),
                [one] => char::from_u32(one).unwrap_or(c).to_string(),
                _ => format!("{}{c}", spacing(accent)),
            };
        }
        let m = self.modifiers(state);
        let writes = !m.control && !m.alt && !m.meta;
        let text = if writes { key.clone() } else { String::new() };
        Meaning { key, text }
    }
}

fn is_modifier(s: u32) -> bool {
    matches!(s, 0xffe1..=0xffee | 0xfe03 | 0xff7e | 0xff7f)
}

/// The character of a symbol.
fn character(s: u32) -> Option<char> {
    let c = match s {
        0x20..=0x7e | 0xa0..=0xff => s,
        0x0100_0000..=0x0110_ffff => s & 0xff_ffff,
        // Numbers and signs at the right.
        0xffb0..=0xffb9 => s - 0xffb0 + '0' as u32,
        0xffaa..=0xffaf => s - 0xffaa + '*' as u32,
        0xffbd => '=' as u32,
        0xff80 => ' ' as u32,
        _ => {
            let i = KEYSYMS.binary_search_by_key(&s, |k| k.0 as u32).ok()?;
            KEYSYMS[i].1 as u32
        }
    };
    char::from_u32(c).filter(|c| !c.is_control())
}

/// The accent that is put on letters.
fn accent(s: u32) -> Option<u32> {
    const ACCENTS: [u32; 32] = [
        0x300, 0x301, 0x302, 0x303, 0x304, 0x306, 0x307, 0x308, 0x30a, 0x30b, 0x30c, 0x327, 0x328, 0x345, 0x3099,
        0x309a, 0x323, 0x309, 0x31b, 0x335, 0x313, 0x314, 0x30f, 0x325, 0x331, 0x32d, 0x330, 0x32e, 0x324, 0x311,
        0x326, 0x338,
    ];
    ACCENTS.get(s.checked_sub(0xfe50)? as usize).copied()
}

/// An accent on its own.
fn spacing(accent: u32) -> char {
    match accent {
        0x300 => '`',
        0x301 => '´',
        0x302 => '^',
        0x303 => '~',
        0x304 => '¯',
        0x306 => '˘',
        0x307 => '˙',
        0x308 => '¨',
        0x30a => '°',
        0x30b => '˝',
        0x30c => 'ˇ',
        0x327 => '¸',
        0x328 => '˛',
        _ => char::from_u32(accent).unwrap_or(' '),
    }
}

/// The names of keys that do not write anything.
fn name(s: u32) -> Option<&'static str> {
    Some(match s {
        0xff08 => "Backspace",
        0xff09 | 0xfe20 | 0xff89 => "Tab",
        0xff0d | 0xff8d => "Enter",
        0xff13 => "Pause",
        0xff14 => "ScrollLock",
        0xff1b => "Escape",
        0xff20 => "Compose",
        0xff50 | 0xff95 => "Home",
        0xff51 | 0xff96 => "ArrowLeft",
        0xff52 | 0xff97 => "ArrowUp",
        0xff53 | 0xff98 => "ArrowRight",
        0xff54 | 0xff99 => "ArrowDown",
        0xff55 | 0xff9a => "PageUp",
        0xff56 | 0xff9b => "PageDown",
        0xff57 | 0xff9c => "End",
        0xff9d => "Clear",
        0xff61 => "PrintScreen",
        0xff63 | 0xff9e => "Insert",
        0xffff | 0xff9f => "Delete",
        0xff67 => "ContextMenu",
        0xff7f => "NumLock",
        0xffe1 | 0xffe2 => "Shift",
        0xffe3 | 0xffe4 => "Control",
        0xffe5 => "CapsLock",
        0xffe7 | 0xffe8 | 0xffeb | 0xffec => "Meta",
        0xffe9 | 0xffea => "Alt",
        0xfe03 | 0xff7e => "AltGraph",
        0xffbe..=0xffd5 => F_KEYS[(s - 0xffbe) as usize],
        0x1008_ff26 => "BrowserBack",
        0x1008_ff27 => "BrowserForward",
        0x1008_ff29 => "BrowserRefresh",
        _ => return None,
    })
}

const F_KEYS: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17",
    "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

/// The place of a key, as in `KeyboardEvent.code`. The numbers are those of Linux and 8 more.
pub fn code(keycode: u8) -> &'static str {
    const NAMES: [&str; 128] = [
        "",
        "Escape",
        "Digit1",
        "Digit2",
        "Digit3",
        "Digit4",
        "Digit5",
        "Digit6",
        "Digit7",
        "Digit8",
        "Digit9",
        "Digit0",
        "Minus",
        "Equal",
        "Backspace",
        "Tab",
        "KeyQ",
        "KeyW",
        "KeyE",
        "KeyR",
        "KeyT",
        "KeyY",
        "KeyU",
        "KeyI",
        "KeyO",
        "KeyP",
        "BracketLeft",
        "BracketRight",
        "Enter",
        "ControlLeft",
        "KeyA",
        "KeyS",
        "KeyD",
        "KeyF",
        "KeyG",
        "KeyH",
        "KeyJ",
        "KeyK",
        "KeyL",
        "Semicolon",
        "Quote",
        "Backquote",
        "ShiftLeft",
        "Backslash",
        "KeyZ",
        "KeyX",
        "KeyC",
        "KeyV",
        "KeyB",
        "KeyN",
        "KeyM",
        "Comma",
        "Period",
        "Slash",
        "ShiftRight",
        "NumpadMultiply",
        "AltLeft",
        "Space",
        "CapsLock",
        "F1",
        "F2",
        "F3",
        "F4",
        "F5",
        "F6",
        "F7",
        "F8",
        "F9",
        "F10",
        "NumLock",
        "ScrollLock",
        "Numpad7",
        "Numpad8",
        "Numpad9",
        "NumpadSubtract",
        "Numpad4",
        "Numpad5",
        "Numpad6",
        "NumpadAdd",
        "Numpad1",
        "Numpad2",
        "Numpad3",
        "Numpad0",
        "NumpadDecimal",
        "",
        "Lang5",
        "IntlBackslash",
        "F11",
        "F12",
        "IntlRo",
        "",
        "",
        "Convert",
        "KanaMode",
        "NonConvert",
        "",
        "NumpadEnter",
        "ControlRight",
        "NumpadDivide",
        "PrintScreen",
        "AltRight",
        "",
        "Home",
        "ArrowUp",
        "PageUp",
        "ArrowLeft",
        "ArrowRight",
        "End",
        "ArrowDown",
        "PageDown",
        "Insert",
        "Delete",
        "",
        "AudioVolumeMute",
        "AudioVolumeDown",
        "AudioVolumeUp",
        "Power",
        "NumpadEqual",
        "",
        "Pause",
        "",
        "NumpadComma",
        "Lang1",
        "Lang2",
        "IntlYen",
        "MetaLeft",
        "MetaRight",
        "ContextMenu",
    ];
    NAMES.get(keycode.wrapping_sub(8) as usize).copied().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A keyboard with some keys of a German one, and a second language.
    fn keyboard() -> Keyboard {
        let keys = [
            [0x71, 0x51, 0x6ca, 0x6ea, 0x40, 0x7d9],          // q, Q, й, Й, @, Ω
            [0xfe51, 0xfe50, 0xfe51, 0xfe50, 0xfe5b, 0xfe5c], // accents
            [0x65, 0x45, 0x6d5, 0x6f5, 0x20ac, 0x20ac],       // e
            [0xff95, 0xffb7, 0xff95, 0xffb7, 0, 0],           // 7 at the right
            [0x20, 0x20, 0x20, 0x20, 0, 0],
            [0xff0d, 0, 0, 0, 0, 0],
        ];
        let symbols = keys.concat();
        Keyboard { first: 8, width: 6, symbols, alt: 8, meta: 64, num_lock: 16, level3: 128, dead: None }
    }

    #[test]
    fn meanings() {
        let mut k = keyboard();
        let mut key = |code: u8, state: u16| {
            let m = k.meaning(code, state, true);
            format!("{} {}", m.key, m.text)
        };
        assert_eq!(key(8, 0), "q q");
        assert_eq!(key(8, SHIFT), "Q Q");
        assert_eq!(key(8, LOCK), "Q Q");
        assert_eq!(key(8, LOCK | SHIFT), "q q");
        assert_eq!(key(8, CONTROL), "q ");
        assert_eq!(key(8, 128), "@ @");
        assert_eq!(key(8, 128 | SHIFT), "Ω Ω");
        assert_eq!(key(8, 1 << 13), "й й");
        assert_eq!(key(8, 1 << 13 | SHIFT), "Й Й");
        assert_eq!(key(10, 128), "€ €");
        assert_eq!(key(11, 0), "Home ");
        assert_eq!(key(11, 16), "7 7");
        assert_eq!(key(11, 16 | SHIFT), "Home ");
        assert_eq!(key(9, 0), "Dead ");
        assert_eq!(key(10, 0), "é é");
        assert_eq!(key(9, SHIFT), "Dead ");
        assert_eq!(key(10, SHIFT), "È È");
        assert_eq!(key(9, 0), "Dead ");
        assert_eq!(key(9, 0), "´ ´");
        assert_eq!(key(9, 0), "Dead ");
        assert_eq!(key(12, 0), "´ ´");
        assert_eq!(key(9, 0), "Dead ");
        assert_eq!(key(8, 0), "´q ´q");
        assert_eq!(key(13, 0), "Enter ");
        assert_eq!(key(200, 0), "Unidentified ");
        assert_eq!((code(24), code(65), code(133)), ("KeyQ", "Space", "MetaLeft"));
    }
}
