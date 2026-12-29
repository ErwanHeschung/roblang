//! The expressions that create a value.

use rob_ast::{BinOp, Block, Expr, ExprKind, Literal, StrPart, UnaryOp};
use rob_resolve::Target;
use rob_types::{Prim, Ty};

use super::place::{is_mutable, Spot};
use super::{Body, Typed, Want};
use crate::{BlockId, Callee, End, LocalId, Operand, Place, Step, TextPart, Type, Value};

pub(super) const BOOL: Type = Type::Value(Ty::Prim(Prim::Bool));
pub(super) const INT: Type = Type::Value(Ty::Prim(Prim::Int));
const UNIT: Type = Type::Value(Ty::Prim(Prim::Unit));

/// How the code gives a value of this type.
fn want_for(ty: &Type) -> Want {
    match ty {
        Type::Value(_)
        | Type::Iterator { .. }
        | Type::Generator(_)
        | Type::Body(_)
        | Type::Lock(_) => Want::Own,
        Type::Ref { mutable: true, .. } => Want::Change,
        Type::Ref { .. } => Want::Read,
        Type::Option(inner) => want_for(inner),
        Type::Tuple(items) => {
            let mut wants = items.iter().map(want_for).filter(|want| *want != Want::Own);
            wants.next().unwrap_or(Want::Own)
        }
    }
}

pub(super) fn optional(ty: Type) -> Type {
    match ty {
        Type::Value(ty) => Type::Value(Ty::Option(Box::new(ty))),
        ty => Type::Option(Box::new(ty)),
    }
}

pub(super) fn is_optional(ty: &Type) -> bool {
    matches!(ty, Type::Option(_) | Type::Value(Ty::Option(_)))
}

fn is_none(ty: &Type) -> bool {
    matches!(ty, Type::Value(Ty::Option(inner)) if **inner == Ty::Prim(Prim::Nothing))
}

fn is_nothing(ty: &Type) -> bool {
    *ty == Type::Value(Ty::Prim(Prim::Nothing))
}

/// The number of `?`, then whether this is a handle.
fn shape(ty: &Type) -> (usize, bool) {
    match ty {
        Type::Option(inner) => {
            let (options, is_handle) = shape(inner);
            (options + 1, is_handle)
        }
        Type::Value(Ty::Option(inner)) => {
            let (options, is_handle) = shape(&Type::Value((**inner).clone()));
            (options + 1, is_handle)
        }
        Type::Value(ty) | Type::Ref { ty, .. } => (0, matches!(ty, Ty::Shared(_))),
        _ => (0, false),
    }
}

/// Whether reading the expression changes nothing and always continues.
pub(super) fn is_simple(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(_)
        | ExprKind::This
        | ExprKind::Super
        | ExprKind::Ident(_)
        | ExprKind::Lambda { .. } => true,
        ExprKind::Str(parts) => parts.iter().all(|part| matches!(part, StrPart::Text(_))),
        ExprKind::Member {
            object: value,
            safe: false,
            ..
        }
        | ExprKind::TupleIndex { tuple: value, .. }
        | ExprKind::Unary {
            op: UnaryOp::Not | UnaryOp::Neg | UnaryOp::BitNot,
            operand: value,
        } => is_simple(value),
        ExprKind::Binary { op, left, right } => {
            *op != BinOp::Elvis && is_simple(left) && is_simple(right)
        }
        _ => false,
    }
}

impl<'a> Body<'_, 'a> {
    pub(super) fn unit() -> Typed {
        Typed {
            operand: Operand::Literal(Literal::Unit),
            ty: UNIT,
        }
    }

    pub(super) fn read_local(&self, local: LocalId) -> Typed {
        let Self { locals, .. } = self;
        let place = Place::local(local);
        Typed {
            operand: match locals[local.0].is_owned {
                true => Operand::Move(place),
                false => Operand::Copy(place),
            },
            ty: locals[local.0].ty.clone(),
        }
    }

    /// A new value.
    pub(super) fn made(&mut self, ty: Type, value: Value) -> Typed {
        let local = self.temporary(ty, value);
        self.read_local(local)
    }

    // Where a value goes

    /// Puts the value of an expression in a local.
    pub(super) fn into(&mut self, expr: &'a Expr, to: LocalId) {
        self.at(start(expr), |body| body.value_into(expr, to));
    }

    fn value_into(&mut self, expr: &'a Expr, to: LocalId) {
        match &expr.kind {
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => self.if_expr(condition, then, otherwise.as_deref(), Some(to)),
            ExprKind::Match {
                mode,
                subject,
                arms,
            } => self.match_expr(*mode, subject, arms, Some(to)),
            ExprKind::Block(block) => self.block(block, Some(to)),
            _ => {
                let ty = self.locals[to.0].ty.clone();
                let value = self.value_as(expr, &ty);
                self.store(to, value);
            }
        }
    }

    pub(super) fn store(&mut self, to: LocalId, value: Typed) {
        if is_nothing(&value.ty) {
            return; // the code already left
        }
        let ty = self.locals[to.0].ty.clone();
        let value = self.convert(value, &ty);
        if self.redirect(&value.operand, to) {
            return;
        }
        self.set(Place::local(to), Value::Use(value.operand));
    }

    /// If the value was just created, creates it in `to` instead.
    fn redirect(&mut self, operand: &Operand, to: LocalId) -> bool {
        let (Operand::Move(from) | Operand::Copy(from)) = operand else {
            return false;
        };
        let crate::Root::Local(id) = from.root else {
            return false;
        };
        let is_new = from.path.is_empty() && self.locals[id.0].name.is_empty();
        if !is_new || self.pending.iter().any(|item| item.local == id) {
            return false;
        }
        match self.blocks[self.current.0].0.last_mut() {
            Some(crate::Statement {
                kind: crate::StatementKind::Set(place, _),
                ..
            }) if place == from => {
                *place = Place::local(to);
                true
            }
            Some(_) => false,
            None => {
                let call = self.last_call.filter(|(_, next)| *next == self.current);
                let end = call.map(|(block, _)| &mut self.blocks[block.0].1);
                match end {
                    Some(Some(End::Call { result, .. })) if *result == id => {
                        *result = to;
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    /// Reads an expression as a value of this type.
    pub(super) fn value_as(&mut self, expr: &'a Expr, ty: &Type) -> Typed {
        let want = want_for(ty);
        let has_branches = matches!(
            expr.kind,
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
        );
        if has_branches {
            let local = self.local("", ty.clone());
            self.into(expr, local);
            return self.kept(local, expr, want);
        }
        let known = self.ty(expr);
        let is_opened = shape(&Type::Value(known)).1 && !shape(ty).1;
        if want == Want::Own && is_opened {
            // Copies the object behind the handle.
            let value = self.value(expr, Want::Read);
            let spot = self.typed_spot(value).object();
            let value = self.take(spot);
            return self.convert(value, ty);
        }
        if let (Type::Ref { mutable, ty: to }, Ty::Option(_) | Ty::Tuple(_)) = (ty, self.ty(expr)) {
            if self.world().can_vary(to) {
                // The object is the whole value, and not its parts.
                let spot = self.spot_of(expr).follow();
                if let Type::Value(found) = spot.ty.clone() {
                    self.builder.note_objects(&found, to);
                    let mutable = *mutable;
                    let whole = Type::Ref { mutable, ty: found };
                    let value = self.lend_as(spot.place, whole);
                    return self.made(ty.clone(), Value::Convert(value.operand));
                }
            }
        }
        let value = self.value(expr, want);
        self.convert(value, ty)
    }

    /// The result of several branches.
    fn kept(&mut self, local: LocalId, expr: &Expr, want: Want) -> Typed {
        let value = self.read_local(local);
        self.fit(value, expr.span, want)
    }

    /// Changes the type of a value that is ready.
    pub(super) fn convert(&mut self, value: Typed, to: &Type) -> Typed {
        let ty = to.clone();
        if value.ty == *to || is_nothing(&value.ty) {
            return value;
        }
        if is_none(&value.ty) || value.operand == Operand::None {
            let operand = Operand::None;
            return Typed { operand, ty };
        }
        self.builder.note_objects(&value.ty.owned(), &to.owned());
        let is_constant = matches!(value.operand, Operand::Literal(_) | Operand::Text(_));
        let mut inside = to.owned();
        while let Ty::Option(inner) = inside {
            inside = *inner;
        }
        if is_constant && self.world().can_vary(&inside) {
            // Its type matters.
            let local = self.temporary(value.ty.clone(), Value::Use(value.operand));
            return self.convert(self.read_local(local), to);
        }
        let (options, handle) = shape(to);
        if let Type::Ref { ty: whole, .. } = &value.ty {
            if options > 0 && shape(&Type::Value(whole.clone())).0 >= options {
                // The address of the whole optional value, such as the one of a `yields mut view T?`.
                let spot = self.typed_spot(value).follow();
                let lent = self.lend(spot, is_mutable(to));
                return self.convert(lent, to);
            }
        }
        let (from_options, from_handle) = shape(&value.ty);
        if from_options < options {
            let inner = match to {
                Type::Option(inner) => (**inner).clone(),
                Type::Value(Ty::Option(inner)) => Type::Value((**inner).clone()),
                ty => ty.clone(),
            };
            let value = self.convert(value, &inner);
            return self.made(ty, Value::Convert(value.operand));
        }
        if let (
            Type::Ref {
                mutable,
                ty: target,
            },
            0,
        ) = (to, from_options)
        {
            let mut spot = self.typed_spot(value);
            spot = match from_handle && !handle {
                true => spot.object(),
                false => spot.follow(),
            };
            let Type::Value(found) = spot.ty.clone() else {
                return self.made(ty, Value::Convert(Operand::Copy(spot.place)));
            };
            let lent = Type::Ref {
                mutable: *mutable,
                ty: found.clone(),
            };
            let value = self.lend_as(spot.place, lent);
            return match found == *target {
                true => value,
                false => self.made(ty, Value::Convert(value.operand)),
            };
        }
        self.made(ty, Value::Convert(value.operand))
    }

    /// Adapts a new value to what the code around does with it.
    fn fit(&mut self, value: Typed, span: rob_span::Span, want: Want) -> Typed {
        let Type::Value(ty) = &value.ty else {
            return match want {
                Want::Own => self.owned_copy(value),
                _ => value,
            };
        };
        if want == Want::Own || !self.world().is_owned(&value.ty) || is_nothing(&value.ty) {
            return value;
        }
        match &value.operand {
            Operand::None => value,
            Operand::Text(_) => Typed {
                ty: Type::Ref {
                    mutable: false,
                    ty: ty.clone(),
                },
                ..value
            },
            _ => {
                let ty = value.ty.clone();
                let local = self.local("", ty.clone());
                self.store(local, value);
                let spot = self.keep(local, ty, span);
                self.lend(spot, want == Want::Change)
            }
        }
    }

    /// Copies a borrowed value, which only contains plain values and handles.
    fn owned_copy(&mut self, value: Typed) -> Typed {
        if let Type::Ref { .. } = value.ty {
            let spot = self.typed_spot(value);
            return self.take(spot);
        }
        let ty = Type::Value(value.ty.owned());
        let spot = self.typed_spot(value);
        self.made(ty, Value::Share(spot.place))
    }

    // Values

    /// Reads an expression whose value is not used.
    pub(super) fn ignore(&mut self, expr: &'a Expr) {
        self.at(start(expr), |body| body.ignore_value(expr));
    }

    fn ignore_value(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => self.if_expr(condition, then, otherwise.as_deref(), None),
            ExprKind::Match {
                mode,
                subject,
                arms,
            } => self.match_expr(*mode, subject, arms, None),
            ExprKind::Block(block) => self.block(block, None),
            _ => {
                self.value(expr, Want::Read);
            }
        }
    }

    pub(super) fn value(&mut self, expr: &'a Expr, want: Want) -> Typed {
        self.at(start(expr), |body| body.value_here(expr, want))
    }

    fn value_here(&mut self, expr: &'a Expr, want: Want) -> Typed {
        if let Some(spot) = self.spot(expr) {
            let value = match want {
                Want::Own => self.take_named(spot, expr.span),
                _ => self.lend(spot, want == Want::Change),
            };
            return self.precise(value, expr);
        }
        let value = self.new_value(expr, want);
        self.fit(value, expr.span, want)
    }

    fn is_type(&mut self, value: Typed, ty: Ty) -> Typed {
        let mut found = value.ty.owned();
        while let Ty::Option(inner) | Ty::Shared(inner) = found {
            found = *inner;
        }
        if !self.world().can_vary(&found) && !self.world().is_subtype(&found, &ty) {
            let operand = Operand::Literal(rob_ast::Literal::Bool(false));
            return Typed { operand, ty: BOOL };
        }
        self.made(BOOL, Value::IsType(value.operand, ty))
    }

    /// Reads a class as a more precise one, after `x is T`.
    fn precise(&mut self, value: Typed, expr: &Expr) -> Typed {
        let Some(known) = self.more_precise(&value.ty, expr) else {
            return value;
        };
        let ty = match value.ty {
            Type::Ref { mutable, .. } => Type::Ref { mutable, ty: known },
            _ => Type::Value(known),
        };
        self.made(ty, Value::Cast(value.operand))
    }

    /// The type of the expression, if the place that it names has a less precise one.
    pub(super) fn more_precise(&mut self, found: &Type, expr: &Expr) -> Option<Ty> {
        fn class(ty: &Ty) -> &Ty {
            match ty {
                Ty::Option(inner) | Ty::Shared(inner) => class(inner),
                ty => ty,
            }
        }
        let (Type::Value(found) | Type::Ref { ty: found, .. }) = found else {
            return None;
        };
        if matches!(expr.kind, ExprKind::This | ExprKind::Super) {
            return None;
        }
        let known = self.ty(expr);
        let (from, to) = (class(found), class(&known));
        let are_types = matches!(from, Ty::Named { .. }) && !matches!(to, Ty::Tuple(_));
        let is_more = are_types
            && *to != Ty::Prim(Prim::Nothing)
            && from != to
            && !self.world().is_subtype(from, to);
        is_more.then_some(known)
    }

    /// The type of a value that has several sources.
    fn wanted_type(&mut self, expr: &Expr, want: Want) -> Type {
        let ty = self.ty(expr);
        match want {
            Want::Own => Type::Value(ty),
            _ => self.world().lent(&ty, want == Want::Change),
        }
    }

    fn new_value(&mut self, expr: &'a Expr, want: Want) -> Typed {
        match &expr.kind {
            ExprKind::Literal(literal) => {
                let ty = self.ty(expr);
                let is_float = matches!(ty, Ty::Prim(Prim::Float | Prim::Double));
                let literal = match literal {
                    Literal::Int(value) if is_float => Literal::Float(*value as f64),
                    literal => literal.clone(),
                };
                Typed {
                    operand: Operand::Literal(literal),
                    ty: Type::Value(ty),
                }
            }
            ExprKind::Str(parts) => self.text(parts),
            ExprKind::Ident(_) | ExprKind::Member { safe: false, .. } => {
                let name = match &expr.kind {
                    ExprKind::Member { name, .. } => name.span,
                    _ => expr.span,
                };
                match self.world().resolved.targets.get(&name) {
                    Some(target @ (Target::Variant(_) | Target::Std { .. })) => {
                        self.variant(expr, *target, name, &[], want)
                    }
                    _ => self.failed("this name", expr),
                }
            }
            ExprKind::Member { object, name, .. } => self.safe(expr, object, want, |body, spot| {
                let field = body.field_spot(spot, &name.text, expr);
                match field {
                    Some(field) if want == Want::Own => body.take_named(field, expr.span),
                    Some(field) => body.lend(field, want == Want::Change),
                    None => Self::unit(),
                }
            }),
            ExprKind::Unary { op, operand } => self.unary(*op, operand, expr, want),
            ExprKind::Binary { op, left, right } => self.binary(*op, left, right, expr, want),
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value);
                Self::unit()
            }
            ExprKind::Is { value, ty } => {
                let ty = self.world().read(ty, None, &self.types);
                let value = self.value(value, Want::Read);
                self.is_type(value, ty)
            }
            ExprKind::Cast { value, ty } => {
                let to = self.world().read(ty, None, &self.types);
                let value = self.value(value, want);
                let to = match value.ty {
                    Type::Ref { mutable, .. } => Type::Ref { mutable, ty: to },
                    _ => Type::Value(to),
                };
                match (&value.ty, &to) {
                    (Type::Ref { ty: from, .. }, Type::Ref { ty: into, .. })
                    | (Type::Value(from), Type::Value(into))
                        if !self.world().is_subtype(from, into) && from != into =>
                    {
                        self.made(to, Value::Cast(value.operand))
                    }
                    _ => self.convert(value, &to),
                }
            }
            ExprKind::Weak(value) => {
                let ty = Type::Value(self.ty(expr));
                let value = self.value(value, Want::Read);
                self.made(ty, Value::Weak(value.operand))
            }
            ExprKind::Lambda {
                captures_by_move,
                params,
                body,
            } => self.lambda(expr, *captures_by_move, params, body),
            ExprKind::Tuple(items) => self.tuple(items, expr, want),
            ExprKind::Call { callee, args, .. } => self.call(expr, callee, args, want),
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_) => {
                let ty = self.wanted_type(expr, want);
                if is_nothing(&ty) {
                    self.ignore(expr);
                    return self.never();
                }
                let local = self.local("", ty);
                self.into(expr, local);
                self.read_local(local)
            }
            ExprKind::Return(value) => {
                self.return_value(value.as_deref(), expr.span);
                self.never()
            }
            ExprKind::Yield { value, .. } => {
                self.yield_value(value, expr);
                Self::unit()
            }
            ExprKind::Throw(value) => {
                let value = self.value(value, Want::Own);
                let Type::Value(ty) = value.ty.clone() else {
                    return self.never();
                };
                let error = self.local("", value.ty.clone());
                self.store(error, value);
                self.throw(expr.span, error, &ty);
                self.never()
            }
            ExprKind::Break | ExprKind::Continue => {
                self.leave_turn(matches!(expr.kind, ExprKind::Break), expr.span);
                self.never()
            }
            ExprKind::This | ExprKind::Super | ExprKind::TupleIndex { .. } | ExprKind::Error => {
                self.failed("this value", expr)
            }
        }
    }

    /// The code does not continue.
    pub(super) fn never(&mut self) -> Typed {
        Typed {
            operand: Operand::Literal(Literal::Unit),
            ty: Type::Value(Ty::Prim(Prim::Nothing)),
        }
    }

    pub(super) fn failed(&mut self, what: &str, expr: &Expr) -> Typed {
        self.unsupported(what, expr.span);
        self.never()
    }

    /// Lends a new text, which ends with the statement.
    fn lend_new(&mut self, text: Typed) -> Typed {
        let ty = text.ty.clone();
        let local = self.local("", ty.clone());
        self.store(local, text);
        let spot = self.keep(local, ty, rob_span::Span::new(0, 0));
        self.lend(spot, false)
    }

    fn text(&mut self, parts: &'a [StrPart]) -> Typed {
        let ty = Type::Value(Ty::Prim(Prim::String));
        let text = self.text_parts(parts);
        if text.iter().all(|part| matches!(part, TextPart::Text(_))) {
            let parts = text.into_iter().map(|part| match part {
                TextPart::Text(text) => text,
                TextPart::Value(_) => String::new(),
            });
            let operand = Operand::Text(parts.collect());
            return Typed { operand, ty };
        }
        self.made(ty, Value::Text(text))
    }

    fn text_parts(&mut self, parts: &'a [StrPart]) -> Vec<TextPart> {
        let ty = Type::Value(Ty::Prim(Prim::String));
        let mut text = Vec::new();
        let mut values = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let value = match part {
                StrPart::Text(part) => {
                    text.push(TextPart::Text(part.clone()));
                    continue;
                }
                StrPart::Interpolation(value) => value,
            };
            let mut value = self.value(value, Want::Read);
            if let Some(text) = self.operator_call("Any", "toString", &[value.clone()]) {
                value = self.lend_new(text);
            }
            let is_last = parts[index + 1..].iter().all(|part| match part {
                StrPart::Text(_) => true,
                StrPart::Interpolation(value) => is_simple(value),
            });
            let value = match (is_last, &value.ty) {
                (true, _) => value,
                // The next values can change what this one borrows.
                (false, Type::Ref { .. } | Type::Option(_) | Type::Tuple(_)) => {
                    let now = Value::Text(vec![TextPart::Value(value.operand)]);
                    let now = self.made(ty.clone(), now);
                    self.lend_new(now)
                }
                (false, _) => self.hold(value),
            };
            text.push(TextPart::Value(value.operand.clone()));
            values.push(value);
        }
        self.release(&values);
        text
    }

    fn tuple(&mut self, items: &'a [Expr], expr: &Expr, want: Want) -> Typed {
        let ty = self.wanted_type(expr, want);
        let types: Vec<Type> = match &ty {
            Type::Value(Ty::Tuple(items)) => items.iter().cloned().map(Type::Value).collect(),
            Type::Tuple(items) => items.clone(),
            _ => return self.failed("this tuple", expr),
        };
        let mut values = Vec::new();
        for (index, (item, ty)) in items.iter().zip(&types).enumerate() {
            let value = self.value_as(item, ty);
            values.push(self.hold_before(value, items[index + 1..].iter()));
        }
        self.release(&values);
        let values = values.into_iter().map(|value| value.operand).collect();
        self.made(ty, Value::Tuple(values))
    }

    /// Keeps a value while the next expressions are read.
    pub(super) fn hold_before<'e>(
        &mut self,
        value: Typed,
        mut next: impl Iterator<Item = &'e Expr>,
    ) -> Typed {
        match next.all(is_simple) {
            true => value,
            false => self.hold(value),
        }
    }

    // Operators

    fn unary(&mut self, op: UnaryOp, operand: &'a Expr, expr: &'a Expr, want: Want) -> Typed {
        match op {
            UnaryOp::Not | UnaryOp::Neg | UnaryOp::BitNot => {
                let value = self.value(operand, Want::Read);
                let value = self.behind(value);
                self.made(value.ty.clone(), Value::Unary(op, value.operand))
            }
            UnaryOp::Shared => {
                let ty = self.ty(expr);
                let inner = match &ty {
                    Ty::Shared(inner) => Type::Value((**inner).clone()),
                    _ => return self.failed("this shared value", expr),
                };
                let value = self.value_as(operand, &inner);
                self.made(Type::Value(ty), Value::Shared(value.operand))
            }
            UnaryOp::Try => {
                let before = self.tried.replace(expr.span);
                let value = self.value(operand, want);
                self.tried = before;
                value
            }
            UnaryOp::Await => self.wait(operand, want),
        }
    }

    fn binary(
        &mut self,
        op: BinOp,
        left: &'a Expr,
        right: &'a Expr,
        expr: &'a Expr,
        want: Want,
    ) -> Typed {
        match op {
            BinOp::And | BinOp::Or => {
                let result = self.local("", BOOL);
                self.into(left, result);
                let (then, otherwise) = self.branch(Operand::Copy(Place::local(result)));
                let (more, end) = match op {
                    BinOp::And => (then, otherwise),
                    _ => (otherwise, then),
                };
                self.current = more;
                self.depth += 1;
                self.into(right, result);
                self.depth -= 1;
                self.goto(end);
                self.current = end;
                self.read_local(result)
            }
            BinOp::Elvis => {
                let value = self.value(left, want);
                if is_nothing(&value.ty) {
                    return value;
                }
                let spot = self.typed_spot(value).follow();
                let ty = self.wanted_type(expr, want);
                let result = self.local("", ty);
                let test = self.temporary(BOOL, Value::IsSome(spot.place.clone()));
                let (then, otherwise) = self.branch(Operand::Copy(Place::local(test)));
                let end = self.new_block();
                self.current = then;
                let some = match want {
                    Want::Own => self.taken(spot.clone().some()),
                    _ => self.lend(spot.clone().some(), want == Want::Change),
                };
                self.store(result, some);
                self.goto(end);
                self.current = otherwise;
                if want == Want::Own {
                    self.end_empty(&spot);
                }
                self.depth += 1;
                self.into(right, result);
                self.depth -= 1;
                self.goto(end);
                self.current = end;
                self.read_local(result)
            }
            BinOp::Eq | BinOp::NotEq => self.equality(op, left, right),
            BinOp::Range => {
                let ty = Type::Value(self.ty(expr));
                let (a, b) = self.operands(left, right);
                self.made(ty, Value::Binary(op, a.operand, b.operand))
            }
            _ => {
                let ty = Type::Value(self.ty(expr));
                let (a, b) = self.operands(left, right);
                self.operation(op, ty, a, b)
            }
        }
    }

    /// `+`, `<`... on values that are ready.
    fn operation(&mut self, op: BinOp, ty: Type, a: Typed, b: Typed) -> Typed {
        let is_order = matches!(
            op,
            BinOp::Less | BinOp::LessEq | BinOp::Greater | BinOp::GreaterEq
        );
        if is_order {
            let args = [a.clone(), b.clone()];
            if let Some(order) = self.operator_call("Comparable", "compareTo", &args) {
                let zero = Operand::Literal(Literal::Int(0));
                return self.made(ty, Value::Binary(op, order.operand, zero));
            }
        }
        if op == BinOp::Add && b.ty.owned() == Ty::Prim(Prim::Char) {
            let parts = vec![TextPart::Value(a.operand), TextPart::Value(b.operand)];
            return self.made(ty, Value::Text(parts));
        }
        self.made(ty, Value::Binary(op, a.operand, b.operand))
    }

    fn operands(&mut self, left: &'a Expr, right: &'a Expr) -> (Typed, Typed) {
        let a = self.value(left, Want::Read);
        let a = self.hold_before(a, std::iter::once(right));
        let b = self.value(right, Want::Read);
        self.release(std::slice::from_ref(&a));
        (self.behind(a), self.behind(b))
    }

    /// The number, the `Bool`... that a `mut view` leads to.
    pub(super) fn behind(&mut self, value: Typed) -> Typed {
        match &value.ty {
            Type::Ref { ty, .. } if matches!(ty, Ty::Prim(_)) && self.world().is_plain(ty) => {
                let spot = self.typed_spot(value).follow();
                self.taken(spot)
            }
            _ => value,
        }
    }

    fn equality(&mut self, op: BinOp, left: &'a Expr, right: &'a Expr) -> Typed {
        let not = |body: &mut Self, test: Value| {
            let test = body.temporary(BOOL, test);
            let test = Operand::Copy(Place::local(test));
            body.made(BOOL, Value::Unary(UnaryOp::Not, test))
        };
        let none = |body: &mut Self, expr| is_none(&Type::Value(body.ty(expr)));
        let tested = match (none(self, left), none(self, right)) {
            (false, true) => Some((left, right)),
            (true, false) => Some((right, left)),
            _ => None,
        };
        if let Some((value, _)) = tested {
            let spot = self.spot_of(value).follow();
            let test = Value::IsSome(spot.place);
            return match op {
                BinOp::Eq => not(self, test),
                _ => self.made(BOOL, test),
            };
        }
        let (mut a, mut b) = self.operands(left, right);
        // Both sides need the same type.
        let (size_a, handle_a) = shape(&a.ty);
        let (size_b, handle_b) = shape(&b.ty);
        let is_wider = a.ty != b.ty && self.world().fits(&a.ty.owned(), &b.ty.owned());
        let is_simpler = handle_a && !handle_b || handle_a == handle_b && is_wider;
        if size_a < size_b || size_a == size_b && is_simpler {
            a = self.convert(a, &b.ty.clone());
        } else if a.ty != b.ty {
            b = self.convert(b, &a.ty.clone());
        }
        let test = match self.operator_call("Equatable", "equals", &[a.clone(), b.clone()]) {
            Some(result) if op == BinOp::Eq => return result,
            Some(result) => Value::Unary(UnaryOp::Not, result.operand),
            None => Value::Binary(op, a.operand, b.operand),
        };
        self.made(BOOL, test)
    }

    /// Calls the method that the program writes for an operator. `None` if the compiler has it.
    fn operator_call(&mut self, interface: &str, name: &str, args: &[Typed]) -> Option<Typed> {
        let mut ty = args[0].ty.owned();
        while let Ty::Shared(inner) = ty {
            ty = *inner;
        }
        if !matches!(ty, Ty::Named { .. }) {
            return None;
        }
        let method = self.world().std_method(interface, name)?;
        let (callee, this) = self.builder.callee(&ty, &method, &[], false);
        if matches!(callee, Callee::Built(_)) {
            return None;
        }
        let result = match name {
            "equals" => Prim::Bool,
            "compareTo" => Prim::Int,
            _ => Prim::String,
        };
        Some(self.read_method(callee, &this, args, result))
    }

    /// Calls a method that only reads the object, `args[0]`, and its other arguments.
    pub(super) fn read_method(
        &mut self,
        callee: Callee,
        this: &Ty,
        args: &[Typed],
        result: Prim,
    ) -> Typed {
        let mut args: Vec<Typed> = args.to_vec();
        for arg in &mut args {
            let spot = self.typed_spot(arg.clone()).object();
            *arg = self.lend(spot, false);
        }
        args[0] = self.convert(args[0].clone(), &self.world().lent(this, false));
        let args = args.into_iter().map(|arg| arg.operand).collect();
        self.end_call(callee, args, Type::Value(Ty::Prim(result)), None)
    }

    // Optional values

    /// `object?.member`, where `read` reads the member.
    pub(super) fn safe(
        &mut self,
        expr: &'a Expr,
        object: &'a Expr,
        want: Want,
        read: impl FnOnce(&mut Self, Spot) -> Typed,
    ) -> Typed {
        let depth = self.depth;
        let otherwise = self.new_block();
        let spot = self.present(object, otherwise);
        let end = self.new_block();
        let value = read(self, spot);
        self.depth = depth;
        let ty = match &value.ty {
            ty if is_nothing(ty) => self.wanted_type(expr, want),
            ty if is_optional(ty) => ty.clone(),
            ty => optional(ty.clone()),
        };
        let result = self.local("", ty);
        self.store(result, value);
        self.goto(end);
        self.current = otherwise;
        self.set(Place::local(result), Value::Use(Operand::None));
        self.goto(end);
        self.current = end;
        self.read_local(result)
    }

    /// The value inside `object`. Goes to `otherwise` if it is absent. In `a?.b?.c`, `b` is read
    /// from `a` itself, so that `c` can be taken from it.
    fn present(&mut self, object: &'a Expr, otherwise: BlockId) -> Spot {
        let ready = self.ready.as_ref();
        let is_ready = ready.is_some_and(|(span, _)| *span == object.span);
        let field = match &object.kind {
            ExprKind::Member {
                object: whole,
                name,
                safe: true,
            } if !is_ready => {
                let whole = self.present(whole, otherwise);
                self.field_spot(whole, &name.text, object)
            }
            _ => None,
        };
        let spot = match field {
            Some(field) if !is_optional(&field.clone().follow().ty) => return field,
            Some(field) => field,
            None => self.spot_of(object),
        };
        // Behind a reference to the whole optional value.
        let spot = spot.follow();
        let test = self.temporary(BOOL, Value::IsSome(spot.place.clone()));
        let then = self.new_block();
        let test = Operand::Copy(Place::local(test));
        self.end(End::If(test, then, otherwise));
        self.current = then;
        self.depth += 1;
        spot.some()
    }

    /// An absent value has nothing to destroy, but it must not be used after.
    fn end_empty(&mut self, spot: &Spot) {
        if self.world().is_owned(&spot.ty) {
            self.statement(crate::StatementKind::Drop(crate::Drop {
                place: spot.place.clone(),
                gone: None,
                parts: Vec::new(),
            }));
        }
    }

    /// Takes the content of a value that nobody else has.
    pub(super) fn taken(&mut self, spot: Spot) -> Typed {
        let is_owned = self.world().is_owned(&spot.ty);
        let operand = match is_owned {
            true => Operand::Move(spot.place),
            false => Operand::Copy(spot.place),
        };
        Typed {
            operand,
            ty: spot.ty,
        }
    }

    // Branches

    pub(super) fn if_expr(
        &mut self,
        condition: &'a Expr,
        then: &'a Block,
        otherwise: Option<&'a Expr>,
        to: Option<LocalId>,
    ) {
        let condition = self.condition(condition);
        let (yes, no) = self.branch(condition);
        let end = self.new_block();
        self.depth += 1;
        self.current = yes;
        self.block(then, to);
        self.goto(end);
        self.current = no;
        match (otherwise, to) {
            (Some(otherwise), Some(to)) => self.into(otherwise, to),
            (Some(otherwise), None) => self.ignore(otherwise),
            (None, _) => {}
        }
        self.depth -= 1;
        self.goto(end);
        self.current = end;
    }

    // Changes

    /// Adds to the end of a text, in the memory that it already has: `text += part`.
    fn add_to_text(&mut self, target: &'a Expr, value: &'a Expr) {
        let mut parts = match &value.kind {
            ExprKind::Str(parts) if self.can_add_directly(parts) => self.text_parts(parts),
            _ => {
                let value = self.value(value, Want::Read);
                if is_nothing(&value.ty) {
                    return;
                }
                vec![TextPart::Value(value.operand)]
            }
        };
        let Some(spot) = self.spot(target) else {
            self.unsupported("this target", target.span);
            return;
        };
        let place = spot.follow().place;
        parts.insert(0, TextPart::Value(Operand::Move(place.clone())));
        self.set(place, Value::Text(parts));
    }

    /// Whether no part reads the text after it started to change. A first part that is a text can be
    /// the changed one: it is read before.
    fn can_add_directly(&mut self, parts: &[StrPart]) -> bool {
        let mut parts = parts.iter().enumerate();
        parts.all(|(index, part)| match part {
            StrPart::Text(_) => true,
            StrPart::Interpolation(value) => match self.ty(value) {
                Ty::Prim(Prim::String) => index == 0,
                Ty::Prim(_) => true,
                _ => false,
            },
        })
    }

    fn assign(&mut self, op: Option<BinOp>, target: &'a Expr, value: &'a Expr) {
        let name = match self.world().resolved.targets.get(&target.span) {
            Some(Target::Local(name)) => Some(*name),
            _ => None,
        };
        let is_view = name.is_some_and(|name| self.views.contains(&name));
        if is_view && op.is_none() {
            // The view reads something else.
            if let Some(spot) = self.declared_spot(target) {
                let value = self.value_as(value, &spot.ty);
                if !is_nothing(&value.ty) {
                    self.set(spot.place, Value::Use(value.operand));
                }
            }
            return;
        }
        let is_text = self.ty(target) == Ty::Prim(Prim::String);
        if op == Some(BinOp::Add) && is_text && is_place_of_variable(target) {
            self.add_to_text(target, value);
            return;
        }
        // The target can be behind an object that another expression gives, so it comes last. That
        // expression runs once.
        let base = op.and_then(|_| base_of(target));
        let first = base.map(|base| {
            let value = self.value(value, Want::Read);
            let value = self.hold(value);
            let spot = match is_lent_by_call(base) && base.span == target.span {
                true => self.lent_spot(base),
                false => self.spot_of(base),
            };
            self.ready = Some((base.span, spot));
            value
        });
        self.assign_to(op, target, value, first);
        self.ready = None;
    }

    /// `first` is the value, if it was already read.
    fn assign_to(
        &mut self,
        op: Option<BinOp>,
        target: &'a Expr,
        value: &'a Expr,
        first: Option<Typed>,
    ) {
        let value = match op {
            Some(op) => {
                let old = self.value(target, Want::Read);
                let value = match first {
                    Some(value) => {
                        self.release(std::slice::from_ref(&value));
                        value
                    }
                    None => {
                        let old = self.hold_before(old.clone(), std::iter::once(value));
                        let value = self.value(value, Want::Read);
                        self.release(std::slice::from_ref(&old));
                        value
                    }
                };
                if is_nothing(&value.ty) {
                    return;
                }
                let ty = Type::Value(self.ty(target));
                self.operation(op, ty, old, value)
            }
            None => {
                let ty = Type::Value(self.ty(target));
                self.value_as(value, &ty)
            }
        };
        if is_nothing(&value.ty) {
            return;
        }
        let value = match is_place_of_variable(target) {
            true => value,
            false => self.hold(value),
        };
        let spot = match is_lent_by_call(target) {
            true => Some(self.lent_spot(target)),
            // The content of an optional value that was tested.
            false if op.is_some() => self.spot(target),
            false => self.declared_spot(target),
        };
        let Some(spot) = spot else {
            self.unsupported("this target", target.span);
            return;
        };
        let spot = spot.follow();
        let value = self.convert(value, &spot.ty.clone());
        self.release(std::slice::from_ref(&value));
        let mut operand = value.operand;
        // `node.next = node.next.next`: the new value leaves the old one before its end.
        if let Operand::Move(place) = &operand {
            let is_inside = place.root == spot.place.root
                && place.path.len() > spot.place.path.len()
                && place.path.starts_with(&spot.place.path);
            if is_inside {
                let local = self.temporary(value.ty.clone(), Value::Use(operand));
                operand = Operand::Move(Place::local(local));
            }
        }
        let value = Typed { operand, ..value };
        self.drop_target(target.span, &spot, self.is_followed(target));
        let root = match spot.place.root {
            crate::Root::Local(id) if spot.place.path.is_empty() => Some(id),
            _ => None,
        };
        match root {
            Some(id) => self.store(id, value),
            None => self.set(spot.place, Value::Use(value.operand)),
        }
        if let Some((owner, path)) = &spot.origin {
            self.fill(*owner, path);
        }
    }

    /// The place that a call lends, to replace its content.
    fn lent_spot(&mut self, target: &'a Expr) -> Spot {
        if let Some(spot) = self.spot(target) {
            return spot; // the call already ran
        }
        let value = self.value(target, Want::Change);
        self.typed_spot(value)
    }

    /// Whether the ownership checker knows where the target is.
    fn is_followed(&self, target: &'a Expr) -> bool {
        match &target.kind {
            ExprKind::This | ExprKind::Ident(_) => true,
            ExprKind::Cast { value, .. }
            | ExprKind::Member { object: value, .. }
            | ExprKind::TupleIndex { tuple: value, .. } => self.is_followed(value),
            _ => false,
        }
    }
}

/// Whether the target is `f()`.
fn is_lent_by_call(target: &Expr) -> bool {
    matches!(target.kind, ExprKind::Call { .. })
}

/// The expression that gives the object of a target, if it runs some code.
fn base_of(target: &Expr) -> Option<&Expr> {
    fn runs(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::This | ExprKind::Super | ExprKind::Ident(_) => false,
            ExprKind::Cast { value, .. }
            | ExprKind::Member { object: value, .. }
            | ExprKind::TupleIndex { tuple: value, .. } => runs(value),
            _ => true,
        }
    }
    match &target.kind {
        ExprKind::Member { object: value, .. } | ExprKind::TupleIndex { tuple: value, .. } => {
            base_of(value)
        }
        _ => runs(target).then_some(target),
    }
}

/// Whether nothing runs when the target is read.
fn is_place_of_variable(target: &Expr) -> bool {
    is_simple(target)
}

impl Step {
    /// The name of this part for the ownership checker.
    pub(super) fn name(&self) -> Option<String> {
        match self {
            Step::Field(name) => Some(name.clone()),
            Step::Item(index) | Step::Variant(_, index) => Some(index.to_string()),
            Step::Some | Step::Deref => None,
        }
    }
}

/// Where the code of an expression starts. For a call on an object, it is the name of the method:
/// the object can be on the lines before.
fn start(expr: &Expr) -> usize {
    match &expr.kind {
        ExprKind::Call { callee, .. } => match &callee.kind {
            ExprKind::Member { name, .. } => name.span.start,
            _ => expr.span.start,
        },
        _ => expr.span.start,
    }
}
