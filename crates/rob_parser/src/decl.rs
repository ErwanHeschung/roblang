use rob_ast::{
    Alias, Class, ConstructorParam, Decl, DeclKind, Enum, Field, File, Function, Import, Interface,
    Mode, Modifier, ModifierKind, Name, Param, TypeParam, Variant,
};
use rob_lexer::{StrPart, Token};

use crate::{ParseErrorKind, Parser, Result};

impl Parser<'_> {
    /// `packageDecl? importDecl* topLevelDecl* EOF`
    pub(crate) fn file(&mut self) -> File {
        let mut package = None;
        if self.eat(&Token::Package) {
            package = self.recovering(|p| {
                let path = p.path("a package name")?;
                p.semicolon()?;
                Ok(path)
            });
        }
        let mut imports = Vec::new();
        let mut declarations = Vec::new();
        while self.peek().is_some() {
            if self.at(&Token::Import) {
                if !declarations.is_empty() {
                    self.report(ParseErrorKind::ImportAfterDeclaration, self.span());
                }
                imports.extend(self.recovering(Self::import));
            } else if let Some(declaration) = self.recovering(Self::top_level) {
                declarations.push(declaration);
            } else {
                self.eat(&Token::RBrace); // one too many
            }
        }
        File {
            package,
            imports,
            declarations,
        }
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
            Some(Token::Ident(word))
                if word == "test"
                    && modifiers.is_empty()
                    && matches!(self.peek_at(1), Some(Token::Str(_))) =>
            {
                self.pos += 1;
                self.test()?
            }
            Some(Token::Ident(word))
                if word == "type" && matches!(self.peek_at(1), Some(Token::Ident(_))) =>
            {
                self.pos += 1;
                self.alias()?
            }
            Some(Token::Interface) => self.interface()?,
            Some(Token::Enum) => self.enumeration()?,
            Some(Token::Fun | Token::Async) => self.function(Mode::Read, false)?,
            Some(Token::Mut | Token::Move)
                if matches!(self.peek_at(1), Some(Token::Fun | Token::Async)) =>
            {
                self.report(ParseErrorKind::ReceiverModeOutsideType, self.span());
                self.pos += 1;
                self.function(Mode::Read, false)?
            }
            Some(Token::Ident(_)) if self.foreign_function() => {
                self.function_after_fun(Mode::Read, false, false)?
            }
            Some(Token::Ident(_)) => {
                let field = self.field()?;
                if field.value.is_none() {
                    self.report(ParseErrorKind::ConstantWithoutValue, field.name.span);
                }
                DeclKind::Field(field)
            }
            _ if self.keyword_before_colon().is_some() => DeclKind::Field(self.field()?),
            _ => return Err(self.expected("a class, interface, enum, function or constant")),
        };
        self.useless_modifiers(&modifiers, &kind);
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
            if self.foreign_final() {
                continue;
            }
            let kind = match self.peek() {
                Some(Token::Public) => {
                    self.useless_public();
                    self.pos += 1;
                    continue;
                }
                Some(Token::Private) => ModifierKind::Private,
                Some(Token::Open) => ModifierKind::Open,
                Some(Token::Override) => ModifierKind::Override,
                Some(Token::Abstract) => ModifierKind::Abstract,
                Some(Token::Static) => ModifierKind::Static,
                Some(Token::Native) => ModifierKind::Native,
                _ => return Ok(modifiers),
            };
            let span = self.span();
            if modifiers.iter().any(|previous| previous.kind == kind) {
                self.report(ParseErrorKind::RepeatedModifier(kind), span);
            }
            self.pos += 1;
            modifiers.push(Modifier { kind, span });
        }
    }

    fn class(&mut self, is_data: bool) -> Result<DeclKind> {
        self.expect(&Token::Class, "'class'")?;
        let name = self.declared_name("a class name")?;
        let type_params = self.type_params()?;
        if is_data && !self.at(&Token::LParen) {
            return Err(self.expected("'(' and the fields of the data class"));
        }
        let parentheses = self.span().start;
        let has_header = self.at(&Token::LParen);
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
        match constructor.as_deref() {
            Some([]) => self.empty_header(parentheses),
            Some(params) if !is_data => self.class_header(&name.text, params, parentheses),
            _ => {}
        }
        let mut supertypes = Vec::new();
        while self.supertype_follows(supertypes.is_empty()) {
            let ty = self.ty()?;
            if self.at(&Token::LParen) {
                self.base_arguments(is_data)?;
            }
            supertypes.push(ty);
        }
        self.repeated_types(&supertypes.iter().collect::<Vec<_>>());
        let before = self.last_end();
        let braces = self.span().start;
        let members = if self.eat(&Token::Semi) {
            Vec::new()
        } else {
            self.expect(&Token::LBrace, "'{' or ';'")?;
            let is_empty = self.at(&Token::RBrace);
            // A class with the old parentheses already has an error.
            let own = (is_data || !has_header).then(|| name.text.clone());
            let outer = std::mem::replace(&mut self.class, own);
            let members = self.members();
            self.class = outer;
            if is_empty {
                self.empty_body(before, braces);
            }
            members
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

    /// What follows `type`: `Name<T> = type;`
    fn alias(&mut self) -> Result<DeclKind> {
        let name = self.name("a name")?;
        let type_params = self.type_params()?;
        self.expect(&Token::Eq, "'='")?;
        let ty = self.ty()?;
        self.semicolon()?;
        Ok(DeclKind::Alias(Alias {
            name,
            type_params,
            ty,
        }))
    }

    fn interface(&mut self) -> Result<DeclKind> {
        self.expect(&Token::Interface, "'interface'")?;
        let name = self.declared_name("an interface name")?;
        let type_params = self.type_params()?;
        let supertypes = self.supertypes()?;
        self.expect(&Token::LBrace, "'{'")?;
        let members = self.members();
        Ok(DeclKind::Interface(Interface {
            name,
            type_params,
            supertypes,
            members,
        }))
    }

    fn enumeration(&mut self) -> Result<DeclKind> {
        self.expect(&Token::Enum, "'enum'")?;
        let name = self.declared_name("an enum name")?;
        let type_params = self.type_params()?;
        let supertypes = self.supertypes()?;
        self.expect(&Token::LBrace, "'{'")?;
        let mut variants = Vec::new();
        let members = self.recovering(|p| {
            variants.push(p.variant()?);
            while p.eat(&Token::Comma) && matches!(p.peek(), Some(Token::Ident(_))) {
                variants.push(p.variant()?);
            }
            if p.eat(&Token::Semi) {
                return Ok(p.members());
            }
            p.expect(&Token::RBrace, "',', ';' or '}'")?;
            Ok(Vec::new())
        });
        // After an error in the variants, the members can still be read.
        let members = members.unwrap_or_else(|| self.members());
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
    fn members(&mut self) -> Vec<Decl> {
        let mut members = Vec::new();
        while !self.eat(&Token::RBrace) {
            if self.peek().is_none() {
                let error = self.expected("'}'");
                self.record(error);
                break;
            }
            members.extend(self.recovering(Self::member_decl).flatten());
        }
        members
    }

    /// A member, or `None` for a nested type, which is parsed but not allowed.
    pub(crate) fn member_decl(&mut self) -> Result<Option<Decl>> {
        let start = self.span().start;
        let modifiers = self.modifiers()?;
        if matches!(
            self.peek(),
            Some(Token::Class | Token::Interface | Token::Enum)
        ) {
            self.report(ParseErrorKind::NestedType, self.span());
            self.nested(Self::top_level)?;
            return Ok(None);
        }
        let kind = match (self.peek(), self.peek_at(1)) {
            (Some(Token::Ident(name)), Some(Token::LBrace)) if name == "init" => {
                self.init_block()?;
                return Ok(None);
            }
            (Some(Token::Ident(name)), Some(Token::LParen))
                if self.class.as_ref() == Some(name) =>
            {
                self.constructor()?
            }
            (Some(Token::Fun | Token::Async), _)
            | (Some(Token::Mut | Token::Move), Some(Token::Fun | Token::Async)) => {
                let receiver = self.mode();
                self.function(receiver, true)?
            }
            (Some(Token::Ident(_)), _) if self.foreign_function() => {
                self.function_after_fun(Mode::Read, false, true)?
            }
            (Some(Token::Ident(_) | Token::Mut), _) => DeclKind::Field(self.field()?),
            _ if self.keyword_before_colon().is_some() => DeclKind::Field(self.field()?),
            _ => return Err(self.expected("a field, a method or '}'")),
        };
        let span = self.span_from(start);
        Ok(Some(Decl {
            modifiers,
            kind,
            span,
        }))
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
    /// `"name" { ... }`, after `test`.
    fn test(&mut self) -> Result<DeclKind> {
        let span = self.span();
        let text = match self.peek() {
            Some(Token::Str(parts)) => match parts.as_slice() {
                [] => return Err(self.expected("the name of the test")),
                [StrPart::Text(text)] if text.trim().is_empty() => {
                    return Err(self.expected("the name of the test"));
                }
                [StrPart::Text(text)] => text.clone(),
                _ => return Err(self.expected("a name without '${...}' for the test")),
            },
            _ => return Err(self.expected("the name of the test")),
        };
        self.pos += 1;
        // It is written on one line.
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let body = self.block()?;
        Ok(DeclKind::Function(Function {
            receiver: Mode::Read,
            is_async: false,
            is_test: true,
            name: Name {
                text: format!("test \"{text}\""),
                span,
            },
            type_params: Vec::new(),
            params: Vec::new(),
            result: None,
            yields: false,
            throws: None,
            bounds: Vec::new(),
            body: Some(body),
        }))
    }

    /// `User(name: String) { ... }`, in the class `User`.
    fn constructor(&mut self) -> Result<DeclKind> {
        let name = self.name("the name of the class")?;
        self.expect(&Token::LParen, "'('")?;
        let params = self.comma_list(&Token::RParen, "',' or ')'", |p| {
            let marker = p.span();
            if p.mode() != Mode::Read {
                p.constructor_mode(marker);
            }
            let (name, ty) = p.typed_name("a parameter name")?;
            let default = p.default_value()?;
            Ok(Param {
                mode: Mode::Move,
                name,
                ty,
                default,
            })
        })?;
        let body = match self.eat(&Token::Semi) {
            true => None,
            false if self.at(&Token::LBrace) => Some(self.block()?),
            false => return Err(self.expected("'{'")),
        };
        Ok(DeclKind::Constructor(Function {
            receiver: Mode::Read,
            is_async: false,
            is_test: false,
            name,
            type_params: Vec::new(),
            params,
            result: None,
            yields: false,
            throws: None,
            bounds: Vec::new(),
            body,
        }))
    }

    fn function(&mut self, receiver: Mode, is_method: bool) -> Result<DeclKind> {
        let is_async = self.eat(&Token::Async);
        self.expect(&Token::Fun, "'fun'")?;
        self.function_after_fun(receiver, is_async, is_method)
    }

    fn function_after_fun(
        &mut self,
        receiver: Mode,
        is_async: bool,
        is_method: bool,
    ) -> Result<DeclKind> {
        // `void f()` has its own fix.
        let word = self.tokens[self.pos - 1].span;
        let words = ["fun", "fn", "def", "func", "function"];
        let has_fun = words.contains(&&self.source[word.start..word.end]);
        // A method is called after a dot, where keywords are allowed.
        let name = if is_method {
            self.member_name("a method name")?
        } else {
            self.declared_name("a function name")?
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
        let mut yields = false;
        let result = if self.eat(&Token::Colon) || self.foreign_result_arrow() {
            yields = self.eat(&Token::Yields);
            Some(self.ty()?)
        } else {
            if has_fun {
                self.missing_result(name.span);
            }
            None
        };
        let throws = if self.eat(&Token::Throws) {
            Some(self.ty()?)
        } else {
            None
        };
        let before = self.last_end();
        let bounds = self.where_clause()?;
        let body = if self.eat(&Token::Semi) {
            None
        } else if self.at(&Token::LBrace) {
            let element = result.clone().filter(|_| yields);
            let outer = std::mem::replace(&mut self.yields, element);
            let body = self.block();
            self.yields = outer;
            Some(body?)
        } else {
            return Err(self.expected("'{' or ';'"));
        };
        let function = Function {
            receiver,
            is_async,
            is_test: false,
            name,
            type_params,
            params,
            result,
            yields,
            throws,
            bounds,
            body,
        };
        self.useless_where(&function, before);
        Ok(DeclKind::Function(function))
    }

    /// The name of a declaration, after its first word.
    fn declared_name(&mut self, expected: &'static str) -> Result<Name> {
        match self.is_keyword(self.pos) && !self.at_line_start() {
            true => Ok(self.keyword_name(self.pos, expected)),
            false => self.name(expected),
        }
    }

    /// Reports a keyword, then reads it as a name.
    fn keyword_name(&mut self, index: usize, expected: &'static str) -> Name {
        let span = self.tokens[index].span;
        self.report(self.keyword_as_name(index, expected), span);
        self.pos = index + 1;
        let text = self.source[span.start..span.end].to_owned();
        Name { text, span }
    }

    /// `IDENT ':' type`
    pub(crate) fn typed_name(&mut self, expected: &'static str) -> Result<(Name, rob_ast::Type)> {
        self.foreign_final();
        if self.peek_at(1) != Some(&Token::Colon) {
            let next = [
                Token::Comma,
                Token::RParen,
                Token::Eq,
                Token::Semi,
                Token::In,
                Token::Colon,
            ];
            if let Some((ty, name)) = self.type_before_name(&next) {
                return Ok((name, ty));
            }
        }
        let name = match self.keyword_before_colon() {
            Some(index) => self.keyword_name(index, expected),
            None => self.name(expected)?,
        };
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
            let bounds = if p.eat(&Token::Colon) {
                p.bounds()?
            } else {
                Vec::new()
            };
            Ok(TypeParam { name, bounds })
        })
    }

    /// `A + B`
    fn bounds(&mut self) -> Result<Vec<rob_ast::Type>> {
        let mut bounds = vec![self.ty()?];
        while self.eat(&Token::Plus) {
            bounds.push(self.ty()?);
        }
        self.repeated_types(&bounds.iter().collect::<Vec<_>>());
        Ok(bounds)
    }

    /// `where T: A + B, U: C`. `where` is only a keyword here.
    fn where_clause(&mut self) -> Result<Vec<TypeParam>> {
        let mut clause = Vec::new();
        if !matches!(self.peek(), Some(Token::Ident(word)) if word == "where") {
            return Ok(clause);
        }
        loop {
            self.pos += 1; // `where`, then each comma
            let name = self.name("a type parameter")?;
            self.expect(&Token::Colon, "':' and an interface")?;
            let bounds = self.bounds()?;
            clause.push(TypeParam { name, bounds });
            if !self.at(&Token::Comma) {
                return Ok(clause);
            }
        }
    }

    /// `':' type (',' type)*`, or nothing.
    fn supertypes(&mut self) -> Result<Vec<rob_ast::Type>> {
        let mut types = Vec::new();
        while self.supertype_follows(types.is_empty()) {
            types.push(self.ty()?);
        }
        self.repeated_types(&types.iter().collect::<Vec<_>>());
        Ok(types)
    }

    /// Reads the `:` before the first supertype, or the `,` before the others.
    fn supertype_follows(&mut self, is_first: bool) -> bool {
        let separator = if is_first { Token::Colon } else { Token::Comma };
        self.eat(&separator) || self.foreign_supertypes(is_first)
    }
}
