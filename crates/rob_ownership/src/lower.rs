//! Turns the code of a function into a graph.

mod access;
mod call;
mod parallel;
mod statement;
mod view;

use std::collections::{BTreeMap, HashMap, HashSet};

use rob_ast::{
    BinOp, Block, Expr, ExprKind, MatchArm, Mode, Name, Pattern, PatternKind, StrPart, UnaryOp,
};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::Ty;

use crate::drops::{drops, Exit};
use crate::graph::{Access, Event, Graph, NodeId, Place, Root, UseKind};
use crate::report::{Owner, Refusal};
use crate::Checker;
use access::Together;
use parallel::{Parallel, Part};
use view::Borrow;

/// What the code around an expression does with its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Read,
    /// Puts it in a variable.
    Own,
    /// Puts it somewhere that can last longer than the function.
    Keep,
}

/// What a function does with the value that it returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Result {
    Ignored,
    /// A `view`.
    Lent,
    /// A `mut view`.
    LentToChange,
    Given,
}

/// Where a name leads.
enum Found {
    Place {
        place: Place,
        /// Reached through a `shared` handle: the part before it.
        handle: Option<Place>,
    },
    /// A constant or a static field.
    Global,
}

/// A function or a lambda.
struct Frame {
    /// What it does with the value of each `return`, or of each `yield` if it `yields`.
    result: Result,
    yields: bool,
    /// An error can leave it.
    throws: bool,
    /// The variables that it declares, with `this` for a function.
    roots: Vec<Root>,
    /// What belongs to the caller, and must be complete at the end.
    owed: Vec<Root>,
    /// The values that it owns, for each block that is open.
    scopes: Vec<Vec<Root>>,
    loops: Vec<Loop>,
    handlers: Vec<Handler>,
    /// For a lambda, the values that it uses from outside.
    captures: Vec<Place>,
}

#[derive(Default)]
struct Loop {
    /// How many blocks were open before it.
    scopes: usize,
    breaks: Vec<NodeId>,
    continues: Vec<NodeId>,
}

/// A `try` block, or a `catch` that a `finally` follows.
struct Handler {
    /// How many loops were open before it.
    loops: usize,
    /// How many blocks were open before it.
    scopes: usize,
    /// The block of the `try`, if a `catch` follows.
    catches: Option<Span>,
    finally: Option<Span>,
    /// Where an error can leave the block.
    thrown: Vec<NodeId>,
    /// Where a `return`, a `break` or a `continue` can.
    left: Vec<NodeId>,
}

pub(crate) struct Lowering<'c, 'a> {
    checker: &'c mut Checker<'a>,
    graph: Graph,
    current: NodeId,
    frames: Vec<Frame>,
    is_in_finally: bool,
    /// Every use of a place, in the order of the code.
    accesses: Vec<Access>,
    /// What each lambda borrows, by its position.
    lambdas: HashMap<Span, Vec<Access>>,
    /// The expressions whose value is not used.
    ignored: HashSet<Span>,
    /// The uses that wait for the start of a call.
    delayed: Option<Vec<Event>>,
    /// The places that each `finally` moves or fills.
    finals: BTreeMap<Span, Vec<Place>>,
    /// The parallel loops that are open.
    parallel: Vec<Parallel>,
    /// The part of each list that a call uses, by the position of the list.
    parts: HashMap<Span, Part>,
    /// The values before which `move` also says something else.
    chosen_moves: HashSet<Span>,
}

impl<'c, 'a> Lowering<'c, 'a> {
    pub(crate) fn new(checker: &'c mut Checker<'a>, result: Result, throws: bool) -> Self {
        let mut frame = Frame::new(result, throws);
        frame.roots.push(Root::This);
        if checker.owners.get(&Root::This) == Some(&Owner::Function) {
            frame.scopes[0].push(Root::This);
        }
        Self {
            checker,
            graph: Graph::new(),
            current: 0,
            frames: vec![frame],
            is_in_finally: false,
            accesses: Vec::new(),
            lambdas: HashMap::new(),
            ignored: HashSet::new(),
            delayed: None,
            finals: BTreeMap::new(),
            parallel: Vec::new(),
            parts: HashMap::new(),
            chosen_moves: HashSet::new(),
        }
    }

    /// `body` is the position of the code of a function.
    pub(crate) fn finish(mut self, body: Option<Span>) {
        if let Some(body) = body {
            self.leave_scopes(0, body, Exit::Around);
        }
        self.exit();
        let mut problems = self.graph.problems();
        problems.extend(self.graph.view_problems());
        self.checker.report(problems);
        if self.checker.errors.is_empty() {
            self.checker.drops.extend(drops(&self.graph, &self.finals));
        }
    }

    pub(crate) fn unset(&mut self, place: Place, always: bool) {
        self.event(Event::Unset { place, always });
    }

    /// Says that a value belongs to the caller, and must be complete at the end.
    pub(crate) fn owe(&mut self, root: Root) {
        self.frame().owed.push(root);
    }

    pub(crate) fn param(&mut self, name: Span, mode: Mode) {
        let (owner, refusal) = match mode {
            Mode::Read => (Owner::Param(name), Some(Refusal::Param(name))),
            Mode::Mut => (Owner::Caller, None),
            Mode::Move => (Owner::Function, Some(Refusal::Taken)),
        };
        self.declare(name, owner, refusal);
        if mode == Mode::Mut {
            self.owe(Root::Local(name));
        }
    }

    /// Reads the body of a function that gives its values to a loop.
    pub(crate) fn generator(&mut self, block: &Block) {
        self.frame().yields = true;
        self.ignore_block(block);
        self.block(block, Want::Read);
    }

    pub(crate) fn body(&mut self, block: &Block) {
        let want = self.returned();
        if self.frame().result == Result::Ignored {
            self.ignore_block(block);
        }
        self.block(block, want);
        if let Some(value) = &block.value {
            self.check_returned(value);
            self.end_function(value);
        }
    }

    /// Whoever receives a `mut view` can change the value.
    fn check_returned(&mut self, value: &Expr) {
        if self.frame().result == Result::LentToChange {
            let refusal = self.refusal(value);
            self.refuse(refusal, value.span);
        }
    }

    pub(crate) fn read(&mut self, expr: &Expr) {
        self.expr(expr, Want::Read);
    }

    pub(crate) fn keep(&mut self, expr: &Expr) {
        self.expr(expr, Want::Keep);
    }

    // The graph

    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("a function is open")
    }

    fn event(&mut self, event: Event) {
        self.graph.add_event(self.current, event);
    }

    /// Starts a node that follows these ones.
    fn start_after(&mut self, nodes: &[NodeId]) {
        self.current = self.graph.add_node();
        for node in nodes {
            self.graph.link(*node, self.current);
        }
    }

    /// Reads code that does not always run.
    fn maybe(&mut self, read: impl FnOnce(&mut Self)) {
        let before = self.current;
        self.start_after(&[before]);
        read(self);
        let after = self.current;
        self.start_after(&[before, after]);
    }

    /// The function ends here.
    fn exit(&mut self) {
        let owed = self.frame().owed.clone();
        if !owed.is_empty() {
            self.event(Event::Exit(owed));
        }
    }

    /// An error can leave the current code here.
    fn can_throw(&mut self, span: Span) {
        self.leave_for_error(span);
        let from = self.current;
        let frame = self.frame();
        let leaves_function = frame.throws;
        let scopes: Vec<usize> = frame.handlers.iter().map(|h| h.scopes).collect();
        for (i, scopes) in scopes.into_iter().enumerate() {
            let node = self.end_scopes_after(from, scopes);
            self.frame().handlers[i].thrown.push(node);
        }
        if leaves_function {
            self.start_after(&[from]);
            self.exit();
        }
        self.start_after(&[from]);
    }

    /// The code stops here, with a `return`, or with a `break` or `continue` if `is_loop`.
    fn leave(&mut self, is_loop: bool) {
        let from = self.current;
        let frame = self.frame();
        let loops = frame.loops.len();
        // A loop inside the block does not leave it.
        let handlers = frame.handlers.iter().map(|handler| {
            let is_left = !is_loop || loops <= handler.loops;
            is_left.then_some(handler.scopes)
        });
        let handlers: Vec<Option<usize>> = handlers.collect();
        for (i, scopes) in handlers.into_iter().enumerate() {
            if let Some(scopes) = scopes {
                let node = self.end_scopes_after(from, scopes);
                self.frame().handlers[i].left.push(node);
            }
        }
        self.start_after(&[]);
    }

    /// `refusal` says why the value of the variable cannot change in place.
    fn declare(&mut self, name: Span, owner: Owner, refusal: Option<Refusal>) {
        let root = Root::Local(name);
        match refusal {
            Some(refusal) => self.checker.refusals.insert(root, refusal),
            None => self.checker.refusals.remove(&root),
        };
        self.checker.owners.insert(root, owner);
        self.frame().roots.push(root);
        if owner == Owner::Function {
            self.own(root);
        }
        self.event(Event::Declare(root));
    }

    // Values

    fn yields(&mut self) -> bool {
        self.frame().yields
    }

    fn returned(&mut self) -> Want {
        match self.frame().result {
            Result::Given => Want::Keep,
            Result::Ignored | Result::Lent | Result::LentToChange => Want::Read,
        }
    }

    fn is_copied(&self, expr: &Expr) -> bool {
        self.checker.checked.copied.contains(&expr.span)
    }

    /// Whether nobody else has the value.
    fn is_new(&self, expr: &Expr) -> bool {
        let is_part = matches!(
            expr.kind,
            ExprKind::Ident(_) | ExprKind::Member { .. } | ExprKind::TupleIndex { .. }
        );
        if is_part || self.checker.checked.types.get(&expr.span) == Some(&Ty::NOTHING) {
            return false;
        }
        match self.is_copied(expr) {
            // A number of someone else is copied, but a view can still look at the first one.
            true => self.loans(expr, true).is_empty(),
            false => !self.is_lent(expr),
        }
    }

    fn is_shared(&self, expr: &Expr) -> bool {
        let mut ty = self.checker.checked.types.get(&expr.span);
        while let Some(Ty::Option(inner)) = ty {
            ty = Some(inner);
        }
        matches!(ty, Some(Ty::Shared(_)))
    }

    /// What a name refers to. `None` if the expression creates a value.
    fn find(&self, expr: &Expr) -> Option<Found> {
        let targets = &self.checker.resolved.targets;
        let place = |place| {
            let handle = None;
            Some(Found::Place { place, handle })
        };
        let (object, field) = match &expr.kind {
            ExprKind::This => return place(Place::new(Root::This)),
            ExprKind::Ident(text) => {
                return match targets.get(&expr.span)? {
                    Target::Local(name) => place(Place::new(Root::Local(*name))),
                    Target::Field(name) if self.checker.statics.contains(name) => {
                        Some(Found::Global)
                    }
                    Target::Field(_) => place(Place::new(Root::This).field(text)),
                    Target::Constant(_) => Some(Found::Global),
                    _ => None,
                }
            }
            ExprKind::Cast { value, .. } => return self.find(value),
            ExprKind::Member { object, name, .. } => {
                if targets.contains_key(&name.span) {
                    return None; // a variant
                }
                if self.is_type(object) {
                    return Some(Found::Global);
                }
                (object, name.text.clone())
            }
            ExprKind::TupleIndex { tuple, index } => (tuple, index.to_string()),
            _ => return None,
        };
        Some(match self.find(object)? {
            Found::Global => Found::Global,
            Found::Place { place, handle } => {
                let is_handle = handle.is_none() && self.is_shared(object);
                let handle = if is_handle {
                    Some(place.clone())
                } else {
                    handle
                };
                let place = place.field(field);
                Found::Place { place, handle }
            }
        })
    }

    fn place_of(&self, expr: &Expr) -> Option<Place> {
        match self.find(expr)? {
            Found::Place { place, .. } => Some(place),
            Found::Global => None,
        }
    }

    /// Whether this is the name of a type, as in `Config.path`.
    fn is_type(&self, expr: &Expr) -> bool {
        let target = self.checker.resolved.targets.get(&expr.span);
        matches!(expr.kind, ExprKind::Ident(_))
            && matches!(target, Some(Target::Type(_) | Target::Std { .. }))
    }

    /// Whether the value of `expr` belongs to someone else when it is only read.
    fn is_lent(&self, expr: &Expr) -> bool {
        if self.is_copied(expr) {
            return false;
        }
        if self.find(expr).is_some() {
            return true;
        }
        let in_block = |block: &Block| block.value.as_ref().is_some_and(|v| self.is_lent(v));
        match &expr.kind {
            ExprKind::Call { callee, args, .. } => match self.is_some(callee) {
                true => args.iter().any(|arg| self.is_lent(&arg.value)),
                false => self.passing(callee).is_some_and(|passing| passing.lends),
            },
            ExprKind::Tuple(items) => items.iter().any(|item| self.is_lent(item)),
            ExprKind::Member { object, .. } | ExprKind::TupleIndex { tuple: object, .. } => {
                self.is_shared(object) || self.is_lent(object)
            }
            ExprKind::Cast { value, .. }
            | ExprKind::Unary {
                op: UnaryOp::Try,
                operand: value,
            } => self.is_lent(value),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => self.is_lent(left) || self.is_lent(right),
            ExprKind::If {
                then, otherwise, ..
            } => in_block(then) || otherwise.as_ref().is_some_and(|e| self.is_lent(e)),
            ExprKind::Match { arms, .. } => arms.iter().any(|arm| self.is_lent(&arm.body)),
            ExprKind::Block(block) => in_block(block),
            _ => false,
        }
    }

    /// Who owns the value of a place. A lambda does not own what comes from outside.
    fn owner(&mut self, place: &Place) -> Owner {
        if !self.frame().roots.contains(&place.root) {
            return match self.frames.len() {
                // A field, given to the constructor of the base class.
                1 => Owner::Object,
                _ => Owner::Outside,
            };
        }
        let owner = self.checker.owners.get(&place.root).copied();
        owner.unwrap_or(Owner::Function)
    }

    /// Records the use of a place, in each lambda that it comes into.
    fn capture(&mut self, place: &Place, is_copied: bool) {
        for frame in self.frames.iter_mut().rev() {
            if frame.roots.contains(&place.root) {
                break;
            }
            if !is_copied {
                frame.captures.push(place.clone());
            }
        }
    }

    fn use_place(&mut self, place: Place, span: Span) {
        self.event(Event::Use {
            place,
            span,
            during_call: false,
        });
    }

    /// Reads the value of a name, or gives it away.
    fn named(&mut self, expr: &Expr, found: Found, want: Want) {
        let is_opened = self.checker.checked.opened.contains(&expr.span);
        let is_moved = want != Want::Read && (is_opened || !self.is_copied(expr));
        let span = expr.span;
        let Found::Place { place, handle } = found else {
            if is_moved {
                self.checker.not_owned(None, Owner::Program, span);
            }
            return;
        };
        match &handle {
            Some(handle) => self.capture(handle, true),
            None => self.capture(&place, self.is_copied(expr)),
        }
        let kind = if is_moved {
            UseKind::Move
        } else {
            UseKind::Read
        };
        self.access(place.clone(), kind, span);
        if want == Want::Keep && is_moved && self.can_borrow(place.root) {
            self.event(Event::Keep {
                root: place.root,
                span,
            });
        }
        if !is_moved {
            return self.use_place(place, span);
        }
        let owner = match handle.is_some() || is_opened {
            true => Owner::Handles,
            false => match self.owner(&place) {
                Owner::Function if self.is_of_droppable(expr) => Owner::Droppable,
                owner => owner,
            },
        };
        match can_be_absent(expr) {
            // `user?.name` gives nothing away if there is no user.
            true => self.maybe(|lowering| lowering.give(place, owner, span)),
            false => self.give(place, owner, span),
        }
    }

    /// Whether `expr` is a part of an object that is `Droppable`.
    fn is_of_droppable(&self, expr: &Expr) -> bool {
        let droppable = &self.checker.checked.droppable;
        let object = match &expr.kind {
            ExprKind::Ident(_) => {
                let target = self.checker.resolved.targets.get(&expr.span);
                let class = self.checker.class;
                return matches!(target, Some(Target::Field(_)))
                    && class.is_some_and(|class| droppable.contains(&class));
            }
            ExprKind::Cast { value, .. } => return self.is_of_droppable(value),
            ExprKind::Member { object, .. } => object,
            ExprKind::TupleIndex { tuple, .. } => tuple,
            _ => return false,
        };
        let mut ty = self.checker.checked.types.get(&object.span);
        while let Some(Ty::Option(inner)) = ty {
            ty = Some(inner);
        }
        let is_it = matches!(ty, Some(Ty::Named { decl: Target::Type(name), .. })
            if droppable.contains(name));
        is_it || self.is_of_droppable(object)
    }

    fn give(&mut self, place: Place, owner: Owner, span: Span) {
        if matches!(owner, Owner::Function | Owner::Caller) {
            self.event(Event::Move { place, span });
        } else {
            self.checker.not_owned(Some(&place), owner, span);
            self.use_place(place, span);
        }
    }

    fn expr(&mut self, expr: &Expr, want: Want) {
        if let Some(found) = self.find(expr) {
            return self.named(expr, found, want);
        }
        self.value(expr, want);
        if want == Want::Read {
            for access in self.temporary_of(expr) {
                let place = access.place;
                self.event(Event::Fill {
                    place,
                    span: expr.span,
                });
            }
        }
    }

    fn value(&mut self, expr: &Expr, want: Want) {
        let is_moved = want != Want::Read;
        match &expr.kind {
            ExprKind::Literal(_)
            | ExprKind::Ident(_)
            | ExprKind::This
            | ExprKind::Super
            | ExprKind::Error => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        self.read(value);
                    }
                }
            }
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Shared => self.keep(operand),
                UnaryOp::Await => self.expr(operand, Want::Own),
                UnaryOp::Try => {
                    self.expr(operand, want);
                    self.can_throw(expr.span);
                }
                UnaryOp::Not | UnaryOp::Neg | UnaryOp::BitNot => self.read(operand),
            },
            ExprKind::Binary { op, left, right } => match op {
                BinOp::And | BinOp::Or => {
                    self.read(left);
                    self.maybe(|lowering| lowering.read(right));
                }
                BinOp::Elvis => {
                    self.expr(left, want);
                    self.maybe(|lowering| lowering.expr(right, want));
                }
                _ => {
                    let mut together = Together::default();
                    self.read_with(&mut together, left);
                    self.read_with(&mut together, right);
                    self.release(&mut together);
                }
            },
            ExprKind::Assign { op, target, value } => self.assign(*op, target, value),
            ExprKind::Is { value, .. } | ExprKind::Weak(value) => self.read(value),
            ExprKind::Cast { value, .. } => self.expr(value, want),
            ExprKind::Member { object, .. } | ExprKind::TupleIndex { tuple: object, .. } => {
                if !self.is_type(object) && !self.checker.is_variant(expr) {
                    self.read(object);
                    if is_moved && !self.is_copied(expr) {
                        let owner = match self.is_shared(object) {
                            true => Some(Owner::Handles),
                            false => self.is_lent(object).then_some(Owner::Source),
                        };
                        if let Some(owner) = owner {
                            self.checker.not_owned(None, owner, expr.span);
                        }
                    }
                }
            }
            ExprKind::Call { callee, args, .. } => self.call(expr, callee, args, want),
            ExprKind::Lambda {
                captures_by_move,
                params,
                body,
            } => self.lambda(expr, *captures_by_move, params, body, want),
            ExprKind::Tuple(items) if is_moved => {
                items.iter().for_each(|item| self.expr(item, want));
            }
            ExprKind::Tuple(items) => {
                let mut together = Together::default();
                for item in items {
                    self.read_with(&mut together, item);
                }
                self.release(&mut together);
            }
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => {
                self.read(condition);
                let before = self.current;
                self.start_after(&[before]);
                self.block(then, want);
                let after_then = self.current;
                self.start_after(&[before]);
                if let Some(otherwise) = otherwise {
                    self.expr(otherwise, want);
                }
                let after_else = self.current;
                self.start_after(&[after_then, after_else]);
            }
            ExprKind::Match {
                mode,
                subject,
                arms,
            } => self.match_expr(*mode, subject, arms, want),
            ExprKind::Block(block) => self.block(block, want),
            ExprKind::Yield {
                value,
                is_each: true,
            } => {
                // `yield each move make()` gives the elements, instead of lending them.
                let values = value.yielded_values().map(|(_, values)| values.span);
                self.chosen_moves.extend(values);
                self.ignore(value);
                self.read(value);
            }
            ExprKind::Yield { value, .. } => {
                let want = self.returned();
                self.expr(value, want);
                self.check_returned(value);
                let from = self.current;
                self.start_after(&[from]);
                self.end_function(value);
                // The loop can stop here.
                self.start_after(&[from]);
                self.leave_early(0, 0, expr.span, Exit::Jump);
                self.exit();
                self.leave(false);
                self.start_after(&[from]);
            }
            ExprKind::Return(value) => {
                if let Some(value) = value.as_ref().filter(|_| !self.yields()) {
                    let want = self.returned();
                    self.expr(value, want);
                    self.check_returned(value);
                    let from = self.current;
                    self.start_after(&[from]);
                    self.end_function(value);
                    self.current = from;
                }
                self.leave_early(0, 0, expr.span, Exit::Jump);
                self.exit();
                self.leave(false);
            }
            ExprKind::Throw(value) => {
                self.keep(value);
                self.can_throw(expr.span);
                self.start_after(&[]);
            }
            ExprKind::Break | ExprKind::Continue => {
                let scopes = self.frame().loops.last().map_or(0, |turn| turn.scopes);
                let loops = self.frame().loops.len();
                self.leave_early(scopes, loops, expr.span, Exit::Jump);
                let from = self.end_scopes_after(self.current, scopes);
                if let Some(turn) = self.frame().loops.last_mut() {
                    match expr.kind {
                        ExprKind::Break => turn.breaks.push(from),
                        _ => turn.continues.push(from),
                    }
                }
                self.leave(true);
            }
        }
        // `x: Node = node.get()`, where the result is a handle.
        let is_opened = self.checker.checked.opened.contains(&expr.span);
        if is_moved && is_opened && !matches!(expr.kind, ExprKind::Tuple(_)) {
            self.checker.not_owned(None, Owner::Handles, expr.span);
        }
    }

    fn read_with(&mut self, together: &mut Together, expr: &Expr) {
        let start = self.accesses.len();
        self.delay(expr);
        self.read(expr);
        self.hold(together, expr, Mode::Read, start);
    }

    fn assign(&mut self, op: Option<BinOp>, target: &Expr, value: &Expr) {
        let place = self.place_of(target);
        if op.is_some() && place.is_none() {
            // The object of the target comes from some code, which runs once, after the value.
            let mut together = Together::default();
            self.read_with(&mut together, value);
            match &target.kind {
                ExprKind::Member { object, .. } if self.is_type(object) => {}
                _ => self.read_with(&mut together, target),
            }
            self.release(&mut together);
        } else if op.is_some() {
            self.read(target);
            self.read(value);
        } else {
            let want = match &place {
                Some(place) if place.fields.is_empty() => match self.is_view(place.root) {
                    true => Want::Read,
                    false if self.is_own(place.root) => Want::Own,
                    // Of the caller, or of the code around a lambda: it can last longer.
                    false => Want::Keep,
                },
                _ => Want::Keep,
            };
            let view = place
                .as_ref()
                .map(|place| place.root)
                .filter(|root| want == Want::Read && !self.checker.refusals.contains_key(root));
            match view {
                // What a `mut view` looks at can change.
                Some(root) => {
                    self.expr(value, want);
                    let refusal = match self.is_shared(value) {
                        true => Some(Refusal::Shared),
                        false => self.refusal(value),
                    };
                    self.refuse(refusal, value.span);
                    if self.is_new(value) {
                        self.checker.lost_value(root, value.span);
                    }
                }
                None => self.expr(value, want),
            }
        }
        match place {
            Some(place) => {
                self.capture(&place, self.is_copied(target));
                let span = target.span;
                let root = place.fields.is_empty().then_some(place.root);
                let kind = match root {
                    Some(_) => UseKind::Replace,
                    None => UseKind::Change,
                };
                self.access(place.clone(), kind, span);
                let is_view = root.is_some_and(|root| self.is_view(root));
                if !self.is_plain(span) && !is_view {
                    self.leave_place(place.clone(), span, Exit::Assign);
                }
                self.event(Event::Fill { place, span });
                if let Some(root) = root {
                    self.rebind(root, value);
                }
            }
            None if op.is_some() => {}
            None => {
                if let ExprKind::Member { object, .. } = &target.kind {
                    if !self.is_type(object) {
                        self.read(object);
                    }
                } else {
                    self.read(target);
                }
            }
        }
        // The type checker verified that the field, or the variable, is `mut`.
        let refusal = match &target.kind {
            ExprKind::Ident(_) => match self.find(target) {
                Some(Found::Place { place, .. }) if !place.fields.is_empty() => self.this_refusal(),
                _ => None,
            },
            ExprKind::Member { object, .. } | ExprKind::TupleIndex { tuple: object, .. } => {
                match self.is_shared(object) {
                    true => Some(Refusal::Shared),
                    false if self.is_type(object) => None,
                    false => self.refusal(object),
                }
            }
            _ => None,
        };
        self.refuse(refusal, target.span);
    }

    fn match_expr(&mut self, mode: Mode, subject: &Expr, arms: &[MatchArm], want: Want) {
        let is_moved = mode == Mode::Move;
        match is_moved {
            true => self.moved_value(mode, subject, Want::Own),
            false => self.read(subject),
        }
        // Nobody else has a new value, so its parts belong to the names of the pattern.
        let (owner, view, lambdas) = match !is_moved && self.is_lent(subject) {
            true => {
                let place = self.place_of(subject);
                let owner = place.map(|place| self.owner(&place));
                let is_whole = !arms.iter().any(|arm| self.has_opened(&arm.pattern));
                let owner = match owner {
                    Some(Owner::Function | Owner::Caller) if is_whole => Owner::MatchedVariable,
                    _ => Owner::Matched,
                };
                (
                    owner,
                    self.borrow(subject, false),
                    Borrow::new(subject.span),
                )
            }
            false => {
                let whole = Place::new(Root::Temporary(subject.span));
                self.event(Event::Declare(whole.root));
                // Something else must keep it if a name reads through a handle.
                if arms.iter().any(|arm| self.has_opened(&arm.pattern)) {
                    self.own(whole.root);
                }
                let view = self.borrow_new(subject, whole, is_moved);
                (Owner::Function, view, self.borrow_of_lambdas(subject))
            }
        };
        let subject = Place::new(Root::Temporary(subject.span));
        let mut tests = vec![self.current];
        let mut ends = Vec::new();
        for arm in arms {
            self.start_after(&tests);
            tests = vec![self.current];
            self.start_after(&tests);
            if let Some(guard) = &arm.guard {
                // If the guard is false, the next arm reads the value.
                self.pattern(&arm.pattern, Owner::Matched, (&view, &lambdas), &subject);
                self.read(guard);
                tests.push(self.current);
                self.start_after(&[tests[1]]);
            }
            let key = (arm.body.span, Exit::Around);
            self.scope(key, Some(&arm.body), want, |lowering| {
                lowering.pattern(&arm.pattern, owner, (&view, &lambdas), &subject);
                lowering.expr(&arm.body, want);
            });
            ends.push(self.current);
        }
        if !arms.is_empty() {
            self.start_after(&ends);
        }
    }

    /// Whether this pattern opens an object that is `Droppable`.
    fn opens_droppable(&self, pattern: &Pattern) -> bool {
        let PatternKind::Variant { path, .. } = &pattern.kind else {
            return false;
        };
        let name = path.last().map(|name| name.span);
        let target = name.and_then(|name| self.checker.resolved.targets.get(&name));
        matches!(target, Some(Target::Type(name))
            if self.checker.checked.droppable.contains(name))
    }

    /// Whether a part of the pattern only reads an object: one behind a handle, or one that is
    /// `Droppable`.
    fn has_opened(&self, pattern: &Pattern) -> bool {
        self.checker.checked.opened.contains(&pattern.span)
            || self.opens_droppable(pattern)
            || match &pattern.kind {
                PatternKind::Variant { fields, .. } => {
                    fields.iter().any(|(_, field)| self.has_opened(field))
                }
                PatternKind::Tuple(items) | PatternKind::Or(items) => {
                    items.iter().any(|item| self.has_opened(item))
                }
                _ => false,
            }
    }

    /// `value` is what the pattern reads. The parts of a variant have their position as a name.
    /// `borrows` has what a name that reads a part borrows, then what the lambdas of a name that
    /// takes a part borrow.
    fn pattern(
        &mut self,
        pattern: &Pattern,
        owner: Owner,
        borrows: (&Borrow, &Borrow),
        value: &Place,
    ) {
        let is_opened = self.checker.checked.opened.contains(&pattern.span);
        let owner = match owner {
            _ if is_opened => Owner::Handles,
            Owner::Function if self.opens_droppable(pattern) => Owner::Droppable,
            owner => owner,
        };
        let refusal = match owner {
            Owner::Handles => Refusal::Shared,
            Owner::Function => Refusal::Taken,
            _ => Refusal::Matched,
        };
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Negative(_)
            | PatternKind::Range(..)
            | PatternKind::Str(_) => {}
            PatternKind::Or(items) => {
                // The names are the same variables, so all of them take their value, or none.
                let owner = match owner {
                    Owner::Function if self.has_opened(pattern) => Owner::Matched,
                    owner => owner,
                };
                let before = self.current;
                let mut ends = Vec::new();
                for item in items {
                    self.start_after(&[before]);
                    self.pattern(item, owner, borrows, value);
                    ends.push(self.current);
                }
                self.start_after(&ends);
            }
            PatternKind::Name(name) => {
                // Otherwise, it is a variant.
                if !self.checker.resolved.targets.contains_key(&name.span) {
                    match self.checker.resolved.again.get(&name.span) {
                        Some(first) => self.event(Event::Declare(Root::Local(*first))),
                        None => self.declare(name.span, owner, Some(refusal)),
                    }
                    if owner == Owner::Function && !self.is_plain(name.span) {
                        let (place, span) = (value.clone(), name.span);
                        self.event(Event::Move { place, span });
                        let first = self.checker.resolved.again.get(&name.span);
                        let root = Root::Local(*first.unwrap_or(&name.span));
                        if self.can_borrow(root) {
                            self.bind(root, borrows.1.clone());
                        }
                    }
                    let is_first = !self.checker.resolved.again.contains_key(&name.span);
                    if owner != Owner::Function && !self.is_plain(name.span) && is_first {
                        self.bind(Root::Local(name.span), borrows.0.clone());
                    }
                }
            }
            PatternKind::Variant { fields, .. } => {
                for (index, (_, field)) in fields.iter().enumerate() {
                    self.pattern(
                        field,
                        owner,
                        borrows,
                        &value.clone().field(index.to_string()),
                    );
                }
            }
            PatternKind::Tuple(items) => {
                for (index, item) in items.iter().enumerate() {
                    self.pattern(
                        item,
                        owner,
                        borrows,
                        &value.clone().field(index.to_string()),
                    );
                }
            }
        }
    }
}

impl Frame {
    fn new(result: Result, throws: bool) -> Self {
        Self {
            result,
            yields: false,
            throws,
            roots: Vec::new(),
            owed: Vec::new(),
            scopes: vec![Vec::new()],
            loops: Vec::new(),
            handlers: Vec::new(),
            captures: Vec::new(),
        }
    }
}

impl Checker<'_> {
    fn is_named_variant(&self, name: &Name) -> bool {
        self.resolved.targets.contains_key(&name.span)
    }

    /// `Color.Red`
    fn is_variant(&self, expr: &Expr) -> bool {
        matches!(&expr.kind, ExprKind::Member { name, .. } if self.is_named_variant(name))
    }
}

/// Whether the place has a `?.`.
fn can_be_absent(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Member { safe: true, .. } => true,
        ExprKind::Member { object: value, .. }
        | ExprKind::TupleIndex { tuple: value, .. }
        | ExprKind::Cast { value, .. } => can_be_absent(value),
        _ => false,
    }
}
