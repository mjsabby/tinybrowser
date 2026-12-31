//! The interface for C, described in `include/tinybrowser.h`.
//!
//! Every function here is a thin layer over [`engine`]. What is unsafe about them is what C
//! programs promise in the header: that pointers are valid, and which thread they are used on.
//! Panics never leave this crate: a function that fails gives its neutral result.

#![allow(non_camel_case_types)]

mod loader;
mod scripts;
mod text;
mod value;
mod view;
#[cfg(windows)]
mod window;

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Calls something without letting a panic out to C.
fn guard<T>(otherwise: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(otherwise)
}
