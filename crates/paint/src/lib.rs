//! Paints pages that have been laid out.
//!
//! A [`Painter`] walks over the boxes in the order in which they cover each other
//! ([`stack`]) and makes a [`Scene`]: a list of simple operations in device pixels. That is
//! drawn by several threads at once, compared with the one before so that only what has
//! changed is drawn again, and asked which element is at a point.

mod background;
mod border;
mod geometry;
mod gradient;
mod painter;
pub mod scene;
mod stack;
mod svg;
mod text;

pub use geometry::{Bar, Geometry, Local};
pub use gradient::gradient;
pub use painter::{Cache, Handle, Painter, Source, paint, paint_over, snap, to_filters};
pub use scene::{Builder, Draw, Group, Scene, Spot, Target};
pub use stack::{Stack, Which};
pub use svg::{Outline, Svg, draw_image, parse_transform as svg_transform};
pub use text::{Lines, draw_text, shape_line, text_shapes};
