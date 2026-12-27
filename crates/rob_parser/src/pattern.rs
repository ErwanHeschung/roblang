use rob_ast::{Literal, Name, Pattern, PatternKind};
use rob_lexer::{StrPart, Token};

use crate::{ParseErrorKind, Parser, Result};

/// The start or the end of a range.
enum End {
    Int(i128),
    Float(f64),
    Char(char),
}

impl End {
    fn of(pattern: &Pattern) -> Option<Self> {
        Some(match &pattern.kind {
            PatternKind::Literal(Literal::Int(value)) => Self::Int(i128::from(*value)),
            PatternKind::Negative(Literal::Int(value)) => Self::Int(-i128::from(*value)),
            PatternKind::Literal(Literal::Float(value)) => Self::Float(*value),
            PatternKind::Negative(Literal::Float(value)) => Self::Float(-value),
            PatternKind::Literal(Literal::Char(value)) => Self::Char(*value),
            _ => return None,
        })
    }

    fn is_after(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a > b,
            (Self::Float(a), Self::Float(b)) => a > b,
            (Self::Int(a), Self::Float(b)) => *a as f64 > *b,
            (Self::Float(a), Self::Int(b)) => *a > *b as f64,
            (Self::Char(a), Self::Char(b)) => a > b,
            _ => false, // not the same type
        }
    }
}

impl Parser<'_> {
    pub(crate) fn pattern(&mut self) -> Result<Pattern> {
        let first = self.nested(Self::one_pattern)?;
        if !self.at(&Token::Pipe) {
            return Ok(first);
        }
        let start = first.span.start;
        let mut items = vec![first];
        while self.eat(&Token::Pipe) {
            items.push(self.nested(Self::one_pattern)?);
        }
        let span = self.span_from(start);
        let kind = PatternKind::Or(items);
        Ok(Pattern { kind, span })
    }

    fn one_pattern(&mut self) -> Result<Pattern> {
        let span = self.span();
        if let Some(first) = self.literal_pattern() {
            return self.range_pattern(first);
        }
        if let Some(name) = self.foreign_null() {
            let kind = PatternKind::Name(name);
            return Ok(Pattern { kind, span });
        }
        let kind = match self.peek() {
            Some(Token::Underscore) => {
                self.pos += 1;
                PatternKind::Wildcard
            }
            Some(Token::Str(parts)) => {
                self.pos += 1;
                match parts.as_slice() {
                    [] => PatternKind::Str(String::new()),
                    [StrPart::Text(text)] => PatternKind::Str(text.clone()),
                    _ => {
                        self.report(ParseErrorKind::InterpolatedPattern, span);
                        PatternKind::Wildcard
                    }
                }
            }
            Some(Token::LParen) => {
                self.pos += 1;
                let first = self.pattern()?;
                self.expect(&Token::Comma, "',' in a tuple pattern")?;
                let mut items = vec![first];
                items.extend(self.comma_list(&Token::RParen, "',' or ')'", Self::pattern)?);
                if items.len() < 2 {
                    self.pos -= 1;
                    return Err(self.expected("a pattern"));
                }
                PatternKind::Tuple(items)
            }
            Some(Token::Ident(_)) => {
                let mut path = self.path("a pattern")?;
                if self.eat(&Token::LParen) {
                    if self.at(&Token::RParen) {
                        return Err(self.expected("a pattern"));
                    }
                    let fields =
                        self.comma_list(&Token::RParen, "',' or ')'", Self::field_pattern)?;
                    PatternKind::Variant { path, fields }
                } else if path.len() == 1 {
                    PatternKind::Name(path.remove(0))
                } else {
                    let fields = Vec::new();
                    PatternKind::Variant { path, fields }
                }
            }
            _ => return Err(self.expected("a pattern")),
        };
        let span = self.span_from(span.start);
        Ok(Pattern { kind, span })
    }

    /// `literal` or `'-' NUMBER`
    fn literal_pattern(&mut self) -> Option<Pattern> {
        let start = self.span().start;
        let is_negative = self.at(&Token::Minus)
            && matches!(self.peek_at(1), Some(Token::Int(_) | Token::Float(_)));
        self.pos += usize::from(is_negative);
        let literal = self.literal()?;
        let kind = match is_negative {
            true => PatternKind::Negative(literal),
            false => PatternKind::Literal(literal),
        };
        let span = self.span_from(start);
        Some(Pattern { kind, span })
    }

    /// `literal ('..=' literal)?`, after the first literal
    fn range_pattern(&mut self, first: Pattern) -> Result<Pattern> {
        let Some(start) = End::of(&first) else {
            return Ok(first);
        };
        if !self.at(&Token::DotDotEq) && !self.at(&Token::DotDot) {
            return Ok(first);
        }
        if self.at(&Token::DotDot) {
            self.foreign_range_pattern();
        }
        self.pos += 1;
        let position = self.pos;
        let last = self.literal_pattern();
        let Some((last, end)) = last.and_then(|last| End::of(&last).map(|end| (last, end))) else {
            self.pos = position;
            return Err(self.expected("a number or a character"));
        };
        let span = self.span_from(first.span.start);
        if start.is_after(&end) {
            self.report(ParseErrorKind::EmptyRange, span);
        }
        let kind = PatternKind::Range(Box::new(first), Box::new(last));
        Ok(Pattern { kind, span })
    }

    /// `(IDENT '=')? pattern`
    fn field_pattern(&mut self) -> Result<(Option<Name>, Pattern)> {
        let name = self.argument_name()?;
        Ok((name, self.pattern()?))
    }
}
