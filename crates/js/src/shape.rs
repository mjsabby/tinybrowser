//! Shapes (hidden classes): the mapping from property names to slots.
//!
//! Objects built the same way share a shape, so an inline cache only needs to
//! compare one integer to know where a property lives. Objects that grow large
//! or have properties deleted get a private, mutable ("unique") shape instead,
//! which behaves like an ordinary dictionary.

use crate::value::{NameKey, ObjId, ShapeId};
use std::cell::OnceCell;
use std::collections::HashMap;

/// Property attribute bits.
pub mod attr {
    pub const W: u8 = 1;
    pub const E: u8 = 2;
    pub const C: u8 = 4;
    pub const ACCESSOR: u8 = 8;
    /// Ordinary assigned properties.
    pub const ALL: u8 = W | E | C;
    /// Built-in methods and class methods.
    pub const HIDDEN: u8 = W | C;
}

/// Objects with more properties than this stop sharing shapes.
const MAX_SHARED_PROPS: usize = 64;
/// A shape with this many distinct children is probably a dictionary's.
const MAX_TRANSITIONS: usize = 128;
const LINEAR_LIMIT: usize = 8;
const TOMBSTONE: NameKey = NameKey(u32::MAX);

#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub key: NameKey,
    pub attrs: u8,
}

impl Prop {
    pub fn is_live(&self) -> bool {
        self.key != TOMBSTONE
    }
}

#[derive(Default)]
pub struct Shape {
    pub proto: Option<ObjId>,
    pub props: Vec<Prop>,
    index: OnceCell<KeyIndex>,
    transitions: Vec<(NameKey, u8, ShapeId)>,
    transition_map: Option<HashMap<(NameKey, u8), ShapeId>>,
    pub unique: bool,
    tombstones: u32,
}

/// Open-addressing hash from key to property position.
#[derive(Clone)]
struct KeyIndex {
    table: Vec<u32>,
    used: usize,
}

#[inline]
fn hash_key(k: NameKey) -> usize {
    (k.0.wrapping_mul(0x9e37_79b1) >> 7) as usize
}

impl KeyIndex {
    fn build(props: &[Prop]) -> KeyIndex {
        let cap = ((props.len() + 4) * 2).next_power_of_two();
        let mut ix = KeyIndex { table: vec![0; cap], used: 0 };
        for (i, p) in props.iter().enumerate() {
            if p.is_live() {
                ix.insert(p.key, i);
            }
        }
        ix
    }
    fn insert(&mut self, key: NameKey, pos: usize) {
        let mask = self.table.len() - 1;
        let mut i = hash_key(key) & mask;
        while self.table[i] != 0 {
            i = (i + 1) & mask;
        }
        self.table[i] = pos as u32 + 1;
        self.used += 1;
    }
    fn find(&self, key: NameKey, props: &[Prop]) -> Option<usize> {
        let mask = self.table.len() - 1;
        let mut i = hash_key(key) & mask;
        loop {
            match self.table[i] {
                0 => return None,
                n => {
                    let pos = n as usize - 1;
                    if props[pos].key == key {
                        return Some(pos);
                    }
                }
            }
            i = (i + 1) & mask;
        }
    }
}

/// What adding a property to an object's shape should do.
pub(crate) enum AddResult {
    /// Move to this existing or new shared shape.
    Shared(ShapeId),
    /// The caller must create a shared child and register the transition.
    NeedsChild,
    /// The shape is (or must become) unique and is mutated in place.
    Unique,
}

impl Shape {
    pub(crate) fn root(proto: Option<ObjId>) -> Shape {
        Shape { proto, ..Shape::default() }
    }

    #[inline]
    pub fn find(&self, key: NameKey) -> Option<(usize, u8)> {
        if self.props.len() <= LINEAR_LIMIT {
            for (i, p) in self.props.iter().enumerate() {
                if p.key == key {
                    return Some((i, p.attrs));
                }
            }
            return None;
        }
        let ix = self.index.get_or_init(|| KeyIndex::build(&self.props));
        ix.find(key, &self.props).map(|i| (i, self.props[i].attrs))
    }

    /// Live properties in insertion order, with their slots.
    pub fn iter(&self) -> impl Iterator<Item = (usize, Prop)> + '_ {
        self.props.iter().copied().enumerate().filter(|(_, p)| p.is_live())
    }

    pub(crate) fn plan_add(&self, key: NameKey, attrs: u8) -> AddResult {
        if self.unique {
            return AddResult::Unique;
        }
        let hit = match &self.transition_map {
            Some(m) => m.get(&(key, attrs)).copied(),
            None => self.transitions.iter().find(|t| t.0 == key && t.1 == attrs).map(|t| t.2),
        };
        if let Some(s) = hit {
            return AddResult::Shared(s);
        }
        let count = self.transition_map.as_ref().map_or(self.transitions.len(), |m| m.len());
        if self.props.len() >= MAX_SHARED_PROPS || count >= MAX_TRANSITIONS {
            return AddResult::Unique;
        }
        AddResult::NeedsChild
    }

    pub(crate) fn child(&self, key: NameKey, attrs: u8) -> Shape {
        let mut props = Vec::with_capacity(self.props.len() + 1);
        props.extend_from_slice(&self.props);
        props.push(Prop { key, attrs });
        Shape { proto: self.proto, props, ..Shape::default() }
    }

    pub(crate) fn add_transition(&mut self, key: NameKey, attrs: u8, to: ShapeId) {
        if let Some(m) = &mut self.transition_map {
            m.insert((key, attrs), to);
            return;
        }
        self.transitions.push((key, attrs, to));
        if self.transitions.len() > 8 {
            self.transition_map = Some(self.transitions.drain(..).map(|(k, a, s)| ((k, a), s)).collect());
        }
    }

    pub(crate) fn retain_transitions(&mut self, mut keep: impl FnMut(ShapeId) -> bool) {
        self.transitions.retain(|t| keep(t.2));
        if let Some(m) = &mut self.transition_map {
            m.retain(|_, s| keep(*s));
        }
    }

    /// A private copy that can be edited in place.
    pub(crate) fn to_unique(&self) -> Shape {
        Shape {
            proto: self.proto,
            props: self.props.clone(),
            unique: true,
            tombstones: self.tombstones,
            ..Shape::default()
        }
    }

    pub(crate) fn push_unique(&mut self, key: NameKey, attrs: u8) {
        debug_assert!(self.unique);
        let pos = self.props.len();
        self.props.push(Prop { key, attrs });
        let rebuild = match self.index.get_mut() {
            Some(ix) if (ix.used + 1) * 2 <= ix.table.len() => {
                ix.insert(key, pos);
                false
            }
            Some(_) => true,
            None => false,
        };
        if rebuild {
            self.index = OnceCell::new();
        }
    }

    /// Marks a property deleted; its slot becomes unused.
    pub(crate) fn remove_unique(&mut self, pos: usize) {
        debug_assert!(self.unique);
        self.props[pos] = Prop { key: TOMBSTONE, attrs: 0 };
        self.tombstones += 1;
        if self.props.len() <= LINEAR_LIMIT + 1 {
            self.index = OnceCell::new();
        }
    }

    /// Whether enough slots are dead to be worth squeezing out.
    pub(crate) fn wants_compaction(&self) -> bool {
        self.tombstones > 16 && self.tombstones as usize * 2 > self.props.len()
    }

    /// Drops tombstones, returning the surviving slot positions in order.
    pub(crate) fn compact(&mut self) -> Vec<usize> {
        let keep: Vec<usize> = self.iter().map(|(i, _)| i).collect();
        self.props.retain(|p| p.is_live());
        self.tombstones = 0;
        self.index = OnceCell::new();
        keep
    }

    pub(crate) fn len_live(&self) -> usize {
        self.props.len() - self.tombstones as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_add_remove() {
        let mut s = Shape::root(None).to_unique();
        for i in 0..100 {
            s.push_unique(NameKey(i), attr::ALL);
        }
        assert_eq!(s.find(NameKey(57)), Some((57, attr::ALL)));
        assert_eq!(s.find(NameKey(100)), None);
        for i in 0..60 {
            s.remove_unique(i);
        }
        assert_eq!(s.find(NameKey(57)), None);
        assert_eq!(s.find(NameKey(77)), Some((77, attr::ALL)));
        assert!(s.wants_compaction());
        let keep = s.compact();
        assert_eq!(keep.len(), 40);
        assert_eq!(s.find(NameKey(77)), Some((17, attr::ALL)));
        s.push_unique(NameKey(500), attr::ALL);
        assert_eq!(s.find(NameKey(500)), Some((40, attr::ALL)));
    }
}
