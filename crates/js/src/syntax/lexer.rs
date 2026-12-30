//! Tokeniser. The parser drives it one token at a time and asks for a re-scan
//! where the grammar is context dependent (regular expressions, templates).

use super::SyntaxError;
use crate::heap::Heap;
use crate::names;
use crate::string::StrBuf;
use crate::value::StrId;

macro_rules! tokens {
    (punct { $($p:ident = $ptext:literal),* $(,)? } keyword { $($k:ident = $ktext:literal),* $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Tok {
            Eof, Ident, PrivateName, Num, BigInt, Str,
            /// A reserved word spelled with escapes: usable as a property name only.
            EscapedKeyword,
            /// A whole template without substitutions, or its head up to `${`.
            TemplateFull, TemplateHead,
            $($p,)* $($k,)*
        }
        impl Tok {
            pub fn text(self) -> &'static str {
                match self {
                    Tok::Eof => "end of input", Tok::Ident => "identifier", Tok::PrivateName => "private name",
                    Tok::Num | Tok::BigInt => "number", Tok::Str => "string", Tok::EscapedKeyword => "escaped keyword",
                    Tok::TemplateFull | Tok::TemplateHead => "template",
                    $(Tok::$p => $ptext,)* $(Tok::$k => $ktext,)*
                }
            }
        }
        fn keyword(s: &str) -> Option<Tok> {
            match s { $($ktext => Some(Tok::$k),)* _ => None }
        }
    };
}

tokens! {
    punct {
        LBrace = "{", RBrace = "}", LParen = "(", RParen = ")", LBracket = "[", RBracket = "]", Dot = ".",
        Ellipsis = "...", Semi = ";", Comma = ",", Lt = "<", Gt = ">", Le = "<=", Ge = ">=", EqEq = "==",
        NotEq = "!=", EqEqEq = "===", NotEqEq = "!==", Plus = "+", Minus = "-", Star = "*", StarStar = "**",
        Slash = "/", Percent = "%", PlusPlus = "++", MinusMinus = "--", Shl = "<<", Shr = ">>", UShr = ">>>",
        Amp = "&", Pipe = "|", Caret = "^", Bang = "!", Tilde = "~", AmpAmp = "&&", PipePipe = "||",
        Question = "?", QuestionQuestion = "??", QuestionDot = "?.", Colon = ":", Assign = "=", Arrow = "=>",
        PlusAssign = "+=", MinusAssign = "-=", StarAssign = "*=", SlashAssign = "/=", PercentAssign = "%=",
        StarStarAssign = "**=", ShlAssign = "<<=", ShrAssign = ">>=", UShrAssign = ">>>=", AmpAssign = "&=",
        PipeAssign = "|=", CaretAssign = "^=", AmpAmpAssign = "&&=", PipePipeAssign = "||=",
        QuestionQuestionAssign = "??=",
    }
    keyword {
        Break = "break", Case = "case", Catch = "catch", Class = "class", Const = "const", Continue = "continue",
        Debugger = "debugger", Default = "default", Delete = "delete", Do = "do", Else = "else", Enum = "enum",
        Export = "export", Extends = "extends", False = "false", Finally = "finally", For = "for",
        Function = "function", If = "if", Import = "import", In = "in", InstanceOf = "instanceof", New = "new",
        Null = "null", Return = "return", Super = "super", Switch = "switch", This = "this", Throw = "throw",
        True = "true", Try = "try", TypeOf = "typeof", Var = "var", Void = "void", While = "while", With = "with",
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Tok,
    pub start: u32,
    pub end: u32,
    /// A line terminator precedes the token.
    pub nl: bool,
    /// The identifier or keyword contained an escape, so it is never contextual.
    pub escaped: bool,
    /// Identifier, keyword or string contents; cooked template text.
    pub name: StrId,
    pub num: f64,
}

/// One template segment: `(cooked, raw, is_last)`.
pub type TemplatePart = (Option<StrId>, StrId, bool);

pub struct Lexer<'s> {
    src: &'s str,
    bytes: &'s [u8],
    pub pos: usize,
    /// Set by the most recent template scan.
    pub template: TemplatePart,
}

type LexResult<T> = Result<T, SyntaxError>;

fn err<T>(message: impl Into<String>, pos: usize) -> LexResult<T> {
    Err(SyntaxError { message: message.into(), pos: pos as u32 })
}

impl<'s> Lexer<'s> {
    pub fn new(src: &'s str) -> Lexer<'s> {
        let mut lx = Lexer { src, bytes: src.as_bytes(), pos: 0, template: (None, names::EMPTY, true) };
        if src.starts_with('\u{feff}') {
            lx.pos = 3;
        }
        if src[lx.pos..].starts_with("#!") {
            lx.skip_line();
        }
        lx
    }
    #[inline]
    fn peek(&self, ahead: usize) -> u8 {
        self.bytes.get(self.pos + ahead).copied().unwrap_or(0)
    }
    fn char_at(&self, pos: usize) -> Option<char> {
        self.src[pos..].chars().next()
    }
    fn skip_line(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\n' | b'\r' => return,
                0xe2 if matches!(self.char_at(self.pos), Some('\u{2028}' | '\u{2029}')) => return,
                _ => self.pos += 1,
            }
        }
    }

    /// The next significant byte, without scanning past comments or line ends.
    pub fn next_byte(&self) -> u8 {
        let rest = &self.bytes[self.pos.min(self.bytes.len())..];
        rest.iter().copied().find(|b| !matches!(b, b' ' | b'\t')).unwrap_or(0)
    }

    /// Skips white space and comments; reports whether a line break was crossed.
    fn skip_trivia(&mut self) -> LexResult<bool> {
        let mut nl = false;
        loop {
            match self.peek(0) {
                b' ' | b'\t' | 0x0b | 0x0c => self.pos += 1,
                b'\n' | b'\r' => {
                    nl = true;
                    self.pos += 1;
                }
                b'/' if self.peek(1) == b'/' => self.skip_line(),
                b'/' if self.peek(1) == b'*' => {
                    let start = self.pos;
                    self.pos += 2;
                    loop {
                        if self.pos >= self.bytes.len() {
                            return err("Unterminated comment", start);
                        }
                        match self.bytes[self.pos] {
                            b'*' if self.peek(1) == b'/' => break,
                            b'\n' | b'\r' => nl = true,
                            0xe2 if matches!(self.char_at(self.pos), Some('\u{2028}' | '\u{2029}')) => nl = true,
                            _ => {}
                        }
                        self.pos += 1;
                    }
                    self.pos += 2;
                }
                c if c >= 0x80 => {
                    let c = self.char_at(self.pos).unwrap_or('\0');
                    if (c as u32) < 0x10000 && crate::string::is_space(c as u32 as u16) {
                        nl |= matches!(c, '\u{2028}' | '\u{2029}');
                        self.pos += c.len_utf8();
                    } else {
                        return Ok(nl);
                    }
                }
                _ => return Ok(nl),
            }
        }
    }

    pub fn next(&mut self, heap: &mut Heap) -> LexResult<Token> {
        let nl = self.skip_trivia()?;
        let start = self.pos;
        let mut t = Token {
            kind: Tok::Eof,
            start: start as u32,
            end: start as u32,
            nl,
            escaped: false,
            name: names::EMPTY,
            num: 0.0,
        };
        if start >= self.bytes.len() {
            return Ok(t);
        }
        let c = self.bytes[start];
        t.kind = match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'\\' => self.ident(heap, &mut t)?,
            b'0'..=b'9' => self.number(heap, &mut t)?,
            b'"' | b'\'' => {
                t.name = self.string(heap, c)?;
                Tok::Str
            }
            b'`' => {
                self.pos += 1;
                self.template_part(heap)?;
                if self.template.2 { Tok::TemplateFull } else { Tok::TemplateHead }
            }
            b'#' => {
                self.pos += 1;
                let first = self.char_at(self.pos.min(self.src.len()));
                if !first.is_some_and(|c| matches!(c, '$' | '_' | '\\') || tb_unicode::is_id_start(c as u32)) {
                    return err("Invalid or unexpected token", start);
                }
                let mut inner = t;
                self.ident(heap, &mut inner)?;
                let name = format!("#{}", heap[inner.name].view().to_rust());
                t.name = heap.intern_str(&name);
                Tok::PrivateName
            }
            b'.' if self.peek(1).is_ascii_digit() => self.number(heap, &mut t)?,
            c if c >= 0x80 => {
                let ch = self.char_at(start).unwrap_or('\0');
                if !tb_unicode::is_id_start(ch as u32) {
                    return err(format!("Unexpected character '{ch}'"), start);
                }
                self.ident(heap, &mut t)?
            }
            _ => self.punct(c)?,
        };
        t.end = self.pos as u32;
        Ok(t)
    }

    fn punct(&mut self, c: u8) -> LexResult<Tok> {
        let (c1, c2, c3) = (self.peek(1), self.peek(2), self.peek(3));
        let (tok, n) = match c {
            b'{' => (Tok::LBrace, 1),
            b'}' => (Tok::RBrace, 1),
            b'(' => (Tok::LParen, 1),
            b')' => (Tok::RParen, 1),
            b'[' => (Tok::LBracket, 1),
            b']' => (Tok::RBracket, 1),
            b';' => (Tok::Semi, 1),
            b',' => (Tok::Comma, 1),
            b':' => (Tok::Colon, 1),
            b'~' => (Tok::Tilde, 1),
            b'.' if c1 == b'.' && c2 == b'.' => (Tok::Ellipsis, 3),
            b'.' => (Tok::Dot, 1),
            b'<' if c1 == b'<' && c2 == b'=' => (Tok::ShlAssign, 3),
            b'<' if c1 == b'<' => (Tok::Shl, 2),
            b'<' if c1 == b'=' => (Tok::Le, 2),
            b'<' => (Tok::Lt, 1),
            b'>' if c1 == b'>' && c2 == b'>' && c3 == b'=' => (Tok::UShrAssign, 4),
            b'>' if c1 == b'>' && c2 == b'>' => (Tok::UShr, 3),
            b'>' if c1 == b'>' && c2 == b'=' => (Tok::ShrAssign, 3),
            b'>' if c1 == b'>' => (Tok::Shr, 2),
            b'>' if c1 == b'=' => (Tok::Ge, 2),
            b'>' => (Tok::Gt, 1),
            b'=' if c1 == b'=' && c2 == b'=' => (Tok::EqEqEq, 3),
            b'=' if c1 == b'=' => (Tok::EqEq, 2),
            b'=' if c1 == b'>' => (Tok::Arrow, 2),
            b'=' => (Tok::Assign, 1),
            b'!' if c1 == b'=' && c2 == b'=' => (Tok::NotEqEq, 3),
            b'!' if c1 == b'=' => (Tok::NotEq, 2),
            b'!' => (Tok::Bang, 1),
            b'+' if c1 == b'+' => (Tok::PlusPlus, 2),
            b'+' if c1 == b'=' => (Tok::PlusAssign, 2),
            b'+' => (Tok::Plus, 1),
            b'-' if c1 == b'-' => (Tok::MinusMinus, 2),
            b'-' if c1 == b'=' => (Tok::MinusAssign, 2),
            b'-' => (Tok::Minus, 1),
            b'*' if c1 == b'*' && c2 == b'=' => (Tok::StarStarAssign, 3),
            b'*' if c1 == b'*' => (Tok::StarStar, 2),
            b'*' if c1 == b'=' => (Tok::StarAssign, 2),
            b'*' => (Tok::Star, 1),
            b'/' if c1 == b'=' => (Tok::SlashAssign, 2),
            b'/' => (Tok::Slash, 1),
            b'%' if c1 == b'=' => (Tok::PercentAssign, 2),
            b'%' => (Tok::Percent, 1),
            b'&' if c1 == b'&' && c2 == b'=' => (Tok::AmpAmpAssign, 3),
            b'&' if c1 == b'&' => (Tok::AmpAmp, 2),
            b'&' if c1 == b'=' => (Tok::AmpAssign, 2),
            b'&' => (Tok::Amp, 1),
            b'|' if c1 == b'|' && c2 == b'=' => (Tok::PipePipeAssign, 3),
            b'|' if c1 == b'|' => (Tok::PipePipe, 2),
            b'|' if c1 == b'=' => (Tok::PipeAssign, 2),
            b'|' => (Tok::Pipe, 1),
            b'^' if c1 == b'=' => (Tok::CaretAssign, 2),
            b'^' => (Tok::Caret, 1),
            b'?' if c1 == b'?' && c2 == b'=' => (Tok::QuestionQuestionAssign, 3),
            b'?' if c1 == b'?' => (Tok::QuestionQuestion, 2),
            b'?' if c1 == b'.' && !c2.is_ascii_digit() => (Tok::QuestionDot, 2),
            b'?' => (Tok::Question, 1),
            _ => return err(format!("Unexpected character '{}'", c as char), self.pos),
        };
        self.pos += n;
        Ok(tok)
    }

    fn ident(&mut self, heap: &mut Heap, t: &mut Token) -> LexResult<Tok> {
        let start = self.pos;
        loop {
            let c = self.peek(0);
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
                self.pos += 1;
            } else if c == b'\\' {
                return self.ident_escaped(heap, t, start);
            } else if c >= 0x80 {
                let ch = self.char_at(self.pos).unwrap_or('\0');
                if !(tb_unicode::is_id_continue(ch as u32) || ch == '\u{200c}' || ch == '\u{200d}') {
                    break;
                }
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            return err("Expected an identifier", start);
        }
        let text = &self.src[start..self.pos];
        t.name = heap.intern_str(text);
        Ok(keyword(text).unwrap_or(Tok::Ident))
    }

    #[cold]
    fn ident_escaped(&mut self, heap: &mut Heap, t: &mut Token, start: usize) -> LexResult<Tok> {
        let mut text = self.src[start..self.pos].to_owned();
        t.escaped = true;
        loop {
            let c = if self.peek(0) == b'\\' {
                if self.peek(1) != b'u' {
                    return err("Invalid Unicode escape sequence", self.pos);
                }
                self.pos += 2;
                match self.unicode_escape().and_then(char::from_u32) {
                    Some(c) => c,
                    None => return err("Invalid Unicode escape sequence", self.pos),
                }
            } else {
                match self.char_at(self.pos) {
                    Some(c) if matches!(c, '$' | '\u{200c}' | '\u{200d}') || tb_unicode::is_id_continue(c as u32) => {
                        self.pos += c.len_utf8();
                        c
                    }
                    _ => break,
                }
            };
            let ok = if text.is_empty() {
                tb_unicode::is_id_start(c as u32)
            } else {
                tb_unicode::is_id_continue(c as u32) || matches!(c, '\u{200c}' | '\u{200d}')
            };
            if !ok && !matches!(c, '$' | '_') {
                return err("Invalid Unicode escape sequence", self.pos);
            }
            text.push(c);
        }
        t.name = heap.intern_str(&text);
        Ok(if keyword(&text).is_some() { Tok::EscapedKeyword } else { Tok::Ident })
    }

    /// After `\u`: `XXXX` or `{X…}`.
    fn unicode_escape(&mut self) -> Option<u32> {
        if self.peek(0) == b'{' {
            self.pos += 1;
            let mut v = 0u32;
            let mut any = false;
            while self.peek(0) != b'}' {
                v = v.checked_mul(16)?.checked_add((self.peek(0) as char).to_digit(16)?)?;
                any = true;
                self.pos += 1;
            }
            self.pos += 1;
            return if any && v <= 0x10ffff { Some(v) } else { None };
        }
        self.hex_digits(4)
    }
    fn hex_digits(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for i in 0..n {
            v = v * 16 + (self.peek(i) as char).to_digit(16)?;
        }
        self.pos += n;
        Some(v)
    }

    /// Consumes digits of a radix with `_` separators, appending them to `out`.
    fn digits(&mut self, radix: u32, out: &mut String) -> LexResult<()> {
        let mut last_sep = true;
        loop {
            let c = self.peek(0);
            if c == b'_' {
                if last_sep {
                    return err("Numeric separators are not allowed here", self.pos);
                }
                last_sep = true;
            } else if (c as char).is_digit(radix) {
                out.push(c as char);
                last_sep = false;
            } else {
                break;
            }
            self.pos += 1;
        }
        if last_sep && !out.is_empty() && self.bytes[self.pos - 1] == b'_' {
            return err("Numeric separators are not allowed at the end of numeric literals", self.pos);
        }
        Ok(())
    }

    fn number(&mut self, heap: &mut Heap, t: &mut Token) -> LexResult<Tok> {
        let start = self.pos;
        let radix = match (self.peek(0), self.peek(1) | 0x20) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        let mut text = String::new();
        let kind = if radix != 10 {
            self.pos += 2;
            self.digits(radix, &mut text)?;
            if text.is_empty() {
                return err("Invalid or unexpected token", start);
            }
            if self.peek(0) == b'n' {
                self.pos += 1;
                // Keep the radix prefix so the value can be parsed later.
                let prefix = ["0b", "0o", "0x"][(radix as usize / 8).min(2)];
                t.name = heap.intern_str(&format!("{prefix}{text}"));
                Tok::BigInt
            } else {
                t.num = parse_radix(&text, radix);
                Tok::Num
            }
        } else {
            if self.peek(0) == b'0' && (self.peek(1).is_ascii_digit() || self.peek(1) == b'_') {
                return err("Octal literals are not allowed; use the 0o prefix", start);
            }
            self.digits(10, &mut text)?;
            if self.peek(0) == b'n' {
                self.pos += 1;
                t.name = heap.intern_str(&text);
                Tok::BigInt
            } else {
                if self.peek(0) == b'.' {
                    self.pos += 1;
                    let mut frac = String::new();
                    if self.peek(0) != b'_' {
                        self.digits(10, &mut frac)?;
                    }
                    text.push('.');
                    text.push_str(&frac);
                }
                if self.peek(0) | 0x20 == b'e' {
                    let sign = matches!(self.peek(1), b'+' | b'-') as usize;
                    if !self.peek(1 + sign).is_ascii_digit() {
                        return err("Invalid or unexpected token", self.pos);
                    }
                    text.push('e');
                    if sign == 1 {
                        text.push(self.peek(1) as char);
                    }
                    self.pos += 1 + sign;
                    let mut exp = String::new();
                    self.digits(10, &mut exp)?;
                    text.push_str(&exp);
                }
                t.num = text.parse().unwrap_or(f64::NAN);
                Tok::Num
            }
        };
        let next = self.char_at(self.pos.min(self.src.len()));
        if next.is_some_and(|c| c == '$' || tb_unicode::is_id_continue(c as u32)) {
            return err("Identifier directly after number", self.pos);
        }
        Ok(kind)
    }

    /// Decodes one escape sequence after the backslash. `Ok(false)` means it was
    /// malformed (allowed in tagged templates only).
    fn escape(&mut self, out: &mut StrBuf) -> bool {
        let c = self.peek(0);
        self.pos += 1;
        match c {
            b'n' => out.push_unit(10),
            b't' => out.push_unit(9),
            b'r' => out.push_unit(13),
            b'b' => out.push_unit(8),
            b'f' => out.push_unit(12),
            b'v' => out.push_unit(11),
            b'0' if !self.peek(0).is_ascii_digit() => out.push_unit(0),
            b'0'..=b'9' => return false,
            b'x' => match self.hex_digits(2) {
                Some(v) => out.push_unit(v as u16),
                None => return false,
            },
            b'u' => match self.unicode_escape() {
                Some(v) => out.push_code_point(v),
                None => return false,
            },
            b'\r' => {
                if self.peek(0) == b'\n' {
                    self.pos += 1;
                }
            }
            b'\n' => {}
            _ => {
                self.pos -= 1;
                if let Some(ch) = self.char_at(self.pos) {
                    self.pos += ch.len_utf8();
                    if !matches!(ch, '\u{2028}' | '\u{2029}') {
                        out.push_code_point(ch as u32);
                    }
                }
            }
        }
        true
    }

    fn string(&mut self, heap: &mut Heap, quote: u8) -> LexResult<StrId> {
        let start = self.pos;
        self.pos += 1;
        // Fast path: plain ASCII without escapes.
        let body = self.pos;
        while self.pos < self.bytes.len() {
            let c = self.bytes[self.pos];
            if c == quote {
                let s = &self.src[body..self.pos];
                self.pos += 1;
                return Ok(heap.intern_str(s));
            }
            if c == b'\\' || c >= 0x80 || c == b'\n' || c == b'\r' {
                break;
            }
            self.pos += 1;
        }
        let mut out = StrBuf::new();
        out.push_str(&self.src[body..self.pos]);
        loop {
            match self.char_at(self.pos.min(self.src.len())) {
                None | Some('\n' | '\r') => return err("Unterminated string literal", start),
                Some(c) if c as u32 == quote as u32 => {
                    self.pos += 1;
                    let id = heap.str_from_buf(out);
                    return Ok(heap.intern(id));
                }
                Some('\\') => {
                    self.pos += 1;
                    let at = self.pos;
                    if at >= self.bytes.len() {
                        return err("Unterminated string literal", start);
                    }
                    if !self.escape(&mut out) {
                        return err("Invalid escape sequence", at - 1);
                    }
                }
                Some(c) => {
                    self.pos += c.len_utf8();
                    out.push_code_point(c as u32);
                }
            }
        }
    }

    /// Scans template characters up to `` ` `` or `${`, storing the result in
    /// `self.template`.
    pub fn template_part(&mut self, heap: &mut Heap) -> LexResult<()> {
        let start = self.pos;
        let (mut cooked, mut raw) = (StrBuf::new(), StrBuf::new());
        let mut valid = true;
        let last = loop {
            match self.char_at(self.pos.min(self.src.len())) {
                None => return err("Unterminated template literal", start.saturating_sub(1)),
                Some('`') => {
                    self.pos += 1;
                    break true;
                }
                Some('$') if self.peek(1) == b'{' => {
                    self.pos += 2;
                    break false;
                }
                Some('\\') => {
                    let at = self.pos;
                    self.pos += 1;
                    if self.pos >= self.bytes.len() {
                        return err("Unterminated template literal", start.saturating_sub(1));
                    }
                    valid &= self.escape(&mut cooked);
                    raw.push_str(&self.src[at..self.pos].replace("\r\n", "\n").replace('\r', "\n"));
                }
                Some('\r') => {
                    self.pos += 1;
                    if self.peek(0) == b'\n' {
                        self.pos += 1;
                    }
                    cooked.push_unit(10);
                    raw.push_unit(10);
                }
                Some(c) => {
                    self.pos += c.len_utf8();
                    cooked.push_code_point(c as u32);
                    raw.push_code_point(c as u32);
                }
            }
        };
        let cooked = if valid {
            let id = heap.str_from_buf(cooked);
            Some(heap.intern(id))
        } else {
            None
        };
        let raw = heap.str_from_buf(raw);
        self.template = (cooked, heap.intern(raw), last);
        Ok(())
    }

    /// Re-scans from a `/` token as a regular expression literal.
    pub fn regexp(&mut self, start: u32, heap: &mut Heap) -> LexResult<(StrId, StrId)> {
        self.pos = start as usize + 1;
        let body = self.pos;
        let mut in_class = false;
        loop {
            match self.char_at(self.pos.min(self.src.len())) {
                None | Some('\n' | '\r' | '\u{2028}' | '\u{2029}') => {
                    return err("Invalid regular expression: missing /", start as usize);
                }
                Some('\\') => {
                    self.pos += 1;
                    self.pos += self.char_at(self.pos.min(self.src.len())).map_or(0, |c| c.len_utf8());
                    continue;
                }
                Some('[') => in_class = true,
                Some(']') => in_class = false,
                Some('/') if !in_class => break,
                Some(_) => {}
            }
            self.pos += self.char_at(self.pos).map_or(1, |c| c.len_utf8());
        }
        let source = heap.intern_str(&self.src[body..self.pos]);
        self.pos += 1;
        let flags_at = self.pos;
        while self.peek(0).is_ascii_alphanumeric() {
            self.pos += 1;
        }
        let flags = heap.intern_str(&self.src[flags_at..self.pos]);
        Ok((source, flags))
    }
}

/// Value of digits in a power-of-two radix, correctly rounded.
pub fn parse_radix(digits: &str, radix: u32) -> f64 {
    let mut exact: u64 = 0;
    for (i, c) in digits.chars().enumerate() {
        let d = c.to_digit(radix).unwrap_or(0) as u64;
        match exact.checked_mul(radix as u64).and_then(|v| v.checked_add(d)) {
            Some(v) => exact = v,
            None => {
                // Too big for u64: continue via big-integer arithmetic.
                let big = crate::bigint::BigInt::parse_radix(digits, radix);
                debug_assert!(i > 0);
                return big.map_or(f64::NAN, |b| b.to_f64());
            }
        }
    }
    exact as f64
}
