//! Names for the parts of a tuple, in a loop or in a variable.
//!
//! `(a: A, b: B) = value;` means `t: (A, B) = value; a: A = t.0; b: B = t.1;`, and nobody can write
//! the name of `t`. In a loop, these variables are the first ones of its body.

use rob_ast::{Expr, ExprKind, Mode, Name, Stmt, StmtKind, Type, TypeKind, TUPLE_NAME};
use rob_lexer::Token;
use rob_span::Span;

use crate::{Parser, Result};

/// `name: T`, or `_`.
struct Part {
    mutable: bool,
    name: Option<Name>,
    ty: Type,
    span: Span,
}

pub(crate) struct Parts {
    pub name: Name,
    pub ty: Type,
    parts: Vec<Part>,
}

impl Parts {
    /// The variables of the parts. In a loop that does not take its elements, they are views.
    pub fn variables(self, mode: Option<Mode>) -> Vec<Stmt> {
        let tuple = &self.name;
        let parts = self.parts.into_iter().enumerate();
        let named = parts.filter_map(|(index, part)| {
            part.name
                .map(|name| (index, name, part.mutable, part.ty.span, part.span))
        });
        named
            .map(|(index, name, mutable, ty, span)| {
                let inferred = Type {
                    kind: TypeKind::Inferred,
                    span: ty,
                };
                let kind = match mode {
                    None | Some(Mode::Move) => TypeKind::Inferred,
                    Some(mode) => TypeKind::View {
                        mutable: mode == Mode::Mut,
                        sources: Vec::new(),
                        inner: Box::new(inferred),
                    },
                };
                // Each expression has its own position.
                let object = Expr {
                    kind: ExprKind::Ident(tuple.text.clone()),
                    span: Span::new(name.span.end, ty.start),
                };
                let value = Expr {
                    kind: ExprKind::TupleIndex {
                        tuple: Box::new(object),
                        index: index as u64,
                    },
                    span,
                };
                let kind = StmtKind::Let {
                    mutable: mutable || mode == Some(Mode::Mut),
                    name,
                    ty: Type { kind, span: ty },
                    value: Some(value),
                };
                Stmt { kind, span }
            })
            .collect()
    }
}

impl Parser<'_> {
    /// `(name: T, _) =`, and not a value in parentheses.
    pub(crate) fn at_parts(&self) -> bool {
        let is_name = match (self.peek_at(1), self.peek_at(2)) {
            (Some(Token::Underscore | Token::Mut), _) => true,
            (Some(Token::Ident(_)), Some(Token::Colon | Token::Comma)) => true,
            _ => false,
        };
        let end = || self.closing_paren(self.pos);
        self.at(&Token::LParen)
            && is_name
            && end().is_some_and(|end| {
                self.tokens.get(end + 1).map(|token| &token.token) == Some(&Token::Eq)
            })
    }

    /// `'(' part (',' part)+ ')'`
    pub(crate) fn parts(&mut self, in_loop: bool) -> Result<Parts> {
        let start = self.span().start;
        self.expect(&Token::LParen, "'('")?;
        let mut parts = vec![self.part(in_loop)?];
        self.expect(&Token::Comma, "',' and another part")?;
        parts.extend(self.comma_list(&Token::RParen, "',' or ')'", |p| p.part(in_loop))?);
        if parts.len() < 2 {
            self.pos -= 1;
            return Err(self.expected("a variable name"));
        }
        let span = self.span_from(start);
        let types = parts.iter().map(|part| part.ty.clone()).collect();
        Ok(Parts {
            name: Name {
                text: TUPLE_NAME.to_owned(),
                span,
            },
            ty: Type {
                kind: TypeKind::Tuple(types),
                span,
            },
            parts,
        })
    }

    /// `'_' | 'mut'? IDENT ':' type`
    fn part(&mut self, in_loop: bool) -> Result<Part> {
        let span = self.span();
        if self.eat(&Token::Underscore) {
            let end = self.last_end();
            if self.eat(&Token::Colon) {
                self.ty()?;
                let extra = Span::new(end, self.last_end());
                let edits = vec![rob_diagnostics::Edit::delete(extra)];
                self.spelling(
                    extra,
                    "a part without a name has no type",
                    "write '_'",
                    edits,
                );
            }
            return Ok(Part {
                mutable: false,
                name: None,
                ty: Type {
                    kind: TypeKind::Inferred,
                    span,
                },
                span,
            });
        }
        let mutable = !in_loop && self.eat(&Token::Mut);
        let start = self.span().start;
        let (name, ty) = self.typed_name("a variable name")?;
        Ok(Part {
            mutable,
            name: Some(name),
            ty,
            span: self.span_from(start),
        })
    }
}
