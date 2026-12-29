//! Recognizes common syntax from Java, Kotlin, Rust and others, to show the Rob equivalent.
//!
//! These checks only run where the code would be invalid anyway. After reporting, the parser
//! continues as if the code had been written in Rob.

use rob_ast::{Arg, Expr, ExprKind, Mode, Name, StmtKind, Type};
use rob_diagnostics::{Edit, Fix};
use rob_lexer::Token;
use rob_span::Span;

use crate::diagnostic::with_space_after;
use crate::expr::assign_op;
use crate::{ParseErrorKind, Parser, Result};

/// Syntax from another language, with the advice to give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreign {
    pub message: String,
    pub help: Option<String>,
    pub fix: Option<Fix>,
}

/// Java primitive types, and their Rob equivalent.
const PRIMITIVES: [(&str, &str); 9] = [
    ("byte", "Byte"),
    ("short", "Short"),
    ("int", "Int"),
    ("long", "Long"),
    ("float", "Float"),
    ("double", "Double"),
    ("boolean", "Bool"),
    ("char", "Char"),
    ("void", "Unit"),
];

/// Replaces the Java primitive types in the text of a type.
fn rob_type(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let len = if is_word(c) {
            rest.find(|c| !is_word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let word = &rest[..len];
        let known = PRIMITIVES.iter().find(|(java, _)| *java == word);
        out.push_str(known.map_or(word, |(_, rob)| rob));
        rest = &rest[len..];
    }
    out
}

impl Parser<'_> {
    fn foreign(
        &mut self,
        span: Span,
        message: impl Into<String>,
        help: Option<String>,
        fix: Option<Fix>,
    ) {
        let message = message.into();
        let foreign = Foreign { message, help, fix };
        self.report(ParseErrorKind::Foreign(Box::new(foreign)), span);
    }

    fn text(&self, span: Span) -> &str {
        &self.source[span.start..span.end]
    }

    /// The spans of the current token and of the next one, if they touch each other.
    fn touching_pair(&self, first: &Token, second: &Token) -> Option<Span> {
        let (a, b) = (self.tokens.get(self.pos)?, self.tokens.get(self.pos + 1)?);
        (a.token == *first && b.token == *second && a.span.end == b.span.start)
            .then(|| Span::new(a.span.start, b.span.end))
    }

    fn same_line(&self, start: usize, end: usize) -> bool {
        !self.source[start..end].contains('\n')
    }

    fn error_expr(&self, start: usize) -> Expr {
        let span = self.span_from(start);
        let kind = ExprKind::Error;
        Expr { kind, span }
    }

    /// `null`, read as `None`
    pub(crate) fn foreign_null(&mut self) -> Option<Name> {
        let span = self.span();
        if !self.eat(&Token::Null) {
            return None;
        }
        let edits = vec![Edit::replace(span, "None")];
        let fix = Fix::safe("write 'None'", edits);
        self.foreign(span, "Rob has no 'null'", None, Some(fix));
        let text = "None".to_owned();
        Some(Name { text, span })
    }

    /// `var x = 1`, `let mut x: Int = 1`, `String x = ""`, `x := 1`
    pub(crate) fn foreign_declaration(&mut self) -> Result<Option<StmtKind>> {
        let start = self.span();
        let keyword = match self.peek() {
            Some(Token::Val) => "val",
            Some(Token::Ident(word)) if matches!(&word[..], "var" | "let" | "const") => word,
            Some(Token::Ident(_)) => {
                if self.peek_at(1) == Some(&Token::Colon) {
                    return self.walrus();
                }
                let Some((ty, name)) = self.type_before_name(&[Token::Eq, Token::Semi]) else {
                    return Ok(None);
                };
                let value = if self.eat(&Token::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                self.semicolon()?;
                let mutable = false;
                return Ok(Some(StmtKind::Let {
                    mutable,
                    name,
                    ty,
                    value,
                }));
            }
            _ => return Ok(None),
        };
        let has_mut = self.peek_at(1) == Some(&Token::Mut);
        if !matches!(
            self.peek_at(1 + usize::from(has_mut)),
            Some(Token::Ident(_))
        ) {
            return Ok(None);
        }
        let is_mutable = keyword == "var" || has_mut;
        let prefix = if is_mutable { "mut " } else { "" };
        let message = format!("Rob has no '{keyword}'");
        self.pos += 1 + usize::from(has_mut);
        let name_start = self.span().start;
        if self.peek_at(1) == Some(&Token::Colon) {
            let title = match is_mutable {
                true => format!("replace '{keyword}' with 'mut'"),
                false => format!("remove '{keyword}'"),
            };
            let edits = vec![Edit::replace(Span::new(start.start, name_start), prefix)];
            self.foreign(start, message, None, Some(Fix::safe(title, edits)));
            return self.declaration().map(|kind| match kind {
                StmtKind::Let {
                    name, ty, value, ..
                } => Some(StmtKind::Let {
                    mutable: is_mutable,
                    name,
                    ty,
                    value,
                }),
                other => Some(other),
            });
        }
        let name = self.name("a variable name")?;
        let help = format!("write the type: '{prefix}{}: Type = ...'", name.text);
        self.foreign(start, message, Some(help), None);
        self.rest_of_untyped(start.start)
    }

    /// `x := 1`
    fn walrus(&mut self) -> Result<Option<StmtKind>> {
        let name = self.span();
        self.pos += 1;
        let Some(operator) = self.touching_pair(&Token::Colon, &Token::Eq) else {
            self.pos -= 1;
            return Ok(None);
        };
        let help = format!("write the type: '{}: Type = ...'", self.text(name));
        self.foreign(operator, "Rob has no ':='", Some(help), None);
        self.pos += 1;
        self.rest_of_untyped(name.start)
    }

    /// The value of a declaration without a type.
    fn rest_of_untyped(&mut self, start: usize) -> Result<Option<StmtKind>> {
        if self.eat(&Token::Eq) {
            self.expr()?;
        }
        self.semicolon()?;
        Ok(Some(StmtKind::Expr(self.error_expr(start))))
    }

    /// Reads `Type name` if it is followed by one of `next`, and reports it. Otherwise
    /// consumes nothing.
    pub(crate) fn type_before_name(&mut self, next: &[Token]) -> Option<(Type, Name)> {
        let (ty, name) = self.java_order()?;
        if !self.peek().is_some_and(|token| next.contains(token)) {
            self.pos = self.index_of(ty.span.start);
            return None;
        }
        let rob = format!("{}: {}", name.text, rob_type(self.text(ty.span)));
        let span = Span::new(ty.span.start, name.span.end);
        let title = format!("write '{rob}'");
        let fix = Fix::safe(title, vec![Edit::replace(span, rob)]);
        self.foreign(span, "the name comes before the type", None, Some(fix));
        Some((ty, name))
    }

    /// Reads `Type name` on one line, where `Type` looks like a type. Otherwise consumes
    /// nothing.
    fn java_order(&mut self) -> Option<(Type, Name)> {
        let start = self.pos;
        let Some(Token::Ident(first)) = self.peek() else {
            return None;
        };
        let looks_like_type = first.starts_with(|c: char| c.is_ascii_uppercase())
            || PRIMITIVES.iter().any(|(java, _)| java == first);
        if looks_like_type {
            if let Ok(ty) = self.ty() {
                if let Ok(name) = self.name("a name") {
                    if self.same_line(ty.span.start, name.span.end) {
                        return Some((ty, name));
                    }
                }
            }
        }
        self.pos = start;
        None
    }

    fn index_of(&self, offset: usize) -> usize {
        self.tokens.partition_point(|t| t.span.start < offset)
    }

    /// `fn f(`, `def f(` or `int f(`. The parser is then right before the name.
    pub(crate) fn foreign_function(&mut self) -> bool {
        let start = self.span();
        let Some(Token::Ident(word)) = self.peek() else {
            return false;
        };
        let is_keyword = matches!(&word[..], "fn" | "def" | "func" | "function");
        if is_keyword && matches!(self.peek_at(1), Some(Token::Ident(_))) {
            let message = format!("Rob has no '{word}'");
            let fix = Fix::safe("write 'fun'", vec![Edit::replace(start, "fun")]);
            self.foreign(start, message, None, Some(fix));
            self.pos += 1;
            return true;
        }
        let first = self.pos;
        let Some((ty, name)) = self.java_order() else {
            return false;
        };
        let close = self.closing(self.pos);
        let (true, Some(close)) = (self.at(&Token::LParen), close) else {
            self.pos = first;
            return false;
        };
        let result = rob_type(self.text(ty.span));
        let mut edits = vec![Edit::replace(ty.span, "fun")];
        let mut help = format!("write 'fun {}(...)", name.text);
        let offset = self.tokens[close].span.end;
        edits.push(Edit::insert(offset, format!(": {result}")));
        help.push_str(&format!(": {result}"));
        help.push('\'');
        let span = Span::new(ty.span.start, name.span.end);
        let message = "functions start with 'fun', and the result type comes last";
        let fix = Fix::safe(help, edits);
        self.foreign(span, message, None, Some(fix));
        self.pos -= 1;
        true
    }

    /// `fn f() -> Int`, at the arrow.
    pub(crate) fn foreign_result_arrow(&mut self) -> bool {
        let span = self.span();
        if !self.eat(&Token::Arrow) {
            return false;
        }
        let previous = self.tokens[self.pos - 2].span.end;
        let edits = vec![Edit::replace(Span::new(previous, span.end), ":")];
        let message = "the result type comes after ':', not '->'";
        self.foreign(span, message, None, Some(Fix::safe("write ':'", edits)));
        true
    }

    /// The index of the token that closes the parenthesis or the brace at `open`.
    pub(crate) fn closing(&self, open: usize) -> Option<usize> {
        let (opens, closes) = match self.tokens.get(open)?.token {
            Token::LBrace => (Token::LBrace, Token::RBrace),
            _ => (Token::LParen, Token::RParen),
        };
        let mut depth = 0usize;
        for (i, t) in self.tokens.iter().enumerate().skip(open) {
            if t.token == opens {
                depth += 1;
            } else if t.token == closes {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        None
    }

    /// `extends` or `implements`, instead of `:` or `,`.
    pub(crate) fn foreign_supertypes(&mut self, is_first: bool) -> bool {
        let span = self.span();
        let Some(Token::Ident(word)) = self.peek() else {
            return false;
        };
        if !matches!(&word[..], "extends" | "implements") {
            return false;
        }
        let message = format!("Rob has no '{word}'");
        let fix = if is_first {
            Fix::safe("write ':'", vec![Edit::replace(span, ":")])
        } else {
            let previous = self.tokens[self.pos - 1].span.end;
            let span = Span::new(previous, span.end);
            Fix::safe("write ','", vec![Edit::replace(span, ",")])
        };
        self.foreign(span, message, None, Some(fix));
        self.pos += 1;
        true
    }

    /// `for (int i = 0; i < n; i++)`, after its opening parenthesis.
    pub(crate) fn c_style_for(&mut self) -> Result<Option<StmtKind>> {
        let Some(close) = self.closing(self.pos - 1) else {
            return Ok(None);
        };
        let header = &self.tokens[self.pos..close];
        let has_block = header.iter().any(|t| t.token == Token::LBrace);
        if has_block || !header.iter().any(|t| t.token == Token::Semi) {
            return Ok(None);
        }
        let start = self.span().start;
        let span = Span::new(start, self.tokens[close].span.start);
        let help = "write 'for (i: Int in 0..n)', or use 'while'".to_owned();
        self.foreign(span, "Rob has no 'for (;;)' loop", Some(help), None);
        self.pos = close + 1;
        self.block()?;
        Ok(Some(StmtKind::Expr(self.error_expr(start))))
    }

    fn at_word(&self, expected: &str) -> bool {
        matches!(self.peek(), Some(Token::Ident(word)) if word == expected)
    }

    /// `switch (n) {`
    pub(crate) fn at_switch(&self) -> bool {
        if !self.at_word("switch") || self.peek_at(1) != Some(&Token::LParen) {
            return false;
        }
        let body = self.closing(self.pos + 1).map(|close| close + 1);
        let body = body.and_then(|body| self.tokens.get(body));
        body.is_some_and(|t| t.token == Token::LBrace)
    }

    /// `switch (n) { ... }`, read as a `match`. The cases of Java, `case 1:`, are not read.
    pub(crate) fn foreign_switch(&mut self) -> Result<Expr> {
        let span = self.span();
        let body = self.closing(self.pos + 1).unwrap_or(self.pos) + 1;
        let first = self.tokens.get(body + 1).map(|t| &t.token);
        let is_java = matches!(first, Some(Token::Ident(word)) if word == "case");
        let help = is_java.then(|| "a case is 'pattern -> value', with ',' after it".to_owned());
        let edits = vec![Edit::replace(span, "match")];
        let fix = (!is_java).then(|| Fix::safe("write 'match'", edits));
        self.foreign(span, "Rob has no 'switch': it has 'match'", help, fix);
        if is_java {
            self.pos = self.closing(body).unwrap_or(body) + 1; // without its end, the error is there
            return Ok(self.error_expr(span.start));
        }
        self.pos += 1;
        self.match_after_word(span.start)
    }

    /// `a instanceof User`. The parser stays at the word, which is read as `is`.
    pub(crate) fn at_instance_of(&self) -> bool {
        self.at_word("instanceof") && matches!(self.peek_at(1), Some(Token::Ident(_)))
    }

    pub(crate) fn foreign_instance_of(&mut self) {
        let span = self.span();
        let fix = Fix::safe("write 'is'", vec![Edit::replace(span, "is")]);
        self.foreign(span, "Rob has no 'instanceof'", None, Some(fix));
    }

    /// The `final` of `final x: Int = 1` or `final class A`. Skips it.
    pub(crate) fn foreign_final(&mut self) -> bool {
        let is_before = matches!(
            self.peek_at(1),
            Some(
                Token::Ident(_)
                    | Token::Mut
                    | Token::Class
                    | Token::Fun
                    | Token::Async
                    | Token::Static
                    | Token::Private
                    | Token::Public
                    | Token::Override
            )
        );
        if !is_before || !self.at_word("final") {
            return false;
        }
        let span = self.span();
        let edits = vec![Edit::delete(with_space_after(self.source, span))];
        let help = "only a 'mut' variable changes, and only an 'open' class is extended".to_owned();
        let fix = Fix::safe("remove 'final'", edits);
        self.foreign(span, "Rob has no 'final'", Some(help), Some(fix));
        self.pos += 1;
        true
    }

    /// `do { ... } while (c);`
    pub(crate) fn foreign_do_while(&mut self) -> Result<Option<StmtKind>> {
        let start = self.span();
        let is_do = matches!(self.peek(), Some(Token::Ident(word)) if word == "do");
        if !is_do || self.peek_at(1) != Some(&Token::LBrace) {
            return Ok(None);
        }
        self.pos += 1;
        let first = self.pos;
        let body = self.block()?;
        let has_continue = self.tokens[first..self.pos]
            .iter()
            .any(|token| token.token == Token::Continue);
        let message = "Rob has no 'do ... while' loop";
        let help = "write 'while (true) { ... if (!again) { break; } }'".to_owned();
        if !self.eat(&Token::While) {
            self.foreign(start, message, Some(help), None);
            return Ok(Some(StmtKind::Expr(self.error_expr(start.start))));
        }
        let condition = self.parenthesized()?;
        self.eat(&Token::Semi);
        // A `continue` would not read the condition any more.
        let fix = (!has_continue && body.value.is_none()).then(|| {
            let close = body.span.end - 1;
            let line = self.source[..close].rfind('\n').map_or(0, |at| at + 1);
            let indent = &self.source[line..close];
            let (before, after) = match indent.trim().is_empty() {
                true => ("    ", format!("\n{indent}")),
                false => ("", " ".to_owned()),
            };
            let end = self.tokens[self.pos - 1].span.end;
            let edits = vec![
                Edit::replace(start, "while (true)"),
                Edit::replace(
                    Span::new(close, condition.span.start),
                    format!("{before}if (!("),
                ),
                Edit::replace(
                    Span::new(condition.span.end, end),
                    format!(")) {{ break; }}{after}}}"),
                ),
            ];
            Fix::suggestion("write 'while (true)' with a 'break'", edits)
        });
        self.foreign(start, message, Some(help), fix);
        Ok(Some(StmtKind::Expr(self.error_expr(start.start))))
    }

    /// `for (String s : list)`, at the colon.
    pub(crate) fn java_for_colon(&mut self) -> bool {
        let span = self.span();
        if !self.eat(&Token::Colon) {
            return false;
        }
        let fix = Fix::safe("write 'in'", vec![Edit::replace(span, "in")]);
        let message = "a 'for' loop uses 'in', not ':'";
        self.foreign(span, message, None, Some(fix));
        true
    }

    /// `new User("Ada")`. Skips `new`.
    pub(crate) fn foreign_new(&mut self) -> bool {
        let span = self.span();
        let is_new = matches!(self.peek(), Some(Token::Ident(word)) if word == "new");
        if !is_new || !matches!(self.peek_at(1), Some(Token::Ident(_))) {
            return false;
        }
        let edits = vec![Edit::delete(with_space_after(self.source, span))];
        let fix = Fix::safe("remove 'new'", edits);
        self.foreign(span, "Rob has no 'new'", None, Some(fix));
        self.pos += 1;
        true
    }

    /// `&x` or `&mut x`, before a value or a type
    pub(crate) fn foreign_reference(&mut self) {
        let span = self.span();
        if !self.eat(&Token::Amp) {
            return;
        }
        let help = "'f(x)' reads, 'f(mut x)' modifies".to_owned();
        let fix = Fix::safe("remove '&'", vec![Edit::delete(span)]);
        self.foreign(span, "references are not written", Some(help), Some(fix));
    }

    /// `&T` or `&mut T`, before a type
    pub(crate) fn foreign_reference_type(&mut self) {
        let span = self.span();
        if self.peek_at(1) != Some(&Token::Mut) {
            return self.foreign_reference();
        }
        if self.eat(&Token::Amp) {
            self.pos += 1;
            let help = "a parameter that changes is 'mut x: Type'".to_owned();
            self.foreign(span, "references are not written", Some(help), None);
        }
    }

    /// `Int[]`, `Int[8]` or `Int[][]`, after the type that starts at `start`.
    pub(crate) fn foreign_array(&mut self, start: usize) {
        let first = self.span().start;
        let mut sizes = Vec::new();
        let mut end = first;
        while self.at(&Token::LBracket) {
            let size = match (self.peek_at(1), self.peek_at(2)) {
                (Some(Token::RBracket), _) => None,
                (Some(Token::Int(size)), Some(Token::RBracket)) => Some(*size),
                _ => break,
            };
            self.pos += 1 + usize::from(size.is_some());
            end = self.span().end;
            self.pos += 1;
            sizes.push(size);
        }
        if sizes.is_empty() {
            return;
        }
        // The first size is the one of the whole array.
        let (mut before, mut after) = (String::new(), String::new());
        for size in sizes.iter().rev() {
            before.insert_str(0, if size.is_some() { "Array<" } else { "List<" });
            after += &size.map_or(">".to_owned(), |size| format!(", {size}>"));
        }
        let element = self.text(Span::new(start, first)).trim_end();
        let title = format!("write '{before}{element}{after}'");
        let help = format!("with a fixed size, it is 'Array<{element}, 8>'");
        let help = sizes.contains(&None).then_some(help);
        let span = Span::new(first, end);
        // The element can have a fix too.
        let edits = vec![Edit::insert(start, before), Edit { span, text: after }];
        let fix = Fix::safe(title, edits);
        self.foreign(span, "Rob has no 'T[]' type", help, Some(fix));
    }

    /// `i++` or `i--`, after the variable that starts at `start`.
    pub(crate) fn foreign_increment(&mut self, start: usize) -> bool {
        let (span, symbol) = if let Some(span) = self.touching_pair(&Token::Plus, &Token::Plus) {
            (span, '+')
        } else if let Some(span) = self.touching_pair(&Token::Minus, &Token::Minus) {
            (span, '-')
        } else {
            return false;
        };
        let end = self.peek_at(2);
        if !matches!(
            end,
            None | Some(Token::Semi | Token::RParen | Token::Comma | Token::RBrace)
        ) {
            return false; // `a + +b`
        }
        let before = self.source[..start].trim_end();
        let is_statement = before.ends_with([';', '{', '}']) && end == Some(&Token::Semi);
        let variable = self.text(Span::new(start, span.start)).trim_end();
        let title = format!("write '{variable} {symbol}= 1'");
        let edits = vec![Edit::replace(span, format!(" {symbol}= 1"))];
        let fix = match is_statement {
            true => Fix::safe(title, edits),
            false => Fix::suggestion(title, edits),
        };
        let message = format!("Rob has no '{symbol}{symbol}'");
        self.foreign(span, message, None, Some(fix));
        self.pos += 2;
        true
    }

    /// `0..9` as a pattern, at the dots. Some languages include 9, and others do not.
    pub(crate) fn foreign_range_pattern(&mut self) {
        let span = self.span();
        let fix = Fix::suggestion(
            "write '..=', which includes the end",
            vec![Edit::replace(span, "..=")],
        );
        self.foreign(span, "a range in a pattern is '..='", None, Some(fix));
    }

    /// `0..=9` outside a pattern, at the dots.
    pub(crate) fn foreign_range(&mut self) {
        let help = "'a..b' stops before 'b': write 'a..b + 1' to include it".to_owned();
        let message = "'..=' is only for the patterns of a 'match'";
        self.foreign(self.span(), message, Some(help), None);
    }

    /// `list[0]`, at the bracket: read as `list.get(0)`, `list.set(0, value)` or
    /// `list.getMut(0)`.
    pub(crate) fn foreign_index(&mut self, object: Expr) -> Result<ExprKind> {
        let open = self.span();
        self.pos += 1;
        let mut values = vec![self.expr()?];
        let close = self.span();
        self.expect(&Token::RBracket, "']'")?;
        let text = match self.is_changed() {
            false => "get",
            true if self.at(&Token::Eq) => "set",
            true => "getMut",
        };
        let mut edits = vec![Edit::replace(open, format!(".{text}("))];
        if text == "set" {
            self.pos += 1;
            let value = self.expr()?;
            let between = Span::new(close.start, value.span.start);
            edits.push(Edit::replace(between, ", "));
            edits.push(Edit::insert(value.span.end, ")"));
            values.push(value);
        } else {
            edits.push(Edit::replace(close, ")"));
        }
        let fix = Fix::safe(format!("write '.{text}(...)'"), edits);
        let span = Span::new(open.start, close.end);
        self.foreign(span, "Rob has no '[]'", None, Some(fix));
        let name = Name {
            text: text.to_owned(),
            span: open,
        };
        let callee = Expr {
            span: Span::new(object.span.start, open.end),
            kind: ExprKind::Member {
                object: Box::new(object),
                name,
                safe: false,
            },
        };
        let args = values.into_iter().map(|value| Arg {
            name: None,
            mode: Mode::Read,
            value,
        });
        Ok(ExprKind::Call {
            callee: Box::new(callee),
            type_args: Vec::new(),
            args: args.collect(),
        })
    }

    /// Whether the place that ends here is given a value: `= 1`, `.name = 1`, `[2] += 1`, `++`.
    fn is_changed(&self) -> bool {
        let mut pos = self.pos;
        let mut depth = 0usize;
        while let Some(t) = self.tokens.get(pos) {
            match t.token {
                Token::LBracket => depth += 1,
                Token::RBracket if depth > 0 => depth -= 1,
                _ if depth > 0 => {}
                Token::Dot => pos += 1, // and the name after it
                _ => break,
            }
            pos += 1;
        }
        let token = |at: usize| self.tokens.get(at).map(|t| &t.token);
        let is_twice = |sign: &Token| token(pos) == Some(sign) && token(pos + 1) == Some(sign);
        let is_arrow = token(pos) == Some(&Token::Eq) && token(pos + 1) == Some(&Token::Greater);
        let is_assigned = token(pos).is_some_and(|token| assign_op(token).is_some());
        is_assigned && !is_arrow || is_twice(&Token::Plus) || is_twice(&Token::Minus)
    }

    /// `f()?` from Rust, after the expression that starts at `start`.
    pub(crate) fn foreign_question(&mut self, start: usize) -> bool {
        let span = self.span();
        let ends = matches!(
            self.peek_at(1),
            None | Some(Token::Semi | Token::RParen | Token::Comma | Token::RBrace)
        );
        if !self.at(&Token::Question) || !ends {
            return false;
        }
        let before = self.source[..start].trim_end();
        let fix = if before.ends_with("try") {
            Fix::safe("remove '?'", vec![Edit::delete(span)])
        } else {
            let edits = vec![Edit::insert(start, "try "), Edit::delete(span)];
            let title = "write 'try' before the call";
            match before.ends_with("await") {
                true => Fix::suggestion(title, edits),
                false => Fix::safe(title, edits),
            }
        };
        self.foreign(span, "errors are not propagated with '?'", None, Some(fix));
        self.pos += 1;
        true
    }

    /// `x!!`, as in Kotlin, after the value that starts at `start`.
    pub(crate) fn foreign_assertion(&mut self, start: usize) {
        let span = self.span();
        let edits = vec![
            Edit::insert(start, "("),
            Edit::replace(span, " ?: panic(\"no value\"))"),
        ];
        let fix = Fix::suggestion("stop the program with 'panic'", edits);
        let help =
            "say what happens without a value: 'x ?: 0', 'x ?: return', 'x?.name' or 'match'";
        let help = Some(help.to_owned());
        self.foreign(span, "Rob has no '!!'", help, Some(fix));
        self.pos += 1;
    }

    /// `a ? b : c`, after the condition that starts at `start`.
    pub(crate) fn foreign_ternary(&mut self, start: usize) -> Result<Option<Expr>> {
        let condition = self.span_from(start);
        let question = self.span();
        if !self.eat(&Token::Question) {
            return Ok(None);
        }
        let from = self.span().start;
        self.expr()?;
        let then = self.span_from(from);
        self.expect(&Token::Colon, "':'")?;
        let from = self.span().start;
        self.expr()?;
        let otherwise = self.span_from(from);
        // The three parts are left untouched, because they can have their own fixes.
        let edits = vec![
            Edit::insert(start, "if ("),
            Edit::replace(Span::new(condition.end, then.start), ") { "),
            Edit::replace(Span::new(then.end, otherwise.start), " } else { "),
            Edit::insert(otherwise.end, " }"),
        ];
        let title = "write 'if (...) { ... } else { ... }'";
        let fix = Fix::safe(title, edits);
        self.foreign(question, "Rob has no '? :'", None, Some(fix));
        Ok(Some(self.error_expr(start)))
    }

    pub(crate) fn at_fat_arrow(&self) -> bool {
        self.touching_pair(&Token::Eq, &Token::Greater).is_some()
    }

    /// `->`. Also reads `=>`, with an error.
    pub(crate) fn arrow(&mut self) -> Result<()> {
        if let Some(span) = self.touching_pair(&Token::Eq, &Token::Greater) {
            let fix = Fix::safe("write '->'", vec![Edit::replace(span, "->")]);
            self.foreign(span, "Rob has no '=>'", None, Some(fix));
            self.pos += 2;
            return Ok(());
        }
        self.expect(&Token::Arrow, "'->'")
    }

    /// `x -> x + 1` or `(x) -> x + 1` as an argument, after the parameters.
    pub(crate) fn untyped_lambda(&mut self, params: Expr) -> Result<Expr> {
        if !self.at(&Token::Arrow) && !self.at_fat_arrow() {
            return Ok(params);
        }
        let start = params.span.start;
        let name = match &params.kind {
            ExprKind::Ident(name) => name,
            _ => "x",
        };
        let help = format!("write '({name}: Type) -> ...'");
        let message = "the parameters of a lambda need a type";
        self.foreign(params.span, message, Some(help), None);
        self.pos += if self.at(&Token::Arrow) { 1 } else { 2 };
        self.body()?;
        Ok(self.error_expr(start))
    }
}
