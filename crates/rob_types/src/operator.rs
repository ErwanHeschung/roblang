//! Literals and operators.

use rob_ast::{BinOp, Expr, ExprKind, Literal, UnaryOp};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::flow::join;
use crate::{Checker, Prim, Ty, Want};

/// Whether `expr` only contains literal numbers, so that its type depends on its use.
pub(crate) fn is_literal_number(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => matches!(literal, Literal::Int(_) | Literal::Float(_)),
        ExprKind::Unary { op, operand } => {
            matches!(op, UnaryOp::Neg | UnaryOp::Plus) && is_literal_number(operand)
        }
        ExprKind::Binary { op, left, right } => {
            is_arithmetic(*op) && is_literal_number(left) && is_literal_number(right)
        }
        _ => false,
    }
}

pub(crate) fn has_float(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => matches!(literal, Literal::Float(_)),
        ExprKind::Unary { operand, .. } => has_float(operand),
        ExprKind::Binary { left, right, .. } => has_float(left) || has_float(right),
        _ => false,
    }
}

/// Whether the literal numbers of `expr` can have the type `prim`.
pub(crate) fn literal_fits(expr: &Expr, prim: Prim) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Int(value)) => integer_fits(*value, prim, false),
        ExprKind::Literal(Literal::Float(_)) => prim.is_float(),
        ExprKind::Unary { op, operand } => match operand.kind {
            ExprKind::Literal(Literal::Int(value)) => {
                integer_fits(value, prim, *op == UnaryOp::Neg)
            }
            _ => literal_fits(operand, prim),
        },
        ExprKind::Binary { left, right, .. } => {
            literal_fits(left, prim) && literal_fits(right, prim)
        }
        _ => false,
    }
}

fn integer_fits(value: u64, prim: Prim, is_negative: bool) -> bool {
    match prim {
        Prim::Float => value as f32 as u128 == u128::from(value),
        Prim::Double => value as f64 as u128 == u128::from(value),
        _ => prim
            .max_integer()
            .is_some_and(|max| value <= max + u64::from(is_negative)),
    }
}

fn is_arithmetic(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
    )
}

impl<'a> Checker<'a> {
    pub(crate) fn literal(&mut self, literal: &Literal, span: Span, hint: Option<&Ty>) -> Ty {
        match literal {
            Literal::Int(value) => self.integer(*value, false, span, hint),
            Literal::Float(value) => {
                let is_single = hint.and_then(Ty::as_numeric) == Some(Prim::Float);
                let is_infinite = value.is_infinite() || is_single && (*value as f32).is_infinite();
                let prim = if is_single { Prim::Float } else { Prim::Double };
                if is_infinite {
                    self.out_of_range(prim, span);
                }
                Ty::Prim(prim)
            }
            Literal::Char(_) => Ty::Prim(Prim::Char),
            Literal::Bool(_) => Ty::BOOL,
            Literal::Null => Ty::null(),
            Literal::Unit => Ty::UNIT,
        }
    }

    fn integer(&mut self, value: u64, is_negative: bool, span: Span, hint: Option<&Ty>) -> Ty {
        let prim = hint.and_then(Ty::as_numeric).unwrap_or(Prim::Long);
        if !integer_fits(value, prim, is_negative) {
            self.out_of_range(prim, span);
        }
        Ty::Prim(prim)
    }

    fn out_of_range(&mut self, prim: Prim, span: Span) {
        let text = &self.source[span.start..span.end];
        let message = format!("{text} does not fit in '{}'", prim.name());
        let help = match prim.max_integer() {
            Some(max) => format!("'{}' goes from -{} to {max}", prim.name(), max + 1),
            None => format!("'{}' cannot represent it exactly", prim.name()),
        };
        self.error(Code::LiteralOutOfRange, span, message).help = Some(help);
    }

    pub(crate) fn unary(
        &mut self,
        op: UnaryOp,
        operand: &'a Expr,
        span: Span,
        hint: Option<&Ty>,
    ) -> Ty {
        match op {
            UnaryOp::Not => {
                self.expr(operand, Want::Type(&Ty::BOOL));
                Ty::BOOL
            }
            UnaryOp::Neg | UnaryOp::Plus => {
                if let ExprKind::Literal(Literal::Int(value)) = &operand.kind {
                    let ty = self.integer(*value, op == UnaryOp::Neg, span, hint);
                    self.types.insert(operand.span, ty.clone());
                    return ty;
                }
                let ty = self.infer(operand, hint);
                match ty {
                    Ty::Prim(prim) if prim.is_numeric() || prim == Prim::Nothing => ty,
                    Ty::Unknown => ty,
                    Ty::Param { .. } if self.has_interface(&ty, "Numeric") => ty,
                    _ => {
                        let message = format!("'{}' cannot be applied to '{ty}'", op.symbol());
                        self.error(Code::InvalidOperands, span, message);
                        Ty::Unknown
                    }
                }
            }
            UnaryOp::Try => self.infer(operand, hint),
            UnaryOp::Await => {
                self.infer(operand, hint);
                Ty::Unknown // #51
            }
            UnaryOp::Shared => {
                let mut hint = hint;
                while let Some(Ty::Option(inner)) = hint {
                    hint = Some(inner);
                }
                let hint = match hint {
                    Some(Ty::Shared(inner)) => Some(&**inner),
                    _ => None,
                };
                match self.infer(operand, hint) {
                    Ty::Unknown => Ty::Unknown,
                    ty => Ty::Shared(Box::new(ty)),
                }
            }
        }
    }

    pub(crate) fn binary(
        &mut self,
        op: BinOp,
        left: &'a Expr,
        right: &'a Expr,
        span: Span,
        hint: Option<&Ty>,
    ) -> Ty {
        match op {
            BinOp::And | BinOp::Or => {
                self.expr(left, Want::Type(&Ty::BOOL));
                // The right side is only read if the left one is true, or false for `||`.
                let before = self.facts.clone();
                self.narrow(left, op == BinOp::And);
                self.expr(right, Want::Type(&Ty::BOOL));
                self.facts = join(&before, &self.facts);
                Ty::BOOL
            }
            BinOp::Range => {
                let int = Ty::Prim(Prim::Int);
                self.expr(left, Want::Type(&int));
                self.expr(right, Want::Type(&int));
                match rob_resolve::std_type("Range") {
                    Some(decl) => Ty::Named {
                        name: "Range".to_owned(),
                        decl,
                        args: Vec::new(),
                    },
                    None => Ty::Unknown,
                }
            }
            BinOp::Elvis => self.elvis(left, right, hint),
            BinOp::Eq | BinOp::NotEq => {
                let (a, b) = self.operands(left, right, None);
                if !self.is_assignable(&a, &b) && !self.is_assignable(&b, &a) {
                    let null = Ty::null();
                    let (message, help) = match (&a, &b) {
                        (ty, other) | (other, ty) if *other == null => {
                            (format!("'{ty}' is never null"), None)
                        }
                        _ => {
                            let help = self.conversion(&a, &b);
                            (format!("cannot compare '{a}' and '{b}'"), help)
                        }
                    };
                    self.error(Code::InvalidOperands, span, message).help = help;
                }
                Ty::BOOL
            }
            BinOp::Less | BinOp::Greater | BinOp::LessEq | BinOp::GreaterEq => {
                let (a, b) = self.operands(left, right, None);
                let is_same = self.is_assignable(&a, &b) || self.is_assignable(&b, &a);
                if !is_same || !self.is_ordered(&a) || !self.is_ordered(&b) {
                    self.invalid_operands(op, &a, &b, span);
                }
                Ty::BOOL
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let (a, b) = self.operands(left, right, hint);
                self.arithmetic(op, &a, &b, span)
            }
        }
    }

    /// Reads two operands. A literal number takes the type of the other operand.
    fn operands(&mut self, left: &'a Expr, right: &'a Expr, hint: Option<&Ty>) -> (Ty, Ty) {
        let double = Ty::Prim(Prim::Double);
        match (is_literal_number(left), is_literal_number(right)) {
            (true, true) => {
                let hint = match hint.filter(|ty| ty.as_numeric().is_some()) {
                    None if has_float(left) || has_float(right) => Some(&double),
                    hint => hint,
                };
                (self.infer(left, hint), self.infer(right, hint))
            }
            (true, false) => {
                let b = self.infer(right, hint);
                (self.literal_operand(left, &b), b)
            }
            (false, true) => {
                let a = self.infer(left, hint);
                let b = self.literal_operand(right, &a);
                (a, b)
            }
            (false, false) => {
                let a = self.infer(left, hint);
                let b = self.infer(right, Some(&a));
                (a, b)
            }
        }
    }

    fn literal_operand(&mut self, literal: &'a Expr, other: &Ty) -> Ty {
        let ty = self.infer(literal, Some(other));
        match other {
            Ty::Unknown => Ty::Unknown,
            // The number is converted in each version of the code.
            Ty::Param { .. } if self.has_interface(other, "Numeric") => {
                self.types.insert(literal.span, other.clone());
                other.clone()
            }
            _ => ty,
        }
    }

    pub(crate) fn arithmetic(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) -> Ty {
        match (a, b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Ty::Unknown,
            (Ty::Param { .. }, Ty::Param { .. }) if a == b && self.has_interface(a, "Numeric") => {
                a.clone()
            }
            (Ty::Prim(Prim::Nothing), _) | (_, Ty::Prim(Prim::Nothing)) => Ty::NOTHING,
            (Ty::Prim(x), Ty::Prim(y)) if x == y && x.is_numeric() => a.clone(),
            (Ty::Prim(Prim::String), Ty::Prim(Prim::String)) if op == BinOp::Add => a.clone(),
            _ => {
                self.invalid_operands(op, a, b, span);
                Ty::Unknown
            }
        }
    }

    fn invalid_operands(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) {
        let symbol = op.symbol();
        let message = format!("'{symbol}' cannot be applied to '{a}' and '{b}'");
        let is_text = [a, b].contains(&&Ty::STRING);
        let help = if [a, b].iter().any(|ty| matches!(ty, Ty::Option(_))) {
            Some("a value can be absent: use '?:', 'match' or a '!= null' test".to_owned())
        } else if is_text && op == BinOp::Add {
            Some("write \"${a}${b}\" to put values in a text".to_owned())
        } else {
            self.conversion(a, b)
        };
        self.error(Code::InvalidOperands, span, message).help = help;
    }

    /// The advice for two different numeric types.
    fn conversion(&self, a: &Ty, b: &Ty) -> Option<String> {
        let (Ty::Prim(a), Ty::Prim(b)) = (a, b) else {
            return None;
        };
        let (from, to) = if a.widens_to(*b) {
            (a, b)
        } else if b.widens_to(*a) {
            (b, a)
        } else {
            return None;
        };
        let (from, to) = (from.name(), to.name());
        Some(format!("convert the '{from}' with '.to{to}()'"))
    }

    fn elvis(&mut self, left: &'a Expr, right: &'a Expr, hint: Option<&Ty>) -> Ty {
        let optional = hint.map(|ty| Ty::Option(Box::new(ty.clone())));
        let inner = match self.infer(left, optional.as_ref()) {
            Ty::Option(inner) => *inner,
            Ty::Unknown => Ty::Unknown,
            ty => {
                self.not_optional("?:", &ty, left.span);
                ty
            }
        };
        let hint = if inner == Ty::Unknown {
            hint
        } else {
            Some(&inner)
        };
        let before = self.facts.clone();
        let other = self.infer(right, hint);
        if other == Ty::NOTHING {
            // `x ?: return`
            self.facts = before;
            self.exists(left);
        } else {
            self.facts = join(&before, &self.facts);
        }
        if is_literal_number(right) && inner == Ty::Unknown {
            return Ty::Unknown;
        }
        match self.common(&inner, &other) {
            Some(ty) => ty,
            None => {
                self.expect_type(right, &other, &inner);
                inner
            }
        }
    }

    pub(crate) fn not_optional(&mut self, symbol: &str, ty: &Ty, span: Span) {
        let message = format!("'{symbol}' is useless: '{ty}' is never absent");
        self.error(Code::NotOptional, span, message);
    }
}
