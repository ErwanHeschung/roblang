use rob_ast::{Literal, Name, Pattern, PatternKind};
use rob_lexer::{StrPart, Token};

use crate::{ParseErrorKind, Parser, Result};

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
        if let Some(literal) = self.literal() {
            let kind = PatternKind::Literal(literal);
            return self.range_pattern(Pattern { kind, span });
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

    /// `literal ('..=' literal)?`, after the first literal
    fn range_pattern(&mut self, first: Pattern) -> Result<Pattern> {
        let is_value = |literal: &Literal| {
            matches!(
                literal,
                Literal::Int(_) | Literal::Float(_) | Literal::Char(_)
            )
        };
        let PatternKind::Literal(start) = &first.kind else {
            return Ok(first);
        };
        if !is_value(start) || !self.at(&Token::DotDotEq) && !self.at(&Token::DotDot) {
            return Ok(first);
        }
        if self.at(&Token::DotDot) {
            self.foreign_range_pattern();
        }
        self.pos += 1;
        let span = self.span();
        let end = match self.literal() {
            Some(end) if is_value(&end) => end,
            Some(_) => {
                self.pos -= 1;
                return Err(self.expected("a number or a character"));
            }
            None => return Err(self.expected("a number or a character")),
        };
        let is_empty = match (start, &end) {
            (Literal::Int(start), Literal::Int(end)) => start > end,
            (Literal::Float(start), Literal::Float(end)) => start > end,
            (Literal::Int(start), Literal::Float(end)) => *start as f64 > *end,
            (Literal::Float(start), Literal::Int(end)) => *start > *end as f64,
            (Literal::Char(start), Literal::Char(end)) => start > end,
            _ => false, // not the same type
        };
        let kind = PatternKind::Literal(end);
        let last = Pattern { kind, span };
        let span = self.span_from(first.span.start);
        if is_empty {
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
