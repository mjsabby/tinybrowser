//! Image files: decoding of PNG, JPEG, GIF and WebP, and encoding of PNG.
//!
//! Decoded pixels are `u32` values with red in the lowest and alpha in the
//! highest byte, not premultiplied.

mod brotli;
mod brotli_tables;
pub mod deflate;
mod gif;
pub mod inflate;
mod jpeg;
mod jpeg_encode;
mod png;
mod vp8;
mod vp8_tables;
mod vp8l;
mod webp;

pub use brotli::unbrotli;
pub use jpeg_encode::encode_jpeg;
pub use png::encode_png;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pixels: Vec<u32>,
    /// How long the frame is shown, in milliseconds.
    pub delay: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// At least one; more for animations.
    pub frames: Vec<Frame>,
    /// How often an animation plays; `None` for endlessly.
    pub loops: Option<u32>,
}

impl Picture {
    fn still(width: u32, height: u32, pixels: Vec<u32>) -> Picture {
        Picture { width, height, frames: vec![Frame { pixels, delay: 0 }], loops: Some(1) }
    }
}

/// Larger images are refused, so that a small file cannot use up the memory.
pub const MAX_PIXELS: usize = 1 << 28;

fn check_size(width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error("empty image"));
    }
    if width as usize * height as usize > MAX_PIXELS || width > 1 << 16 || height > 1 << 16 {
        return Err(Error("image is too large"));
    }
    Ok(())
}

/// Recognises the format by the first bytes.
pub fn format(data: &[u8]) -> Option<Format> {
    if data.starts_with(&png::SIGNATURE) {
        Some(Format::Png)
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(Format::Jpeg)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some(Format::Gif)
    } else if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        Some(Format::WebP)
    } else {
        None
    }
}

/// Width and height from the beginning of a file.
pub fn size(data: &[u8]) -> Option<(u32, u32)> {
    match format(data)? {
        Format::Png => png::size(data),
        Format::Jpeg => jpeg::size(data),
        Format::Gif => gif::size(data),
        Format::WebP => webp::size(data),
    }
}

pub fn decode(data: &[u8]) -> Result<Picture, Error> {
    match format(data).ok_or(Error("unknown image format"))? {
        Format::Png => png::decode(data),
        Format::Jpeg => jpeg::decode(data),
        Format::Gif => gif::decode(data),
        Format::WebP => webp::decode(data),
    }
}
