//! Insertion-ordered hash table behind `Map` and `Set`.
//!
//! Keys must be normalised first (see `Vm::map_key`): strings interned, numbers
//! canonical. Key equality is then plain bit equality on [`Value`].

use crate::value::Value;
use std::cell::Cell;
use std::rc::{Rc, Weak};

/// A live iteration position. Compaction rewrites it, so iterators survive
/// arbitrary mutation of the collection.
pub type Cursor = Rc<Cell<u32>>;

#[derive(Default)]
pub struct OrderedMap {
    /// `HOLE` marks a deleted entry.
    keys: Vec<Value>,
    vals: Vec<Value>,
    table: Vec<u32>,
    live: usize,
    has_vals: bool,
    cursors: Vec<Weak<Cell<u32>>>,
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
        self.cursors.retain(|c| match c.upgrade() {
            Some(c) => {
                c.set(0);
                true
            }
            None => false,
        });
    }

    /// Grows the table, squeezing out deleted entries and moving cursors along.
    fn rehash(&mut self) {
        if self.live < self.keys.len() {
            self.cursors.retain(|c| c.strong_count() > 0);
            for c in self.cursors.iter().filter_map(|c| c.upgrade()) {
                let at = (c.get() as usize).min(self.keys.len());
                let dead = self.keys[..at].iter().filter(|k| k.is_hole()).count();
                c.set((at - dead) as u32);
            }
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
        let c = Rc::new(Cell::new(0));
        if self.cursors.len() >= 32 {
            self.cursors.retain(|c| c.strong_count() > 0);
        }
        self.cursors.push(Rc::downgrade(&c));
        c
    }
    /// Advances a cursor to the next live entry.
    pub fn advance(&self, c: &Cursor) -> Option<(Value, Value)> {
        let mut i = c.get() as usize;
        while i < self.keys.len() {
            if !self.keys[i].is_hole() {
                c.set(i as u32 + 1);
                return Some((self.keys[i], if self.has_vals { self.vals[i] } else { self.keys[i] }));
            }
            i += 1;
        }
        c.set(i as u32);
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
}
