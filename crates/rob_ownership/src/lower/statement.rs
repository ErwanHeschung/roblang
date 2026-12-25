//! Statements.

use rob_ast::{Block, Catch, Expr, ExprKind, Literal, Mode, StmtKind};

use super::{Handler, Loop, Lowering, Want};
use crate::graph::NodeId;
use crate::report::{Owner, Refusal};

impl Lowering<'_, '_> {
    pub(super) fn block(&mut self, block: &Block, want: Want) {
        for statement in &block.statements {
            self.statement(&statement.kind);
        }
        if let Some(value) = &block.value {
            self.expr(value, want);
        }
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
            }
            StmtKind::Expr(expr) => self.read(expr),
            StmtKind::While { condition, body } => {
                let before = self.current;
                self.start_after(&[before]);
                let head = self.current;
                self.read(condition);
                let end = self.current;
                self.start_after(&[end]);
                let mut ends = self.loop_body(body, head);
                // An infinite loop only ends with a `break`.
                if !matches!(condition.kind, ExprKind::Literal(Literal::Bool(true))) {
                    ends.push(end);
                }
                self.start_after(&ends);
            }
            StmtKind::For {
                mode,
                name,
                iterable_mode,
                iterable,
                body,
                ..
            } => {
                self.iterable(*mode, *iterable_mode, iterable);
                let before = self.current;
                self.start_after(&[before]);
                let head = self.current;
                self.start_after(&[head]);
                let (owner, refusal) = match mode {
                    Mode::Move => (Owner::Function, Some(Refusal::Taken)),
                    Mode::Mut => (Owner::Collection, None),
                    Mode::Read => (Owner::Collection, Some(Refusal::Element)),
                };
                self.declare(name.span, owner, refusal);
                let mut ends = self.loop_body(body, head);
                ends.push(head);
                self.start_after(&ends);
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => self.try_block(body, catches, finally.as_ref()),
        }
    }

    /// Reads the body of a loop that starts at `head`. Returns the `break`s.
    fn loop_body(&mut self, body: &Block, head: NodeId) -> Vec<NodeId> {
        self.frame().loops.push(Loop::default());
        self.block(body, Want::Read);
        let turn = self.frame().loops.pop().unwrap_or_default();
        self.graph.link(self.current, head);
        for node in turn.continues {
            self.graph.link(node, head);
        }
        turn.breaks
    }

    /// The value that a loop reads, or empties if its elements are moved.
    fn iterable(&mut self, mode: Mode, written: Mode, iterable: &Expr) {
        if mode != Mode::Move {
            if written == Mode::Move {
                self.checker.useless_move(mode, iterable.span);
            }
            if mode == Mode::Mut {
                if self.is_shared(iterable) {
                    self.refuse(Some(Refusal::Shared), iterable.span);
                    return self.read(iterable);
                }
                return self.change_argument(written, iterable);
            }
            if written == Mode::Mut {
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
        self.moved_value(written, iterable, Want::Own);
    }

    fn try_block(&mut self, body: &Block, catches: &[Catch], finally: Option<&Block>) {
        let start = self.current;
        let mut leaving = self.guarded(|lowering| lowering.block(body, Want::Read));
        let mut ends = vec![self.current];
        if !catches.is_empty() {
            // Without any `try`, the errors are not known.
            let thrown = match leaving.thrown.is_empty() {
                true => vec![start],
                false => std::mem::take(&mut leaving.thrown),
            };
            for catch in catches {
                self.start_after(&thrown);
                let caught = self.guarded(|lowering| {
                    lowering.declare(catch.name.span, Owner::Function, Some(Refusal::Taken));
                    lowering.block(&catch.body, Want::Read);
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
    }

    /// Reads code, and returns how it can be left before its end.
    fn guarded(&mut self, read: impl FnOnce(&mut Self)) -> Handler {
        let loops = self.frame().loops.len();
        self.frame().handlers.push(Handler {
            loops,
            thrown: Vec::new(),
            left: Vec::new(),
        });
        read(self);
        self.frame().handlers.pop().expect("just added")
    }
}
