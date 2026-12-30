//! Source text to AST.

pub mod ast;
pub mod lexer;
pub mod parser;

/// A syntax error with its byte offset in the source.
#[derive(Clone, Debug)]
pub struct SyntaxError {
    pub message: String,
    pub pos: u32,
}
