//! Lambdas, and what they use from the function around.

use rob_ast::{walk_expr, Expr, ExprKind, LambdaParam, Mode, Node, StmtKind};
use rob_ownership::Exit;
use rob_resolve::Target;
use rob_span::Span;
use rob_types::Ty;

use super::call::can_throw;
use super::place::Spot;
use super::{Body, Typed};
use crate::{End, LocalId, Operand, Type, Value};

/// A variable, or `this` without a name, then the fields.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Path {
    root: Option<Span>,
    fields: Vec<String>,
}

impl Path {
    fn is_inside(&self, other: &Path) -> bool {
        self.root == other.root && self.fields.starts_with(&other.fields)
    }
}

/// A place that an expression names.
pub(super) struct Chain<'a> {
    path: Path,
    /// The expression for `path`.
    place: &'a Expr,
    /// The expression goes further, through a handle or an optional value.
    is_cut: bool,
}

/// What a lambda takes from the function around.
#[derive(Debug, Clone)]
pub(super) struct Capture {
    pub local: LocalId,
    path: Path,
    spot: Spot,
}

/// Something that the code of a lambda uses.
struct Used<'a> {
    path: Path,
    /// `None` for `this`, when it is not written.
    place: Option<&'a Expr>,
    is_cut: bool,
}

impl<'a> Body<'_, 'a> {
    /// The place that an expression names, from its variable.
    pub(super) fn chain(&self, expr: &'a Expr) -> Option<Chain<'a>> {
        let world = self.world();
        let start = |root, fields| {
            Some(Chain {
                path: Path { root, fields },
                place: expr,
                is_cut: false,
            })
        };
        let (object, field, is_safe) = match &expr.kind {
            ExprKind::This | ExprKind::Super => return start(None, Vec::new()),
            ExprKind::Ident(text) => {
                return match world.resolved.targets.get(&expr.span)? {
                    Target::Local(name) => start(Some(*name), Vec::new()),
                    Target::Field(name) if self.global_name(*name).is_none() => {
                        start(None, vec![text.clone()])
                    }
                    _ => None,
                }
            }
            ExprKind::NonNull(value) | ExprKind::Cast { value, .. } => return self.chain(value),
            ExprKind::Member { object, name, safe } => {
                let is_variant = world.resolved.targets.contains_key(&name.span);
                if is_variant || self.type_name(object).is_some() {
                    return None;
                }
                (object, name.text.clone(), *safe)
            }
            ExprKind::TupleIndex { tuple, index } => (tuple, index.to_string(), false),
            _ => return None,
        };
        let mut chain = self.chain(object)?;
        let mut ty = world.checked.types.get(&object.span);
        while let Some(Ty::Option(inner)) = ty {
            ty = Some(inner);
        }
        let is_direct = matches!(
            object.kind,
            ExprKind::This
                | ExprKind::Super
                | ExprKind::Ident(_)
                | ExprKind::Member { .. }
                | ExprKind::TupleIndex { .. }
        );
        if chain.is_cut || is_safe || !is_direct || matches!(ty, Some(Ty::Shared(_))) {
            chain.is_cut = true;
        } else {
            chain.path.fields.push(field);
            chain.place = expr;
        }
        Some(chain)
    }

    /// Where a lambda finds a part of a value from outside.
    pub(super) fn captured(&self, expr: &'a Expr) -> Option<Spot> {
        if self.captures.is_empty()
            || matches!(expr.kind, ExprKind::NonNull(_) | ExprKind::Cast { .. })
        {
            return None;
        }
        let chain = self.chain(expr).filter(|chain| !chain.is_cut)?;
        let mut captures = self.captures.iter();
        let found = captures.find(|capture| capture.path == chain.path)?;
        Some(found.spot.clone())
    }

    /// Everything that the lambda uses from outside, and what it changes.
    fn uses(&self, lambda: &'a Expr) -> (Vec<Used<'a>>, Vec<Path>) {
        let checked = self.world().checked;
        let mut used: Vec<Used> = Vec::new();
        let mut changed: Vec<Path> = Vec::new();
        let mut inside: Vec<Span> = Vec::new();
        let mut methods: Vec<Span> = Vec::new();
        let is_outside = |path: &Path| match path.root {
            Some(name) => name.start < lambda.span.start || lambda.span.end <= name.start,
            None => true,
        };
        let mut visit = |node: Node<'a>| {
            let mut change = |expr: &'a Expr| changed.extend(self.chain(expr).map(|c| c.path));
            let expr = match node {
                Node::Statement(StmtKind::For {
                    mode: Mode::Mut,
                    iterable,
                    ..
                }) => {
                    change(iterable);
                    return true;
                }
                Node::Statement(StmtKind::Let {
                    ty,
                    value: Some(value),
                    ..
                }) if matches!(ty.view_parts(), Some((true, _))) => {
                    change(value);
                    return true;
                }
                Node::Statement(_) => return true,
                Node::Expr(expr) => expr,
            };
            match &expr.kind {
                ExprKind::Assign { target, .. } => change(target),
                ExprKind::Call { callee, args, .. } => {
                    let name = match &callee.kind {
                        ExprKind::Member { name, .. } => name.span,
                        _ => callee.span,
                    };
                    if let Some(passing) = checked.calls.get(&name) {
                        for (arg, mode) in args.iter().zip(&passing.args) {
                            if *mode == Mode::Mut {
                                change(&arg.value);
                            }
                        }
                        if passing.function.is_some() {
                            // The name of a method is not a value.
                            methods.push(callee.span);
                        }
                        let is_own = matches!(callee.kind, ExprKind::Ident(_));
                        let this = Path {
                            root: None,
                            fields: Vec::new(),
                        };
                        if passing.receiver.is_some() && is_own {
                            used.push(Used {
                                path: this.clone(),
                                place: None,
                                is_cut: false,
                            });
                        }
                        if passing.receiver == Some(Mode::Mut) {
                            match &callee.kind {
                                ExprKind::Member { object, .. } => change(object),
                                _ => changed.push(this),
                            }
                        }
                    }
                }
                _ => {}
            }
            if methods.contains(&expr.span) {
                return true;
            }
            if inside.contains(&expr.span) {
                // Already read, as a part of a longer name.
                if let Some(object) = inner(expr) {
                    inside.push(object.span);
                }
                return true;
            }
            if let Some(chain) = self.chain(expr) {
                if let Some(object) = inner(expr) {
                    inside.push(object.span);
                }
                if is_outside(&chain.path) {
                    used.push(Used {
                        path: chain.path,
                        place: Some(chain.place),
                        is_cut: chain.is_cut,
                    });
                }
            }
            true
        };
        if let ExprKind::Lambda { body, .. } = &lambda.kind {
            walk_expr(body, &mut visit);
        }
        // A part of something that is already there adds nothing.
        used.sort_by(|a, b| a.path.cmp(&b.path));
        let mut kept: Vec<Used> = Vec::new();
        for item in used {
            match kept
                .iter_mut()
                .find(|known| item.path.is_inside(&known.path))
            {
                Some(known) => known.is_cut &= item.path != known.path || item.is_cut,
                None => kept.push(item),
            }
        }
        (kept, changed)
    }

    pub(super) fn lambda(
        &mut self,
        expr: &'a Expr,
        by_move: bool,
        params: &'a [LambdaParam],
        code: &'a Expr,
    ) -> Typed {
        let ty = self.ty(expr);
        let Ty::Function {
            params: types,
            result,
            lends,
            throws,
            ..
        } = &ty
        else {
            return self.failed("this lambda", expr);
        };
        let world = self.world();
        let result = match lends {
            true => world.lent(result, false),
            false => Type::Value((**result).clone()),
        };
        let (used, changed) = self.uses(expr);
        let mut values = Vec::new();
        let mut found: Vec<(Path, Type, String, bool)> = Vec::new();
        for item in used {
            let spot = match item.place {
                Some(place) => self.declared_spot(place),
                None => self.this.clone(),
            };
            let Some(spot) = spot else {
                return self.failed("what this lambda uses", expr);
            };
            let is_changed = changed
                .iter()
                .any(|path| path.is_inside(&item.path) || item.path.is_inside(path));
            let name = match (item.path.fields.last(), item.path.root) {
                (Some(field), _) => field.clone(),
                (None, Some(name)) => world.text(name).to_owned(),
                (None, None) => "this".to_owned(),
            };
            let is_view = item.path.fields.is_empty()
                && item
                    .path
                    .root
                    .is_some_and(|name| self.views.contains(&name));
            let root = item.path.root.filter(|_| item.path.fields.is_empty());
            let (value, ty) = self.capture(spot, by_move, is_changed, root);
            if item.is_cut
                && by_move
                && matches!(value.operand, Operand::Move(ref place)
                if !place.path.is_empty() || !self.locals_are_new(place))
            {
                return self.failed(
                    "a 'move' lambda that takes a part of an optional value",
                    expr,
                );
            }
            values.push(self.hold(value));
            found.push((item.path, ty, name, is_view));
        }
        self.release(&values);

        self.lambdas += 1;
        let name = format!("{}.lambda{}", self.name, self.lambdas);
        let mut body = Body::new(self.builder, name.clone(), self.types.clone(), result);
        let own = params.iter().zip(types).map(|(param, ty)| {
            let passed = world.passed(param.mode, ty);
            (param, body.local(&param.name.text, passed.clone()), passed)
        });
        let own: Vec<_> = own.collect();
        body.throws = Some((**throws).clone()).filter(can_throw);
        body.starts(self.start.map(|_| expr.span));
        body.find_exits(expr.span);
        for (param, local, passed) in own {
            body.variable(param.name.span, local, passed);
        }
        for (path, ty, name, is_view) in found {
            let local = body.local(&name, ty.clone());
            let spot = Spot::local(local, ty);
            body.locals[local.0].at = body.start;
            if path.fields.is_empty() {
                match path.root {
                    Some(name) => {
                        body.variables.insert(name, spot.clone());
                        if is_view {
                            body.views.insert(name);
                        }
                    }
                    None => body.this = Some(spot.clone()),
                }
            }
            body.captures.push(Capture { local, path, spot });
        }
        if let Some(error) = world.checked.task_errors.get(&expr.span) {
            // The code is a call, whose error goes in the task.
            body.throws = Some(body.known(error, code.span));
            body.tried = Some(code.span);
        }
        body.result(code);
        body.leave_block(code.span, Exit::Around);
        body.end(End::Return);
        body.finish(params.len());
        let values = values.into_iter().map(|value| value.operand).collect();
        self.made(Type::Value(ty.clone()), Value::Lambda(name, values))
    }

    /// Whether the place is a new local, such as the copy of a handle.
    fn locals_are_new(&self, place: &crate::Place) -> bool {
        matches!(place.root, crate::Root::Local(id) if self.locals[id.0].name.is_empty())
    }

    /// What the lambda keeps, and how its code sees it.
    fn capture(
        &mut self,
        spot: Spot,
        by_move: bool,
        is_changed: bool,
        name: Option<Span>,
    ) -> (Typed, Type) {
        let (Type::Value(ty) | Type::Ref { ty, .. }) = spot.ty.clone() else {
            // Already borrowed.
            let ty = spot.ty.clone();
            return (self.lend(spot, false), ty);
        };
        if self.world().is_plain(&ty) && !is_changed {
            let value = self.take(spot);
            return (value, Type::Value(ty));
        }
        let lent = Type::Ref {
            mutable: is_changed,
            ty: ty.clone(),
        };
        let is_owned = matches!(spot.ty, Type::Value(_)) || self.world().is_copied(&ty);
        let value = match by_move && is_owned {
            true => match name {
                Some(name) => self.take_named(spot, name),
                None => self.take(spot),
            },
            false => {
                let spot = spot.follow();
                self.lend_as(spot.place, lent.clone())
            }
        };
        (value, lent)
    }
}

/// What is before the last part of a name.
fn inner(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::NonNull(value)
        | ExprKind::Cast { value, .. }
        | ExprKind::Member { object: value, .. }
        | ExprKind::TupleIndex { tuple: value, .. } => Some(value),
        _ => None,
    }
}
