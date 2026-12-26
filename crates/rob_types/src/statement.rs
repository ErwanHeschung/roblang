//! Statements, and what a condition says about optional values.

use rob_ast::{Block, Expr, ExprKind, Literal, Mode, StmtKind};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::flow::{each_expr, each_in_block, join};
use crate::relation::{same, Upcast};
use crate::{Checker, Mutability, Ty, Want};

impl<'a> Checker<'a> {
    /// Reads a block. Its type is `Nothing` if its end is never reached.
    pub(crate) fn block(&mut self, block: &'a Block, want: Want) -> Ty {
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
                if value.is_none() {
                    self.without_value.insert(name.span);
                    self.facts.unset(name.span);
                }
                found != Some(Ty::NOTHING)
            }
            StmtKind::Expr(expr) => self.expr(expr, Want::Discard) != Ty::NOTHING,
            StmtKind::While { condition, body } => {
                // The body can run before the condition is read again.
                self.forget_changes(|visit| {
                    each_expr(condition, visit);
                    each_in_block(body, visit);
                });
                self.expr(condition, Want::Type(&Ty::BOOL));
                let before = self.facts.clone();
                self.narrow(condition, true);
                let breaks = self.loop_body(body, before);
                self.narrow(condition, false);
                let is_infinite = matches!(condition.kind, ExprKind::Literal(Literal::Bool(true)));
                // An infinite loop only ends with a `break`.
                let end = (!is_infinite).then(|| self.facts.clone());
                let ends = end.into_iter().chain(breaks);
                if let Some(end) = ends.reduce(|a, b| join(&a, &b)) {
                    self.facts = end;
                }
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
                if *mode == Mode::Mut {
                    self.check_changed_element(&found, &ty, iterable.span);
                    self.check_changing_loop(&found, iterable.span);
                }
                let mutability = match mode {
                    Mode::Mut => Mutability::Mutable,
                    _ => Mutability::Immutable,
                };
                self.declare(name.span, ty, mutability);
                self.forget_changes(|visit| each_in_block(body, visit));
                let before = self.facts.clone();
                let breaks = self.loop_body(body, before);
                for end in breaks {
                    self.facts = join(&self.facts, &end);
                }
                true
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                let before = self.facts.clone();
                let mut ends = self.block(body, Want::Discard) != Ty::NOTHING;
                let mut after = ends.then(|| self.facts.clone());
                // The body can stop anywhere.
                self.facts = before;
                self.forget_block(body);
                let stopped = self.facts.clone();
                for catch in catches {
                    self.facts = stopped.clone();
                    self.check_type(&catch.ty);
                    let ty = self.lower(&catch.ty, None);
                    self.check_error(&ty, "catch", catch.ty.span);
                    self.declare(catch.name.span, ty, Mutability::Immutable);
                    if self.block(&catch.body, Want::Discard) != Ty::NOTHING {
                        ends = true;
                        after = Some(match after {
                            Some(after) => join(&after, &self.facts),
                            None => self.facts.clone(),
                        });
                    }
                }
                if let Some(finally) = finally {
                    self.facts = stopped;
                    for catch in catches {
                        self.forget_block(&catch.body);
                    }
                    ends &= self.block(finally, Want::Discard) != Ty::NOTHING;
                }
                if let Some(mut after) = after {
                    if finally.is_some() {
                        after.add_set(&self.facts);
                    }
                    self.facts = after;
                }
                if let Some(finally) = finally {
                    self.forget_block(finally);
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

    /// The loop can put any value of type `expected` in the place of an element.
    fn check_changed_element(&mut self, found: &Ty, expected: &Ty, span: Span) {
        if let Ty::Named { args, .. } = found {
            if let [element] = &args[..] {
                if self.is_assignable(element, expected) && !same(element, expected) {
                    let message =
                        format!("a 'mut' loop needs exactly the type of the elements, '{element}'");
                    self.error(Code::TypeMismatch, span, message);
                }
            }
        }
    }

    /// The elements of some types cannot change in place.
    fn check_changing_loop(&mut self, ty: &Ty, span: Span) {
        let help = if ty.is_std(&["Map"]) {
            "read the keys with 'keys()', and change each value with 'getMut(key)'"
        } else if ty.is_std(&["Set"]) {
            "a changed element could be at the wrong place: remove it, and add the new one"
        } else if ty.is_std(&["Range"]) {
            "remove 'mut': a range has no element to change"
        } else {
            return;
        };
        let message = format!("a loop cannot change the elements of '{ty}'");
        self.error(Code::NotMutable, span, message).help = Some(help.to_owned());
    }

    fn not_iterable(&mut self, ty: &Ty, span: Span) {
        let message = format!("a 'for' loop cannot read a value of type '{ty}'");
        let error = self.error(Code::TypeMismatch, span, message);
        if ty.as_numeric().is_some() {
            error.help = Some("to count, write a range such as '0..n'".to_owned());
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
