use rob_ast::{Mode, Name, Type, TypeKind};
use rob_lexer::Token;

use crate::{Parser, Result};

impl Parser<'_> {
    pub(crate) fn ty(&mut self) -> Result<Type> {
        self.nested(Self::ty_inner)
    }

    fn ty_inner(&mut self) -> Result<Type> {
        self.foreign_reference_type();
        let start = self.span().start;
        let mut ty = if self.eat(&Token::Shared) {
            let inner = Box::new(self.base_type()?);
            self.type_node(TypeKind::Shared(inner), start)
        } else if self.eat(&Token::Weak) {
            let inner = Box::new(self.base_type()?);
            self.type_node(TypeKind::Weak(inner), start)
        } else if self.at(&Token::View) || self.at_mut_view() {
            let mutable = self.eat(&Token::Mut);
            self.pos += 1;
            let sources = if self.at_view_sources() {
                self.pos += 1;
                self.comma_list(&Token::RParen, "',' or ')'", Self::view_source)?
            } else {
                Vec::new()
            };
            let inner = Box::new(self.base_type()?);
            let kind = TypeKind::View {
                mutable,
                sources,
                inner,
            };
            self.type_node(kind, start)
        } else {
            self.base_type()?
        };
        self.foreign_array(start);
        while self.eat(&Token::Question) {
            ty = self.type_node(TypeKind::Optional(Box::new(ty)), start);
        }
        Ok(ty)
    }

    /// A parameter, or `this`.
    fn view_source(&mut self) -> Result<Name> {
        let span = self.span();
        if self.eat(&Token::This) {
            let text = "this".to_owned();
            return Ok(Name { text, span });
        }
        self.name("a parameter name")
    }

    fn at_mut_view(&self) -> bool {
        self.at(&Token::Mut) && self.peek_at(1) == Some(&Token::View)
    }

    /// Whether this is `(a, b) T` after `view`, as opposed to a type such as `(A, B)`.
    fn at_view_sources(&self) -> bool {
        let mut next = 0;
        let mut separator = &Token::LParen;
        while self.peek_at(next) == Some(separator) {
            if !matches!(self.peek_at(next + 1), Some(Token::Ident(_) | Token::This)) {
                return false;
            }
            next += 2;
            separator = &Token::Comma;
        }
        next > 0
            && self.peek_at(next) == Some(&Token::RParen)
            && matches!(
                self.peek_at(next + 1),
                Some(Token::Ident(_) | Token::LParen)
            )
    }

    fn type_node(&self, kind: TypeKind, start: usize) -> Type {
        let span = self.span_from(start);
        Type { kind, span }
    }

    /// A type without a qualifier or `?`.
    fn base_type(&mut self) -> Result<Type> {
        let start = self.span().start;
        if !self.eat(&Token::LParen) {
            let path = self.path("a type")?;
            let args = if self.at(&Token::Less) {
                self.type_args()?
            } else {
                Vec::new()
            };
            return Ok(self.type_node(TypeKind::Named { path, args }, start));
        }
        let mut params = self.comma_list(&Token::RParen, "',' or ')'", |p| {
            let mode = p.mode();
            Ok((mode, p.ty()?))
        })?;
        let has_mode = params.iter().any(|(mode, _)| *mode != Mode::Read);
        if params.is_empty() || has_mode || self.at(&Token::Arrow) {
            self.expect(&Token::Arrow, "'->'")?;
            let result = Box::new(self.ty()?);
            let throws = match self.eat(&Token::Throws) {
                true => Some(Box::new(self.ty()?)),
                false => None,
            };
            let kind = TypeKind::Function {
                params,
                result,
                throws,
            };
            return Ok(self.type_node(kind, start));
        }
        if params.len() == 1 {
            return Ok(params.remove(0).1);
        }
        let items = params.into_iter().map(|(_, ty)| ty).collect();
        Ok(self.type_node(TypeKind::Tuple(items), start))
    }

    /// `<T, U>`
    pub(crate) fn type_args(&mut self) -> Result<Vec<Type>> {
        self.expect(&Token::Less, "'<'")?;
        if self.at(&Token::Greater) {
            return Err(self.expected("a type"));
        }
        self.comma_list(&Token::Greater, "',' or '>'", Self::type_arg)
    }

    /// A type, or the size of an array.
    fn type_arg(&mut self) -> Result<Type> {
        let start = self.span().start;
        let Some(Token::Int(size)) = self.peek() else {
            return self.ty();
        };
        let kind = TypeKind::Size(*size);
        self.pos += 1;
        Ok(self.type_node(kind, start))
    }

    /// An optional `mut` or `move`.
    pub(crate) fn mode(&mut self) -> Mode {
        if self.eat(&Token::Mut) {
            Mode::Mut
        } else if self.eat(&Token::Move) {
            Mode::Move
        } else {
            Mode::Read
        }
    }
}
