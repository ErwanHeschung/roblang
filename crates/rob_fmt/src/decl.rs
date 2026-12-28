use rob_ast::{
    Block, Class, ConstructorParam, Decl, DeclKind, Enum, Field, File, Function, Modifier, Param,
    Type, TypeParam,
};
use rob_lexer::Token;

use crate::builder::Builder;

impl<'a> Builder<'a> {
    pub fn file(&mut self, file: &'a File) {
        self.comments();
        if file.package.is_some() {
            self.line_of_names();
            self.empty_line();
        }
        let count = file.imports.len();
        for index in 0..count {
            if index > 0 {
                self.new_line();
            }
            self.line_of_names();
        }
        if count > 0 {
            self.empty_line();
        }
        for (index, declaration) in file.declarations.iter().enumerate() {
            if index > 0 {
                self.new_line();
            }
            self.declaration(declaration);
        }
        self.last_comments();
    }

    /// `package a.b;` or `import a.b.C as D;`
    fn line_of_names(&mut self) {
        self.comments();
        self.token_and_space();
        while !self.at(&Token::Semi) {
            if self.at(&Token::As) {
                self.text(" ");
                self.token_and_space();
            } else {
                self.token();
            }
        }
        self.token();
    }

    fn modifiers(&mut self, modifiers: &[Modifier]) {
        for _ in modifiers {
            self.token_and_space();
        }
    }

    fn declaration(&mut self, declaration: &'a Decl) {
        self.comments();
        self.modifiers(&declaration.modifiers);
        match &declaration.kind {
            DeclKind::Class(class) => self.class(class),
            DeclKind::Interface(interface) => {
                self.token_and_space();
                self.token();
                self.type_params(&interface.type_params);
                self.supertypes(&interface.supertypes, Self::ty);
                self.text(" ");
                self.token();
                self.members(&interface.members);
            }
            DeclKind::Enum(declaration) => self.enumeration(declaration),
            DeclKind::Function(function) => self.function(function),
            DeclKind::Field(Field {
                mutable, ty, value, ..
            }) => {
                if *mutable {
                    self.token_and_space();
                }
                self.typed_name(ty);
                self.value(value.as_ref());
                self.token();
            }
            DeclKind::Alias(alias) => {
                self.token_and_space();
                self.token();
                self.type_params(&alias.type_params);
                self.text(" ");
                self.token_and_space();
                self.ty(&alias.ty);
                self.token();
            }
            DeclKind::Constructor(function) => {
                self.open();
                self.token();
                self.params(&function.params);
                self.body(function.body.as_ref());
                self.close_braces();
            }
        }
    }

    fn class(&mut self, class: &'a Class) {
        if class.is_data {
            self.token_and_space();
        }
        self.token_and_space();
        self.token();
        self.type_params(&class.type_params);
        if let Some(params) = &class.constructor {
            self.list(params, |b, param| {
                let ConstructorParam {
                    modifiers,
                    mutable,
                    ty,
                    default,
                    ..
                } = param;
                b.modifiers(modifiers);
                if *mutable {
                    b.token_and_space();
                }
                b.typed_name(ty);
                b.value(default.as_ref());
            });
        }
        self.supertypes(&class.supertypes, Self::ty);
        if self.at(&Token::Semi) {
            return self.token();
        }
        self.text(" ");
        self.token();
        self.members(&class.members);
    }

    /// `: A, B`, or nothing.
    fn supertypes<T>(&mut self, types: &'a [T], mut item: impl FnMut(&mut Self, &'a T)) {
        for (index, ty) in types.iter().enumerate() {
            if index == 0 {
                self.text(" ");
            }
            self.token_and_space();
            item(self, ty);
        }
    }

    /// The members and the `}`, after the `{`.
    fn members(&mut self, members: &'a [Decl]) {
        if members.is_empty() && !self.has_comments() {
            return self.token();
        }
        self.open();
        for (index, member) in members.iter().enumerate() {
            self.separate(index, false);
            self.declaration(member);
        }
        self.end_braces(false);
    }

    fn enumeration(&mut self, declaration: &'a Enum) {
        self.token_and_space();
        self.token();
        self.type_params(&declaration.type_params);
        self.supertypes(&declaration.supertypes, Self::ty);
        self.text(" ");
        self.open();
        let (variants, members) = (&declaration.variants, &declaration.members);
        let first = variants.first().map(|variant| variant.name.span.start);
        let is_short = members.is_empty() && self.is_on_same_line(first);
        self.token();
        self.open();
        for (index, variant) in variants.iter().enumerate() {
            self.separate(index, is_short);
            self.comments();
            self.token();
            if !variant.fields.is_empty() {
                self.list(&variant.fields, |b, (_, ty)| b.typed_name(ty));
            }
            if self.at(&Token::Comma) {
                match index + 1 == variants.len() {
                    true => self.skip(),
                    false => self.token(),
                }
            }
        }
        if self.at(&Token::Semi) {
            match members.is_empty() {
                true => self.skip(),
                false => self.token(),
            }
        }
        for (index, member) in members.iter().enumerate() {
            match index {
                0 => self.empty_line(),
                _ => self.new_line(),
            }
            self.declaration(member);
        }
        self.end_braces(is_short);
        self.close_braces();
    }

    fn function(&mut self, function: &'a Function) {
        let Function {
            receiver,
            is_async,
            is_test,
            type_params,
            params,
            result,
            yields,
            throws,
            bounds,
            body,
            ..
        } = function;
        self.open();
        self.mode(*receiver);
        if *is_async {
            self.token_and_space();
        }
        // `fun` or `test`.
        self.token_and_space();
        self.token();
        if !is_test {
            self.type_params(type_params);
            self.params(params);
        }
        if let Some(result) = result {
            self.token_and_space();
            if *yields {
                self.token_and_space();
            }
            self.ty(result);
        }
        if let Some(throws) = throws {
            self.text(" ");
            self.token_and_space();
            self.ty(throws);
        }
        for (index, bound) in bounds.iter().enumerate() {
            if index == 0 {
                self.text(" ");
            }
            // `where`, then each comma.
            self.token_and_space();
            self.type_param(bound);
        }
        self.body(body.as_ref());
        self.close_braces();
    }

    fn params(&mut self, params: &'a [Param]) {
        self.list(params, |b, param| {
            // Those of a constructor have no marker.
            if b.start() != param.name.span.start {
                b.mode(param.mode);
            }
            b.typed_name(&param.ty);
            b.value(param.default.as_ref());
        });
    }

    fn body(&mut self, body: Option<&'a Block>) {
        match body {
            Some(body) => {
                self.text(" ");
                self.block(body, self.is_short(body));
            }
            None => self.token(),
        }
    }

    fn type_params(&mut self, params: &'a [TypeParam]) {
        if !params.is_empty() {
            self.short_list(params, Self::type_param);
        }
    }

    /// `T: A + B`
    fn type_param(&mut self, param: &'a TypeParam) {
        self.token();
        for (index, bound) in param.bounds.iter().enumerate() {
            if index > 0 {
                self.text(" ");
            }
            self.token_and_space();
            let bound: &Type = bound;
            self.ty(bound);
        }
    }
}
