//! What the code above says about a value: that it exists, or that it has a precise type.
//!
//! A fact is about a [`Place`], and lasts until something can change this place.

use std::collections::{HashMap, HashSet};

use rob_ast::{Arg, BinOp, Block, Expr, ExprKind, Mode, StmtKind, StrPart, UnaryOp};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::{Checker, Mutability, Ty, Want};

/// A variable, or a field reached from a variable or from `this`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    root: Root,
    fields: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Root {
    This,
    /// Declared at this position.
    Name(Span),
}

/// What is true at a point of the code.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    /// The types that are more precise than in the declaration.
    types: HashMap<Place, Ty>,
    /// The variables and fields declared without a value that have one on every path.
    set: HashSet<Span>,
    /// Those that have a value on at least one path.
    maybe_set: HashSet<Span>,
}

impl Facts {
    pub(crate) fn get(&self, place: &Place) -> Option<&Ty> {
        self.types.get(place)
    }

    pub(crate) fn forget(&mut self, place: &Place) {
        self.types.remove(place);
    }

    pub(crate) fn is_set(&self, name: Span) -> bool {
        self.set.contains(&name)
    }

    pub(crate) fn is_maybe_set(&self, name: Span) -> bool {
        self.maybe_set.contains(&name)
    }

    pub(crate) fn set(&mut self, name: Span) {
        self.set.insert(name);
        self.maybe_set.insert(name);
    }

    /// At the declaration, which runs again for each turn of a loop.
    pub(crate) fn unset(&mut self, name: Span) {
        self.set.remove(&name);
        self.maybe_set.remove(&name);
    }

    /// Adds what a turn of a loop can give a value to, and returns it.
    pub(crate) fn add_turn(&mut self, end: &Facts) -> Vec<Span> {
        let new: Vec<_> = end.maybe_set.difference(&self.maybe_set).copied().collect();
        self.maybe_set.extend(&new);
        new
    }

    /// Adds the values given by a block that always runs, such as `finally`.
    pub(crate) fn add_set(&mut self, other: &Facts) {
        self.set.extend(&other.set);
        self.maybe_set.extend(&other.maybe_set);
    }
}

impl Place {
    pub(crate) const THIS: Place = Place {
        root: Root::This,
        fields: Vec::new(),
    };

    fn is_inside(&self, other: &Place) -> bool {
        self.root == other.root && self.fields.starts_with(&other.fields)
    }
}

/// Something that a piece of code can change.
enum Change {
    /// The place and its fields.
    All(Place),
    /// Only its fields: an object that changes still exists.
    Fields(Place),
}

/// The facts that are true after two paths.
pub(crate) fn join(a: &Facts, b: &Facts) -> Facts {
    let both = a
        .types
        .iter()
        .filter(|(place, ty)| b.get(place) == Some(ty));
    Facts {
        types: both
            .map(|(place, ty)| (place.clone(), ty.clone()))
            .collect(),
        set: a.set.intersection(&b.set).copied().collect(),
        maybe_set: a.maybe_set.union(&b.maybe_set).copied().collect(),
    }
}

impl<'a> Checker<'a> {
    /// The place that an expression reads. `None` if its value can change at any time.
    pub(crate) fn place(&self, expr: &Expr) -> Option<Place> {
        match &expr.kind {
            ExprKind::This => Some(Place::THIS),
            ExprKind::Ident(text) => match self.resolved.targets.get(&expr.span)? {
                Target::Local(name) => Some(Place {
                    root: Root::Name(*name),
                    fields: Vec::new(),
                }),
                // Any function can change a `static mut` field or a `mut` constant.
                Target::Constant(name) => (!self.is_mutable(*name)).then(|| Place {
                    root: Root::Name(*name),
                    fields: Vec::new(),
                }),
                Target::Field(name) if self.is_static_field(*name) => (!self.is_mutable(*name))
                    .then(|| Place {
                        root: Root::Name(*name),
                        fields: Vec::new(),
                    }),
                Target::Field(_) => Some(Place {
                    root: Root::This,
                    fields: vec![text.clone()],
                }),
                _ => None,
            },
            ExprKind::Member {
                object,
                name,
                safe: false,
            } => {
                let mut place = self.place(object)?;
                place.fields.push(name.text.clone());
                Some(place)
            }
            _ => None,
        }
    }

    fn is_mutable(&self, name: Span) -> bool {
        let mutability = self.values.get(&name).map(|value| value.mutability);
        matches!(
            mutability,
            Some(Mutability::Mutable | Mutability::Uninitialized)
        )
    }

    /// Whether the current code can change the object that a place starts from.
    fn can_change(&self, place: &Place) -> bool {
        match place.root {
            Root::This => self.changes_this || self.in_init,
            Root::Name(name) => self.is_mutable(name),
        }
    }

    // Learning

    /// Records what is true when `condition` is `is_true`.
    pub(crate) fn narrow(&mut self, condition: &'a Expr, is_true: bool) {
        self.learn(condition, is_true);
        // `x != None && reset(mut x)`
        self.forget_changes(|change| each_expr(condition, change));
    }

    fn learn(&mut self, condition: &Expr, is_true: bool) {
        match &condition.kind {
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
            } => self.learn(operand, !is_true),
            ExprKind::Binary { op, left, right } => match (op, is_true) {
                (BinOp::And, true) | (BinOp::Or, false) => {
                    self.learn(left, is_true);
                    self.learn(right, is_true);
                }
                (BinOp::NotEq, true) | (BinOp::Eq, false) => {
                    if is_none(right) {
                        self.exists(left);
                    } else if is_none(left) {
                        self.exists(right);
                    }
                }
                _ => {}
            },
            ExprKind::Is { value, ty } if is_true => {
                let ty = self.lower(ty, None);
                let found = self.types.get(&value.span);
                let found = match found {
                    Some(Ty::Option(inner)) => Some(&**inner),
                    found => found,
                };
                let ty = match (found, ty) {
                    (_, Ty::Unknown) | (None | Some(Ty::Unknown), _) => return,
                    (Some(Ty::Shared(_)), ty @ (Ty::Shared(_) | Ty::Prim(_))) => ty,
                    (Some(Ty::Shared(_)), ty) => Ty::Shared(Box::new(ty)),
                    (_, ty) => ty,
                };
                if let Some(place) = self.place(value) {
                    self.facts.types.insert(place, ty);
                }
            }
            _ => {}
        }
    }

    /// Records that an optional value exists.
    pub(crate) fn exists(&mut self, expr: &Expr) {
        let Some(place) = self.place(expr) else {
            return;
        };
        if let Some(Ty::Option(inner)) = self.types.get(&expr.span) {
            if **inner != Ty::NOTHING {
                self.facts.types.insert(place, (**inner).clone());
            }
        }
    }

    /// Records an assignment of a value of type `found` to a place declared with `declared`.
    pub(crate) fn assigned(&mut self, target: &Expr, declared: &Ty, found: &Ty) {
        let Some(place) = self.place(target) else {
            return;
        };
        self.forget(&Change::All(place.clone()));
        if let Ty::Option(inner) = declared {
            let is_optional = matches!(found, Ty::Option(_) | Ty::Unknown);
            let is_nested = matches!(**inner, Ty::Option(_) | Ty::Unknown);
            if !is_optional && !is_nested && *found != Ty::NOTHING {
                self.facts.types.insert(place, (**inner).clone());
            }
        }
    }

    // Forgetting

    fn forget(&mut self, change: &Change) {
        self.facts.types.retain(|place, _| match change {
            Change::All(changed) => !place.is_inside(changed),
            Change::Fields(changed) => place == changed || !place.is_inside(changed),
        });
    }

    /// After `object.method()`, where the method is a `mut fun`.
    pub(crate) fn forget_fields(&mut self, object: Option<Place>) {
        if let Some(place) = object {
            self.forget(&Change::Fields(place));
        }
    }

    /// After `f(mut x)`.
    pub(crate) fn forget_args(&mut self, args: &[Arg]) {
        for arg in args.iter().filter(|arg| arg.mode == Mode::Mut) {
            if let Some(place) = self.place(&arg.value) {
                self.forget(&Change::All(place));
            }
        }
    }

    /// Forgets all that a piece of code can change, before it is read. `visit` calls its
    /// argument on each expression of this code.
    pub(crate) fn forget_changes(&mut self, visit: impl FnOnce(&mut dyn FnMut(&Expr))) {
        let mut changes = Vec::new();
        visit(&mut |expr| match &expr.kind {
            ExprKind::Assign { target, .. } => {
                changes.extend(self.place(target).map(Change::All));
            }
            ExprKind::Call { callee, args, .. } => {
                let args = args.iter().filter(|arg| arg.mode == Mode::Mut);
                changes.extend(
                    args.filter_map(|arg| self.place(&arg.value))
                        .map(Change::All),
                );
                // The method is not known yet, so it can be a `mut fun`.
                let object = match &callee.kind {
                    ExprKind::Member { object, .. } => self.place(object),
                    ExprKind::Ident(_) => Some(Place::THIS),
                    _ => None,
                };
                let object = object.filter(|object| self.can_change(object));
                changes.extend(object.map(Change::Fields));
            }
            _ => {}
        });
        changes.iter().for_each(|change| self.forget(change));
    }

    /// Reads the body of a loop, and returns what is true at each `break`. Then `self.facts` is
    /// what is true when the loop reads its condition again.
    pub(crate) fn loop_body(&mut self, body: &'a Block, before: Facts) -> Vec<Facts> {
        let breaks = std::mem::take(&mut self.breaks);
        let continues = std::mem::take(&mut self.continues);
        let end = self.block(body, Want::Discard);
        let breaks = std::mem::replace(&mut self.breaks, breaks);
        let mut turns = std::mem::replace(&mut self.continues, continues);
        if end != Ty::NOTHING {
            turns.push(self.facts.clone());
        }
        self.facts = before;
        for turn in turns {
            for name in self.facts.add_turn(&turn) {
                let is_outside = name.start < body.span.start;
                let mutability = self.values.get(&name).map(|value| value.mutability);
                if is_outside && mutability == Some(Mutability::Uninitialized) {
                    if let Some(span) = self.last_assignment.get(&name).copied() {
                        self.already_set(name, span);
                    }
                }
            }
        }
        breaks
    }

    /// Reports a second value for a variable that is not `mut`.
    pub(crate) fn already_set(&mut self, name: Span, span: Span) {
        let text = &self.source[name.start..name.end];
        let message = format!("'{text}' may already have a value");
        let edits = vec![Edit::insert(name.start, "mut ")];
        let fix = Fix::suggestion(format!("declare 'mut {text}'"), edits);
        self.error(Code::NotMutable, span, message).fixes = vec![fix];
    }

    /// Like `forget_changes`, for code that can run before what follows. The variables that it
    /// sets may have a value.
    pub(crate) fn forget_block(&mut self, block: &Block) {
        self.forget_changes(|visit| each_in_block(block, visit));
        self.maybe_changes(|visit| each_in_block(block, visit));
    }

    pub(crate) fn maybe_changes(&mut self, visit: impl FnOnce(&mut dyn FnMut(&Expr))) {
        let targets = &self.resolved.targets;
        visit(&mut |expr| {
            if let ExprKind::Assign { target, .. } = &expr.kind {
                if let Some(Target::Local(name)) = targets.get(&target.span) {
                    self.facts.maybe_set.insert(*name);
                }
            }
        });
    }

    /// Keeps the facts that are still true when a lambda runs, later.
    pub(crate) fn keep_constant_facts(&mut self) {
        let mut facts = std::mem::take(&mut self.facts);
        facts.types.retain(|place, _| !self.can_change(place));
        self.facts = facts;
    }
}

fn is_none(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Ident(name) if name == "None")
}

/// Calls `visit` on `expr` and on every expression inside it.
pub(crate) fn each_expr(expr: &Expr, visit: &mut dyn FnMut(&Expr)) {
    visit(expr);
    let mut all = |exprs: &[&Expr]| exprs.iter().for_each(|expr| each_expr(expr, visit));
    match &expr.kind {
        ExprKind::Literal(_)
        | ExprKind::Ident(_)
        | ExprKind::This
        | ExprKind::Super
        | ExprKind::Return(None)
        | ExprKind::Break
        | ExprKind::Continue
        | ExprKind::Error => {}
        ExprKind::Str(parts) => {
            for part in parts {
                if let StrPart::Interpolation(value) = part {
                    all(&[value]);
                }
            }
        }
        ExprKind::Unary { operand: inner, .. }
        | ExprKind::Is { value: inner, .. }
        | ExprKind::Cast { value: inner, .. }
        | ExprKind::Member { object: inner, .. }
        | ExprKind::TupleIndex { tuple: inner, .. }
        | ExprKind::NonNull(inner)
        | ExprKind::Weak(inner)
        | ExprKind::Lambda { body: inner, .. }
        | ExprKind::Return(Some(inner))
        | ExprKind::Yield { value: inner, .. }
        | ExprKind::Throw(inner) => all(&[inner]),
        ExprKind::Binary { left, right, .. } => all(&[left, right]),
        ExprKind::Assign { target, value, .. } => all(&[target, value]),
        ExprKind::Index { object, index } => all(&[object, index]),
        ExprKind::Call { callee, args, .. } => {
            all(&[callee]);
            args.iter().for_each(|arg| all(&[&arg.value]));
        }
        ExprKind::Tuple(items) => items.iter().for_each(|item| all(&[item])),
        ExprKind::If {
            condition,
            then,
            otherwise,
        } => {
            all(&[condition]);
            each_in_block(then, visit);
            if let Some(otherwise) = otherwise {
                each_expr(otherwise, visit);
            }
        }
        ExprKind::Match { subject, arms } => {
            all(&[subject]);
            for arm in arms {
                arm.guard.iter().for_each(|guard| all(&[guard]));
                all(&[&arm.body]);
            }
        }
        ExprKind::Block(block) => each_in_block(block, visit),
    }
}

/// Calls `visit` on every expression of a block.
pub(crate) fn each_in_block(block: &Block, visit: &mut dyn FnMut(&Expr)) {
    for statement in &block.statements {
        match &statement.kind {
            StmtKind::Let { value, .. } => {
                if let Some(value) = value {
                    each_expr(value, visit);
                }
            }
            StmtKind::Expr(expr) => each_expr(expr, visit),
            StmtKind::While { condition, body } => {
                each_expr(condition, visit);
                each_in_block(body, visit);
            }
            StmtKind::For { iterable, body, .. } => {
                each_expr(iterable, visit);
                each_in_block(body, visit);
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                each_in_block(body, visit);
                catches
                    .iter()
                    .for_each(|catch| each_in_block(&catch.body, visit));
                if let Some(finally) = finally {
                    each_in_block(finally, visit);
                }
            }
        }
    }
    if let Some(value) = &block.value {
        each_expr(value, visit);
    }
}
