//! Software 2D graphics.
//!
//! Everything is drawn on the CPU into premultiplied 32-bit pixels, which makes
//! the engine look the same on every platform and needs nothing from the host but
//! a way to show an image.

pub mod blend;
pub mod canvas;
pub mod color;
pub mod filter;
pub mod geom;
pub mod image;
pub mod mask;
pub mod paint;
pub mod path;
pub mod raster;
pub mod stroke;

pub use blend::BlendMode;
pub use canvas::{Canvas, Layer, Scratch, render_parallel};
pub use color::{Color, ColorSpace, HueMode, mix_in_space};
pub use filter::Filter;
pub use geom::{IRect, Point, Rect, Size, Transform, pt};
pub use image::Image;
pub use mask::{Mask, Shadow};
pub use paint::{Extend, Gradient, Paint, Pattern, Sampling, Shape, Stop};
pub use path::{FillRule, Path, RRect, Segment, Verb};
pub use raster::{Rasterizer, Span};
pub use stroke::{Cap, Join, Stroke};
