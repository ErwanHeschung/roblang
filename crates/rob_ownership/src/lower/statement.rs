//! Statements.

use rob_ast::{Block, Catch, Expr, ExprKind, Literal, Mode, StmtKind};

use rob_span::Span;

use super::{Borrow, Handler, Loop, Lowering, Want};
use crate::drops::Exit;
use crate::graph::{Event, NodeId, Place, Root, UseKind};
use crate::report::{Owner, Refusal};

impl Lowering<'_, '_> {
    pub(super) fn block(&mut self, block: &Block, want: Want) {
        let key = (block.span, Exit::End);
        self.scope(key, block.value.as_deref(), want, |lowering| {
            for statement in &block.statements {
                lowering.statement(&statement.kind);
            }
            if let Some(value) = &block.value {
                lowering.expr(value, want);
            }
        });
    }

    fn statement(&mut self, statement: &StmtKind) {
        match statement {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let (want, owner, refusal) = match ty.view_parts() {
                    Some((true, _)) => (Want::Read, Owner::Source, None),
                    Some((false, _)) => (Want::Read, Owner::Source, Some(Refusal::View)),
                    None if *mutable => (Want::Own, Owner::Function, None),
                    None => (
                        Want::Own,
                        Owner::Function,
                        Some(Refusal::Fixed(Some(name.span))),
                    ),
                };
                if let Some(value) = value {
                    match ty.view_parts() {
                        // Whoever has this view can change the value.
                        Some((true, _)) => self.change(value),
                        _ => self.expr(value, want),
                    }
                }
                self.declare(name.span, owner, refusal);
                match value {
                    Some(value) => self.rebind(Root::Local(name.span), value),
                    None => self.unset(Place::new(Root::Local(name.span))),
                }
            }
            StmtKind::Expr(expr) => {
                self.ignore(expr);
                self.read(expr);
            }
            StmtKind::While { condition, body } => {
                let before = self.current;
                self.start_after(&[before]);
                let head = self.current;
                self.read(condition);
                let end = self.current;
                self.start_after(&[end]);
                let mut ends = self.loop_body(body, head, |_| {});
                // An infinite loop only ends with a `break`.
                if !matches!(condition.kind, ExprKind::Literal(Literal::Bool(true))) {
                    ends.push(end);
                }
                self.start_after(&ends);
            }
            StmtKind::For {
                is_parallel,
                mode,
                name,
                each,
                iterable,
                body,
                ..
            } => {
                self.iterable(*mode, *each, iterable);
                let source = Root::Loop(iterable.span);
                self.frame().scopes.push(Vec::new());
                if *mode == Mode::Move {
                    self.own(source);
                    self.event(Event::Declare(source));
                }
                if *mode != Mode::Move {
                    let view = self.borrow(iterable, *mode == Mode::Mut);
                    self.bind(source, view);
                }
                let generator = self.generator_of(iterable);
                let before = self.current;
                self.start_after(&[before]);
                let head = self.current;
                self.event(Event::Touch(source));
                if let Some(changed) = generator.as_ref().map(|(_, changed)| changed) {
                    // A view kept from another turn cannot see these changes.
                    for place in changed {
                        self.access(place.clone(), UseKind::Change, iterable.span);
                    }
                    if !changed.is_empty() {
                        let view = self.borrow(iterable, false);
                        self.bind(source, view);
                    }
                }
                self.start_after(&[head]);
                let gives = generator.is_some_and(|(gives, _)| gives);
                let (owner, refusal) = match mode {
                    _ if gives => (Owner::Function, Some(Refusal::Taken)),
                    Mode::Move => (Owner::Function, Some(Refusal::Taken)),
                    Mode::Mut => (Owner::Collection, None),
                    Mode::Read => (Owner::Collection, Some(Refusal::Element(name.span))),
                };
                if *is_parallel {
                    let inside = Span::new(name.span.start, body.span.end);
                    self.open_parallel(name.span, inside, iterable);
                }
                let mut ends = self.loop_body(body, head, |lowering| {
                    lowering.declare(name.span, owner, refusal);
                    if *mode != Mode::Move && !gives && !lowering.is_plain(name.span) {
                        let borrow = Borrow::of(source, iterable.span);
                        lowering.bind(Root::Local(name.span), borrow);
                    }
                });
                if *is_parallel {
                    self.close_parallel();
                }
                ends.push(head);
                self.start_after(&ends);
                if *mode == Mode::Move {
                    self.leave_place(Place::new(source), iterable.span, Exit::Around);
                }
                self.merge_scope();
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => self.try_block(body, catches, finally.as_ref()),
        }
    }

    /// Whether the loop reads a function that yields: whether it gives its values, and what it can
    /// change between two turns.
    fn generator_of(&self, iterable: &Expr) -> Option<(bool, Vec<Place>)> {
        let ExprKind::Call { callee, .. } = &iterable.kind else {
            return None;
        };
        let passing = self.passing(callee).filter(|passing| passing.yields)?;
        Some((!passing.lends, self.changed(iterable)))
    }

    /// Reads the body of a loop that starts at `head`. Returns the `break`s.
    fn loop_body(
        &mut self,
        body: &Block,
        head: NodeId,
        declare: impl FnOnce(&mut Self),
    ) -> Vec<NodeId> {
        let scopes = self.frame().scopes.len();
        self.frame().loops.push(Loop {
            scopes,
            ..Loop::default()
        });
        self.ignore_block(body);
        let key = (body.span, Exit::Around);
        self.scope(key, None, Want::Read, |lowering| {
            declare(lowering);
            lowering.block(body, Want::Read);
        });
        let turn = self.frame().loops.pop().unwrap_or_default();
        self.graph.link(self.current, head);
        for node in turn.continues {
            self.graph.link(node, head);
        }
        turn.breaks
    }

    /// The value that a loop reads, or empties if its elements are moved.
    fn iterable(&mut self, mode: Mode, each: Option<Mode>, iterable: &Expr) {
        if mode != Mode::Move {
            if each == Some(Mode::Move) {
                self.checker.useless_move(mode, iterable.span);
            }
            if mode == Mode::Mut {
                if self.is_shared(iterable) {
                    self.refuse(Some(Refusal::Shared), iterable.span);
                    return self.read(iterable);
                }
                return self.change_argument(each.unwrap_or(mode), iterable);
            }
            if each == Some(Mode::Mut) {
                self.checker.useless_mut(iterable.span);
            }
            return self.read(iterable);
        }
        if self.is_shared(iterable) {
            let place = self.place_of(iterable);
            let span = iterable.span;
            self.checker.not_owned(place.as_ref(), Owner::Handles, span);
            return self.read(iterable);
        }
        match each {
            Some(written) => self.moved_value(written, iterable, Want::Own),
            None => self.expr(iterable, Want::Own),
        }
    }

    fn try_block(&mut self, body: &Block, catches: &[Catch], finally: Option<&Block>) {
        let blocks = catches.iter().map(|catch| &catch.body);
        for block in blocks.chain([body]).chain(finally) {
            self.ignore_block(block);
        }
        let start = self.current;
        let caught = (!catches.is_empty()).then_some(body.span);
        let after = finally.map(|block| block.span);
        let read = |lowering: &mut Self| lowering.block(body, Want::Read);
        let mut leaving = self.guarded(caught, after, read);
        let mut ends = vec![self.current];
        if !catches.is_empty() {
            // Without any `try`, the errors are not known.
            let thrown = match leaving.thrown.is_empty() {
                true => vec![start],
                false => std::mem::take(&mut leaving.thrown),
            };
            for catch in catches {
                self.start_after(&thrown);
                let caught = self.guarded(None, after, |lowering| {
                    let key = (catch.body.span, Exit::Around);
                    lowering.scope(key, None, Want::Read, |lowering| {
                        lowering.declare(catch.name.span, Owner::Function, Some(Refusal::Taken));
                        lowering.block(&catch.body, Want::Read);
                    });
                });
                leaving.thrown.extend(caught.thrown);
                leaving.left.extend(caught.left);
                ends.push(self.current);
            }
            // Another type of error is not caught.
            leaving.thrown.extend(thrown);
        }
        let Some(finally) = finally else {
            return self.start_after(&ends);
        };
        let is_nested = std::mem::replace(&mut self.is_in_finally, true);
        let first = self.graph.len();
        let leaving = [leaving.thrown, leaving.left].concat();
        if is_nested {
            // A copy at each level would take too long.
            self.start_after(&[ends, leaving].concat());
        } else {
            // This block runs before what follows, or before leaving.
            self.start_after(&leaving);
            self.block(finally, Want::Read);
            self.start_after(&ends);
        }
        self.block(finally, Want::Read);
        self.is_in_finally = is_nested;
        let changed = self.graph.changed_since(first);
        self.finals.insert(finally.span, changed);
    }

    /// Reads code, and returns how it can be left before its end.
    fn guarded(
        &mut self,
        catches: Option<Span>,
        finally: Option<Span>,
        read: impl FnOnce(&mut Self),
    ) -> Handler {
        let loops = self.frame().loops.len();
        let scopes = self.frame().scopes.len();
        self.frame().handlers.push(Handler {
            loops,
            scopes,
            catches,
            finally,
            thrown: Vec::new(),
            left: Vec::new(),
        });
        read(self);
        self.frame().handlers.pop().expect("just added")
    }
}
