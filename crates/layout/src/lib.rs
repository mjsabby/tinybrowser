//! Decides where everything on a page goes: from the styles of a document to boxes and
//! lines with positions.
//!
//! [`tree`] has the boxes that elements make. A [`Pass`] lays them out: each box is asked
//! for the result in a certain [`space::Space`] and keeps the last answers, so that after
//! a change only what is around it is computed again.

mod block;
pub mod caret;
pub mod content;
mod counters;
mod flex;
pub mod fonts;
pub mod fragment;
mod grid;
mod lines;
mod out;
pub mod px;
mod replaced;
pub mod space;
mod table;
pub mod tree;
pub mod view;

pub use fonts::Fonts;
pub use fragment::{Child, Fragment, Line, LineItem};
pub use out::transform_of;
pub use px::{Area, Extent, Pos, Px, Sides, pos};
pub use tree::{BoxId, Host, Kind, Natural, Part, Place, Tree};
pub use view::Layout;

use tb_dom::Document;

/// One run over the tree with everything it needs to know.
pub struct Pass<'a> {
    pub tree: &'a Tree,
    pub doc: &'a Document,
    pub fonts: &'a Fonts,
    pub host: &'a dyn Host,
}
