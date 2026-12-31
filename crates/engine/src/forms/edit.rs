//! Changing a text by hand: a selection, and steps that can be taken back.

use tb_unicode::{next_grapheme, prev_grapheme, word_at};

/// Where the next characters go.
#[derive(Clone, Debug, Default)]
pub(crate) struct Edit {
    /// The end of the selection that stays, and the one that moves.
    pub anchor: usize,
    pub focus: usize,
    /// At the end of one line and the start of the next: whether it is the latter.
    pub later: bool,
    /// Where vertical movement wants to go.
    pub goal: Option<f32>,
    /// The part that an input method is still working on.
    pub composing: Option<(usize, usize)>,
    /// Whether the user has changed the text.
    pub is_entered: bool,
    past: Vec<Step>,
    future: Vec<Step>,
    /// Whether the next typed character belongs to the last step.
    merges: Option<Act>,
}

#[derive(Clone, Debug)]
struct Step {
    at: usize,
    removed: String,
    added: String,
    /// The selection before.
    before: (usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Type,
    Delete,
    Other,
}

/// How far something reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Character,
    Word,
    /// To the end of the paragraph.
    Line,
    All,
}

const MAX_STEPS: usize = 500;

/// The next position in a direction.
pub(crate) fn reach(text: &str, from: usize, unit: Unit, forward: bool) -> usize {
    match (unit, forward) {
        (Unit::Character, true) => next_grapheme(text, from),
        (Unit::Character, false) => prev_grapheme(text, from),
        (Unit::Word, true) => {
            let mut at = from;
            while at < text.len() {
                let (_, end) = word_at(text, at);
                let is_blank = text[at..end].trim().is_empty();
                at = end.max(next_grapheme(text, at));
                if !is_blank {
                    break;
                }
            }
            at
        }
        (Unit::Word, false) => {
            let mut at = from;
            while at > 0 {
                let start = word_at(text, prev_grapheme(text, at)).0;
                let is_blank = text[start..at].trim().is_empty();
                at = start.min(prev_grapheme(text, at));
                if !is_blank {
                    break;
                }
            }
            at
        }
        (Unit::Line, true) => text[from..].find('\n').map_or(text.len(), |i| from + i),
        (Unit::Line, false) => text[..from].rfind('\n').map_or(0, |i| i + 1),
        (Unit::All, true) => text.len(),
        (Unit::All, false) => 0,
    }
}

impl Edit {
    pub fn at(offset: usize) -> Edit {
        Edit { anchor: offset, focus: offset, ..Edit::default() }
    }

    /// The selection from left to right.
    pub fn range(&self) -> (usize, usize) {
        (self.anchor.min(self.focus), self.anchor.max(self.focus))
    }
    pub fn is_caret(&self) -> bool {
        self.anchor == self.focus
    }

    pub fn select(&mut self, anchor: usize, focus: usize) {
        (self.anchor, self.focus, self.later, self.goal, self.merges) = (anchor, focus, false, None, None);
    }

    /// Moves the end of the selection.
    pub fn go(&mut self, to: usize, extend: bool) {
        let anchor = if extend { self.anchor } else { to };
        self.select(anchor, to);
    }

    /// Replaces a part of a text and returns the new one.
    pub fn replace(&mut self, text: &str, from: usize, to: usize, new: &str, act: Act) -> String {
        let removed = text[from..to].to_string();
        let out = [&text[..from], new, &text[to..]].concat();
        let before = (self.anchor, self.focus);
        // Typing on makes one step out of several, until a word ends.
        let follows = act != Act::Other && self.merges == Some(act) && !new.chars().any(char::is_whitespace);
        let last = self.past.last_mut().filter(|_| follows);
        match last {
            Some(s) if act == Act::Type && from == to && from == s.at + s.added.len() => s.added.push_str(new),
            Some(s) if act == Act::Delete && s.added.is_empty() && to == s.at => {
                s.at = from;
                s.removed.insert_str(0, &removed);
            }
            Some(s) if act == Act::Delete && s.added.is_empty() && from == s.at => s.removed.push_str(&removed),
            _ => {
                if self.past.len() == MAX_STEPS {
                    self.past.remove(0);
                }
                self.past.push(Step { at: from, removed, added: new.to_string(), before });
            }
        }
        self.future.clear();
        let end = from + new.len();
        self.select(end, end);
        self.merges = Some(act);
        self.is_entered = true;
        out
    }

    /// Takes the last step back. Returns the text before, if there was one.
    pub fn undo(&mut self, text: &str) -> Option<String> {
        let s = self.past.pop()?;
        let end = s.at + s.added.len();
        // The text may have been changed by a script in the meantime.
        if text.get(s.at..end) != Some(&s.added) {
            self.past.clear();
            return None;
        }
        let out = [&text[..s.at], &s.removed, &text[end..]].concat();
        self.select(s.before.0.min(out.len()), s.before.1.min(out.len()));
        self.future.push(s);
        Some(out)
    }

    pub fn redo(&mut self, text: &str) -> Option<String> {
        let s = self.future.pop()?;
        let end = s.at + s.removed.len();
        if text.get(s.at..end) != Some(&s.removed) {
            self.future.clear();
            return None;
        }
        let out = [&text[..s.at], &s.added, &text[end..]].concat();
        let end = s.at + s.added.len();
        self.select(end, end);
        self.past.push(s);
        Some(out)
    }
}

/// How often characters are found up to an offset, for texts that are shown in dots.
pub(crate) fn count_to(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps() {
        let mut e = Edit::default();
        let mut t = String::new();
        for c in ["a", "b", " ", "c", "d"] {
            t = e.replace(&t, e.focus, e.focus, c, Act::Type);
        }
        assert_eq!(t, "ab cd");
        t = e.undo(&t).unwrap();
        assert_eq!(t, "ab");
        t = e.redo(&t).unwrap();
        assert_eq!((&t[..], e.focus), ("ab cd", 5));
        t = e.replace(&t, 4, 5, "", Act::Delete);
        t = e.replace(&t, 3, 4, "", Act::Delete);
        assert_eq!(t, "ab ");
        t = e.undo(&t).unwrap();
        assert_eq!((&t[..], e.range()), ("ab cd", (5, 5)));
        assert_eq!(e.undo("else"), None);
    }

    #[test]
    fn reaching() {
        let t = "One two, three\nnext";
        let words = |mut at: usize, forward| {
            let mut out = Vec::new();
            loop {
                let next = reach(t, at, Unit::Word, forward);
                if next == at {
                    return out;
                }
                out.push(next);
                at = next;
            }
        };
        assert_eq!(words(0, true), [3, 7, 8, 14, 19]);
        assert_eq!(words(19, false), [15, 9, 7, 4, 0]);
        assert_eq!(reach(t, 5, Unit::Line, true), 14);
        assert_eq!(reach(t, 17, Unit::Line, false), 15);
    }
}
