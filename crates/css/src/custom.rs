//! Custom properties with a type, as declared by `@property`.

use crate::color;
use crate::length::{self, Context, Length};
use crate::tokens::{Parser, Token};
use crate::types::{Css, paint::Image, paint::Transforms, to_text};
use std::rc::Rc;
use tb_dom::Atom;
use tb_gfx::Color;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Length,
    Number,
    Percentage,
    LengthPercentage,
    Color,
    Image,
    Integer,
    Angle,
    Time,
    CustomIdent,
    String,
    Url,
    Transforms,
    Word(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repeat {
    Once,
    Spaces,
    Commas,
}

/// What values a property accepts.
#[derive(Clone, Debug, PartialEq)]
pub struct Syntax {
    /// Empty for anything.
    kinds: Vec<(Kind, Repeat)>,
}

#[derive(Clone, Debug)]
pub struct Registration {
    pub name: Atom,
    pub syntax: Syntax,
    pub inherits: bool,
    pub initial: Option<Rc<str>>,
}

impl Syntax {
    pub fn parse(s: &str) -> Option<Syntax> {
        if s.trim() == "*" {
            return Some(Syntax { kinds: Vec::new() });
        }
        let kinds = s.split('|').map(|part| {
            let part = part.trim();
            let (part, repeat) = match part.strip_suffix('+') {
                Some(p) => (p, Repeat::Spaces),
                None => part.strip_suffix('#').map_or((part, Repeat::Once), |p| (p, Repeat::Commas)),
            };
            let kind = match part {
                "<length>" => Kind::Length,
                "<number>" => Kind::Number,
                "<percentage>" => Kind::Percentage,
                "<length-percentage>" => Kind::LengthPercentage,
                "<color>" => Kind::Color,
                "<image>" => Kind::Image,
                "<url>" => Kind::Url,
                "<integer>" => Kind::Integer,
                "<angle>" => Kind::Angle,
                "<time>" => Kind::Time,
                "<custom-ident>" => Kind::CustomIdent,
                "<string>" => Kind::String,
                "<transform-function>" | "<transform-list>" => Kind::Transforms,
                w if !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') => {
                    Kind::Word(w.into())
                }
                _ => return None,
            };
            Some((kind, repeat))
        });
        kinds.collect::<Option<Vec<_>>>().map(|kinds| Syntax { kinds })
    }

    /// Whether values can only be exchanged as a whole.
    pub fn is_any(&self) -> bool {
        self.kinds.is_empty()
    }

    pub fn accepts(&self, text: &str) -> bool {
        self.is_any() || self.read(text, &mut |_, _| Some(String::new())).is_some()
    }

    /// Reads a value and hands on each component.
    fn read(&self, text: &str, f: &mut dyn FnMut(&Kind, &mut Parser) -> Option<String>) -> Option<String> {
        self.kinds.iter().find_map(|(kind, repeat)| {
            let mut p = Parser::new(text);
            let mut out = Vec::new();
            loop {
                let before = p;
                skip_one(kind, &mut p)?;
                out.push(f(kind, &mut { before })?);
                let more = match repeat {
                    Repeat::Once => false,
                    Repeat::Spaces => !p.at_end(),
                    Repeat::Commas => p.comma(),
                };
                if !more {
                    break;
                }
            }
            p.at_end().then(|| out.join(if *repeat == Repeat::Commas { ", " } else { " " }))
        })
    }

    /// The computed form of a value, in which lengths are pixels.
    pub fn computed(&self, text: &str, cx: &Context) -> Option<String> {
        self.read(text, &mut |kind, p| {
            let start = p.position();
            Some(match kind {
                Kind::Length => to_text(&length::length(p)?.computed(cx)),
                Kind::LengthPercentage => to_text(&length::length_percentage(p)?.computed(cx)),
                Kind::Color => to_text(&color::parse(p)?.computed(cx)),
                Kind::Number => to_text(&length::number(p)?),
                Kind::Integer => to_text(&length::integer(p)?),
                Kind::Percentage => to_text(&length::percentage(p)?) + "%",
                Kind::Angle => to_text(&length::angle(p)?) + "deg",
                Kind::Time => to_text(&length::time(p)?) + "s",
                k => {
                    skip_one(k, p)?;
                    p.since(start).trim().to_string()
                }
            })
        })
    }

    /// A value between two computed ones.
    pub fn mix(&self, a: &str, b: &str, t: f32) -> Option<String> {
        let mut parts = Vec::new();
        self.read(a, &mut |k, p| {
            parts.push((k.clone(), component(k, p)?));
            Some(String::new())
        })?;
        let mut others = Vec::new();
        self.read(b, &mut |k, p| {
            others.push((k.clone(), component(k, p)?));
            Some(String::new())
        })?;
        if parts.len() != others.len() {
            return None;
        }
        let commas = self.kinds.iter().any(|k| k.1 == Repeat::Commas && Some(&k.0) == parts.first().map(|p| &p.0));
        let mixed = parts.iter().zip(&others).map(|((k, a), (l, b))| {
            let unit = match k {
                Kind::Angle => "deg",
                Kind::Time => "s",
                Kind::Percentage => "%",
                _ => "",
            };
            (k == l).then_some(())?;
            Some(match (a, b) {
                (Component::Length(a), Component::Length(b)) => to_text(&a.mix(b, t)),
                (Component::Color(a), Component::Color(b)) => to_text(&a.mix(b, t, Color::BLACK)),
                (Component::Number(a), Component::Number(b)) if *k == Kind::Integer => {
                    to_text(&(a + (b - a) * t + 0.5).floor())
                }
                (Component::Number(a), Component::Number(b)) => to_text(&(a + (b - a) * t)) + unit,
                (Component::Transforms(a), Component::Transforms(b)) => to_text(&a.mix(b, t, Color::BLACK)?),
                _ => return None,
            })
        });
        mixed.collect::<Option<Vec<_>>>().map(|l| l.join(if commas { ", " } else { " " }))
    }
}

enum Component {
    Length(Length),
    Number(f32),
    Color(color::CssColor),
    Transforms(Transforms),
}

fn component(kind: &Kind, p: &mut Parser) -> Option<Component> {
    Some(match kind {
        Kind::Length | Kind::LengthPercentage => Component::Length(length::length_percentage(p)?),
        Kind::Number | Kind::Integer => Component::Number(length::number(p)?),
        Kind::Percentage => Component::Number(length::percentage(p)?),
        Kind::Angle => Component::Number(length::angle(p)?),
        Kind::Time => Component::Number(length::time(p)?),
        Kind::Color => Component::Color(color::parse(p)?),
        Kind::Transforms => Component::Transforms(Transforms::parse(p)?),
        _ => return None,
    })
}

fn skip_one(kind: &Kind, p: &mut Parser) -> Option<()> {
    let known = match kind {
        Kind::Length => length::length(p).is_some(),
        Kind::Number => length::number(p).is_some(),
        Kind::Integer => length::integer(p).is_some(),
        Kind::Percentage => length::percentage(p).is_some(),
        Kind::LengthPercentage => length::length_percentage(p).is_some(),
        Kind::Color => color::parse(p).is_some(),
        Kind::Image => Image::parse(p).is_some_and(|i| i != Image::None),
        Kind::Url => matches!(Image::parse(p), Some(Image::Url(_))),
        Kind::Angle => length::angle(p).is_some(),
        Kind::Time => length::time(p).is_some(),
        Kind::Transforms => Transforms::parse(p).is_some(),
        Kind::String => p.string_token().is_some(),
        Kind::CustomIdent => p.ident().is_some(),
        Kind::Word(w) => matches!(p.next(), Token::Ident(i) if i == **w),
    };
    known.then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax() {
        let s = |t: &str| Syntax::parse(t).unwrap();
        assert!(s("*").accepts("anything {}") && s("<number>").accepts("1.5") && !s("<number>").accepts("1px"));
        assert!(s("<length>+").accepts("1px 2em") && !s("<length>#").accepts("1px 2em"));
        assert!(s("small | <color>").accepts("red") && s("small | big").accepts("big"));
        assert!(Syntax::parse("<foo>").is_none());
        assert_eq!(s("<number>").mix("0", "10", 0.25).as_deref(), Some("2.5"));
        assert_eq!(s("<angle>").mix("0deg", "1turn", 0.5).as_deref(), Some("180deg"));
        assert_eq!(s("<length>#").mix("0px, 1px", "10px, 2px", 0.5).as_deref(), Some("5px, 1.5px"));
        assert_eq!(s("<custom-ident>").mix("a", "b", 0.5), None);
    }
}
