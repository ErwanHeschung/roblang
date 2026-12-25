//! Statements, and what a condition says about optional values.

use rob_ast::{BinOp, Block, Expr, ExprKind, Literal, Mode, StmtKind, UnaryOp};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::relation::Upcast;
use crate::{Checker, Mutability, Ty, Want};

impl<'a> Checker<'a> {
    /// Reads a block. Its type is `Nothing` if its end is never reached.
    pub(crate) fn block(&mut self, block: &'a Block, want: Want) -> Ty {
        let outer = self.narrowed.clone();
        let mut ends = true;
        for statement in &block.statements {
            ends &= self.statement(&statement.kind);
        }
        let mut ty = Ty::UNIT;
        if let Some(value) = &block.value {
            ty = self.expr(value, want);
            if matches!(want, Want::Discard) && ty != Ty::NOTHING {
                ty = Ty::UNIT;
            }
        }
        self.narrowed = outer;
        if ends {
            ty
        } else {
            Ty::NOTHING
        }
    }

    /// Reads a statement, and returns whether the next one can run.
    fn statement(&mut self, statement: &'a StmtKind) -> bool {
        match statement {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                self.check_type(ty);
                let ty = self.lower(ty, None);
                let found = value.as_ref().map(|v| self.expr(v, Want::Type(&ty)));
                let mutability = match (mutable, value) {
                    (true, _) => Mutability::Mutable,
                    (false, Some(_)) => Mutability::Immutable,
                    (false, None) => Mutability::Uninitialized,
                };
                self.declare(name.span, ty, mutability);
                found != Some(Ty::NOTHING)
            }
            StmtKind::Expr(expr) => self.expr(expr, Want::Discard) != Ty::NOTHING,
            StmtKind::While { condition, body } => {
                self.expr(condition, Want::Type(&Ty::BOOL));
                let outer = self.narrowed.clone();
                self.narrow(condition, true);
                self.block(body, Want::Discard);
                self.narrowed = outer;
                let is_infinite = matches!(condition.kind, ExprKind::Literal(Literal::Bool(true)));
                !is_infinite || block_breaks(body)
            }
            StmtKind::For {
                mode,
                name,
                ty,
                iterable,
                body,
                ..
            } => {
                self.check_type(ty);
                let ty = self.lower(ty, None);
                let found = self.expr(iterable, Want::Any);
                self.check_element(iterable, &found, &ty);
                let mutability = match mode {
                    Mode::Mut => Mutability::Mutable,
                    _ => Mutability::Immutable,
                };
                self.declare(name.span, ty, mutability);
                self.block(body, Want::Discard);
                true
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                let mut ends = self.block(body, Want::Discard) != Ty::NOTHING;
                for catch in catches {
                    self.check_type(&catch.ty);
                    let ty = self.lower(&catch.ty, None);
                    self.declare(catch.name.span, ty, Mutability::Immutable);
                    ends |= self.block(&catch.body, Want::Discard) != Ty::NOTHING;
                }
                if let Some(finally) = finally {
                    ends &= self.block(finally, Want::Discard) != Ty::NOTHING;
                }
                ends
            }
        }
    }

    /// Checks the element type of a loop.
    fn check_element(&mut self, iterable: &Expr, found: &Ty, expected: &Ty) {
        if matches!(found, Ty::Unknown) || *found == Ty::NOTHING {
            return;
        }
        let is_nominal = self.nominal(found).is_some() || matches!(found, Ty::Param { .. });
        let iterable_type = rob_resolve::std_type("Iterable").filter(|_| is_nominal);
        let element = match iterable_type.map_or(Upcast::No, |to| self.upcast(found, to)) {
            Upcast::Yes(args) => args.into_iter().next().unwrap_or(Ty::Unknown),
            Upcast::Unknown => return,
            Upcast::No => return self.not_iterable(found, iterable.span),
        };
        if !self.is_assignable(&element, expected) {
            let message = format!("the elements are '{element}', not '{expected}'");
            self.error(Code::TypeMismatch, iterable.span, message);
        }
    }

    fn not_iterable(&mut self, ty: &Ty, span: Span) {
        let message = format!("a 'for' loop cannot read a value of type '{ty}'");
        let error = self.error(Code::TypeMismatch, span, message);
        if ty.as_numeric().is_some() {
            error.help = Some("to count, write a range such as '0..n'".to_owned());
        }
    }

    // Optional values

    /// Records which values exist when `condition` is `is_true`.
    pub(crate) fn narrow(&mut self, condition: &Expr, is_true: bool) {
        match &condition.kind {
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
            } => self.narrow(operand, !is_true),
            ExprKind::Binary { op, left, right } => match (op, is_true) {
                (BinOp::And, true) | (BinOp::Or, false) => {
                    self.narrow(left, is_true);
                    self.narrow(right, is_true);
                }
                (BinOp::NotEq, true) | (BinOp::Eq, false) => {
                    let is_null = |e: &Expr| matches!(e.kind, ExprKind::Literal(Literal::Null));
                    if is_null(right) {
                        self.exists(left);
                    } else if is_null(left) {
                        self.exists(right);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn exists(&mut self, expr: &Expr) {
        let target = self.resolved.targets.get(&expr.span);
        let Some(Target::Local(name) | Target::Field(name) | Target::Constant(name)) = target
        else {
            return;
        };
        if let Some(Ty::Option(inner)) = self.types.get(&expr.span) {
            let assignments = self.assignments.get(name).copied().unwrap_or(0);
            self.narrowed
                .insert(*name, ((**inner).clone(), assignments));
        }
    }
}

/// Whether a `break` leaves the loop that has this body.
fn block_breaks(block: &Block) -> bool {
    let statement = |kind: &StmtKind| match kind {
        StmtKind::Let { value, .. } => value.as_ref().is_some_and(breaks),
        StmtKind::Expr(expr) => breaks(expr),
        // A `break` in these belongs to them.
        StmtKind::While { .. } | StmtKind::For { .. } => false,
        StmtKind::Try {
            body,
            catches,
            finally,
        } => {
            block_breaks(body)
                || catches.iter().any(|catch| block_breaks(&catch.body))
                || finally.as_ref().is_some_and(block_breaks)
        }
    };
    block.statements.iter().any(|s| statement(&s.kind))
        || block.value.as_deref().is_some_and(breaks)
}

fn breaks(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Break => true,
        ExprKind::If {
            then, otherwise, ..
        } => block_breaks(then) || otherwise.as_deref().is_some_and(breaks),
        ExprKind::Match { arms, .. } => arms.iter().any(|arm| breaks(&arm.body)),
        ExprKind::Block(block) => block_breaks(block),
        ExprKind::Binary { right, .. } => breaks(right), // `x ?: break`
        _ => false,
    }
}
