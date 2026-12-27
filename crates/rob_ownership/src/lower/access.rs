//! Who can change a value, and what a call uses at the same time.

use rob_ast::{Arg, BinOp, Block, Expr, ExprKind, Mode, StrPart, UnaryOp};
use rob_span::Span;
use rob_types::{Passing, Source, Ty};

use super::{Found, Lowering};
use crate::graph::{Access, Event, Place, Root, UseKind};
use crate::report::Refusal;

impl Access {
    fn conflicts(&self, other: &Access) -> bool {
        let is_same = self.place.is_inside(&other.place) || other.place.is_inside(&self.place);
        is_same && (self.changes || other.changes)
    }
}

/// A value that stays lent until the call starts, or ends.
struct Held {
    loans: Vec<Access>,
    /// The result of a call. A name is only read when the other values are ready.
    is_ready: bool,
}

/// The values that one call, or one operator, uses at the same time.
#[derive(Default)]
pub(super) struct Together {
    held: Vec<Held>,
    /// What happens when all the values are ready.
    delayed: Vec<Event>,
    has_error: bool,
}

impl Lowering<'_, '_> {
    pub(super) fn access(&mut self, place: Place, kind: UseKind, span: Span) {
        self.note_use(&place, kind, span);
        let changes = kind != UseKind::Read;
        self.accesses.push(Access {
            place: place.clone(),
            changes,
        });
        let event = Event::Access { place, kind, span };
        match &mut self.delayed {
            Some(delayed) => delayed.push(event),
            None => self.event(event),
        }
    }

    /// Starts to read a value that a call uses. Those that have a name are only used when the call
    /// starts: `x` can be a view of `list` in `list.add(x.clone())`.
    pub(super) fn delay(&mut self, expr: &Expr) {
        self.delayed = self.find(expr).map(|_| Vec::new());
    }

    /// Changes the value of an expression in place.
    pub(super) fn change(&mut self, expr: &Expr) {
        self.read(expr);
        if let Some(place) = self.place_of(expr) {
            self.access(place, UseKind::Change, expr.span);
        }
        let refusal = match self.is_shared(expr) {
            true => Some(Refusal::Shared),
            false => self.refusal(expr),
        };
        self.refuse(refusal, expr.span);
    }

    /// `f(mut x)`, where the parameter can also be a handle.
    pub(super) fn change_argument(&mut self, written: Mode, expr: &Expr) {
        self.read(expr);
        if let Some(place) = self.place_of(expr) {
            self.access(place, UseKind::Change, expr.span);
        }
        let is_opened = self.checker.checked.opened.contains(&expr.span);
        let refusal = match is_opened {
            true => Some(Refusal::Shared),
            false => self.refusal(expr),
        };
        let is_valid = refusal.is_none();
        self.refuse(refusal, expr.span);
        if is_valid && written == Mode::Read && self.find(expr).is_some() {
            self.checker.missing_mut(expr.span);
        }
    }

    pub(super) fn refuse(&mut self, refusal: Option<Refusal>, span: Span) {
        if let Some(refusal) = refusal {
            self.checker.not_mutable(refusal, span);
        }
    }

    pub(super) fn this_refusal(&self) -> Option<Refusal> {
        self.checker.refusals.get(&Root::This).copied()
    }

    /// Why the value of an expression cannot change. `None` if it can.
    pub(super) fn refusal(&self, expr: &Expr) -> Option<Refusal> {
        let fixed = self.checker.checked.fixed_fields.get(&expr.span);
        let fixed = fixed.map(|name| Refusal::Fixed(*name));
        let in_block = |block: &Block| block.value.as_ref().and_then(|v| self.refusal(v));
        match &expr.kind {
            ExprKind::This | ExprKind::Super => self.this_refusal(),
            ExprKind::Ident(_) => match self.find(expr)? {
                Found::Global => fixed,
                Found::Place { place, .. } => {
                    // `init` can change every field.
                    let fixed = fixed.filter(|_| !self.checker.is_in_init);
                    fixed.or(self.checker.refusals.get(&place.root).copied())
                }
            },
            ExprKind::Member { object, .. } => {
                if self.checker.is_variant(expr) {
                    return None;
                }
                if self.is_type(object) {
                    return fixed;
                }
                if self.is_shared(object) {
                    return Some(Refusal::Shared);
                }
                let is_own = matches!(object.kind, ExprKind::This) && self.checker.is_in_init;
                fixed.filter(|_| !is_own).or_else(|| self.refusal(object))
            }
            ExprKind::TupleIndex { tuple, .. } => match self.is_shared(tuple) {
                true => Some(Refusal::Shared),
                false => self.refusal(tuple),
            },
            ExprKind::NonNull(value)
            | ExprKind::Cast { value, .. }
            | ExprKind::Unary {
                op: UnaryOp::Try,
                operand: value,
            } => self.refusal(value),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => self.refusal(left).or_else(|| self.refusal(right)),
            ExprKind::Call { callee, args, .. } => {
                if self.is_some(callee) {
                    return args.iter().find_map(|arg| self.refusal(&arg.value));
                }
                let passing = self.passing(callee)?;
                (passing.lends && !passing.lends_changes).then_some(Refusal::View)
            }
            ExprKind::If {
                then, otherwise, ..
            } => in_block(then).or_else(|| self.refusal(otherwise.as_ref()?)),
            ExprKind::Match { arms, .. } => arms.iter().find_map(|arm| self.refusal(&arm.body)),
            ExprKind::Block(block) => in_block(block),
            _ => None,
        }
    }

    // What a value borrows

    fn is_plain_copy(&self, expr: &Expr) -> bool {
        self.is_plain(expr.span)
    }

    /// Whether the value at this position is copied, without any handle.
    pub(super) fn is_plain(&self, span: Span) -> bool {
        let checked = self.checker.checked;
        checked.copied.contains(&span) && !checked.types.get(&span).is_some_and(Ty::has_handle)
    }

    /// What a value uses while it exists.
    pub(super) fn loans(&self, expr: &Expr, changes: bool) -> Vec<Access> {
        if self.is_plain_copy(expr) && !changes {
            return Vec::new();
        }
        self.sources(expr, changes)
    }

    /// The places that a view of `expr` borrows.
    fn sources(&self, expr: &Expr, changes: bool) -> Vec<Access> {
        if let Some(found) = self.find(expr) {
            return match found {
                Found::Place { place, .. } => vec![Access { place, changes }],
                Found::Global => Vec::new(),
            };
        }
        let in_block = |block: &Block| match &block.value {
            Some(value) => self.loans(value, changes),
            None => Vec::new(),
        };
        match &expr.kind {
            ExprKind::Super => vec![Access {
                place: Place::new(Root::This),
                changes,
            }],
            ExprKind::Lambda { .. } => {
                let known = self.lambdas.get(&expr.span);
                known.cloned().unwrap_or_default()
            }
            ExprKind::Call { callee, args, .. } => {
                if self.is_some(callee) {
                    let args = args.iter().filter(|arg| arg.mode != Mode::Move);
                    return args.flat_map(|a| self.loans(&a.value, changes)).collect();
                }
                let passing = self.passing(callee);
                if let Some(passing) = passing.filter(|passing| passing.yields) {
                    return self.used_by_generator(callee, args, passing);
                }
                let Some(passing) = passing.filter(|passing| passing.lends) else {
                    return self.temporary(expr);
                };
                // `Cell.getMut` changes the content of a cell that is only read.
                let is_changed = |mode| passing.lends_changes && mode == Some(Mode::Mut);
                let sources = passing.sources.iter();
                let sources = sources.flat_map(|source| match source {
                    Source::Arg(index) => {
                        let changes = is_changed(passing.args.get(*index).copied());
                        self.sources(&args[*index].value, changes)
                    }
                    Source::Receiver => match &callee.kind {
                        ExprKind::Member { object, .. } => {
                            self.sources(object, is_changed(passing.receiver))
                        }
                        _ => vec![Access {
                            place: Place::new(Root::This),
                            changes: is_changed(passing.receiver),
                        }],
                    },
                });
                let mut sources: Vec<Access> = sources.collect();
                // A lambda can lend what it takes from outside.
                if let (None, Some(place)) = (passing.receiver, self.place_of(callee)) {
                    sources.push(Access {
                        place,
                        changes: false,
                    });
                }
                sources
            }
            ExprKind::Member { object, .. } | ExprKind::TupleIndex { tuple: object, .. }
                if !self.is_type(object) && !self.checker.is_variant(expr) =>
            {
                self.loans(object, changes)
            }
            ExprKind::NonNull(value)
            | ExprKind::Cast { value, .. }
            | ExprKind::Unary {
                op: UnaryOp::Try,
                operand: value,
            } => self.loans(value, changes),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => [self.loans(left, changes), self.loans(right, changes)].concat(),
            ExprKind::Tuple(items) => {
                let items = items.iter();
                items.flat_map(|item| self.loans(item, changes)).collect()
            }
            ExprKind::If {
                then, otherwise, ..
            } => {
                let otherwise = otherwise.as_ref().map(|e| self.loans(e, changes));
                [in_block(then), otherwise.unwrap_or_default()].concat()
            }
            ExprKind::Match { arms, .. } => {
                let arms = arms.iter();
                arms.flat_map(|arm| self.loans(&arm.body, changes))
                    .collect()
            }
            ExprKind::Block(block) => in_block(block),
            ExprKind::Str(parts) => {
                let is_constant = |part: &StrPart| matches!(part, StrPart::Text(_));
                match parts.iter().all(is_constant) {
                    true => Vec::new(),
                    false => self.temporary(expr),
                }
            }
            ExprKind::Binary { .. } | ExprKind::Unary { .. } => self.temporary(expr),
            _ => Vec::new(),
        }
    }

    /// What a function that yields can still read or change between two turns of the loop.
    fn used_by_generator(&self, callee: &Expr, args: &[Arg], passing: &Passing) -> Vec<Access> {
        let used = |value: &Expr, mode: Mode| match mode {
            Mode::Read => self.loans(value, false),
            Mode::Mut => self.sources(value, true),
            Mode::Move => Vec::new(),
        };
        let receiver = match (passing.receiver, &callee.kind) {
            (None | Some(Mode::Move), _) => Vec::new(),
            (Some(mode), ExprKind::Member { object, .. }) => used(object, mode),
            (Some(mode), _) => vec![Access {
                place: Place::new(Root::This),
                changes: mode == Mode::Mut,
            }],
        };
        let args = args.iter().zip(&passing.args);
        let args = args.flat_map(|(arg, mode)| used(&arg.value, *mode));
        receiver.into_iter().chain(args).collect()
    }

    /// The new value that this expression creates itself.
    pub(super) fn temporary_of(&self, expr: &Expr) -> Vec<Access> {
        let creates = match &expr.kind {
            ExprKind::Call { callee, .. } => {
                let passing = self.passing(callee);
                !self.is_some(callee) && !passing.is_some_and(|p| p.lends || p.yields)
            }
            ExprKind::Str(_) | ExprKind::Binary { .. } | ExprKind::Unary { .. } => true,
            _ => false,
        };
        match creates {
            true => self.temporary(expr),
            false => Vec::new(),
        }
    }

    /// A new value, that nobody owns yet.
    fn temporary(&self, expr: &Expr) -> Vec<Access> {
        match self.is_plain_copy(expr) {
            true => Vec::new(),
            false => vec![Access {
                place: Place::new(Root::Temporary(expr.span)),
                changes: false,
            }],
        }
    }

    // Several values at the same time

    /// Adds a value that is already read, since the access number `start`.
    pub(super) fn hold(&mut self, together: &mut Together, expr: &Expr, mode: Mode, start: usize) {
        let loans = match mode {
            // It belongs to the function that is called.
            Mode::Move => Vec::new(),
            _ => self.loans(expr, mode == Mode::Mut),
        };
        let is_ready = self.find(expr).is_none();
        self.hold_loans(together, loans, is_ready, expr.span, start);
    }

    /// Adds `this`, for a method called without an object.
    pub(super) fn hold_this(&mut self, together: &mut Together, changes: bool, span: Span) {
        let place = Place::new(Root::This);
        let start = self.accesses.len();
        self.hold_loans(
            together,
            vec![Access { place, changes }],
            false,
            span,
            start,
        );
    }

    fn hold_loans(
        &mut self,
        together: &mut Together,
        loans: Vec<Access>,
        is_ready: bool,
        span: Span,
        start: usize,
    ) {
        let find = |new: &[Access], only_ready: bool| {
            let held = together.held.iter();
            let held = held.filter(|held| held.is_ready || !only_ready);
            let mut before = held.flat_map(|held| &held.loans);
            before.find_map(|loan| {
                let mut others = new.iter().filter(|new| loan.conflicts(new));
                // A second change says more than a read.
                let first = others.clone().next()?;
                let other = others.find(|other| other.changes).unwrap_or(first);
                Some((loan.clone(), other.clone()))
            })
        };
        together
            .delayed
            .extend(self.delayed.take().unwrap_or_default());
        // What this value did to be computed, then what it still uses.
        let done = self.accesses.get(start..).unwrap_or_default();
        let conflict = find(done, true).or_else(|| find(&loans, false));
        if let (Some((loan, other)), false) = (conflict, together.has_error) {
            together.has_error = true;
            self.checker.conflict(&loan, &other, span);
        }
        together.held.push(Held { loans, is_ready });
    }

    /// All the values are ready, and used until here.
    pub(super) fn release(&mut self, together: &mut Together) {
        for event in together.delayed.drain(..) {
            self.event(event);
        }
        let loans = together.held.iter().flat_map(|held| &held.loans);
        for loan in loans {
            self.event(Event::Touch(loan.place.root));
        }
    }
}
