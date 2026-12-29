use rob_ast::{
    Arg, BinOp, Block, Expr, ExprKind, LambdaParam, Literal, MatchArm, Mode, Name, Pattern,
    PatternKind, Stmt, StmtKind, StrPart, UnaryOp,
};
use rob_lexer::Token;
use rob_span::Span;

use crate::{ParseErrorKind, Parser, Result};

/// Binding power of `is` and `as`, between comparisons and ranges.
const TYPE_TEST_POWER: u8 = 6;
const RANGE_POWER: u8 = 7;
const SHIFT_POWER: u8 = 11;

/// Binary operators, from the loosest (1) to the tightest.
fn binary_op(token: &Token) -> Option<(BinOp, u8)> {
    Some(match token {
        Token::Elvis => (BinOp::Elvis, 1),
        Token::OrOr => (BinOp::Or, 2),
        Token::AndAnd => (BinOp::And, 3),
        Token::EqEq => (BinOp::Eq, 4),
        Token::NotEq => (BinOp::NotEq, 4),
        Token::Less => (BinOp::Less, 5),
        Token::Greater => (BinOp::Greater, 5),
        Token::LessEq => (BinOp::LessEq, 5),
        Token::GreaterEq => (BinOp::GreaterEq, 5),
        Token::DotDot | Token::DotDotEq => (BinOp::Range, RANGE_POWER),
        Token::Pipe => (BinOp::BitOr, 8),
        Token::Caret => (BinOp::BitXor, 9),
        Token::Amp => (BinOp::BitAnd, 10),
        Token::Shl => (BinOp::Shl, SHIFT_POWER),
        Token::Plus => (BinOp::Add, 12),
        Token::Minus => (BinOp::Sub, 12),
        Token::Star => (BinOp::Mul, 13),
        Token::Slash => (BinOp::Div, 13),
        Token::Percent => (BinOp::Rem, 13),
        _ => return None,
    })
}

/// `=` gives `Some(None)`, and `+=` gives `Some(Some(Add))`.
pub(crate) fn assign_op(token: &Token) -> Option<Option<BinOp>> {
    Some(match token {
        Token::Eq => None,
        Token::PlusEq => Some(BinOp::Add),
        Token::MinusEq => Some(BinOp::Sub),
        Token::StarEq => Some(BinOp::Mul),
        Token::SlashEq => Some(BinOp::Div),
        Token::PercentEq => Some(BinOp::Rem),
        Token::AmpEq => Some(BinOp::BitAnd),
        Token::PipeEq => Some(BinOp::BitOr),
        Token::CaretEq => Some(BinOp::BitXor),
        Token::ShlEq => Some(BinOp::Shl),
        _ => return None,
    })
}

impl Parser<'_> {
    pub(crate) fn expr(&mut self) -> Result<Expr> {
        self.nested(Self::assignment)
    }

    fn node(&self, kind: ExprKind, start: usize) -> Expr {
        let span = self.span_from(start);
        Expr { kind, span }
    }

    /// `>>` and `>>>`, or `>>=` and `>>>=` if `last` is `>=`, with their number of tokens.
    fn right_shift(&self, last: &Token) -> Option<(BinOp, usize)> {
        let rest = &self.tokens[self.pos..];
        let is_joined = |index: usize| {
            let (a, b) = (rest.get(index), rest.get(index + 1));
            a.zip(b)
                .is_some_and(|(a, b)| a.token == Token::Greater && a.span.end == b.span.start)
        };
        let is_last = |index: usize| rest.get(index).is_some_and(|t| t.token == *last);
        match is_joined(0) {
            true if is_joined(1) && is_last(2) => Some((BinOp::UnsignedShr, 3)),
            true if is_last(1) => Some((BinOp::Shr, 2)),
            _ => None,
        }
    }

    fn assignment(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let target = self.binary(1)?;
        if let Some(expr) = self.foreign_ternary(start)? {
            return Ok(expr);
        }
        if self.at_fat_arrow() {
            return Ok(target);
        }
        let shift = self.right_shift(&Token::GreaterEq);
        let shift = shift.map(|(op, count)| (Some(op), count));
        let simple = || Some((self.peek().and_then(assign_op)?, 1));
        let Some((op, count)) = shift.or_else(simple) else {
            return Ok(target);
        };
        let is_place = matches!(
            target.kind,
            ExprKind::Ident(_) | ExprKind::Member { safe: false, .. } | ExprKind::TupleIndex { .. }
        );
        // The type checker verifies that the call gives a 'mut view'.
        let is_call = matches!(target.kind, ExprKind::Call { .. });
        if !is_place && !is_call {
            self.report(ParseErrorKind::InvalidAssignmentTarget, target.span);
        }
        self.pos += count;
        let target = Box::new(target);
        let value = Box::new(self.expr()?);
        Ok(self.node(ExprKind::Assign { op, target, value }, start))
    }

    /// Consumes operators whose binding power is at least `min_power`.
    fn binary(&mut self, min_power: u8) -> Result<Expr> {
        let start = self.span().start;
        let mut left = self.unary()?;
        // Set after an operator that cannot be followed by one of the same level.
        let mut unchainable = None;
        while let Some(token) = self.peek() {
            if self.foreign_increment(start) {
                continue;
            }
            let test = match token {
                Token::Is => Some("is"),
                Token::As => Some("as"),
                _ if self.at_instance_of() => Some("is"),
                _ => None,
            };
            if self.right_shift(&Token::GreaterEq).is_some() {
                break; // an assignment
            }
            let shift = self.right_shift(&Token::Greater);
            let (binary, count) = match shift {
                Some((op, count)) => (Some((op, SHIFT_POWER)), count),
                None => (binary_op(token), 1),
            };
            let power = match (test, binary) {
                (Some(_), _) => TYPE_TEST_POWER,
                (None, Some((_, power))) => power,
                (None, None) => break,
            };
            if power < min_power {
                break;
            }
            if unchainable == Some(power) {
                let symbol = test.unwrap_or("..");
                self.report(ParseErrorKind::NotChainable(symbol), self.span());
            }
            if *token == Token::DotDotEq {
                self.foreign_range();
            }
            if self.at_instance_of() {
                self.foreign_instance_of();
            }
            self.pos += count;
            let kind = if test == Some("is") && self.at_variant() {
                self.question(left)?
            } else if let Some((op, _)) = binary {
                let right = Box::new(self.binary(power + 1)?);
                let left = Box::new(left);
                ExprKind::Binary { op, left, right }
            } else {
                let value = Box::new(left);
                let ty = self.ty()?;
                match test {
                    Some("is") => ExprKind::Is { value, ty },
                    _ => ExprKind::Cast { value, ty },
                }
            };
            left = self.node(kind, start);
            unchainable = matches!(power, TYPE_TEST_POWER | RANGE_POWER).then_some(power);
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr> {
        self.foreign_reference();
        let start = self.span().start;
        let op = match self.peek() {
            Some(Token::Bang) => UnaryOp::Not,
            Some(Token::BangBang) => {
                // The lexer reads `!!x` as one token. Here it is two negations.
                self.pos += 1;
                let operand = Box::new(self.nested(Self::unary)?);
                let op = UnaryOp::Not;
                let mut inner = self.node(ExprKind::Unary { op, operand }, start + 1);
                inner.span.start = start + 1;
                let operand = Box::new(inner);
                return Ok(self.node(ExprKind::Unary { op, operand }, start));
            }
            Some(Token::Minus) => UnaryOp::Neg,
            Some(Token::Plus) => {
                self.useless_plus();
                self.pos += 1;
                return self.nested(Self::unary);
            }
            Some(Token::Tilde) => UnaryOp::BitNot,
            Some(Token::Await) => UnaryOp::Await,
            Some(Token::Shared) => UnaryOp::Shared,
            Some(Token::Try) => {
                if self.peek_at(1) == Some(&Token::LBrace) {
                    return self.error(ParseErrorKind::TryBlockAsValue, self.span());
                }
                UnaryOp::Try
            }
            _ => return self.postfix(),
        };
        self.pos += 1;
        let operand = Box::new(self.nested(Self::unary)?);
        Ok(self.node(ExprKind::Unary { op, operand }, start))
    }

    fn postfix(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let mut expr = self.primary()?;
        loop {
            let kind = match self.peek() {
                Some(Token::Dot) => {
                    self.pos += 1;
                    if let Some(Token::Int(index)) = self.peek() {
                        self.pos += 1;
                        let tuple = Box::new(expr);
                        let index = *index;
                        ExprKind::TupleIndex { tuple, index }
                    } else {
                        self.member(expr, false)?
                    }
                }
                Some(Token::QuestionDot) => {
                    self.pos += 1;
                    self.member(expr, true)?
                }
                Some(Token::LParen) => self.call(expr, Vec::new())?,
                Some(Token::Less) => match self.call_type_args() {
                    Some(type_args) => self.call(expr, type_args)?,
                    None => return Ok(expr), // a comparison
                },
                Some(Token::LBracket) => self.foreign_index(expr)?,
                Some(Token::BangBang) => {
                    self.foreign_assertion(start);
                    continue;
                }
                Some(Token::Question) if self.foreign_question(start) => continue,
                _ => return Ok(expr),
            };
            expr = self.node(kind, start);
        }
    }

    fn member(&mut self, object: Expr, safe: bool) -> Result<ExprKind> {
        let object = Box::new(object);
        let name = self.member_name("a member name")?;
        Ok(ExprKind::Member { object, name, safe })
    }

    /// Keywords are allowed after a dot, where they are not ambiguous: `File.open(path)`.
    pub(crate) fn member_name(&mut self, expected: &'static str) -> Result<Name> {
        let span = self.span();
        let text = &self.source[span.start..span.end];
        if !text.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return self.name(expected);
        }
        self.pos += 1;
        let text = text.to_owned();
        Ok(Name { text, span })
    }

    /// Reads `<T, U>` if it is followed by `(`. Otherwise `<` is a comparison, and nothing
    /// is consumed.
    fn call_type_args(&mut self) -> Option<Vec<rob_ast::Type>> {
        let start = self.pos;
        let args = self.type_args().ok();
        if args.is_none() || !self.at(&Token::LParen) {
            self.pos = start;
            return None;
        }
        args
    }

    fn call(&mut self, callee: Expr, type_args: Vec<rob_ast::Type>) -> Result<ExprKind> {
        let args = self.arguments()?;
        Ok(ExprKind::Call {
            callee: Box::new(callee),
            type_args,
            args,
        })
    }

    /// Arguments, parentheses included.
    pub(crate) fn arguments(&mut self) -> Result<Vec<Arg>> {
        self.expect(&Token::LParen, "'('")?;
        self.comma_list(&Token::RParen, "',' or ')'", |p| {
            let name = p.argument_name()?;
            p.foreign_reference();
            // In `spawn(move () -> ...)`, `move` belongs to the lambda.
            let mode = if p.at_lambda() { Mode::Read } else { p.mode() };
            let value = p.expr()?;
            let value = p.untyped_lambda(value)?;
            Ok(Arg { name, mode, value })
        })
    }

    /// The `name =` in front of an argument or a field pattern.
    pub(crate) fn argument_name(&mut self) -> Result<Option<Name>> {
        let is_fat_arrow = match (self.tokens.get(self.pos + 1), self.tokens.get(self.pos + 2)) {
            (Some(a), Some(b)) => b.token == Token::Greater && a.span.end == b.span.start,
            _ => false,
        };
        if self.peek_at(1) != Some(&Token::Eq) || is_fat_arrow {
            return Ok(None);
        }
        let name = self.name("an argument name")?;
        self.pos += 1;
        Ok(Some(name))
    }

    /// Whether a lambda starts here. `(name :` cannot start anything else.
    pub(crate) fn at_lambda(&self) -> bool {
        let start = usize::from(self.at(&Token::Move));
        if self.peek_at(start) != Some(&Token::LParen) {
            return false;
        }
        match self.peek_at(start + 1) {
            Some(Token::RParen) => self.peek_at(start + 2) == Some(&Token::Arrow),
            Some(Token::Mut | Token::Move) => {
                matches!(self.peek_at(start + 2), Some(Token::Ident(_)))
                    && self.peek_at(start + 3) == Some(&Token::Colon)
            }
            Some(Token::Ident(_)) => self.peek_at(start + 2) == Some(&Token::Colon),
            _ => false,
        }
    }

    /// Reads a literal other than a string, if there is one.
    pub(crate) fn literal(&mut self) -> Option<Literal> {
        let literal = match self.peek()? {
            Token::Int(value) => Literal::Int(*value),
            Token::Float(value) => Literal::Float(*value),
            Token::Char(value) => Literal::Char(*value),
            Token::True => Literal::Bool(true),
            Token::False => Literal::Bool(false),
            _ => return None,
        };
        self.pos += 1;
        Some(literal)
    }

    fn primary(&mut self) -> Result<Expr> {
        let start = self.span().start;
        if self.at_lambda() {
            return self.lambda();
        }
        self.foreign_new();
        if let Some(name) = self.foreign_null() {
            return Ok(self.node(ExprKind::Ident(name.text), start));
        }
        if let Some(literal) = self.literal() {
            return Ok(self.node(ExprKind::Literal(literal), start));
        }
        let kind = match self.peek() {
            Some(Token::If) => return self.if_expr(true),
            Some(Token::Match) => return self.match_expr(),
            Some(Token::Ident(_)) if self.at_switch() => return self.foreign_switch(),
            Some(Token::Str(parts)) => {
                self.pos += 1;
                ExprKind::Str(self.string(parts))
            }
            Some(Token::Ident(name)) => {
                self.pos += 1;
                ExprKind::Ident(name.clone())
            }
            Some(Token::This) => {
                self.pos += 1;
                ExprKind::This
            }
            Some(Token::Super) => {
                self.pos += 1;
                ExprKind::Super
            }
            Some(Token::Weak) => {
                self.pos += 1;
                ExprKind::Weak(Box::new(self.parenthesized()?))
            }
            Some(Token::Break) => {
                self.pos += 1;
                ExprKind::Break
            }
            Some(Token::Continue) => {
                self.pos += 1;
                ExprKind::Continue
            }
            Some(Token::Throw) => {
                self.pos += 1;
                ExprKind::Throw(Box::new(self.expr()?))
            }
            Some(Token::Yield) => self.yield_expr()?,
            Some(Token::Return) => {
                let keyword = self.span();
                self.pos += 1;
                let has_value = !matches!(
                    self.peek(),
                    None | Some(
                        Token::Semi
                            | Token::Comma
                            | Token::RBrace
                            | Token::RParen
                            | Token::RBracket
                    )
                );
                let value = if has_value { Some(self.expr()?) } else { None };
                let is_unit = |value: &Expr| value.kind == ExprKind::Literal(Literal::Unit);
                if value.as_ref().is_some_and(is_unit) {
                    self.useless_unit(keyword);
                }
                ExprKind::Return(value.filter(|value| !is_unit(value)).map(Box::new))
            }
            Some(Token::LParen) => {
                self.pos += 1;
                let mut items = self.comma_list(&Token::RParen, "',' or ')'", Self::expr)?;
                match items.len() {
                    0 => ExprKind::Literal(Literal::Unit),
                    1 => return Ok(items.remove(0)),
                    _ => ExprKind::Tuple(items),
                }
            }
            Some(Token::Move) => {
                self.report(ParseErrorKind::NeedlessMove, self.span());
                self.pos += 1;
                return self.nested(Self::primary);
            }
            _ => return Err(self.expected("an expression")),
        };
        Ok(self.node(kind, start))
    }

    /// `'(' expr ')'`
    pub(crate) fn parenthesized(&mut self) -> Result<Expr> {
        self.expect(&Token::LParen, "'('")?;
        let expr = self.expr()?;
        self.expect(&Token::RParen, "')'")?;
        Ok(expr)
    }

    fn string(&mut self, parts: &[rob_lexer::StrPart]) -> Vec<StrPart> {
        let parse = |part: &rob_lexer::StrPart| match part {
            rob_lexer::StrPart::Text(text) => StrPart::Text(text.clone()),
            rob_lexer::StrPart::Interpolation { tokens, span } => {
                // The end of the input is the closing brace.
                let end = Span::new(span.end - 1, span.end);
                let mut parser = Parser::new(self.source, tokens, end, self.depth);
                let expr = parser.expr();
                let expr = expr.and_then(|expr| parser.expect_end().map(|()| expr));
                let expr = expr.unwrap_or_else(|error| {
                    parser.record(error);
                    let (kind, span) = (ExprKind::Error, *span);
                    Expr { kind, span }
                });
                for error in parser.errors {
                    self.record(error);
                }
                StrPart::Interpolation(expr)
            }
        };
        parts.iter().map(parse).collect()
    }

    /// `yield value` or `yield each values`.
    fn yield_expr(&mut self) -> Result<ExprKind> {
        let keyword = self.span();
        self.pos += 1;
        // `each` is not a keyword: it can also be a variable, or a function.
        let each = self.span();
        let is_each = matches!(self.peek(), Some(Token::Ident(name)) if name == "each")
            && matches!(
                self.peek_at(1),
                Some(Token::Ident(_) | Token::This | Token::Super | Token::Mut | Token::Move)
            );
        let mut mode = Mode::Read;
        if is_each {
            self.pos += 1;
            mode = self.mode();
        }
        let value = self.expr()?;
        let Some(ty) = &self.yields else {
            self.report(ParseErrorKind::MisplacedYield, keyword);
            return Ok(ExprKind::Yield {
                value: Box::new(value),
                is_each: false,
            });
        };
        let value = match is_each {
            true => each_value(keyword, each, ty, mode, value),
            false => value,
        };
        Ok(ExprKind::Yield {
            value: Box::new(value),
            is_each,
        })
    }

    /// Parses code that cannot give values to the loop that calls the function around.
    pub(crate) fn without_yield<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let yields = self.yields.take();
        let result = parse(self);
        self.yields = yields;
        result
    }

    fn lambda(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let captures_by_move = self.eat(&Token::Move);
        self.expect(&Token::LParen, "'('")?;
        let params = self.comma_list(&Token::RParen, "',' or ')'", |p| {
            let mode = p.mode();
            let (name, ty) = p.typed_name("a parameter name")?;
            Ok(LambdaParam { mode, name, ty })
        })?;
        self.arrow()?;
        let body = Box::new(self.without_yield(Self::body)?);
        let kind = ExprKind::Lambda {
            captures_by_move,
            params,
            body,
        };
        Ok(self.node(kind, start))
    }

    /// What follows `->`: a block or an expression.
    pub(crate) fn body(&mut self) -> Result<Expr> {
        if self.at(&Token::LBrace) {
            self.block_expr()
        } else {
            self.expr()
        }
    }

    /// As a value, an `if` needs an `else`.
    pub(crate) fn if_expr(&mut self, as_value: bool) -> Result<Expr> {
        let keyword = self.span();
        self.expect(&Token::If, "'if'")?;
        let condition = Box::new(self.parenthesized()?);
        let then = self.block()?;
        let otherwise = if self.eat(&Token::Else) {
            Some(Box::new(if self.at(&Token::If) {
                self.nested(|p| p.if_expr(as_value))?
            } else {
                self.block_expr()?
            }))
        } else {
            if as_value {
                self.report(ParseErrorKind::MissingElse, keyword);
            }
            None
        };
        let kind = ExprKind::If {
            condition,
            then,
            otherwise,
        };
        Ok(self.node(kind, keyword.start))
    }

    /// After `is`: `Token.Int`, `Some(` or `None`, and not the name of a class.
    fn at_variant(&self) -> bool {
        let name = |offset| match self.peek_at(offset) {
            Some(Token::Ident(name)) => Some(name),
            _ => None,
        };
        let mut last = 0;
        while self.peek_at(last + 1) == Some(&Token::Dot) && name(last + 2).is_some() {
            last += 2;
        }
        let owner = last.checked_sub(2).and_then(name);
        match self.peek_at(last + 1) {
            Some(Token::LParen | Token::Pipe) => name(last).is_some(),
            _ => {
                owner.is_some_and(|owner| owner.starts_with(char::is_uppercase))
                    || name(last).is_some_and(|name| name == "None")
            }
        }
    }

    /// `value is Token.Int(_)`, after `is`. It means `match (value) { Token.Int(_) -> true, _ -> false }`.
    fn question(&mut self, value: Expr) -> Result<ExprKind> {
        let keyword = Span::new(self.last_end() - 2, self.last_end());
        let pattern = self.pattern()?;
        self.check_question(&value, &pattern);
        let end = pattern.span.end;
        let otherwise = Pattern {
            kind: PatternKind::Wildcard,
            span: Span::new(end, end),
        };
        let arm = |pattern, answer| MatchArm {
            pattern,
            guard: None,
            body: Expr {
                kind: ExprKind::Literal(Literal::Bool(answer)),
                span: keyword,
            },
        };
        Ok(ExprKind::Match {
            mode: Mode::Read,
            subject: Box::new(value),
            arms: vec![arm(pattern, true), arm(otherwise, false)],
        })
    }

    /// An arm of a `match`, with the comma after it.
    fn arm(&mut self) -> Result<MatchArm> {
        let pattern = self.pattern()?;
        let guard = if self.eat(&Token::If) {
            Some(self.expr()?)
        } else {
            None
        };
        self.arrow()?;
        let body = self.body()?;
        if !self.eat(&Token::Comma) && !self.at(&Token::RBrace) {
            if !self.at_line_start() {
                return Err(self.expected("',' or '}'"));
            }
            // Just forgotten: the next arm starts here.
            let end = self.span_from(0).end;
            let found = self.found();
            let span = Span::new(end, end);
            self.report(ParseErrorKind::MissingComma { found }, span);
        }
        Ok(MatchArm {
            pattern,
            guard,
            body,
        })
    }

    pub(crate) fn match_expr(&mut self) -> Result<Expr> {
        let start = self.span().start;
        self.expect(&Token::Match, "'match'")?;
        self.match_after_word(start)
    }

    pub(crate) fn match_after_word(&mut self, start: usize) -> Result<Expr> {
        self.expect(&Token::LParen, "'('")?;
        let is_moved = !self.at_lambda() && self.eat(&Token::Move);
        let mode = if is_moved { Mode::Move } else { Mode::Read };
        let subject = Box::new(self.expr()?);
        self.expect(&Token::RParen, "')'")?;
        self.expect(&Token::LBrace, "'{'")?;
        let mut arms = Vec::new();
        loop {
            match self.arm() {
                Ok(arm) => arms.push(arm),
                Err(error) => {
                    self.record(error);
                    self.skip_arm();
                }
            }
            if self.eat(&Token::RBrace) {
                break;
            }
            if self.peek().is_none() || self.at_declaration() {
                return Err(self.expected("'}'"));
            }
        }
        self.match_question(start, &subject, &arms);
        let kind = ExprKind::Match {
            mode,
            subject,
            arms,
        };
        Ok(self.node(kind, start))
    }
}

/// What `yield each values` means: `{ for (x: T in values) { yield x; } }`. Each part has its own
/// position, and nobody can write the name of the variable.
fn each_value(keyword: Span, each: Span, ty: &rob_ast::Type, written: Mode, values: Expr) -> Expr {
    let end = values.span.end;
    let text = "each element";
    let element = Expr {
        kind: ExprKind::Ident(text.to_owned()),
        span: keyword,
    };
    let one = Expr {
        kind: ExprKind::Yield {
            value: Box::new(element),
            is_each: false,
        },
        span: Span::new(keyword.start, each.end),
    };
    let body = Span::new(each.start + 1, end);
    let turn = StmtKind::For {
        is_parallel: false,
        mode: match (written, ty.view_parts()) {
            (Mode::Move, _) => Mode::Move,
            (_, Some((true, _))) => Mode::Mut,
            _ => Mode::Read,
        },
        name: Name {
            text: text.to_owned(),
            span: each,
        },
        ty: ty.without_view(),
        each: Some(written),
        iterable: values,
        body: Block {
            statements: vec![Stmt {
                kind: StmtKind::Expr(one),
                span: body,
            }],
            value: None,
            span: body,
        },
    };
    let span = Span::new(each.start, end);
    let block = Block {
        statements: vec![Stmt { kind: turn, span }],
        value: None,
        span,
    };
    Expr {
        kind: ExprKind::Block(block),
        span,
    }
}
