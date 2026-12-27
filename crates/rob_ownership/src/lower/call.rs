//! Calls and lambdas.

use std::collections::BTreeSet;
use std::slice;

use rob_ast::{Arg, Expr, ExprKind, LambdaParam, Mode};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::{Passing, Prim, Ty};

use super::access::Together;
use super::{Frame, Lowering, Result, Want};
use crate::drops::Exit;
use crate::graph::{Event, Place, Root, UseKind};
use crate::report::Owner;

impl Lowering<'_, '_> {
    /// The position that identifies a call for the type checker.
    pub(super) fn passing(&self, callee: &Expr) -> Option<&Passing> {
        let span = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        self.checker.checked.calls.get(&span)
    }

    /// Whether this is the `Some` of an optional value.
    pub(super) fn is_some(&self, callee: &Expr) -> bool {
        let target = self.checker.resolved.targets.get(&callee.span);
        matches!(&callee.kind, ExprKind::Ident(name) if name == "Some")
            && matches!(target, Some(Target::Std { .. }))
    }

    pub(super) fn call(&mut self, expr: &Expr, callee: &Expr, args: &[Arg], want: Want) {
        // `Some(x)` in a `view T?` is a view of `x`.
        if want == Want::Read && self.is_some(callee) {
            for arg in args {
                match arg.mode {
                    Mode::Move => self.keep(&arg.value),
                    _ => self.read(&arg.value),
                }
            }
            return;
        }
        let passing = self.passing(callee);
        let receiver = passing.and_then(|passing| passing.receiver);
        let lends = passing.is_some_and(|passing| passing.lends);
        let is_moved = receiver == Some(Mode::Move);
        let log = passing.and_then(Passing::log);
        let span = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        let changes = receiver == Some(Mode::Mut);
        let mut together = Together::default();
        let start = self.accesses.len();
        let mut is_safe = false;
        let mut consumed = None;
        match &callee.kind {
            ExprKind::Member { object, name, safe } => {
                is_safe = *safe;
                if self.checker.is_named_variant(name) || self.is_type(object) {
                    // Nothing to read.
                } else if is_moved && self.find(object).is_none() {
                    self.expr(object, Want::Own);
                    if self.is_shared(object) {
                        self.checker.not_owned(None, Owner::Handles, object.span);
                    }
                } else {
                    let params = passing.map_or(Vec::new(), |passing| passing.params.clone());
                    self.note_part(object, &name.text, args, &params);
                    self.delay(object);
                    match changes {
                        true => self.change(object),
                        false => self.read(object),
                    }
                    consumed = is_moved.then_some(&**object);
                    let mode = if changes { Mode::Mut } else { Mode::Read };
                    self.hold(&mut together, object, mode, start);
                }
            }
            ExprKind::Ident(_) => match self.find(callee) {
                Some(_) => self.read(callee),
                None if receiver.is_some() => {
                    let this = Place::new(Root::This);
                    self.capture(&this, false);
                    let kind = match changes {
                        true => UseKind::Change,
                        false => UseKind::Read,
                    };
                    self.delayed = Some(Vec::new());
                    self.access(this.clone(), kind, callee.span);
                    self.use_place(this, callee.span);
                    if changes {
                        self.refuse(self.this_refusal(), callee.span);
                    }
                    self.hold_this(&mut together, changes, callee.span);
                }
                None => {}
            },
            _ => self.read(callee),
        }
        if let Some((level, message)) = log {
            if let Some(level) = level.and_then(|level| args.get(level)) {
                self.args_with(&mut together, span, slice::from_ref(level));
            }
            self.maybe(|lowering| {
                lowering.args_with(
                    &mut together,
                    span,
                    args.get(message..=message).unwrap_or(&[]),
                );
                lowering.release(&mut together);
            });
            return;
        }
        let mut rest = |lowering: &mut Self| {
            lowering.args_with(&mut together, span, args);
            if let Some(object) = consumed {
                lowering.consume(object);
            } else if let ExprKind::Member { object, .. } = &callee.kind {
                if args.iter().any(|arg| arg.mode == Mode::Move) {
                    lowering.use_again(object);
                }
            } else if is_moved {
                let this = Place::new(Root::This);
                let owner = lowering.owner(&this);
                lowering.give(this, owner, callee.span);
            }
            lowering.release(&mut together);
        };
        // The arguments are not read if the object is absent.
        match is_safe {
            true => self.maybe(&mut rest),
            false => rest(self),
        }
        if want != Want::Read && lends && !self.is_copied(expr) {
            self.checker.not_owned(None, Owner::Source, expr.span);
        }
    }

    /// `object.f()`, where `f` is a `move fun`.
    fn consume(&mut self, object: &Expr) {
        if self.is_shared(object) {
            let place = self.place_of(object);
            self.checker
                .not_owned(place.as_ref(), Owner::Handles, object.span);
        } else if let Some(found) = self.find(object) {
            self.named(object, found, Want::Own);
        }
    }

    /// The arguments of the call at `span`.
    pub(crate) fn args(&mut self, span: Span, args: &[Arg]) {
        self.args_with(&mut Together::default(), span, args);
    }

    fn args_with(&mut self, together: &mut Together, span: Span, args: &[Arg]) {
        let modes = self.checker.checked.calls.get(&span);
        let modes = modes.map(|passing| passing.args.clone());
        let mut has_moved = false;
        for (i, arg) in args.iter().enumerate() {
            let known = modes.as_ref().and_then(|modes| modes.get(i)).copied();
            let mode = known.unwrap_or(arg.mode);
            let start = self.accesses.len();
            if arg.mode == Mode::Move && mode != Mode::Move {
                self.checker.useless_move(mode, arg.value.span);
            }
            self.delay(&arg.value);
            match mode {
                Mode::Move => {
                    has_moved = true;
                    self.moved_value(arg.mode, &arg.value, Want::Keep);
                }
                Mode::Mut => self.change_argument(arg.mode, &arg.value),
                Mode::Read => {
                    if arg.mode == Mode::Mut {
                        self.checker.useless_mut(arg.value.span);
                    }
                    self.read(&arg.value);
                }
            }
            self.hold(together, &arg.value, mode, start);
        }
        if has_moved {
            // `f(x, move x)`: the first parameter would read a value that is gone.
            for (i, arg) in args.iter().enumerate() {
                let mode = modes.as_ref().and_then(|modes| modes.get(i)).copied();
                if mode.unwrap_or(arg.mode) != Mode::Move {
                    self.use_again(&arg.value);
                }
            }
        }
    }

    /// The value is still lent at the end of the call.
    fn use_again(&mut self, expr: &Expr) {
        if self.is_copied(expr) {
            return;
        }
        if let Some(place) = self.place_of(expr) {
            let span = expr.span;
            self.event(Event::Use {
                place,
                span,
                during_call: true,
            });
        }
    }

    pub(crate) fn moves_are_chosen(&mut self, args: &[Arg]) {
        let params = args.iter().filter(|arg| self.find(&arg.value).is_some());
        let spans: Vec<_> = params.map(|arg| arg.value.span).collect();
        self.chosen_moves.extend(spans);
    }

    /// A value that is given away, with the marker that is written before it.
    pub(super) fn moved_value(&mut self, written: Mode, value: &Expr, want: Want) {
        let errors = self.checker.errors.len();
        self.expr(value, want);
        // Without an owner, adding `move` is not the solution.
        let is_valid = self.checker.errors.len() == errors;
        let is_named = self.find(value).is_some();
        let needs_marker = is_named && !self.is_copied(value);
        if is_valid && needs_marker && written != Mode::Move {
            self.checker.missing_move(written, value.span);
        } else if !needs_marker && written == Mode::Mut {
            self.checker.useless_mut(value.span);
        } else if is_valid
            && !needs_marker
            && written == Mode::Move
            && !self.chosen_moves.contains(&value.span)
        {
            self.checker.move_of_nothing(is_named, value.span);
        }
    }

    pub(super) fn lambda(
        &mut self,
        expr: &Expr,
        captures_by_move: bool,
        params: &[LambdaParam],
        body: &Expr,
        want: Want,
    ) {
        let start = self.current;
        let first_access = self.accesses.len();
        let result = match self.checker.checked.types.get(&expr.span) {
            Some(Ty::Function { lends: true, .. }) => Result::Lent,
            Some(Ty::Function { result, .. }) if **result == Ty::Prim(Prim::Unit) => {
                Result::Ignored
            }
            _ => Result::Given,
        };
        self.start_after(&[start]);
        // The code of a task can be a call that throws.
        let is_task = self.checker.checked.task_errors.contains_key(&expr.span);
        let throws = match self.checker.checked.types.get(&expr.span) {
            Some(Ty::Function { throws, .. }) => **throws != Ty::NOTHING,
            _ => false,
        };
        self.frames.push(Frame::new(result, is_task || throws));
        for param in params {
            self.checker.lambda_params.insert(param.name.span);
            self.param(param.name.span, param.mode);
        }
        let returned = self.returned();
        if result == Result::Ignored {
            self.ignore(body);
        }
        self.expr(body, returned);
        if is_task {
            self.can_throw(body.span);
        }
        self.end_function(body);
        self.leave_scopes(0, body.span, Exit::Around);
        self.exit();
        let frame = self.frames.pop().expect("just added");
        self.start_after(&[start]);

        // The code runs later: only what it borrows matters here.
        let mut borrowed = self.accesses.split_off(first_access);
        borrowed.retain(|access| !frame.roots.contains(&access.place.root));
        if !captures_by_move {
            for access in &borrowed {
                let kind = match access.changes {
                    true => UseKind::Change,
                    false => UseKind::Read,
                };
                self.access(access.place.clone(), kind, expr.span);
            }
            self.lambdas.insert(expr.span, borrowed);
        }

        let mut captures = frame.captures;
        captures.sort();
        captures.dedup_by(|place, before| place.is_inside(before));
        if captures_by_move {
            for place in captures {
                let owner = self.owner(&place);
                self.access(place.clone(), UseKind::Move, expr.span);
                self.event(Event::Keep {
                    root: place.root,
                    span: expr.span,
                });
                self.give(place, owner, expr.span);
            }
        } else if let (Want::Keep, Some(place)) = (want, captures.first()) {
            let text = self.checker.text(place);
            let message = format!("this lambda is kept, so it must own '{text}'");
            let fix = self.own_captures(&captures, expr.span);
            let error = self
                .checker
                .error(Code::LambdaWithoutMove, expr.span, message);
            if fix.is_none() {
                let help = "put a '.clone()' in a variable, and use it in a 'move' lambda";
                error.help = Some(help.to_owned());
            }
            error.fixes.extend(fix);
        }
    }

    /// Makes a lambda own what it uses, if the function can give it.
    fn own_captures(&mut self, captures: &[Place], lambda: Span) -> Option<Fix> {
        let mut declarations = BTreeSet::new();
        for place in captures {
            match self.owner(place) {
                Owner::Function => {}
                Owner::Param(name) if self.checker.lambda_params.contains(&name) => return None,
                Owner::Param(declaration) => {
                    declarations.insert(declaration);
                }
                _ => return None,
            }
        }
        let mut title = "write 'move' before the lambda".to_owned();
        for name in &declarations {
            title += &format!(", and declare 'move {}'", self.checker.written(*name));
        }
        let starts = declarations.iter().map(|name| name.start);
        let edits = starts.chain([lambda.start]);
        let edits = edits.map(|start| Edit::insert(start, "move ")).collect();
        Some(Fix::suggestion(title, edits))
    }
}
