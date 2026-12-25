use rob_ast::{
    Class, ConstructorParam, Decl, DeclKind, Enum, Field, File, Function, Import, Interface, Mode,
    Modifier, ModifierKind, Name, Param, Supertype, TypeParam, Variant,
};
use rob_lexer::Token;

use crate::{ParseErrorKind, Parser, Result};

impl Parser<'_> {
    /// `packageDecl? importDecl* topLevelDecl* EOF`
    pub(crate) fn file(&mut self) -> Result<File> {
        let package = if self.eat(&Token::Package) {
            let path = self.path("a package name")?;
            self.semicolon()?;
            Some(path)
        } else {
            None
        };
        let mut imports = Vec::new();
        while self.at(&Token::Import) {
            imports.push(self.import()?);
        }
        let mut declarations = Vec::new();
        while self.peek().is_some() {
            declarations.push(self.top_level()?);
        }
        Ok(File {
            package,
            imports,
            declarations,
        })
    }

    fn import(&mut self) -> Result<Import> {
        let start = self.span().start;
        self.expect(&Token::Import, "'import'")?;
        let mut path = vec![self.name("a package name")?];
        let mut wildcard = false;
        while !wildcard && self.eat(&Token::Dot) {
            if self.eat(&Token::Star) {
                wildcard = true;
            } else {
                path.push(self.name("a name or '*'")?);
            }
        }
        let alias = if !wildcard && self.eat(&Token::As) {
            Some(self.name("a name")?)
        } else {
            None
        };
        self.semicolon()?;
        let span = self.span_from(start);
        Ok(Import {
            path,
            wildcard,
            alias,
            span,
        })
    }

    fn top_level(&mut self) -> Result<Decl> {
        let start = self.span().start;
        let modifiers = self.modifiers()?;
        let kind = match self.peek() {
            Some(Token::Class) => self.class(false)?,
            Some(Token::Ident(word))
                if word == "data" && self.peek_at(1) == Some(&Token::Class) =>
            {
                self.pos += 1;
                self.class(true)?
            }
            Some(Token::Interface) => self.interface()?,
            Some(Token::Enum) => self.enumeration()?,
            Some(Token::Fun | Token::Async) => self.function(Mode::Read, false)?,
            Some(Token::Mut | Token::Move)
                if matches!(self.peek_at(1), Some(Token::Fun | Token::Async)) =>
            {
                return self.error(ParseErrorKind::ReceiverModeOutsideType, self.span());
            }
            Some(Token::Ident(_)) => {
                let field = self.field()?;
                if field.value.is_none() {
                    return self.error(ParseErrorKind::ConstantWithoutValue, field.name.span);
                }
                DeclKind::Field(field)
            }
            _ => return Err(self.expected("a class, interface, enum, function or constant")),
        };
        let span = self.span_from(start);
        Ok(Decl {
            modifiers,
            kind,
            span,
        })
    }

    fn modifiers(&mut self) -> Result<Vec<Modifier>> {
        let mut modifiers: Vec<Modifier> = Vec::new();
        loop {
            let kind = match self.peek() {
                Some(Token::Public) => ModifierKind::Public,
                Some(Token::Private) => ModifierKind::Private,
                Some(Token::Open) => ModifierKind::Open,
                Some(Token::Override) => ModifierKind::Override,
                Some(Token::Abstract) => ModifierKind::Abstract,
                Some(Token::Static) => ModifierKind::Static,
                _ => return Ok(modifiers),
            };
            let is_visibility = |kind| matches!(kind, ModifierKind::Public | ModifierKind::Private);
            let span = self.span();
            for previous in &modifiers {
                if previous.kind == kind || is_visibility(previous.kind) && is_visibility(kind) {
                    let kind = ParseErrorKind::ConflictingModifiers(previous.kind, kind);
                    return self.error(kind, span);
                }
            }
            self.pos += 1;
            modifiers.push(Modifier { kind, span });
        }
    }

    fn class(&mut self, is_data: bool) -> Result<DeclKind> {
        self.expect(&Token::Class, "'class'")?;
        let name = self.name("a class name")?;
        let type_params = self.type_params()?;
        if is_data && !self.at(&Token::LParen) {
            return Err(self.expected("'(' and the fields of the data class"));
        }
        let constructor = if self.eat(&Token::LParen) {
            if is_data && self.at(&Token::RParen) {
                return Err(self.expected("a field"));
            }
            Some(self.comma_list(&Token::RParen, "',' or ')'", |p| {
                let modifiers = p.modifiers()?;
                let mutable = p.eat(&Token::Mut);
                let (name, ty) = p.typed_name("a parameter name")?;
                let default = p.default_value()?;
                Ok(ConstructorParam {
                    modifiers,
                    mutable,
                    name,
                    ty,
                    default,
                })
            })?)
        } else {
            None
        };
        let mut supertypes = Vec::new();
        if self.eat(&Token::Colon) {
            loop {
                let ty = self.ty()?;
                let args = if self.at(&Token::LParen) {
                    Some(self.arguments()?)
                } else {
                    None
                };
                supertypes.push(Supertype { ty, args });
                if !self.eat(&Token::Comma) {
                    break;
                }
            }
        }
        let members = if self.eat(&Token::Semi) {
            Vec::new()
        } else {
            self.expect(&Token::LBrace, "'{' or ';'")?;
            self.members()?
        };
        Ok(DeclKind::Class(Class {
            is_data,
            name,
            type_params,
            constructor,
            supertypes,
            members,
        }))
    }

    fn interface(&mut self) -> Result<DeclKind> {
        self.expect(&Token::Interface, "'interface'")?;
        let name = self.name("an interface name")?;
        let type_params = self.type_params()?;
        let supertypes = self.supertypes()?;
        self.expect(&Token::LBrace, "'{'")?;
        let members = self.members()?;
        Ok(DeclKind::Interface(Interface {
            name,
            type_params,
            supertypes,
            members,
        }))
    }

    fn enumeration(&mut self) -> Result<DeclKind> {
        self.expect(&Token::Enum, "'enum'")?;
        let name = self.name("an enum name")?;
        let type_params = self.type_params()?;
        let supertypes = self.supertypes()?;
        self.expect(&Token::LBrace, "'{'")?;
        let mut variants = vec![self.variant()?];
        while self.eat(&Token::Comma) && matches!(self.peek(), Some(Token::Ident(_))) {
            variants.push(self.variant()?);
        }
        let members = if self.eat(&Token::Semi) {
            self.members()?
        } else {
            self.expect(&Token::RBrace, "',', ';' or '}'")?;
            Vec::new()
        };
        Ok(DeclKind::Enum(Enum {
            name,
            type_params,
            supertypes,
            variants,
            members,
        }))
    }

    fn variant(&mut self) -> Result<Variant> {
        let name = self.name("a variant name")?;
        let fields = if self.eat(&Token::LParen) {
            if self.at(&Token::RParen) {
                return Err(self.expected("a field"));
            }
            self.comma_list(&Token::RParen, "',' or ')'", |p| {
                p.typed_name("a field name")
            })?
        } else {
            Vec::new()
        };
        Ok(Variant { name, fields })
    }

    /// Members up to the closing brace, which is consumed.
    fn members(&mut self) -> Result<Vec<Decl>> {
        let mut members = Vec::new();
        while !self.eat(&Token::RBrace) {
            members.push(self.member_decl()?);
        }
        Ok(members)
    }

    fn member_decl(&mut self) -> Result<Decl> {
        let start = self.span().start;
        let modifiers = self.modifiers()?;
        let kind = match (self.peek(), self.peek_at(1)) {
            (Some(Token::Init), _) if modifiers.is_empty() => {
                self.pos += 1;
                DeclKind::Init(self.block()?)
            }
            (Some(Token::Fun | Token::Async), _)
            | (Some(Token::Mut | Token::Move), Some(Token::Fun | Token::Async)) => {
                let receiver = self.mode();
                self.function(receiver, true)?
            }
            (Some(Token::Ident(_) | Token::Mut), _) => DeclKind::Field(self.field()?),
            _ => return Err(self.expected("a field, a method or '}'")),
        };
        let span = self.span_from(start);
        Ok(Decl {
            modifiers,
            kind,
            span,
        })
    }

    /// `'mut'? IDENT ':' type ('=' expr)? ';'`
    fn field(&mut self) -> Result<Field> {
        let mutable = self.eat(&Token::Mut);
        let (name, ty) = self.typed_name("a field name")?;
        let value = self.default_value()?;
        self.semicolon()?;
        Ok(Field {
            mutable,
            name,
            ty,
            value,
        })
    }

    /// A function, after its modifiers and receiver mode.
    fn function(&mut self, receiver: Mode, is_method: bool) -> Result<DeclKind> {
        let is_async = self.eat(&Token::Async);
        self.expect(&Token::Fun, "'fun'")?;
        // A method is called after a dot, where keywords are allowed.
        let name = if is_method {
            self.member_name("a method name")?
        } else {
            self.name("a function name")?
        };
        let type_params = self.type_params()?;
        self.expect(&Token::LParen, "'('")?;
        let params = self.comma_list(&Token::RParen, "',' or ')'", |p| {
            let mode = p.mode();
            let (name, ty) = p.typed_name("a parameter name")?;
            let default = p.default_value()?;
            Ok(Param {
                mode,
                name,
                ty,
                default,
            })
        })?;
        let result = if self.eat(&Token::Colon) {
            Some(self.ty()?)
        } else {
            None
        };
        let throws = if self.eat(&Token::Throws) {
            Some(self.ty()?)
        } else {
            None
        };
        let body = if self.eat(&Token::Semi) {
            None
        } else if self.at(&Token::LBrace) {
            Some(self.block()?)
        } else {
            return Err(self.expected("'{' or ';'"));
        };
        Ok(DeclKind::Function(Function {
            receiver,
            is_async,
            name,
            type_params,
            params,
            result,
            throws,
            body,
        }))
    }

    /// `IDENT ':' type`
    pub(crate) fn typed_name(&mut self, expected: &'static str) -> Result<(Name, rob_ast::Type)> {
        let name = self.name(expected)?;
        self.expect(&Token::Colon, "':' and a type")?;
        Ok((name, self.ty()?))
    }

    /// `('=' expr)?`
    fn default_value(&mut self) -> Result<Option<rob_ast::Expr>> {
        if self.eat(&Token::Eq) {
            return Ok(Some(self.expr()?));
        }
        Ok(None)
    }

    /// `<T: A + B, U>`, or nothing.
    fn type_params(&mut self) -> Result<Vec<TypeParam>> {
        if !self.eat(&Token::Less) {
            return Ok(Vec::new());
        }
        if self.at(&Token::Greater) {
            return Err(self.expected("a type parameter"));
        }
        self.comma_list(&Token::Greater, "',' or '>'", |p| {
            let name = p.name("a type parameter")?;
            let mut bounds = Vec::new();
            if p.eat(&Token::Colon) {
                bounds.push(p.ty()?);
                while p.eat(&Token::Plus) {
                    bounds.push(p.ty()?);
                }
            }
            Ok(TypeParam { name, bounds })
        })
    }

    /// `':' type (',' type)*`, or nothing.
    fn supertypes(&mut self) -> Result<Vec<rob_ast::Type>> {
        let mut types = Vec::new();
        if self.eat(&Token::Colon) {
            types.push(self.ty()?);
            while self.eat(&Token::Comma) {
                types.push(self.ty()?);
            }
        }
        Ok(types)
    }
}
