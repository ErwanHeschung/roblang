//! Literals and operators.

use rob_ast::{BinOp, Expr, ExprKind, Literal, UnaryOp};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::flow::join;
use crate::throws::call_span;
use crate::{Checker, Prim, Ty, Want};

/// Whether `expr` only contains literal numbers, so that its type depends on its use.
pub(crate) fn is_literal_number(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => matches!(literal, Literal::Int(_) | Literal::Float(_)),
        ExprKind::Unary { op, operand } => {
            matches!(op, UnaryOp::Neg | UnaryOp::BitNot) && is_literal_number(operand)
        }
        ExprKind::Binary { op, left, right } => {
            (is_arithmetic(*op) || op.is_bitwise())
                && is_literal_number(left)
                && is_literal_number(right)
        }
        _ => false,
    }
}

pub(crate) fn has_float(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => matches!(literal, Literal::Float(_)),
        ExprKind::Unary { operand, .. } => has_float(operand),
        ExprKind::Binary { op, left, .. } if op.is_shift() => has_float(left),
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
        ExprKind::Binary { op, left, .. } if op.is_shift() => literal_fits(left, prim),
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

fn is_integer(prim: Prim) -> bool {
    prim.max_integer().is_some()
}

/// What replaces an operator on bits between two `Bool`.
fn for_bools(op: BinOp) -> Option<&'static str> {
    match op {
        BinOp::BitAnd => Some("&&"),
        BinOp::BitOr => Some("||"),
        BinOp::BitXor => Some("!="),
        _ => None,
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
            Literal::Unit => Ty::UNIT,
        }
    }

    pub(crate) fn integer(
        &mut self,
        value: u64,
        is_negative: bool,
        span: Span,
        hint: Option<&Ty>,
    ) -> Ty {
        let prim = hint.and_then(Ty::as_numeric).unwrap_or(Prim::Long);
        // `0xFFFFFFFF` writes the 32 bits of an `Int`, so it is -1. Not for a `Byte`: `b & 0xFF`
        // would be `b`.
        let last = match prim {
            Prim::Int => u64::from(u32::MAX),
            Prim::Long => u64::MAX,
            _ => 0,
        };
        let is_bits = !is_negative && self.source[span.start..].starts_with("0x");
        if !integer_fits(value, prim, is_negative) && !(is_bits && value <= last) {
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
            UnaryOp::Neg => {
                if let ExprKind::Literal(Literal::Int(value)) = &operand.kind {
                    let ty = self.integer(*value, op == UnaryOp::Neg, span, hint);
                    self.record(operand.span, &ty);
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
            UnaryOp::BitNot => {
                let ty = self.infer(operand, hint);
                match ty {
                    Ty::Prim(prim) if is_integer(prim) || prim == Prim::Nothing => ty,
                    Ty::Unknown => ty,
                    _ => {
                        let message = format!("'~' cannot be applied to '{ty}'");
                        let error = self.error(Code::InvalidOperands, span, message);
                        if ty == Ty::BOOL {
                            error.help = Some("write '!' for the opposite of a 'Bool'".to_owned());
                        }
                        Ty::Unknown
                    }
                }
            }
            UnaryOp::Try => self.infer(operand, hint),
            UnaryOp::Await => {
                let ty = self.infer(operand, hint);
                let call = match &operand.kind {
                    ExprKind::Call { callee, .. } => self.calls.get(&call_span(callee)),
                    _ => None,
                };
                match ty {
                    ty if call.is_some_and(|call| call.is_async) => ty,
                    Ty::Unknown => ty,
                    Ty::Named { args, .. } if ty.is_std(&["Task"]) => {
                        // Without an argument, there is already an error.
                        args.into_iter().next().unwrap_or(Ty::Unknown)
                    }
                    _ => {
                        let message =
                            format!("'await' needs an 'async' call or a 'Task', not a '{ty}'");
                        let is_try = matches!(
                            &operand.kind,
                            ExprKind::Unary {
                                op: UnaryOp::Try,
                                ..
                            }
                        );
                        let help = is_try.then(|| "write 'try await', not 'await try'".to_owned());
                        self.error(Code::WrongAwait, span, message).help = help;
                        ty
                    }
                }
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
                let (a, b) = self.operands(left, right, None, false);
                if !self.is_assignable(&a, &b) && !self.is_assignable(&b, &a) {
                    let none = Ty::none();
                    let (message, help) = match (&a, &b) {
                        (ty, other) | (other, ty) if *other == none => {
                            (format!("'{ty}' is never absent"), None)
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
                let (a, b) = self.operands(left, right, None, true);
                let is_same = self.is_assignable(&a, &b) || self.is_assignable(&b, &a);
                if !is_same || !self.is_ordered(&a) || !self.is_ordered(&b) {
                    self.invalid_operands(op, &a, &b, span);
                }
                Ty::BOOL
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let (a, b) = self.operands(left, right, hint, true);
                self.arithmetic(op, &a, &b, span)
            }
            BinOp::BitOr | BinOp::BitXor | BinOp::BitAnd => {
                let (a, b) = self.operands(left, right, hint, true);
                self.bitwise(op, &a, &b, span)
            }
            BinOp::Shl | BinOp::Shr | BinOp::UnsignedShr => {
                let ty = self.infer(left, hint);
                self.shift(op, &ty, right, span)
            }
        }
    }

    pub(crate) fn bitwise(&mut self, op: BinOp, a: &Ty, b: &Ty, span: Span) -> Ty {
        match (a, b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Ty::Unknown,
            (Ty::Prim(Prim::Nothing), _) | (_, Ty::Prim(Prim::Nothing)) => Ty::NOTHING,
            (Ty::Prim(x), Ty::Prim(y)) if x == y && is_integer(*x) => a.clone(),
            _ => {
                self.invalid_operands(op, a, b, span);
                Ty::Unknown
            }
        }
    }

    /// A shift has the type of its left side. The number of steps is an `Int`.
    pub(crate) fn shift(&mut self, op: BinOp, ty: &Ty, steps: &'a Expr, span: Span) -> Ty {
        let int = Ty::Prim(Prim::Int);
        let found = self.infer(steps, Some(&int));
        let prim = match (ty, &found) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => return Ty::Unknown,
            (Ty::Prim(Prim::Nothing), _) | (_, Ty::Prim(Prim::Nothing)) => return Ty::NOTHING,
            (Ty::Prim(prim), _) if is_integer(*prim) && found == int => *prim,
            (Ty::Prim(prim), Ty::Prim(Prim::Long)) if is_integer(*prim) => {
                let message = format!("'{}' needs an 'Int' on its right, not 'Long'", op.symbol());
                let error = self.error(Code::InvalidOperands, span, message);
                error.help = Some("convert it with '.toInt()'".to_owned());
                return Ty::Unknown;
            }
            _ => {
                self.invalid_operands(op, ty, &found, span);
                return Ty::Unknown;
            }
        };
        let bits = prim.max_integer().map_or(0, |max| max.count_ones() + 1);
        let is_wrong = match &steps.kind {
            ExprKind::Literal(Literal::Int(steps)) => *steps >= u64::from(bits),
            ExprKind::Unary { op, operand } => *op == UnaryOp::Neg && is_literal_number(operand),
            _ => false,
        };
        if is_wrong {
            let message = format!("'{}' only has {bits} bits", prim.name());
            let error = self.error(Code::LiteralOutOfRange, steps.span, message);
            error.help = Some(format!("write a number from 0 to {}", bits - 1));
        }
        ty.clone()
    }

    /// Reads two operands. A literal number takes the type of the other operand.
    /// `is_same` says that both sides must have the same type.
    fn operands(
        &mut self,
        left: &'a Expr,
        right: &'a Expr,
        hint: Option<&Ty>,
        is_same: bool,
    ) -> (Ty, Ty) {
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
                let b = match is_same {
                    true => self.same_number(right, &a),
                    false => self.infer(right, Some(&a)),
                };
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
                self.record(literal.span, other);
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
            (Ty::Prim(Prim::String), Ty::Prim(Prim::String | Prim::Char)) if op == BinOp::Add => {
                a.clone()
            }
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
            Some("a value can be absent: use '?:', 'match' or a '!= None' test".to_owned())
        } else if let (true, Some(symbol)) = (*a == Ty::BOOL && *b == Ty::BOOL, for_bools(op)) {
            Some(format!("write '{symbol}' between two 'Bool'"))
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
