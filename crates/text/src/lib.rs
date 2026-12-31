//! Fonts and text: everything between characters and the pixels of glyphs.

mod boxes;
mod cff;
mod color;
mod data;
pub mod db;
pub mod font;
mod glyf;
pub mod glyphs;
mod otl;
pub mod runs;
pub mod shape;
mod var;
mod woff;

pub use boxes::box_font;
pub use color::ColorGlyph;
pub use db::{Family, FontDb, FontSet, Generic, Query, Slope, WebFont, set_font_directories, system_families};
pub use font::{Face, Font, FontInfo, Metrics, Tag};
pub use glyphs::{GlyphCache, GlyphImage};
pub use runs::{Kind, Run, TextStyle, shape_directed, shape_simple, shape_text};
pub use shape::{Glyph, Input, NOTHING, language_tag};
pub use var::Axis;
