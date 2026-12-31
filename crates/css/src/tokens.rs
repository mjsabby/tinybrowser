//! Splits CSS into tokens, on demand.
//!
//! A [`Parser`] is a position in the text and can be copied, so that trying one
//! possibility and going back for the next costs nothing.

use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'a> {
    Ident(Cow<'a, str>),
    /// The name in front of an opening parenthesis, which is part of the token.
    Function(Cow<'a, str>),
    At(Cow<'a, str>),
    Hash(Cow<'a, str>),
    Str(Cow<'a, str>),
    Url(Cow<'a, str>),
    Number {
        value: f32,
        integer: bool,
    },
    Percent(f32),
    Dimension(f32, Cow<'a, str>),
    Space,
    Colon,
    Semicolon,
    Comma,
    /// One of `([{`.
    Open(u8),
    /// One of `)]}`.
    Close(u8),
    Delim(char),
    /// A string or address that is broken.
    Bad,
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct Parser<'a> {
    src: &'a str,
    pos: usize,
    end: usize,
    /// How many blocks are around it.
    depth: u16,
}

/// Blocks deeper than this are taken as empty, which makes them invalid in most places. Everything
/// that reads blocks calls itself for those inside.
const MAX_DEPTH: u16 = 60;

fn is_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}
fn is_name(b: u8) -> bool {
    is_name_start(b) || b.is_ascii_digit() || b == b'-'
}
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\t' | b'\r' | b'\x0c')
}

impl<'a> Parser<'a> {
    pub fn new(src: &'a str) -> Parser<'a> {
        Parser { src, pos: 0, end: src.len(), depth: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }
    /// What has not been read yet.
    pub fn rest(&self) -> &'a str {
        &self.src[self.pos..self.end]
    }
    /// The text between an earlier position and this one.
    pub fn since(&self, start: usize) -> &'a str {
        &self.src[start..self.pos]
    }
    pub fn text(&self, start: usize, end: usize) -> &'a str {
        &self.src[start..end.max(start)]
    }
    /// Line and column of a position, starting at 1.
    pub fn line_of(&self, at: usize) -> (usize, usize) {
        let before = &self.src[..at];
        let line = before.rfind('\n').map_or(0, |i| i + 1);
        (before.matches('\n').count() + 1, before[line..].chars().count() + 1)
    }

    fn byte(&self, ahead: usize) -> u8 {
        let i = self.pos + ahead;
        if i < self.end { self.src.as_bytes()[i] } else { 0 }
    }

    fn starts_name(&self, ahead: usize) -> bool {
        match self.byte(ahead) {
            b'-' => {
                let b = self.byte(ahead + 1);
                is_name_start(b) || b == b'-' || b == b'\\' && !matches!(self.byte(ahead + 2), b'\n' | 0)
            }
            b'\\' => !matches!(self.byte(ahead + 1), b'\n' | 0),
            b => is_name_start(b),
        }
    }

    fn starts_number(&self, ahead: usize) -> bool {
        let sign = usize::from(matches!(self.byte(ahead), b'+' | b'-'));
        let b = self.byte(ahead + sign);
        b.is_ascii_digit() || b == b'.' && self.byte(ahead + sign + 1).is_ascii_digit()
    }

    /// Reads a character after a backslash.
    fn escape(&mut self) -> char {
        let hex = self.rest().bytes().take(6).take_while(|b| b.is_ascii_hexdigit()).count();
        if hex > 0 {
            let code = u32::from_str_radix(&self.rest()[..hex], 16).unwrap_or(0);
            self.pos += hex;
            if self.byte(0) == b'\r' && self.byte(1) == b'\n' {
                self.pos += 2;
            } else if is_space(self.byte(0)) {
                self.pos += 1;
            }
            return char::from_u32(code).filter(|c| *c != '\0').unwrap_or('\u{fffd}');
        }
        match self.rest().chars().next() {
            Some(c) => {
                self.pos += c.len_utf8();
                c
            }
            None => '\u{fffd}',
        }
    }

    fn name(&mut self) -> Cow<'a, str> {
        let start = self.pos;
        while is_name(self.byte(0)) {
            self.pos += 1;
        }
        if self.byte(0) != b'\\' {
            return Cow::Borrowed(&self.src[start..self.pos]);
        }
        let mut s = self.src[start..self.pos].to_string();
        loop {
            match self.byte(0) {
                b'\\' if !matches!(self.byte(1), b'\n' | 0) => {
                    self.pos += 1;
                    let c = self.escape();
                    s.push(c);
                }
                b if is_name(b) => {
                    let from = self.pos;
                    while is_name(self.byte(0)) {
                        self.pos += 1;
                    }
                    s.push_str(&self.src[from..self.pos]);
                }
                _ => return Cow::Owned(s),
            }
        }
    }

    fn string(&mut self, quote: u8) -> Token<'a> {
        let start = self.pos;
        let mut owned: Option<String> = None;
        let mut from = start;
        loop {
            match self.byte(0) {
                0 if self.pos >= self.end => break,
                b'\n' => return Token::Bad,
                b'\\' => {
                    let s = owned.get_or_insert_default();
                    s.push_str(&self.src[from..self.pos]);
                    self.pos += 1;
                    if self.byte(0) == b'\n' {
                        self.pos += 1;
                    } else if self.pos < self.end {
                        let c = self.escape();
                        owned.get_or_insert_default().push(c);
                    }
                    from = self.pos;
                }
                b if b == quote => break,
                _ => self.pos += 1,
            }
        }
        let last = &self.src[from..self.pos];
        self.pos = (self.pos + 1).min(self.end);
        Token::Str(match owned {
            Some(s) => Cow::Owned(s + last),
            None => Cow::Borrowed(last),
        })
    }

    /// The rest of an address without quotes.
    fn url(&mut self) -> Token<'a> {
        while is_space(self.byte(0)) {
            self.pos += 1;
        }
        let mut s = String::new();
        let mut bad = false;
        while self.pos < self.end {
            match self.byte(0) {
                b')' => break,
                b'\\' => {
                    self.pos += 1;
                    s.push(self.escape());
                }
                b if is_space(b) => {
                    while is_space(self.byte(0)) {
                        self.pos += 1;
                    }
                    bad |= self.byte(0) != b')' && self.pos < self.end;
                }
                b => {
                    bad |= matches!(b, b'"' | b'\'' | b'(');
                    let c = self.rest().chars().next().unwrap_or(' ');
                    s.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        self.pos = (self.pos + 1).min(self.end);
        if bad { Token::Bad } else { Token::Url(Cow::Owned(s)) }
    }

    fn number(&mut self) -> Token<'a> {
        let start = self.pos;
        let digits = |p: &mut Self| {
            while p.byte(0).is_ascii_digit() {
                p.pos += 1;
            }
        };
        if matches!(self.byte(0), b'+' | b'-') {
            self.pos += 1;
        }
        digits(self);
        let mut integer = true;
        if self.byte(0) == b'.' && self.byte(1).is_ascii_digit() {
            self.pos += 1;
            digits(self);
            integer = false;
        }
        if matches!(self.byte(0), b'e' | b'E') {
            let sign = usize::from(matches!(self.byte(1), b'+' | b'-'));
            if self.byte(1 + sign).is_ascii_digit() {
                self.pos += 1 + sign;
                digits(self);
                integer = false;
            }
        }
        let value: f32 = self.src[start..self.pos].parse().unwrap_or(0.0);
        let value = if value.is_infinite() { f32::MAX.copysign(value) } else { value };
        if self.byte(0) == b'%' {
            self.pos += 1;
            Token::Percent(value)
        } else if self.starts_name(0) {
            Token::Dimension(value, self.name())
        } else {
            Token::Number { value, integer }
        }
    }

    /// The next token, white space included.
    pub fn next_raw(&mut self) -> Token<'a> {
        while self.byte(0) == b'/' && self.byte(1) == b'*' {
            self.pos = self.rest()[2..].find("*/").map_or(self.end, |i| self.pos + 2 + i + 2);
        }
        if self.pos >= self.end {
            return Token::End;
        }
        let b = self.byte(0);
        match b {
            _ if is_space(b) => {
                while is_space(self.byte(0)) {
                    self.pos += 1;
                }
                // Comments between spaces do not make several of them.
                while self.byte(0) == b'/' && self.byte(1) == b'*' {
                    self.pos = self.rest()[2..].find("*/").map_or(self.end, |i| self.pos + 2 + i + 2);
                    while is_space(self.byte(0)) {
                        self.pos += 1;
                    }
                }
                Token::Space
            }
            b'"' | b'\'' => {
                self.pos += 1;
                self.string(b)
            }
            b'#' if is_name(self.byte(1)) || self.byte(1) == b'\\' => {
                self.pos += 1;
                Token::Hash(self.name())
            }
            _ if self.starts_number(0) => self.number(),
            _ if self.starts_name(0) => {
                let name = self.name();
                if self.byte(0) != b'(' {
                    return Token::Ident(name);
                }
                self.pos += 1;
                if name.eq_ignore_ascii_case("url") {
                    let mut ahead = 0;
                    while is_space(self.byte(ahead)) {
                        ahead += 1;
                    }
                    if !matches!(self.byte(ahead), b'"' | b'\'') {
                        return self.url();
                    }
                }
                Token::Function(name)
            }
            b'@' if {
                let p = Parser { pos: self.pos + 1, ..*self };
                p.starts_name(0)
            } =>
            {
                self.pos += 1;
                Token::At(self.name())
            }
            _ => {
                let c = self.rest().chars().next().unwrap_or(' ');
                self.pos += c.len_utf8();
                match b {
                    b':' => Token::Colon,
                    b';' => Token::Semicolon,
                    b',' => Token::Comma,
                    b'(' | b'[' | b'{' => Token::Open(b),
                    b')' | b']' | b'}' => Token::Close(b),
                    _ => Token::Delim(c),
                }
            }
        }
    }

    /// The next token that is not white space.
    pub fn next(&mut self) -> Token<'a> {
        loop {
            match self.next_raw() {
                Token::Space => {}
                t => return t,
            }
        }
    }

    pub fn peek(&self) -> Token<'a> {
        let mut p = *self;
        p.next()
    }

    pub fn peek_raw(&self) -> Token<'a> {
        let mut p = *self;
        p.next_raw()
    }

    /// Skips white space and says whether there was any.
    pub fn space(&mut self) -> bool {
        let mut p = *self;
        let found = p.next_raw() == Token::Space;
        if found {
            *self = p;
        }
        found
    }

    pub fn at_end(&self) -> bool {
        self.peek() == Token::End
    }
    /// Passes on a value if nothing follows it.
    pub fn done<T>(&self, value: T) -> Option<T> {
        self.at_end().then_some(value)
    }

    /// After an opening token: a parser for the contents, going on after the end.
    pub fn block(&mut self) -> Parser<'a> {
        let start = self.pos;
        let mut depth = 0;
        loop {
            let at = self.pos;
            match self.next_raw() {
                Token::Function(_) | Token::Open(_) => depth += 1,
                Token::Close(_) if depth > 0 => depth -= 1,
                Token::Close(_) | Token::End => {
                    let start = if self.depth < MAX_DEPTH { start } else { at };
                    return Parser { src: self.src, pos: start, end: at, depth: self.depth + 1 };
                }
                _ => {}
            }
        }
    }

    /// Goes past a whole component: a token or a block.
    pub fn skip(&mut self) -> Token<'a> {
        let t = self.next_raw();
        if matches!(t, Token::Function(_) | Token::Open(_)) {
            self.block();
        }
        t
    }

    /// Everything up to a token that `stop` accepts, which is not read, outside blocks.
    pub fn until(&mut self, stop: impl Fn(&Token) -> bool) -> Parser<'a> {
        let start = self.pos;
        loop {
            let at = self.pos;
            let mut p = *self;
            let t = p.next_raw();
            if t == Token::End || stop(&t) {
                self.pos = at;
                return Parser { src: self.src, pos: start, end: at, depth: self.depth };
            }
            self.skip();
        }
    }

    /// Runs `f` and stays where it was if that finds nothing.
    pub fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let saved = *self;
        let out = f(self);
        if out.is_none() {
            *self = saved;
        }
        out
    }

    pub fn accept(&mut self, token: &Token) -> bool {
        self.attempt(|p| (p.next() == *token).then_some(())).is_some()
    }
    pub fn comma(&mut self) -> bool {
        self.accept(&Token::Comma)
    }
    pub fn slash(&mut self) -> bool {
        self.accept(&Token::Delim('/'))
    }

    pub fn ident(&mut self) -> Option<Cow<'a, str>> {
        self.attempt(|p| match p.next() {
            Token::Ident(s) => Some(s),
            _ => None,
        })
    }
    /// Reads a word if it is this one, without regard to case.
    pub fn word(&mut self, word: &str) -> bool {
        self.attempt(|p| match p.next() {
            Token::Ident(s) if s.eq_ignore_ascii_case(word) => Some(()),
            _ => None,
        })
        .is_some()
    }
    pub fn string_token(&mut self) -> Option<Cow<'a, str>> {
        self.attempt(|p| match p.next() {
            Token::Str(s) => Some(s),
            _ => None,
        })
    }
    /// The contents of a function if the next token is this one.
    pub fn function(&mut self, name: &str) -> Option<Parser<'a>> {
        self.attempt(|p| match p.next() {
            Token::Function(f) if f.eq_ignore_ascii_case(name) => Some(p.block()),
            _ => None,
        })
    }
    /// Any function: its name and contents.
    pub fn any_function(&mut self) -> Option<(Cow<'a, str>, Parser<'a>)> {
        self.attempt(|p| match p.next() {
            Token::Function(f) => {
                let inner = p.block();
                Some((f, inner))
            }
            _ => None,
        })
    }

    /// Values separated by commas, up to the end.
    pub fn list<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let mut out = vec![f(self)?];
        while self.comma() {
            out.push(f(self)?);
        }
        Some(out)
    }
}

/// Writes an identifier so that it is read again as the same one.
pub fn write_ident(s: &str, out: &mut String) {
    for (i, c) in s.chars().enumerate() {
        let digit_first = c.is_ascii_digit() && (i == 0 || i == 1 && s.starts_with('-'));
        if digit_first || c.is_control() {
            out.push_str(&format!("\\{:x} ", c as u32));
        } else if c.is_ascii() && !is_name(c as u8) || s == "-" {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
}

pub fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push_str(&format!("\\{:x} ", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &str) -> Vec<Token<'_>> {
        let mut p = Parser::new(s);
        std::iter::from_fn(|| Some(p.next_raw()).filter(|t| *t != Token::End)).collect()
    }

    #[test]
    fn tokens() {
        use Token::*;
        let i = |s: &'static str| Ident(s.into());
        assert_eq!(all("a /* x */ b"), [i("a"), Space, i("b")]);
        assert_eq!(all("a/* x */b"), [i("a"), i("b")]);
        assert_eq!(all("--x:-a;-1.5e3px"), [i("--x"), Colon, i("-a"), Semicolon, Dimension(-1500.0, "px".into())]);
        assert_eq!(
            all("1e3 1em .5 +2 5%"),
            [
                Number { value: 1000.0, integer: false },
                Space,
                Dimension(1.0, "em".into()),
                Space,
                Number { value: 0.5, integer: false },
                Space,
                Number { value: 2.0, integer: true },
                Space,
                Percent(5.0)
            ]
        );
        assert_eq!(
            all("url( a.png ) url('b') #fff @media"),
            [
                Url("a.png".into()),
                Space,
                Function("url".into()),
                Str("b".into()),
                Close(b')'),
                Space,
                Hash("fff".into()),
                Space,
                At("media".into())
            ]
        );
        assert_eq!(all(r"\31 a\:b 'x\'y\A z'"), [Ident("1a:b".into()), Space, Str("x'y\nz".into())]);
        assert_eq!(all("'a\nb"), [Bad, Space, i("b")]);
        assert_eq!(all("a>b"), [i("a"), Delim('>'), i("b")]);
        assert_eq!(all("é1 ünd"), [i("é1"), Space, i("ünd")]);
    }

    #[test]
    fn blocks() {
        let mut p = Parser::new("f(a (b) [c;d]) x; y");
        let (name, inner) = p.any_function().unwrap();
        assert_eq!((&*name, inner.rest()), ("f", "a (b) [c;d]"));
        assert_eq!(p.until(|t| *t == Token::Semicolon).rest(), " x");
        assert!(p.accept(&Token::Semicolon) && p.word("Y") && p.at_end());
        let mut p = Parser::new("{a:b");
        assert_eq!(p.next(), Token::Open(b'{'));
        assert_eq!(p.block().rest(), "a:b");
        assert!(p.at_end());
    }

    #[test]
    fn written() {
        let mut s = String::new();
        write_ident("1a:b-é", &mut s);
        write_string("a\"\n", &mut s);
        assert_eq!(s, "\\31 a\\:b-é\"a\\\"\\a \"");
    }
}
