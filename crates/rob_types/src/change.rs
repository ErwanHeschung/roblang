//! What a function can do with the object of a `mut` parameter.
//!
//! The parameter can have a wider type than the object: `mut s: Shape` receives a `Circle`. The
//! function can change this object, but not put a `Square` in its place.

use rob_ast::{Arg, Decl, DeclKind, Expr, ExprKind, Mode};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::inherit::is_extensible;
use crate::relation::same;
use crate::{Checker, Mutability, Ty, Want};

impl<'a> Checker<'a> {
    /// Whether an object of this static type can have a more precise type.
    pub(crate) fn can_vary(&self, ty: &Ty) -> bool {
        let decl = self
            .nominal(ty)
            .and_then(|(target, _)| self.declared_at(target));
        decl.is_some_and(|(decl, _)| varies(decl))
    }

    /// Checks the type of an argument that the function changes. `is_wide` says that the parameter
    /// is written with a type whose objects can have several classes.
    pub(crate) fn check_changed(&mut self, arg: &'a Arg, param: &Ty, is_wide: bool) {
        let value = &arg.value;
        let found = self.types.get(&value.span).cloned();
        let found = found.unwrap_or(Ty::Unknown);
        let is_changed = arg.mode == Mode::Mut && self.is_assignable(&found, param);
        // A `shared` object cannot change: the ownership checker says it.
        if is_wide || !is_changed || self.is_opened(&found, param) {
            return;
        }
        if self.is_kept(value, &found) {
            let message = format!("the function could replace this '{found}' with another object");
            return self.replaced(value.span, message);
        }
        if same(&found, param) || same(&self.without_facts(value, &found), param) {
            return;
        }
        let message = format!("a 'mut' argument needs exactly the type '{param}', found '{found}'");
        let error = self.error(Code::TypeMismatch, value.span, message);
        error.help = Some(format!("the function can put any '{param}' in it"));
    }

    pub(crate) fn replaced(&mut self, span: Span, message: String) {
        let error = self.error(Code::ReplacedObject, span, message);
        let help =
            "the caller can have a more precise type: change the object, or return a new one";
        error.help = Some(help.to_owned());
    }

    /// Whether the object can have a more precise type for its owner.
    fn is_kept(&self, expr: &Expr, ty: &Ty) -> bool {
        let is_call = |name: Span| self.calls.get(&name).is_some_and(|call| call.lends_changes);
        match &expr.kind {
            ExprKind::This => self.can_vary(ty),
            ExprKind::Ident(_) => match self.resolved.targets.get(&expr.span) {
                Some(Target::Local(name)) => {
                    let value = self.values.get(name);
                    value.is_some_and(|value| value.mutability == Mutability::Kept)
                }
                _ => false,
            },
            ExprKind::Call { callee, .. } => {
                let name = match &callee.kind {
                    ExprKind::Member { name, .. } => name.span,
                    _ => callee.span,
                };
                is_call(name) && self.can_vary(ty)
            }
            _ => false,
        }
    }

    /// Whether `f() = value` can replace what the call lends. Otherwise, says why.
    pub(crate) fn check_assigned_call(&mut self, target: &Expr, ty: &Ty) -> bool {
        let call = match &target.kind {
            ExprKind::NonNull(value) => value,
            _ => target,
        };
        let ExprKind::Call { callee, .. } = &call.kind else {
            return true; // the parser refused it
        };
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        let help = match self.calls.get(&name) {
            Some(call) if !call.lends_changes => {
                "this call gives a value, not a 'mut view' of something to change"
            }
            Some(_) if matches!(ty, Ty::Option(_)) => {
                "this value can be absent: write '!!' after the call, or use 'put' or 'set'"
            }
            Some(_) if self.is_kept(call, ty) => {
                let message = format!("this '{ty}' cannot be replaced by another object");
                self.replaced(target.span, message);
                return false;
            }
            Some(_) => return true,
            None => return false, // already an error
        };
        let message = "only a variable, a field or an element can be assigned";
        let error = self.error(
            Code::InvalidAssignmentTarget,
            target.span,
            message.to_owned(),
        );
        error.help = Some(help.to_owned());
        false
    }

    /// The type of a place in its declaration.
    fn without_facts(&mut self, expr: &'a Expr, found: &Ty) -> Ty {
        let Some(place) = self.place(expr) else {
            return found.clone();
        };
        let facts = self.facts.clone();
        let errors = self.errors.len();
        self.facts.forget(&place);
        let declared = self.expr(expr, Want::Any);
        self.errors.truncate(errors);
        self.facts = facts;
        self.expr(expr, Want::Any);
        self.errors.truncate(errors);
        declared
    }
}

/// Whether the objects of this type can have several classes.
pub(crate) fn varies(decl: &Decl) -> bool {
    matches!(decl.kind, DeclKind::Interface(_)) || is_extensible(decl)
}
