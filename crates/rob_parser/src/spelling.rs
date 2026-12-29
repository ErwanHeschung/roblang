//! Refuses the second way to write something, and shows the only one that Rob keeps.
//!
//! The parser then continues with what the code means.

use rob_ast::{
    ConstructorParam, DeclKind, Expr, ExprKind, Field, Function, Literal, MatchArm, Mode, Modifier,
    ModifierKind, Pattern, PatternKind, Type, TypeParam,
};
use rob_diagnostics::{Edit, Fix};
use rob_lexer::Token;
use rob_span::Span;

use crate::diagnostic::with_space_after;
use crate::{Foreign, ParseErrorKind, Parser, Result};

/// `None` and `Some(_)`: whether it is `None`.
fn about_none(pattern: &Pattern) -> Option<bool> {
    match &pattern.kind {
        PatternKind::Name(name) if name.text == "None" => Some(true),
        PatternKind::Variant { path, fields } => match (path.as_slice(), fields.as_slice()) {
            ([name], [(None, inner)]) if name.text == "Some" => {
                matches!(inner.kind, PatternKind::Wildcard).then_some(false)
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether each choice is a variant: `is` does not compare numbers or strings.
fn is_variant(pattern: &Pattern) -> bool {
    match &pattern.kind {
        PatternKind::Name(name) => name.text.starts_with(char::is_uppercase),
        PatternKind::Variant { .. } => true,
        PatternKind::Or(items) => items.iter().all(is_variant),
        _ => false,
    }
}

impl Parser<'_> {
    pub(crate) fn spelling(&mut self, span: Span, message: &str, title: &str, edits: Vec<Edit>) {
        let advice = Foreign {
            message: message.to_owned(),
            help: edits.is_empty().then(|| title.to_owned()),
            fix: (!edits.is_empty()).then(|| Fix::safe(title, edits)),
        };
        self.report(ParseErrorKind::OtherSpelling(Box::new(advice)), span);
    }

    /// The end of the previous token.
    pub(crate) fn last_end(&self) -> usize {
        self.span_from(0).end
    }

    /// `fun f() {`, after the parameters.
    pub(crate) fn missing_result(&mut self, name: Span) {
        let edits = vec![Edit::insert(self.last_end(), ": Unit")];
        let message = "a function says what it returns";
        self.spelling(name, message, "write ': Unit'", edits);
    }

    /// `+1`, at the sign.
    pub(crate) fn useless_plus(&mut self) {
        let span = self.span();
        let edits = vec![Edit::delete(span)];
        self.spelling(span, "a number has no '+' before it", "remove '+'", edits);
    }

    /// `return ();`, after the value.
    pub(crate) fn useless_unit(&mut self, keyword: Span) {
        let span = Span::new(keyword.end, self.last_end());
        let message = "'return' has no value here";
        let edits = vec![Edit::delete(span)];
        self.spelling(
            Span::new(keyword.start, span.end),
            message,
            "write 'return'",
            edits,
        );
    }

    /// `class A(x: Int)`, after the parentheses, as in Kotlin.
    pub(crate) fn class_header(&mut self, name: &str, params: &[ConstructorParam], start: usize) {
        let span = self.span_from(start);
        let text = |param: &ConstructorParam| {
            let end = param
                .default
                .as_ref()
                .map_or(param.ty.span.end, |v| v.span.end);
            &self.source[param.name.span.start..end]
        };
        let params: Vec<&str> = params.iter().map(text).collect();
        let title = format!(
            "write 'data class {name}', or fields and '{name}({}) {{ ... }}' in the class",
            params.join(", ")
        );
        let message = "only a 'data class' has its fields between parentheses";
        self.spelling(span, message, &title, Vec::new());
    }

    /// `: Base(args)`, at the parenthesis.
    pub(crate) fn base_arguments(&mut self, is_data: bool) -> Result<()> {
        let start = self.span().start;
        self.arguments()?;
        let title = match is_data {
            true => "write a 'class' with a constructor that begins with 'super(...)'",
            false => "begin a constructor with 'super(...)'",
        };
        let message = "a base class receives its arguments from a constructor";
        self.spelling(self.span_from(start), message, title, Vec::new());
        Ok(())
    }

    /// `init { ... }`, as in Kotlin.
    pub(crate) fn init_block(&mut self) -> Result<()> {
        let span = self.span();
        self.pos += 1;
        self.block()?;
        let title = match &self.class {
            Some(name) => format!("write a constructor: '{name}(...) {{ ... }}'"),
            None => "write a constructor".to_owned(),
        };
        self.spelling(span, "Rob has no 'init'", &title, Vec::new());
        Ok(())
    }

    /// `mut` or `move` before a parameter of a constructor.
    pub(crate) fn constructor_mode(&mut self, span: Span) {
        let edits = vec![Edit::delete(with_space_after(self.source, span))];
        let word = self.source[span.start..span.end].to_owned();
        let message = "a constructor always owns what it receives";
        self.spelling(span, message, &format!("remove '{word}'"), edits);
    }

    /// `mut` or `move` before what a loop reads. `variable` is the start of the variable.
    pub(crate) fn second_marker(&mut self, mode: &mut Mode, variable: usize) {
        let span = self.span();
        let written = self.mode();
        if written == Mode::Read {
            return;
        }
        let word = self.source[span.start..span.end].to_owned();
        let mut edits = vec![Edit::delete(with_space_after(self.source, span))];
        let mut title = format!("remove '{word}'");
        if *mode == Mode::Read {
            *mode = written;
            edits.insert(0, Edit::insert(variable, format!("{word} ")));
            title = format!("write '{word}' before the variable");
        }
        let message = format!("a loop only has '{word}' before its variable");
        self.spelling(span, &message, &title, edits);
    }

    /// `class A()`, after the parentheses.
    pub(crate) fn empty_header(&mut self, start: usize) {
        let span = self.span_from(start);
        let edits = vec![Edit::delete(span)];
        let message = "a class without parameters has no '()'";
        self.spelling(span, message, "remove '()'", edits);
    }

    /// `class A {}`, after the braces, which begin at `start`. `before` is the end of the rest.
    pub(crate) fn empty_body(&mut self, before: usize, start: usize) {
        let span = self.span_from(start);
        let is_blank = |start: usize, end: usize| self.source[start..end].trim().is_empty();
        let edits = if !is_blank(span.start + 1, span.end - 1) {
            Vec::new()
        } else if is_blank(before, start) {
            vec![Edit::replace(Span::new(before, span.end), ";")]
        } else {
            // Around a comment.
            vec![Edit::insert(before, ";"), Edit::delete(span)]
        };
        let message = "a class without members ends with ';'";
        self.spelling(span, message, "write ';' instead of the braces", edits);
    }

    /// `value is Token.Int(n)`, which gives no name, and `value is None`, which is a comparison.
    pub(crate) fn check_question(&mut self, value: &Expr, pattern: &Pattern) {
        for name in pattern.variables() {
            let message = "'is' gives no name to what the variant contains";
            self.spelling(name, message, "write '_'", vec![Edit::replace(name, "_")]);
        }
        if let Some(is_none) = about_none(pattern) {
            let operator = if is_none { "==" } else { "!=" };
            let span = Span::new(value.span.end, pattern.span.end);
            let edits = vec![Edit::replace(span, format!(" {operator} None"))];
            let message = "'==' and '!=' compare with 'None'";
            self.spelling(
                pattern.span,
                message,
                &format!("write '{operator} None'"),
                edits,
            );
        }
    }

    /// `match (value) { Token.Int(_) -> true, _ -> false }`, which only asks a question.
    pub(crate) fn match_question(&mut self, start: usize, subject: &Expr, arms: &[MatchArm]) {
        let [asked, other] = arms else {
            return;
        };
        let answer = |arm: &MatchArm| match arm.body.kind {
            ExprKind::Literal(Literal::Bool(answer)) if arm.guard.is_none() => Some(answer),
            _ => None,
        };
        let (Some(yes), Some(no)) = (answer(asked), answer(other)) else {
            return;
        };
        let is_other = matches!(other.pattern.kind, PatternKind::Wildcard);
        if yes == no || !is_other || !is_variant(&asked.pattern) {
            return;
        }
        let (value, pattern) = (subject.span, asked.pattern.span);
        let none = about_none(&asked.pattern);
        // `!(a == None)` is `a != None`.
        let is_not = !yes && none.is_none();
        let (test, end) = match none {
            Some(is_none) if is_none == yes => (" == None", pattern.end),
            Some(_) => (" != None", pattern.end),
            None => (" is ", pattern.start),
        };
        let is_simple = matches!(
            subject.kind,
            ExprKind::Ident(_)
                | ExprKind::This
                | ExprKind::Member { .. }
                | ExprKind::TupleIndex { .. }
                | ExprKind::Call { .. }
                | ExprKind::Tuple(_)
        );
        let is_alone = self.is_alone(start);
        let before = format!(
            "{}{}{}",
            if is_alone { "" } else { "(" },
            if is_not { "!(" } else { "" },
            if is_simple { "" } else { "(" },
        );
        let after = format!(
            "{}{}",
            if is_not { ")" } else { "" },
            if is_alone { "" } else { ")" },
        );
        let close = if is_simple { "" } else { ")" };
        let span = self.span_from(start);
        let texts = [
            Span::new(start, value.start),
            Span::new(value.end, pattern.start),
            Span::new(pattern.end, span.end),
        ];
        let has_comment = texts.iter().any(|gap| {
            let text = &self.source[gap.start..gap.end];
            text.contains("//") || text.contains("/*")
        });
        let edits = if has_comment {
            Vec::new()
        } else {
            vec![
                Edit::replace(texts[0], before),
                Edit::replace(Span::new(value.end, end), format!("{close}{test}")),
                Edit::replace(texts[2], after),
            ]
        };
        let title = match none {
            Some(_) => format!("write '{}'", &test[1..]),
            None if is_not => "write '!(... is ...)'".to_owned(),
            None => "write '... is ...'".to_owned(),
        };
        let message = "this 'match' only asks a question";
        let word = Span::new(start, start + "match".len());
        self.spelling(word, message, &title, edits);
    }

    /// Whether what goes from `start` to here is a whole value, and not a part of an operation.
    fn is_alone(&self, start: usize) -> bool {
        let first = self
            .tokens
            .partition_point(|token| token.span.start < start);
        let before = first.checked_sub(1).map(|index| &self.tokens[index].token);
        let starts = matches!(
            before,
            Some(
                Token::Eq
                    | Token::LParen
                    | Token::LBrace
                    | Token::Comma
                    | Token::Arrow
                    | Token::Return
                    | Token::Semi
                    | Token::AndAnd
                    | Token::OrOr
            )
        );
        let ends = matches!(
            self.peek(),
            Some(
                Token::Semi
                    | Token::Comma
                    | Token::RParen
                    | Token::RBrace
                    | Token::AndAnd
                    | Token::OrOr
            )
        );
        starts && ends
    }

    /// `public`, at the word.
    pub(crate) fn useless_public(&mut self) {
        let span = self.span();
        let edits = vec![Edit::delete(with_space_after(self.source, span))];
        let message = "everything is public, unless it is 'private'";
        self.spelling(span, message, "remove 'public'", edits);
    }

    /// `static` and others on what is not in a type.
    pub(crate) fn useless_modifiers(&mut self, modifiers: &[Modifier], kind: &DeclKind) {
        for modifier in modifiers {
            let is_useful = match modifier.kind {
                // The type checker explains `native`.
                ModifierKind::Private | ModifierKind::Native => true,
                ModifierKind::Open | ModifierKind::Abstract => matches!(kind, DeclKind::Class(_)),
                ModifierKind::Static | ModifierKind::Override => false,
            };
            if !is_useful {
                self.useless_modifier(modifier, "here");
            }
        }
        self.useless_member_modifiers(modifiers, kind);
        self.fields(kind);
    }

    /// Fields are never redefined, and only a class has them.
    fn fields(&mut self, kind: &DeclKind) {
        let (params, members) = match kind {
            DeclKind::Class(item) => (item.constructor.as_deref(), &item.members),
            DeclKind::Interface(item) => (None, &item.members),
            DeclKind::Enum(item) => (None, &item.members),
            _ => return,
        };
        for param in params.unwrap_or_default() {
            self.useless_on_field(&param.modifiers, true);
        }
        for member in members {
            let DeclKind::Field(field) = &member.kind else {
                continue;
            };
            self.useless_on_field(&member.modifiers, false);
            let mut modifiers = member.modifiers.iter();
            let is_static = modifiers.any(|modifier| modifier.kind == ModifierKind::Static);
            if matches!(kind, DeclKind::Interface(_)) && !is_static {
                self.field_of_interface(field);
            }
        }
    }

    fn useless_on_field(&mut self, modifiers: &[Modifier], is_param: bool) {
        for modifier in modifiers {
            let is_useless = match modifier.kind {
                ModifierKind::Open | ModifierKind::Abstract | ModifierKind::Override => true,
                ModifierKind::Static => is_param,
                _ => false,
            };
            if is_useless {
                self.useless_modifier(modifier, "on a field");
            }
        }
    }

    /// `name: String;`: a method says the same thing, and a field of the class can implement it.
    fn field_of_interface(&mut self, field: &Field) {
        let ty = &self.source[field.ty.span.start..field.ty.span.end];
        let is_copied = matches!(ty, "Int" | "Long" | "Float" | "Double" | "Bool" | "Char");
        let view = if is_copied { "" } else { "view " };
        let name = &field.name.text;
        let title =
            format!("write 'fun {name}(): {view}{ty};': a field '{name}' of a class implements it");
        let message = "an interface has methods, not fields";
        self.spelling(field.name.span, message, &title, Vec::new());
    }

    /// `abstract open`: what is abstract is made to be redefined.
    fn open_and_abstract(&mut self, modifiers: &[Modifier]) {
        let find = |kind| modifiers.iter().find(|modifier| modifier.kind == kind);
        if let (Some(open), Some(_)) = (find(ModifierKind::Open), find(ModifierKind::Abstract)) {
            self.useless_modifier(open, "with 'abstract'");
        }
    }

    /// `open` and `abstract` on a method, when the type already says it, or prevents it.
    fn useless_member_modifiers(&mut self, modifiers: &[Modifier], kind: &DeclKind) {
        self.open_and_abstract(modifiers);
        if let DeclKind::Class(item) = kind {
            for (decl, _) in item.constructors() {
                let modifiers = decl.modifiers.iter();
                for modifier in modifiers.filter(|m| m.kind != ModifierKind::Private) {
                    self.useless_modifier(modifier, "on a constructor");
                }
            }
        }
        let has = |kind| modifiers.iter().any(|modifier| modifier.kind == kind);
        let (members, place) = match kind {
            DeclKind::Interface(item) => (&item.members, "in an interface"),
            DeclKind::Enum(item) => (&item.members, "in an enum"),
            DeclKind::Class(item) if !has(ModifierKind::Open) && !has(ModifierKind::Abstract) => {
                (&item.members, "in a class that is not 'open'")
            }
            DeclKind::Class(item) => {
                for member in &item.members {
                    if matches!(member.kind, DeclKind::Function(_)) {
                        self.open_and_abstract(&member.modifiers);
                    }
                }
                return;
            }
            _ => return,
        };
        let is_interface = matches!(kind, DeclKind::Interface(_));
        let methods = members
            .iter()
            .filter(|member| matches!(member.kind, DeclKind::Function(_)));
        for modifier in methods.flat_map(|method| &method.modifiers) {
            let is_useless = match modifier.kind {
                ModifierKind::Open => true,
                ModifierKind::Abstract => is_interface,
                _ => false,
            };
            if is_useless {
                self.useless_modifier(modifier, place);
            }
        }
    }

    fn useless_modifier(&mut self, modifier: &Modifier, place: &str) {
        let word = modifier.kind.symbol();
        let edits = vec![Edit::delete(with_space_after(self.source, modifier.span))];
        let message = format!("'{word}' means nothing {place}");
        self.spelling(modifier.span, &message, &format!("remove '{word}'"), edits);
    }

    /// The same interface twice, or `Clonable` with `Copy`, which includes it. Each one follows a
    /// sign or a word.
    pub(crate) fn repeated_types(&mut self, types: &[&Type]) {
        let text = |ty: &Type| self.source[ty.span.start..ty.span.end].to_owned();
        let texts: Vec<_> = types.iter().map(|ty| text(ty)).collect();
        for (index, ty) in types.iter().enumerate() {
            let has_copy = texts[index] == "Clonable" && texts.iter().any(|text| text == "Copy");
            let is_twice = texts[..index].contains(&texts[index]);
            if !has_copy && !is_twice {
                continue;
            }
            // The first one leaves its sign to the next one.
            let span = match index.checked_sub(1) {
                Some(last) => Span::new(types[last].span.end, ty.span.end),
                None => Span::new(ty.span.start, types[1].span.start),
            };
            let name = &texts[index];
            let message = match is_twice {
                true => format!("'{name}' is written twice"),
                false => "'Copy' already includes 'Clonable'".to_owned(),
            };
            let title = format!("remove '{name}'");
            self.spelling(ty.span, &message, &title, vec![Edit::delete(span)]);
        }
    }

    /// `where` is for the parameters of the type around the function. Those of the function have
    /// their interfaces in `<T: A>`. `before` is the end of what is before `where`.
    pub(crate) fn useless_where(&mut self, function: &Function, before: usize) {
        let bounds = &function.bounds;
        for (index, bound) in bounds.iter().enumerate() {
            let name = &bound.name;
            let first = bounds[..index]
                .iter()
                .rposition(|b| b.name.text == name.text);
            if let Some(first) = first {
                let edits = match (
                    first + 1 == index,
                    bound.bounds.first(),
                    end_of(&bounds[first]),
                ) {
                    (true, Some(ty), end) => {
                        vec![Edit::replace(Span::new(end, ty.span.start), " + ")]
                    }
                    _ => Vec::new(),
                };
                let message = format!("'{}' is already in this 'where'", name.text);
                let title = format!("write '{}: A + B'", name.text);
                self.spelling(name.span, &message, &title, edits);
                return;
            }
        }
        let own = |bound: &TypeParam| {
            let mut params = function.type_params.iter();
            params.find(|param| param.name.text == bound.name.text)
        };
        let Some((bound, _)) = bounds.iter().find_map(|b| Some((b, own(b)?))) else {
            return;
        };
        let mut edits = Vec::new();
        if bounds.iter().all(|bound| own(bound).is_some()) {
            for bound in bounds {
                if let (Some(param), Some(first)) = (own(bound), bound.bounds.first()) {
                    let sign = if param.bounds.is_empty() { ": " } else { " + " };
                    let text = &self.source[first.span.start..end_of(bound)];
                    edits.push(Edit::insert(end_of(param), format!("{sign}{text}")));
                }
            }
            let end = bounds.last().map_or(before, end_of);
            edits.push(Edit::delete(Span::new(before, end)));
        }
        let name = &bound.name.text;
        let message = format!("'{name}' belongs to this function, so it needs no 'where'");
        let title = format!("write '<{name}: ...>'");
        self.spelling(bound.name.span, &message, &title, edits);
    }
}

fn end_of(param: &TypeParam) -> usize {
    let last = param.bounds.last().map(|ty| ty.span.end);
    last.unwrap_or(param.name.span.end)
}
