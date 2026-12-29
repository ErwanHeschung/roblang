use rob_ast::{
    Arg, BinOp, Expr, ExprKind, LambdaParam, Literal, MatchArm, Mode, Pattern, PatternKind, UnaryOp,
};
use rob_lexer::Token;

use crate::builder::Builder;

/// A name with this length or less stays with its first call: `x.first()`, then `.second()`.
const SHORT_NAME: usize = 3;

/// The operators of the same level can follow each other without parentheses.
fn level(op: BinOp) -> u8 {
    match op {
        BinOp::Elvis => 1,
        BinOp::Or => 2,
        BinOp::And => 3,
        BinOp::Eq | BinOp::NotEq => 4,
        BinOp::Less | BinOp::Greater | BinOp::LessEq | BinOp::GreaterEq => 5,
        BinOp::Range => 6,
        BinOp::BitOr => 7,
        BinOp::BitXor => 8,
        BinOp::BitAnd => 9,
        BinOp::Shl | BinOp::Shr | BinOp::UnsignedShr => 10,
        BinOp::Add | BinOp::Sub => 11,
        BinOp::Mul | BinOp::Div | BinOp::Rem => 12,
    }
}

/// What a postfix operator is on.
fn object(expr: &Expr) -> Option<&Expr> {
    let object = match &expr.kind {
        ExprKind::Member { object, .. } => object,
        ExprKind::TupleIndex { tuple, .. } => tuple,
        ExprKind::Call { callee, .. } => callee,
        _ => return None,
    };
    Some(object)
}

impl<'a> Builder<'a> {
    pub fn expr(&mut self, expr: &'a Expr) {
        self.comments();
        self.in_parentheses(expr.span.start, |b| b.bare_expr(expr));
    }

    fn bare_expr(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Literal(Literal::Unit) => {
                self.token();
                self.token();
            }
            ExprKind::Literal(_)
            | ExprKind::Str(_)
            | ExprKind::Ident(_)
            | ExprKind::This
            | ExprKind::Super
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Error => self.token(),
            ExprKind::Unary { op, operand } => self.unary(*op, operand),
            ExprKind::Binary {
                op: BinOp::Range,
                left,
                right,
            } => {
                self.expr(left);
                self.token();
                self.expr(right);
            }
            ExprKind::Binary { .. } => {
                self.open();
                self.binary(expr, true);
                self.close_group();
            }
            ExprKind::Is { value, ty } | ExprKind::Cast { value, ty } => {
                self.expr(value);
                self.text(" ");
                self.token_and_space();
                self.ty(ty);
            }
            ExprKind::Assign { op, target, value } => {
                self.expr(target);
                self.text(" ");
                self.operator(*op);
                self.expr(value);
            }
            ExprKind::Member { .. } | ExprKind::TupleIndex { .. } | ExprKind::Call { .. } => {
                self.chain(expr)
            }
            ExprKind::Weak(value) => {
                self.token();
                self.expr(value);
            }
            ExprKind::Lambda {
                captures_by_move,
                params,
                body,
            } => {
                if *captures_by_move {
                    self.token_and_space();
                }
                self.list(params, |b, LambdaParam { mode, ty, .. }| {
                    b.mode(*mode);
                    b.typed_name(ty);
                });
                self.text(" ");
                self.token_and_space();
                self.expr(body);
            }
            ExprKind::Tuple(items) => self.list(items, Self::expr),
            ExprKind::If { .. } => {
                let is_short = self.is_short_if(expr);
                self.open();
                self.if_expr(expr, is_short);
                self.close_braces();
            }
            ExprKind::Match {
                mode,
                subject,
                arms,
            } => match rob_ast::question(arms) {
                Some(pattern) => {
                    self.expr(subject);
                    self.text(" ");
                    self.token_and_space();
                    self.pattern(pattern);
                }
                None => self.match_expr(*mode, subject, arms),
            },
            ExprKind::Block(block) => {
                let is_short = self.is_short(block);
                self.open();
                self.block(block, is_short);
                self.close_braces();
            }
            ExprKind::Return(value) => {
                self.token();
                if let Some(value) = value {
                    self.text(" ");
                    self.expr(value);
                }
            }
            ExprKind::Yield { value, is_each } => {
                self.token_and_space();
                match value.yielded_values().filter(|_| *is_each) {
                    Some((mode, values)) => {
                        self.token_and_space();
                        if mode != Mode::Read {
                            self.token_and_space();
                        }
                        self.expr(values);
                    }
                    None => self.expr(value),
                }
            }
            ExprKind::Throw(value) => {
                self.token_and_space();
                self.expr(value);
            }
        }
    }

    fn unary(&mut self, op: UnaryOp, operand: &'a Expr) {
        // `!!x` is one token and two operators.
        if let (true, ExprKind::Unary { operand, .. }) = (self.at(&Token::BangBang), &operand.kind)
        {
            self.token();
            return self.expr(operand);
        }
        self.token();
        let would_join = match op {
            UnaryOp::Neg => self.at(&Token::Minus),
            UnaryOp::Not => self.at(&Token::Bang) || self.at(&Token::BangBang),
            UnaryOp::BitNot => false,
            UnaryOp::Await | UnaryOp::Try | UnaryOp::Shared => true,
        };
        if would_join {
            self.text(" ");
        }
        self.expr(operand);
    }

    /// An operator and a space. `>>` is two tokens, and `>>>` three.
    fn operator(&mut self, op: Option<BinOp>) {
        let others = match op {
            Some(BinOp::Shr) => 1,
            Some(BinOp::UnsignedShr) => 2,
            _ => 0,
        };
        for _ in 0..others {
            self.token();
        }
        self.token_and_space();
    }

    /// Operators of the same level. A new line starts with one.
    fn binary(&mut self, expr: &'a Expr, is_indented: bool) {
        let mut operands = Vec::new();
        let mut first = expr;
        let own = match &expr.kind {
            ExprKind::Binary { op, .. } => level(*op),
            _ => return self.expr(expr),
        };
        while let ExprKind::Binary { op, left, right } = &first.kind {
            // Something in parentheses starts after them.
            if level(*op) != own || first.span.start != expr.span.start {
                break;
            }
            operands.push((*op, right));
            first = left;
        }
        self.expr(first);
        if is_indented {
            self.open();
        }
        for (op, operand) in operands.into_iter().rev() {
            self.line();
            self.operator(Some(op));
            self.expr(operand);
        }
        if is_indented {
            self.close_indent();
        }
    }

    /// `(condition)`, after `if`, `while` or `match`.
    pub fn condition(&mut self, expr: &'a Expr) {
        self.condition_with(Mode::Read, expr);
    }

    fn condition_with(&mut self, mode: Mode, expr: &'a Expr) {
        self.open();
        self.token();
        self.open();
        self.soft();
        self.comments();
        self.mode(mode);
        let is_bare = self.start() == expr.span.start && !self.at(&Token::LParen);
        match &expr.kind {
            ExprKind::Binary { op, .. } if is_bare && *op != BinOp::Range => {
                self.binary(expr, false);
            }
            _ => self.expr(expr),
        }
        self.close_indent();
        self.soft();
        self.token();
        self.close_group();
    }

    /// `object.name(...)[...]`. With several calls that do not fit, each one has its line.
    fn chain(&mut self, expr: &'a Expr) {
        let mut links = Vec::new();
        let mut base = expr;
        while let Some(object) = object(base) {
            links.push(base);
            base = object;
            // Something in parentheses starts after them.
            if object.span.start != expr.span.start {
                break;
            }
        }
        links.reverse();
        let is_call = |index: usize| {
            let next = links.get(index + 1).map(|link: &&Expr| &link.kind);
            matches!(links[index].kind, ExprKind::Member { .. })
                && matches!(next, Some(ExprKind::Call { .. }))
        };
        let mut calls: Vec<usize> = (0..links.len()).filter(|index| is_call(*index)).collect();
        let stays = match &base.kind {
            ExprKind::Ident(name) => {
                name.starts_with(char::is_uppercase) || name.len() <= SHORT_NAME
            }
            ExprKind::This | ExprKind::Super => true,
            _ => false,
        };
        if stays && calls.first() == Some(&0) {
            calls.remove(0);
        }
        if calls.len() < 2 {
            calls.clear();
        }
        self.open();
        self.expr(base);
        for (index, link) in links.iter().enumerate() {
            if calls.first() == Some(&index) {
                self.open();
            }
            if calls.contains(&index) {
                self.soft();
            }
            self.link(link);
        }
        if !calls.is_empty() {
            self.close_indent();
        }
        self.close_group();
    }

    fn link(&mut self, link: &'a Expr) {
        match &link.kind {
            ExprKind::Call {
                type_args, args, ..
            } => {
                if !type_args.is_empty() {
                    self.short_list(type_args, Self::ty);
                }
                self.args(args);
            }
            _ => {
                self.token();
                self.token();
            }
        }
    }

    pub fn args(&mut self, args: &'a [Arg]) {
        // `print(join(` and not one more line for `join`.
        if let [only] = args {
            let is_call = match &only.value.kind {
                ExprKind::Call { args, .. } => !args.is_empty(),
                _ => false,
            };
            if is_call {
                return self.short_list(args, Self::arg);
            }
        }
        let is_literal = |arg: &Arg| matches!(arg.value.kind, ExprKind::Literal(_));
        if args.len() > 1 && args.iter().all(is_literal) {
            return self.filled(args);
        }
        self.list(args, Self::arg);
    }

    /// As many values as possible on each line.
    fn filled(&mut self, args: &'a [Arg]) {
        self.open();
        self.token();
        self.open();
        self.soft();
        for (index, arg) in args.iter().enumerate() {
            if index > 0 {
                self.token();
                self.open();
                self.line();
                self.close_group();
            }
            self.arg(arg);
        }
        self.close_indent();
        self.soft();
        self.token();
        self.close_group();
    }

    fn arg(&mut self, arg: &'a Arg) {
        if arg.name.is_some() {
            self.token();
            self.text(" ");
            self.token_and_space();
        }
        self.mode(arg.mode);
        self.expr(&arg.value);
    }

    fn match_expr(&mut self, mode: Mode, subject: &'a Expr, arms: &'a [MatchArm]) {
        self.open();
        self.token_and_space();
        self.condition_with(mode, subject);
        self.text(" ");
        let first = arms.first().map(|arm| arm.pattern.span.start);
        let is_short = self.is_on_same_line(first);
        self.token();
        self.open();
        for (index, arm) in arms.iter().enumerate() {
            self.separate(index, is_short);
            self.comments();
            self.pattern(&arm.pattern);
            if let Some(guard) = &arm.guard {
                self.text(" ");
                self.token_and_space();
                self.expr(guard);
            }
            self.text(" ");
            self.token_and_space();
            self.expr(&arm.body);
            if self.at(&Token::Comma) {
                match index + 1 == arms.len() {
                    true => self.skip(),
                    false => self.token(),
                }
            }
        }
        self.end_braces(is_short);
        self.close_braces();
    }

    fn pattern(&mut self, pattern: &'a Pattern) {
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Str(_)
            | PatternKind::Name(_) => self.token(),
            PatternKind::Negative(_) => {
                self.token();
                self.token();
            }
            PatternKind::Range(first, last) => {
                self.pattern(first);
                self.token();
                self.pattern(last);
            }
            PatternKind::Variant { path, fields } => {
                self.path(path);
                if !fields.is_empty() {
                    self.list(fields, |b, (name, pattern)| {
                        if name.is_some() {
                            b.token();
                            b.text(" ");
                            b.token_and_space();
                        }
                        b.pattern(pattern);
                    });
                }
            }
            PatternKind::Tuple(items) => self.list(items, Self::pattern),
            PatternKind::Or(items) => {
                self.open();
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        self.line();
                        self.token_and_space();
                    }
                    self.pattern(item);
                }
                self.close_group();
            }
        }
    }
}
