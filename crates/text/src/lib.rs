//! Fonts and text: everything between characters and the pixels of glyphs.

mod cff;
mod data;
pub mod font;
mod glyf;
mod otl;
pub mod shape;
mod var;
mod woff;

pub use font::{Face, Font, FontInfo, Metrics, Tag};
pub use shape::{Glyph, Input, NOTHING, language_tag};
pub use var::Axis;
