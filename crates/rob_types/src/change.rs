//! What a function can do with the object of a `mut` parameter.
//!
//! The parameter can have a wider type than the object: `mut s: Shape` receives a `Circle`. The
//! function can change this object, but not put a `Square` in its place.

use rob_ast::{Arg, BinOp, Block, Decl, DeclKind, Expr, ExprKind, Mode, UnaryOp};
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
        if matches!(param, Ty::Option(_) | Ty::Tuple(_)) && self.is_lent(value) {
            let message = format!("the function could replace this '{param}', which is only lent");
            let error = self.error(Code::InvalidAssignmentTarget, value.span, message);
            let help = "a 'mut view' of an optional value or of a tuple only gives access to the \
                        objects inside: pass a variable, a field, or the element of a 'mut' loop";
            error.help = Some(help.to_owned());
            return;
        }
        if same(&found, param) || same(&self.without_facts(value, &found), param) {
            return;
        }
        let message = format!("a 'mut' argument needs exactly the type '{param}', found '{found}'");
        let error = self.error(Code::TypeMismatch, value.span, message);
        error.help = Some(format!("the function can put any '{param}' in it"));
    }

    /// Whether an optional value or a tuple is lent part by part: `None` has no address, so nothing
    /// can take its place.
    fn is_lent(&self, expr: &Expr) -> bool {
        let in_block = |block: &Block| block.value.as_ref().is_some_and(|v| self.is_chosen(v));
        match &expr.kind {
            ExprKind::Ident(_) => match self.resolved.targets.get(&expr.span) {
                Some(Target::Local(name)) => self.views.contains(name),
                _ => false,
            },
            ExprKind::Member { safe, .. } => *safe,
            ExprKind::TupleIndex { tuple, .. } => self.is_lent(tuple),
            ExprKind::Call { callee, .. } => {
                let name = match &callee.kind {
                    ExprKind::Member { name, .. } => name.span,
                    _ => callee.span,
                };
                self.calls.get(&name).is_some_and(|call| call.lends)
            }
            ExprKind::Unary {
                op: UnaryOp::Try,
                operand: value,
            }
            | ExprKind::Cast { value, .. } => self.is_lent(value),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => self.is_chosen(left) || self.is_chosen(right),
            ExprKind::If {
                then, otherwise, ..
            } => in_block(then) || otherwise.as_ref().is_some_and(|e| self.is_chosen(e)),
            ExprKind::Match { arms, .. } => arms.iter().any(|arm| self.is_chosen(&arm.body)),
            ExprKind::Block(block) => in_block(block),
            _ => false,
        }
    }

    /// Whether the result of a choice lends something, and is not a new value.
    fn is_chosen(&self, expr: &Expr) -> bool {
        let is_place =
            matches!(expr.kind, ExprKind::TupleIndex { .. }) || self.place(expr).is_some();
        is_place || self.is_lent(expr)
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
        let ExprKind::Call { callee, .. } = &target.kind else {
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
                "this value can be absent: name it first, as in 'x: mut view Int = call() ?: return;', \
                 or use 'put' or 'set'"
            }
            Some(_) if self.is_kept(target, ty) => {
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
