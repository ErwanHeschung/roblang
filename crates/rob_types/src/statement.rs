//! Statements, and what a condition says about optional values.

use rob_ast::{Block, Expr, ExprKind, Literal, Mode, StmtKind};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::flow::{each_expr, each_in_block, join};
use crate::relation::{same, Upcast};
use crate::throws::call_span;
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
                let is_view = ty.view_parts().is_some();
                self.check_type(ty);
                let written = ty;
                let mut ty = self.lower(ty, None);
                if is_view {
                    self.views.insert(name.span);
                }
                let found = value.as_ref().map(|v| self.expr(v, Want::Type(&ty)));
                if let Some(found) = &found {
                    self.infer_parts(written, &mut ty, found);
                }
                let mutability = match (mutable, value) {
                    (true, _) => Mutability::Mutable,
                    (false, Some(_)) => Mutability::Immutable,
                    (false, None) => Mutability::Uninitialized,
                };
                self.declare(name.span, ty, mutability);
                if !mutable {
                    self.without_mut.insert(name.span);
                }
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
                is_parallel,
                mode,
                name,
                ty,
                iterable,
                body,
                ..
            } => {
                self.check_type(ty);
                let written = ty;
                let mut ty = self.lower(ty, None);
                let found = self.iterable(iterable, *mode, &ty);
                if let Some(element) = self.check_element(iterable, &found, &ty) {
                    self.infer_parts(written, &mut ty, &element);
                }
                if *mode == Mode::Mut {
                    self.check_changed_element(&found, &ty, iterable.span);
                    self.check_changing_loop(&found, iterable.span);
                }
                let mutability = match mode {
                    Mode::Mut => Mutability::Mutable,
                    _ => Mutability::Immutable,
                };
                self.declare(name.span, ty, mutability);
                for part in body.statements.iter().take_while(|s| s.kind.is_part()) {
                    if let StmtKind::Let { name, .. } = &part.kind {
                        self.pattern_names.insert(name.span);
                    }
                }
                self.forget_changes(|visit| {
                    // A function that yields continues between two turns.
                    each_expr(iterable, visit);
                    each_in_block(body, visit);
                });
                let before = self.facts.clone();
                let breaks = self.loop_body(body, before);
                for end in breaks {
                    self.facts = join(&self.facts, &end);
                }
                if *is_parallel {
                    let inside = Span::new(name.span.start, body.span.end);
                    self.check_parallel(inside, &found, *mode, iterable.span, body);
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

    /// Reads what a loop reads: a value, or the call of a function that yields.
    /// `element` is the type written in the loop. It is the one of the literal numbers.
    fn iterable(&mut self, iterable: &'a Expr, mode: Mode, element: &Ty) -> Ty {
        let call = match &iterable.kind {
            ExprKind::Call { callee, .. } => Some(call_span(callee)),
            _ => None,
        };
        let outer = std::mem::replace(&mut self.generator, call);
        let hint = iterable_of(element.clone());
        let found = self.infer(iterable, Some(&hint));
        self.generator = outer;
        self.each_call(iterable);
        let span = iterable.span;
        let passing = call.and_then(|call| self.calls.get(&call));
        let Some(passing) = passing.filter(|passing| passing.yields) else {
            self.check_given_elements(&found, mode, span);
            return found;
        };
        let (lends, changes) = (passing.lends, passing.lends_changes);
        let (message, help) = match mode {
            Mode::Mut if !changes => (
                "this function yields no element that can change",
                "it can only change if the function says 'yields mut view'",
            ),
            Mode::Move if lends => (
                "this function lends its elements, so the loop cannot take them",
                "remove 'move', and use 'clone()' to keep an element",
            ),
            Mode::Move => (
                "this function gives its elements, so the loop already owns them",
                "remove 'move'",
            ),
            _ => ("", ""),
        };
        if !message.is_empty() {
            self.error(Code::WrongYield, span, message).help = Some(help.to_owned());
        }
        // The call can be used as any other value that a loop reads.
        let ty = iterable_of(found);
        self.record(span, &ty);
        ty
    }

    /// `yield each values` gives the elements as they are: it neither copies nor keeps them.
    pub(crate) fn check_each(&mut self, mode: Mode, values: &Expr) {
        let call = match &values.kind {
            ExprKind::Call { callee, .. } => self.calls.get(&call_span(callee)),
            _ => None,
        };
        let is_given = call.is_some_and(|passing| passing.yields && !passing.lends);
        let is_lent = mode != Mode::Move && !is_given;
        let element = self.element.clone();
        let (message, help) = match (self.yields_views, is_lent) {
            (true, false) if !self.is_plain(&element) => (
                "these elements are new values, but this function yields a 'view'",
                "a view needs a value that exists before the call: remove 'view' from 'yields view'",
            ),
            (false, true) if !self.is_copied(&element) => (
                "these elements are lent, but this function gives its values",
                "say 'yields view', or give copies: 'for (x: T in values) { yield x.clone(); }'",
            ),
            _ => return,
        };
        self.error(Code::WrongYield, values.span, message).help = Some(help.to_owned());
    }

    /// Only the collections of the standard library can change or give their elements in a loop.
    fn check_given_elements(&mut self, ty: &Ty, mode: Mode, span: Span) {
        let object = match ty {
            Ty::Shared(inner) => inner,
            ty => ty,
        };
        let is_known = match object {
            Ty::Named { name, decl, .. } => {
                matches!(decl, Target::Std { .. }) && name != "Iterable"
            }
            Ty::Param { .. } => false,
            _ => true,
        };
        if mode == Mode::Read || is_known {
            return;
        }
        let iterable = rob_resolve::std_type("Iterable");
        if !iterable.is_some_and(|to| matches!(self.upcast(object, to), Upcast::Yes(_))) {
            return; // reported with the type of the elements
        }
        let verb = if mode == Mode::Mut { "change" } else { "take" };
        let message = format!("a loop cannot {verb} the elements of '{ty}'");
        let help = match mode {
            Mode::Mut => "write a method that 'yields mut view', and call it in the loop",
            _ => "write a method that 'yields' new values, and call it in the loop",
        };
        self.error(Code::WrongYield, span, message).help = Some(help.to_owned());
    }

    /// Checks the element type of a loop.
    fn check_element(&mut self, iterable: &Expr, found: &Ty, expected: &Ty) -> Option<Ty> {
        if matches!(found, Ty::Unknown) || *found == Ty::NOTHING {
            return None;
        }
        let is_nominal = self.nominal(found).is_some() || matches!(found, Ty::Param { .. });
        let iterable_type = rob_resolve::std_type("Iterable").filter(|_| is_nominal);
        let element = match iterable_type.map_or(Upcast::No, |to| self.upcast(found, to)) {
            Upcast::Yes(args) => args.into_iter().next().unwrap_or(Ty::Unknown),
            Upcast::Unknown => return None,
            Upcast::No => {
                self.not_iterable(found, iterable.span);
                return None;
            }
        };
        if !self.is_assignable(&element, expected) {
            let message = format!("the elements are '{element}', not '{expected}'");
            self.error(Code::TypeMismatch, iterable.span, message);
        }
        Some(element)
    }

    /// Completes `ty`, which is `written`, with the type of its value, and keeps it for the next steps.
    fn infer_parts(&mut self, written: &rob_ast::Type, ty: &mut Ty, found: &Ty) {
        if written.is_inferred() {
            complete(ty, found);
            self.record(written.span, ty);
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

fn complete(ty: &mut Ty, found: &Ty) {
    match (ty, found) {
        (ty @ Ty::Unknown, found) => *ty = found.clone(),
        (Ty::Tuple(items), Ty::Tuple(found)) => {
            for (ty, found) in items.iter_mut().zip(found) {
                complete(ty, found);
            }
        }
        _ => {}
    }
}

fn iterable_of(element: Ty) -> Ty {
    match rob_resolve::std_type("Iterable") {
        Some(decl) => Ty::Named {
            name: "Iterable".to_owned(),
            decl,
            args: vec![element],
        },
        None => Ty::Unknown,
    }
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
