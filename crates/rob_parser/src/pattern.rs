use rob_ast::{Name, Pattern, PatternKind};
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
            return Ok(Pattern { kind, span });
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

    /// `(IDENT '=')? pattern`
    fn field_pattern(&mut self) -> Result<(Option<Name>, Pattern)> {
        let name = self.argument_name()?;
        Ok((name, self.pattern()?))
    }
}
