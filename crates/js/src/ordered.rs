//! Insertion-ordered hash table behind `Map` and `Set`.
//!
//! Keys must be normalised first (see `Vm::map_key`): strings interned, numbers
//! canonical. Key equality is then plain bit equality on [`Value`].

use crate::value::Value;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

/// A live iteration position. It survives arbitrary mutation of the collection: when entries
/// move, the collection leaves a note, which the position catches up with when it is used next.
/// So a collection does not know its iterators, of which there can be many that nobody uses.
#[derive(Clone)]
pub struct Cursor(Rc<(Cell<u32>, RefCell<Rc<Epoch>>)>);

/// The time during which entries of a collection keep their places.
#[derive(Default)]
struct Epoch(OnceCell<(Moved, Rc<Epoch>)>);

/// What has ended an epoch.
enum Moved {
    /// The entries at these places were left out.
    Without(Box<[u32]>),
    Cleared,
}

impl Drop for Epoch {
    fn drop(&mut self) {
        // One after the other, as there can be more than fit on the stack.
        let mut next = self.0.take();
        while let Some((_, e)) = next {
            next = Rc::into_inner(e).and_then(|mut e| e.0.take());
        }
    }
}

#[derive(Default)]
pub struct OrderedMap {
    /// `HOLE` marks a deleted entry.
    keys: Vec<Value>,
    vals: Vec<Value>,
    table: Vec<u32>,
    live: usize,
    has_vals: bool,
    epoch: Rc<Epoch>,
}

#[inline]
fn hash(v: Value) -> usize {
    let h = v.bits().wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h >> 32) as usize
}

impl OrderedMap {
    pub fn new(has_vals: bool) -> OrderedMap {
        OrderedMap { has_vals, ..OrderedMap::default() }
    }
    pub fn len(&self) -> usize {
        self.live
    }
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    #[inline]
    fn position(&self, key: Value) -> Option<usize> {
        if self.table.is_empty() {
            return None;
        }
        let mask = self.table.len() - 1;
        let mut i = hash(key) & mask;
        loop {
            match self.table[i] {
                0 => return None,
                n => {
                    if self.keys[n as usize - 1] == key {
                        return Some(n as usize - 1);
                    }
                }
            }
            i = (i + 1) & mask;
        }
    }
    pub fn contains(&self, key: Value) -> bool {
        self.position(key).is_some()
    }
    pub fn get(&self, key: Value) -> Option<Value> {
        self.position(key).map(|i| self.vals[i])
    }
    /// Inserts or overwrites. Returns true if the key was new.
    pub fn insert(&mut self, key: Value, val: Value) -> bool {
        if let Some(i) = self.position(key) {
            if self.has_vals {
                self.vals[i] = val;
            }
            return false;
        }
        if (self.keys.len() + 1) * 2 > self.table.len() {
            self.rehash();
        }
        self.keys.push(key);
        if self.has_vals {
            self.vals.push(val);
        }
        self.live += 1;
        let pos = self.keys.len() - 1;
        self.link(key, pos);
        true
    }
    fn link(&mut self, key: Value, pos: usize) {
        let mask = self.table.len() - 1;
        let mut i = hash(key) & mask;
        while self.table[i] != 0 {
            i = (i + 1) & mask;
        }
        self.table[i] = pos as u32 + 1;
    }
    pub fn remove(&mut self, key: Value) -> bool {
        let Some(i) = self.position(key) else { return false };
        self.keys[i] = Value::HOLE;
        if self.has_vals {
            self.vals[i] = Value::HOLE;
        }
        self.live -= 1;
        // The table entry stays and now points at a hole; probing skips it.
        true
    }
    pub fn clear(&mut self) {
        self.keys.clear();
        self.vals.clear();
        self.table.clear();
        self.live = 0;
        self.end_epoch(|| Moved::Cleared);
    }

    /// Tells the cursors that entries have moved, if there are any.
    fn end_epoch(&mut self, what: impl FnOnce() -> Moved) {
        if Rc::strong_count(&self.epoch) > 1 {
            let new = Rc::new(Epoch::default());
            let old = std::mem::replace(&mut self.epoch, new.clone());
            let _ = old.0.set((what(), new));
        }
    }

    /// Grows the table, squeezing out deleted entries and moving cursors along.
    fn rehash(&mut self) {
        if self.live < self.keys.len() {
            let holes: Vec<u32> = match Rc::strong_count(&self.epoch) {
                1 => Vec::new(),
                _ => (0..self.keys.len()).filter(|i| self.keys[*i].is_hole()).map(|i| i as u32).collect(),
            };
            self.end_epoch(|| Moved::Without(holes.into()));
            if self.has_vals {
                let keys = &self.keys;
                let mut i = 0;
                self.vals.retain(|_| {
                    i += 1;
                    !keys[i - 1].is_hole()
                });
            }
            self.keys.retain(|k| !k.is_hole());
        }
        let cap = ((self.live + 1) * 4).next_power_of_two().max(8);
        self.table.clear();
        self.table.resize(cap, 0);
        for i in 0..self.keys.len() {
            self.link(self.keys[i], i);
        }
    }

    pub fn cursor(&mut self) -> Cursor {
        Cursor(Rc::new((Cell::new(0), RefCell::new(self.epoch.clone()))))
    }
    /// Advances a cursor to the next live entry.
    pub fn advance(&self, c: &Cursor) -> Option<(Value, Value)> {
        let (at, epoch) = &*c.0;
        let mut epoch = epoch.borrow_mut();
        while let Some((what, next)) = epoch.0.get() {
            at.set(match what {
                Moved::Without(gone) => at.get() - gone.partition_point(|g| *g < at.get()) as u32,
                Moved::Cleared => 0,
            });
            let next = next.clone();
            *epoch = next;
        }
        let mut i = at.get() as usize;
        while i < self.keys.len() {
            if !self.keys[i].is_hole() {
                at.set(i as u32 + 1);
                return Some((self.keys[i], if self.has_vals { self.vals[i] } else { self.keys[i] }));
            }
            i += 1;
        }
        at.set(i as u32);
        None
    }
    pub fn iter(&self) -> impl Iterator<Item = (Value, Value)> + '_ {
        (0..self.keys.len())
            .filter(|&i| !self.keys[i].is_hole())
            .map(|i| (self.keys[i], if self.has_vals { self.vals[i] } else { self.keys[i] }))
    }
    /// Removes entries whose key fails the predicate (used by weak collections).
    pub fn retain_keys(&mut self, mut keep: impl FnMut(Value) -> bool) {
        for i in 0..self.keys.len() {
            if !self.keys[i].is_hole() && !keep(self.keys[i]) {
                self.keys[i] = Value::HOLE;
                if self.has_vals {
                    self.vals[i] = Value::HOLE;
                }
                self.live -= 1;
            }
        }
    }
    pub(crate) fn byte_size(&self) -> usize {
        (self.keys.capacity() + self.vals.capacity()) * 8 + self.table.capacity() * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iteration_survives_mutation() {
        let mut m = OrderedMap::new(true);
        for i in 0..10 {
            assert!(m.insert(Value::int(i), Value::int(i * 10)));
        }
        let c = m.cursor();
        for _ in 0..5 {
            m.advance(&c);
        }
        for i in 0..4 {
            assert!(m.remove(Value::int(i)));
        }
        // Force compaction while the cursor is mid-way.
        for i in 100..200 {
            m.insert(Value::int(i), Value::NULL);
        }
        assert_eq!(m.advance(&c), Some((Value::int(5), Value::int(50))));
        assert_eq!(m.len(), 106);
        assert_eq!(m.get(Value::int(3)), None);
        assert_eq!(m.get(Value::int(9)), Some(Value::int(90)));
        assert!(!m.insert(Value::int(9), Value::int(1)));
        m.clear();
        assert_eq!(m.advance(&c), None);
        assert!(m.is_empty());
    }

    #[test]
    fn many_old_positions() {
        let mut m = OrderedMap::new(false);
        let old = m.cursor();
        let mut unused = Vec::new();
        for i in 0..200_000 {
            m.insert(Value::int(i), Value::NULL);
            if m.len() > 5 {
                let first = m.cursor();
                let (k, _) = m.advance(&first).unwrap();
                assert_eq!(k, Value::int(i - 5));
                assert!(m.remove(k));
                unused.push(first);
            }
        }
        assert_eq!(m.advance(&old), Some((Value::int(199_995), Value::int(199_995))));
        // A long chain of notes goes away with the last one who could need it.
        let last = unused.pop();
        drop(unused.drain(1..));
        assert_eq!(m.advance(&unused[0]).map(|e| e.0), Some(Value::int(199_995)));
        drop((old, last, unused));
    }
}
