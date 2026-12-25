//! Expressions.

use rob_ast::{BinOp, Block, Expr, ExprKind, LambdaParam, MatchArm, Mode, StrPart, Type};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::call::contains_unknown;
use crate::{Checker, Mutability, Prim, Ty, Want};

impl<'a> Checker<'a> {
    /// Reads an expression, and checks that its type is the one wanted.
    pub(crate) fn expr(&mut self, expr: &'a Expr, want: Want) -> Ty {
        // The branches are checked one by one, to report the wrong one.
        let ty = match &expr.kind {
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => self.if_expr(condition, then, otherwise.as_deref(), want),
            ExprKind::Match { subject, arms } => self.match_expr(subject, arms, want),
            ExprKind::Block(block) => {
                let ty = self.block(block, want);
                if let Want::Type(expected) = want {
                    if block.value.is_none() {
                        self.no_value(block.span, &ty, expected);
                    }
                }
                ty
            }
            _ => {
                let hint = match want {
                    Want::Type(ty) => Some(ty),
                    Want::Any | Want::Discard => None,
                };
                let ty = self.infer_simple(expr, hint);
                if let Want::Type(expected) = want {
                    self.expect_type(expr, &ty, expected);
                }
                ty
            }
        };
        self.types.insert(expr.span, ty.clone());
        ty
    }

    /// Reads an expression. `hint` is the type of the literal numbers, if it can be known.
    pub(crate) fn infer(&mut self, expr: &'a Expr, hint: Option<&Ty>) -> Ty {
        let has_branches = matches!(
            expr.kind,
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
        );
        if has_branches {
            return self.expr(expr, Want::Any);
        }
        let ty = self.infer_simple(expr, hint);
        self.types.insert(expr.span, ty.clone());
        ty
    }

    fn infer_simple(&mut self, expr: &'a Expr, hint: Option<&Ty>) -> Ty {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Literal(literal) => self.literal(literal, span, hint),
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        self.expr(value, Want::Any);
                    }
                }
                Ty::STRING
            }
            ExprKind::Ident(_) => self.ident(span, hint),
            ExprKind::Unary { op, operand } => self.unary(*op, operand, span, hint),
            ExprKind::Binary { op, left, right } => self.binary(*op, left, right, span, hint),
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value, span);
                Ty::UNIT
            }
            ExprKind::Is { value, .. } => {
                self.expr(value, Want::Any);
                Ty::BOOL
            }
            ExprKind::Cast { value, ty } => self.cast(value, ty, span),
            ExprKind::Member { object, name, safe } => match self.variant(name.span, &[], hint) {
                Some(ty) => ty,
                None => self.read_member(object, name, *safe),
            },
            ExprKind::TupleIndex { tuple, index } => match self.expr(tuple, Want::Any) {
                Ty::Tuple(items) => match items.get(*index as usize) {
                    Some(ty) => ty.clone(),
                    None => {
                        let count = items.len();
                        let message = format!("this tuple has {count} elements, from 0");
                        self.error(Code::NoSuchElement, span, message);
                        Ty::Unknown
                    }
                },
                Ty::Unknown => Ty::Unknown,
                ty => {
                    let message = format!("'{ty}' is not a tuple");
                    self.error(Code::NoSuchElement, span, message);
                    Ty::Unknown
                }
            },
            ExprKind::Index { object, index } => {
                self.expr(object, Want::Any);
                self.expr(index, Want::Any);
                Ty::Unknown
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => self.call(callee, type_args, args, hint),
            ExprKind::NonNull(value) => match self.expr(value, Want::Any) {
                Ty::Option(inner) => *inner,
                Ty::Unknown => Ty::Unknown,
                ty => {
                    self.not_optional("!!", &ty, span);
                    ty
                }
            },
            ExprKind::Weak(value) => match self.expr(value, Want::Any) {
                Ty::Shared(inner) => Ty::Weak(inner),
                _ => Ty::Unknown,
            },
            ExprKind::Lambda { params, body, .. } => self.lambda(params, body, hint),
            ExprKind::Tuple(items) => {
                let hints = match hint {
                    Some(Ty::Tuple(hints)) if hints.len() == items.len() => Some(hints),
                    _ => None,
                };
                let read = |(i, item)| self.infer(item, hints.map(|hints| &hints[i]));
                Ty::Tuple(items.iter().enumerate().map(read).collect())
            }
            ExprKind::Return(value) => {
                let result = self.result.clone();
                match value {
                    Some(value) => {
                        let ty = self.expr(value, Want::Type(&result));
                        self.returned.push(ty);
                    }
                    None if !self.is_assignable(&Ty::UNIT, &result) => {
                        let message = format!("expected a value of type '{result}'");
                        self.error(Code::TypeMismatch, span, message);
                    }
                    None => {}
                }
                Ty::NOTHING
            }
            ExprKind::Throw(value) => {
                self.expr(value, Want::Any);
                Ty::NOTHING
            }
            ExprKind::Break | ExprKind::Continue => Ty::NOTHING,
            ExprKind::This if self.is_static => {
                self.no_object("this", span);
                Ty::Unknown
            }
            ExprKind::This => self.this.clone().unwrap_or(Ty::Unknown),
            ExprKind::Super => self.super_type().unwrap_or(Ty::Unknown),
            ExprKind::Error => Ty::Unknown,
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_) => {
                self.expr(expr, Want::Any)
            }
        }
    }

    fn ident(&mut self, span: Span, hint: Option<&Ty>) -> Ty {
        let Some(target) = self.resolved.targets.get(&span) else {
            return Ty::Unknown;
        };
        if let Some(ty) = self.variant(span, &[], hint) {
            return ty;
        }
        if let Target::Field(name) = target {
            if self.is_static && !self.is_static_field(*name) {
                self.no_object(&self.source[span.start..span.end], span);
            }
        }
        match target {
            Target::Local(name) | Target::Field(name) | Target::Constant(name) => {
                let assignments = self.assignments.get(name).copied().unwrap_or(0);
                match self.narrowed.get(name) {
                    Some((ty, at)) if *at == assignments => ty.clone(),
                    _ => self.declared(*name),
                }
            }
            _ => Ty::Unknown,
        }
    }

    /// The type written in a declaration.
    fn declared(&self, name: Span) -> Ty {
        let Some(value) = self.values.get(&name) else {
            return Ty::Unknown;
        };
        let is_own = |span: Span| self.decl.start <= span.start && span.end <= self.decl.end;
        // An inherited field can use the type parameters of its own class.
        if let (false, Some(this)) = (is_own(name), &self.this) {
            if let Some(ty) = self.field_type(this, &self.source[name.start..name.end]) {
                return ty;
            }
        }
        value
            .ty
            .erase(&|param| !param.declaration().is_some_and(is_own))
    }

    fn assign(&mut self, op: Option<BinOp>, target: &'a Expr, value: &'a Expr, span: Span) {
        let mut declaration = None;
        let ty = match (&target.kind, self.resolved.targets.get(&target.span)) {
            (
                ExprKind::Ident(name),
                Some(Target::Local(decl) | Target::Field(decl) | Target::Constant(decl)),
            ) => {
                self.check_mutable(name, *decl, op.is_some(), target.span);
                declaration = Some(*decl);
                match op {
                    Some(_) => self.ident(target.span, None),
                    None => self.declared(*decl),
                }
            }
            (ExprKind::Member { object, name, .. }, _) => {
                match self.assigned_member(object, name) {
                    Some(field) => {
                        let is_this = matches!(object.kind, ExprKind::This);
                        let is_allowed =
                            field.mutability == Mutability::Mutable || self.in_init && is_this;
                        if !is_allowed {
                            self.not_mutable(&name.text, field.declaration, name.span);
                        }
                        field.ty
                    }
                    None => Ty::Unknown,
                }
            }
            _ => self.expr(target, Want::Any),
        };
        self.types.insert(target.span, ty.clone());
        match op {
            None => {
                self.expr(value, Want::Type(&ty));
            }
            Some(op) => {
                let other = self.infer(value, Some(&ty));
                self.arithmetic(op, &ty, &other, span);
            }
        }
        if let Some(declaration) = declaration {
            *self.assignments.entry(declaration).or_default() += 1;
        }
    }

    fn check_mutable(&mut self, name: &str, declaration: Span, is_update: bool, span: Span) {
        let is_allowed = match self.values.get(&declaration).map(|value| value.mutability) {
            None | Some(Mutability::Mutable) => true,
            Some(Mutability::Uninitialized) => !is_update,
            Some(Mutability::Field) => self.in_init,
            Some(Mutability::Immutable) => false,
        };
        if !is_allowed {
            self.not_mutable(name, Some(declaration), span);
        }
    }

    fn not_mutable(&mut self, name: &str, declaration: Option<Span>, span: Span) {
        let fix = declaration.map(|declaration| {
            let edits = vec![Edit::insert(declaration.start, "mut ")];
            Fix::suggestion(format!("declare 'mut {name}'"), edits)
        });
        let message = format!("'{name}' cannot change: it is not declared 'mut'");
        self.error(Code::NotMutable, span, message).fix = fix;
    }

    fn cast(&mut self, value: &'a Expr, ty: &Type, span: Span) -> Ty {
        let from = self.expr(value, Want::Any);
        self.check_type(ty);
        let to = self.lower(ty, None);
        if let (Ty::Prim(a), Ty::Prim(b)) = (&from, &to) {
            if a != b && *a != Prim::Nothing {
                let message = format!("'as' cannot convert '{from}' to '{to}'");
                let help = match a.is_numeric() && b.is_numeric() {
                    true => Some(format!("use '.to{to}()'")),
                    false => None,
                };
                self.error(Code::InvalidCast, span, message).help = help;
            }
        }
        to
    }

    fn lambda(&mut self, params: &'a [LambdaParam], body: &'a Expr, hint: Option<&Ty>) -> Ty {
        let mut types = Vec::new();
        for param in params {
            self.check_type(&param.ty);
            let ty = self.lower(&param.ty, None);
            let mutability = match param.mode {
                Mode::Mut => Mutability::Mutable,
                _ => Mutability::Immutable,
            };
            self.declare(param.name.span, ty.clone(), mutability);
            types.push(ty);
        }
        let expected = match hint {
            Some(Ty::Function { result, .. }) => (**result).clone(),
            _ => Ty::Unknown,
        };
        let outer = std::mem::replace(&mut self.result, expected.clone());
        let outer_returned = std::mem::take(&mut self.returned);
        let mut result = match &expected {
            Ty::Prim(Prim::Unit) => {
                self.expr(body, Want::Discard);
                Ty::UNIT
            }
            Ty::Unknown => self.expr(body, Want::Any),
            _ if contains_unknown(&expected) => self.expr(body, Want::Type(&expected)),
            _ => {
                self.expr(body, Want::Type(&expected));
                expected.clone()
            }
        };
        self.result = outer;
        let returned = std::mem::replace(&mut self.returned, outer_returned);
        if contains_unknown(&expected) {
            for ty in returned {
                result = self.common(&result, &ty).unwrap_or(Ty::Unknown);
            }
        }
        Ty::Function {
            params: types,
            result: Box::new(result),
        }
    }

    // Branches

    fn if_expr(
        &mut self,
        condition: &'a Expr,
        then: &'a Block,
        otherwise: Option<&'a Expr>,
        want: Want,
    ) -> Ty {
        self.expr(condition, Want::Type(&Ty::BOOL));
        let outer = self.narrowed.clone();
        self.narrow(condition, true);
        let then_span = then.span;
        let Some(otherwise) = otherwise else {
            let then = self.block(then, Want::Discard);
            self.narrowed = outer;
            if then == Ty::NOTHING {
                self.narrow(condition, false); // what follows runs only if it is false
            }
            if let Want::Type(expected) = want {
                self.no_value(then_span, &Ty::UNIT, expected);
            }
            return Ty::UNIT;
        };
        let mut result = self.branch(then, want);
        self.narrowed = outer.clone();
        self.narrow(condition, false);
        let other = self.expr(otherwise, want);
        self.narrowed = outer;
        match (result == Ty::NOTHING, other == Ty::NOTHING) {
            (true, false) => self.narrow(condition, false),
            (false, true) => self.narrow(condition, true),
            _ => {}
        }
        self.join(&mut result, &other, otherwise.span, want);
        result
    }

    /// A block that gives its value to an `if`.
    fn branch(&mut self, block: &'a Block, want: Want) -> Ty {
        let ty = self.block(block, want);
        if let Want::Type(expected) = want {
            if block.value.is_none() {
                self.no_value(block.span, &ty, expected);
            }
        }
        ty
    }

    /// Reports a block that ends without the value that is expected.
    fn no_value(&mut self, span: Span, found: &Ty, expected: &Ty) {
        if !self.is_assignable(found, expected) {
            let message = format!("this block has no value; expected '{expected}'");
            let end = Span::new(span.end - 1, span.end);
            self.error(Code::TypeMismatch, end, message);
        }
    }

    /// Adds the type of a branch to the type of the previous ones.
    fn join(&mut self, result: &mut Ty, branch: &Ty, span: Span, want: Want) {
        if matches!(want, Want::Discard) {
            if *branch != Ty::NOTHING {
                *result = Ty::UNIT;
            }
            return;
        }
        if let Want::Type(expected) = want {
            if *result != Ty::NOTHING || *branch != Ty::NOTHING {
                *result = expected.clone();
            }
            return;
        }
        match self.common(result, branch) {
            Some(ty) => *result = ty,
            None => {
                let message =
                    format!("the branches have different types: '{result}' and '{branch}'");
                self.error(Code::TypeMismatch, span, message);
                *result = Ty::Unknown;
            }
        }
    }

    fn match_expr(&mut self, subject: &'a Expr, arms: &'a [MatchArm], want: Want) -> Ty {
        let subject = self.expr(subject, Want::Any);
        let outer = self.narrowed.clone();
        let mut result = Ty::NOTHING;
        for arm in arms {
            self.pattern(&arm.pattern, &subject);
            if let Some(guard) = &arm.guard {
                self.expr(guard, Want::Type(&Ty::BOOL));
                self.narrow(guard, true);
            }
            let ty = self.expr(&arm.body, want);
            self.narrowed = outer.clone();
            self.join(&mut result, &ty, arm.body.span, want);
        }
        if arms.is_empty() {
            return Ty::UNIT;
        }
        result
    }
}
