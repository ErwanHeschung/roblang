//! What a variable borrows, and when the values of a block end.

use rob_ast::{BinOp, Block, Expr, ExprKind};
use rob_diagnostics::Code;
use rob_span::Span;
use rob_types::Ty;

use super::{Lowering, Result, Want};
use crate::drops::{Exit, Plan};
use crate::graph::{Access, Event, NodeId, Place, Root, UseKind};
use crate::report::Owner;

/// What a value borrows when it is put in a variable.
#[derive(Debug, Clone)]
pub(super) struct Borrow {
    places: Vec<Access>,
    /// The variables whose loans it takes.
    inherits: Vec<Root>,
    span: Span,
}

impl Borrow {
    pub(super) fn new(span: Span) -> Self {
        Self {
            places: Vec::new(),
            inherits: Vec::new(),
            span,
        }
    }

    /// What another variable borrows.
    pub(super) fn of(root: Root, span: Span) -> Self {
        let mut borrow = Self::new(span);
        borrow.inherits.push(root);
        borrow
    }
}

/// Whether a value can contain a lambda, which can borrow.
fn has_lambda(ty: &Ty) -> bool {
    match ty {
        Ty::Function { .. } => true,
        Ty::Option(inner) => has_lambda(inner),
        Ty::Tuple(items) => items.iter().any(has_lambda),
        _ => false,
    }
}

impl Lowering<'_, '_> {
    /// Whether the variable is declared `view`.
    pub(super) fn is_view(&self, root: Root) -> bool {
        self.checker.owners.get(&root) == Some(&Owner::Source)
    }

    /// Whether the variable owns a value that can contain a lambda.
    pub(super) fn can_borrow(&self, root: Root) -> bool {
        let Root::Local(name) = root else {
            return false;
        };
        let ty = self.checker.checked.types.get(&name);
        let is_owned = self.checker.owners.get(&root) == Some(&Owner::Function);
        is_owned && ty.is_some_and(has_lambda)
    }

    /// Whether the variable ends with the function, or the lambda, that is read.
    pub(super) fn is_own(&mut self, root: Root) -> bool {
        let is_owned = self.checker.owners.get(&root) == Some(&Owner::Function);
        is_owned && self.frame().roots.contains(&root)
    }

    /// Whether the variable only reads a value that it does not own. Another variable that reads
    /// through it does not need it.
    fn is_reader(&self, root: Root) -> bool {
        let owner = self.checker.owners.get(&root);
        let is_borrowed = matches!(
            owner,
            Some(
                Owner::Source
                    | Owner::Collection
                    | Owner::Matched
                    | Owner::MatchedVariable
                    | Owner::Handles
            )
        );
        is_borrowed && self.checker.refusals.contains_key(&root)
    }

    /// What a view of `expr` borrows.
    pub(super) fn borrow(&mut self, expr: &Expr, changes: bool) -> Borrow {
        let mut borrow = Borrow::new(expr.span);
        for access in self.loans(expr, changes) {
            let root = access.place.root;
            if matches!(root, Root::Temporary(_)) {
                self.own(root);
            }
            borrow.inherits.push(root);
            if !self.is_reader(root) {
                borrow.places.push(access);
            }
        }
        borrow
    }

    /// The places that a value changes while it is used.
    pub(super) fn changed(&self, expr: &Expr) -> Vec<Place> {
        let loans = self.loans(expr, false).into_iter();
        let changed = loans.filter(|access| access.changes);
        changed.map(|access| access.place).collect()
    }

    /// What reads a new value, whose parts can be taken. `whole` stands for it.
    pub(super) fn borrow_new(&mut self, expr: &Expr, whole: Place, is_moved: bool) -> Borrow {
        let mut borrow = Borrow::new(expr.span);
        for mut access in self.loans(expr, false) {
            if is_moved {
                // The variable is empty now, but what it borrowed still is.
                borrow.inherits.push(access.place.root);
            }
            if is_moved || matches!(access.place.root, Root::Temporary(_)) {
                access.place = whole.clone();
            }
            borrow.inherits.push(access.place.root);
            if !self.is_reader(access.place.root) {
                borrow.places.push(access);
            }
        }
        borrow
    }

    pub(super) fn borrow_of_lambdas(&self, expr: &Expr) -> Borrow {
        let mut borrow = Borrow::new(expr.span);
        self.lambda_borrow(expr, &mut borrow);
        borrow
    }

    /// What the lambdas in a value borrow.
    fn lambda_borrow(&self, expr: &Expr, borrow: &mut Borrow) {
        if let Some(place) = self.place_of(expr) {
            return borrow.inherits.push(place.root);
        }
        let mut in_block = |block: &Block| {
            if let Some(value) = &block.value {
                self.lambda_borrow(value, borrow);
            }
        };
        match &expr.kind {
            ExprKind::Lambda { .. } => {
                for access in self.lambdas.get(&expr.span).into_iter().flatten() {
                    borrow.inherits.push(access.place.root);
                    if !self.is_reader(access.place.root) {
                        borrow.places.push(access.clone());
                    }
                }
            }
            ExprKind::Tuple(items) => items.iter().for_each(|e| self.lambda_borrow(e, borrow)),
            ExprKind::Call { callee, args, .. } if self.is_some(callee) => {
                args.iter()
                    .for_each(|arg| self.lambda_borrow(&arg.value, borrow));
            }
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => {
                self.lambda_borrow(left, borrow);
                self.lambda_borrow(right, borrow);
            }
            ExprKind::If {
                then, otherwise, ..
            } => {
                in_block(then);
                if let Some(otherwise) = otherwise {
                    self.lambda_borrow(otherwise, borrow);
                }
            }
            ExprKind::Match { arms, .. } => {
                arms.iter()
                    .for_each(|arm| self.lambda_borrow(&arm.body, borrow));
            }
            ExprKind::Block(block) => in_block(block),
            ExprKind::Cast { value, .. } | ExprKind::TupleIndex { tuple: value, .. } => {
                self.lambda_borrow(value, borrow);
            }
            _ => {}
        }
    }

    pub(super) fn bind(&mut self, root: Root, borrow: Borrow) {
        self.event(Event::Bind {
            root,
            borrows: borrow.places,
            inherits: borrow.inherits,
            span: borrow.span,
        });
    }

    /// The variable receives a value.
    pub(super) fn rebind(&mut self, root: Root, value: &Expr) {
        if !matches!(root, Root::Local(_)) {
            return;
        }
        if self.is_view(root) {
            let changes = !self.checker.refusals.contains_key(&root);
            let borrow = self.borrow(value, changes);
            if !self.frame().roots.contains(&root) {
                // The lambda can run at any time, so its effect on the view is not known.
                let text = self.checker.text(&Place::new(root));
                let message = format!("a lambda cannot replace the view '{text}'");
                self.checker.error(Code::ViewTooLong, value.span, message);
            }
            return self.bind(root, borrow);
        }
        if self.can_borrow(root) {
            let borrow = self.borrow_of_lambdas(value);
            self.bind(root, borrow);
        }
    }

    // The end of the values

    /// Reads code that gives `value`, then ends everything that was declared in it.
    pub(super) fn scope(
        &mut self,
        (span, exit): (Span, Exit),
        value: Option<&Expr>,
        want: Want,
        read: impl FnOnce(&mut Self),
    ) {
        let outside = self.frame().scopes.len();
        self.frame().scopes.push(Vec::new());
        read(self);
        let value = value.filter(|value| !self.ignored.contains(&value.span));
        let mut results = Vec::new();
        let result = value.map(|value| {
            let root = Root::Value(value.span);
            let mut borrow = Borrow::new(value.span);
            let ty = self.checker.checked.types.get(&value.span);
            if want == Want::Read {
                borrow = self.borrow(value, false);
            } else if ty.is_some_and(has_lambda) {
                self.lambda_borrow(value, &mut borrow);
            }
            let roots = borrow.inherits.iter().copied();
            results.extend(roots.filter(|root| matches!(root, Root::Temporary(_))));
            self.bind(root, borrow);
            root
        });
        // A new value that is the result lasts as long as the code around.
        let ended = self.frame().scopes.pop().unwrap_or_default();
        let (kept, ended): (Vec<Root>, Vec<Root>) =
            ended.into_iter().partition(|root| results.contains(root));
        kept.into_iter().for_each(|root| self.own(root));
        self.frame().scopes.push(ended);
        self.leave_scopes(outside, span, exit);
        self.end_scopes(outside);
        self.frame().scopes.truncate(outside);
        // The value is used after the block.
        if let Some(root) = result {
            self.event(Event::Touch(root));
        }
    }

    /// The value ends with the current block.
    pub(super) fn own(&mut self, root: Root) {
        if let Some(scope) = self.frame().scopes.last_mut() {
            if !scope.contains(&root) {
                scope.push(root);
            }
        }
    }

    /// What was declared in the last block ends with the one around.
    pub(super) fn merge_scope(&mut self) {
        let roots = self.frame().scopes.pop().unwrap_or_default();
        let roots = roots.into_iter();
        // Those are already destroyed.
        for root in roots.filter(|root| !matches!(root, Root::Loop(_))) {
            self.own(root);
        }
    }

    // What to destroy

    /// The values of the blocks between these two numbers, the last one first.
    fn plan(&mut self, from: usize, to: usize) -> Vec<Plan> {
        let scopes = self.frame().scopes.get(from..to).unwrap_or_default();
        let roots: Vec<Root> = scopes.iter().flatten().rev().copied().collect();
        let is_destroyed = |root: &Root| match root {
            Root::Local(name) => !self.is_plain(*name),
            _ => true,
        };
        let roots = roots.into_iter().filter(is_destroyed);
        roots.map(|root| Plan::Drop(Place::new(root))).collect()
    }

    fn leave_with(&mut self, plan: Vec<Plan>, span: Span, exit: Exit) {
        if !plan.is_empty() {
            self.event(Event::Leave { span, exit, plan });
        }
    }

    /// Destroys the values of the blocks opened after the first `count` ones.
    pub(super) fn leave_scopes(&mut self, count: usize, span: Span, exit: Exit) {
        let plan = self.plan(count, self.frames[self.frames.len() - 1].scopes.len());
        self.leave_with(plan, span, exit);
    }

    pub(super) fn leave_place(&mut self, place: Place, span: Span, exit: Exit) {
        self.leave_with(vec![Plan::Drop(place)], span, exit);
    }

    /// Like `leave_scopes`, with the `finally` blocks of the `try` that are left: those that are
    /// inside at least `loops` loops.
    pub(super) fn leave_early(&mut self, count: usize, loops: usize, span: Span, exit: Exit) {
        let handlers = self.frame().handlers.iter().rev();
        let handlers = handlers.filter(|handler| handler.loops >= loops);
        let handlers: Vec<_> = handlers.map(|h| (h.scopes, None, h.finally)).collect();
        let plan = self.plan_through(&handlers, count);
        self.leave_with(plan, span, exit);
    }

    pub(super) fn leave_for_error(&mut self, span: Span) {
        let frame = self.frame();
        let throws = frame.throws;
        let handlers = frame.handlers.iter().rev();
        let handlers: Vec<_> = handlers.map(|h| (h.scopes, h.catches, h.finally)).collect();
        let mut plan = self.plan_through(&handlers, 0);
        if !throws {
            // The last `catch` takes every error that remains.
            let is_catch = |step: &Plan| matches!(step, Plan::Catch(_));
            if let Some(last) = plan.iter().rposition(is_catch) {
                plan.truncate(last + 1);
            }
        }
        self.leave_with(plan, span, Exit::Error);
    }

    /// `handlers` starts with the inner one.
    fn plan_through(
        &mut self,
        handlers: &[(usize, Option<Span>, Option<Span>)],
        count: usize,
    ) -> Vec<Plan> {
        let mut plan = Vec::new();
        let mut open = self.frame().scopes.len();
        for (scopes, catches, finally) in handlers {
            plan.extend(self.plan(*scopes, open));
            plan.extend(catches.map(Plan::Catch));
            plan.extend(finally.map(Plan::Finally));
            open = *scopes;
        }
        plan.extend(self.plan(count, open));
        plan
    }

    /// Ends the blocks that were opened after the first `count` ones.
    pub(super) fn end_scopes(&mut self, count: usize) {
        let scopes = self.frame().scopes.get(count..).unwrap_or_default();
        let roots: Vec<Root> = scopes.iter().flatten().rev().copied().collect();
        for root in roots {
            self.event(Event::Access {
                place: Place::new(root),
                kind: UseKind::Drop,
                span: Span::new(0, 0), // the view is reported, not the end of the block
            });
        }
    }

    /// A node after `from` where these blocks are ended.
    pub(super) fn end_scopes_after(&mut self, from: NodeId, count: usize) -> NodeId {
        let scopes = self.frame().scopes.get(count..).unwrap_or_default();
        if scopes.iter().all(Vec::is_empty) {
            return from;
        }
        let current = self.current;
        self.start_after(&[from]);
        self.end_scopes(count);
        std::mem::replace(&mut self.current, current)
    }

    /// The function gives this value, after the end of everything that it owns.
    pub(super) fn end_function(&mut self, value: &Expr) {
        if matches!(self.frame().result, Result::Lent | Result::LentToChange) {
            let root = Root::Value(value.span);
            let borrow = self.borrow(value, false);
            self.bind(root, borrow);
            self.end_scopes(0);
            let forbidden = match self.frames.len() {
                1 => self.checker.forbidden.clone(),
                // The type of a lambda does not name its sources.
                _ => Vec::new(),
            };
            self.event(Event::Lend { root, forbidden });
        }
    }

    // Values that are not used

    pub(super) fn ignore(&mut self, expr: &Expr) {
        self.ignored.insert(expr.span);
        match &expr.kind {
            ExprKind::If {
                then, otherwise, ..
            } => {
                self.ignore_block(then);
                if let Some(otherwise) = otherwise {
                    self.ignore(otherwise);
                }
            }
            ExprKind::Match { arms, .. } => arms.iter().for_each(|arm| self.ignore(&arm.body)),
            ExprKind::Block(block) => self.ignore_block(block),
            _ => {}
        }
    }

    pub(super) fn ignore_block(&mut self, block: &Block) {
        if let Some(value) = &block.value {
            self.ignore(value);
        }
    }
}
