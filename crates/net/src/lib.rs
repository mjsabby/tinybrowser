//! URLs and loading of resources.
//!
//! A [`Loader`] gets hold of what is at a URL and reports it piece by piece through a
//! [`Reply`], from any thread. [`Network`] is the built-in one: `data:` and `file:` URLs,
//! content that the application provides, and plain HTTP/1.1. Encrypted connections are up
//! to the system or the application, which can add a loader for them; [`Curl`] is one.

mod curl;
mod http;
mod load;
pub mod mime;
mod url;

pub use curl::Curl;
pub use http::{ENCODINGS, Unpacker};
pub use load::{
    Content, Loader, MAX_REDIRECTS, Message, Network, Pool, Reply, Request, Response, is_redirect, read_data,
};
pub use url::{Url, decode_form, encode_component, encode_form, percent_decode};
