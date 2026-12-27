//! What can go to another thread.
//!
//! Nobody declares it: it depends on the fields. A value given to a thread leaves the first one,
//! so it can contain a `Cell`. A `shared` object stays in both, so it cannot, except in a `Mutex`.

use rob_ast::{walk_expr, Arg, DeclKind, Expr, ExprKind, Node, UnaryOp};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::relation::Upcast;
use crate::throws::call_span;
use crate::{name_span, Checker, Prim, Ty};

const STAYS: &str = "keep what the threads change in a 'Mutex', or in an 'Atomic' for a number";

/// How two threads use a value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Between {
    /// The second one receives it, and the first one loses it.
    Given,
    /// Both can read it at the same time.
    Shared,
}

/// Why a value has to stay in its thread.
pub(crate) struct Stays {
    pub reason: String,
    pub help: String,
}

impl Stays {
    fn new(reason: String, help: &str) -> Option<Self> {
        let help = help.to_owned();
        Some(Self { reason, help })
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn stays(&self, ty: &Ty, between: Between) -> Option<Stays> {
        self.stays_in(ty, between, &mut Vec::new())
    }

    /// `seen` has the types that are being read: it is for their other fields to decide.
    fn stays_in(&self, ty: &Ty, between: Between, seen: &mut Vec<(Ty, Between)>) -> Option<Stays> {
        match ty {
            Ty::Prim(_) | Ty::Size(_) | Ty::Unknown => None,
            Ty::Option(inner) => self.stays_in(inner, between, seen),
            Ty::Tuple(items) => items.iter().find_map(|ty| self.stays_in(ty, between, seen)),
            Ty::Shared(inner) | Ty::Weak(inner) => self.stays_in(inner, Between::Shared, seen),
            Ty::Function { .. } => Stays::new(
                format!("a '{ty}' can use values that are not known"),
                "write this code in the lambda given to 'spawn'",
            ),
            Ty::Param { name, .. } if between == Between::Given => {
                if self.is_primitive(ty) || self.has_bound(ty, "Sendable") {
                    return None;
                }
                let reason = format!("the type '{name}' is not known here");
                Stays::new(reason, &format!("declare '{name}: Sendable'"))
            }
            Ty::Param { .. } if self.is_primitive(ty) => None,
            Ty::Param { name, .. } => {
                Stays::new(format!("the type '{name}' could contain a 'Cell'"), STAYS)
            }
            Ty::Named { .. } => self.named_stays(ty, between, seen),
        }
    }

    fn named_stays(
        &self,
        ty: &Ty,
        between: Between,
        seen: &mut Vec<(Ty, Between)>,
    ) -> Option<Stays> {
        let Ty::Named { name, decl, args } = ty else {
            return None;
        };
        if let Target::Std { .. } = decl {
            let is_shared = between == Between::Shared;
            let between = match &name[..] {
                "Atomic" => return None,
                "Pointer" => {
                    let reason = "only C knows if two threads can use a 'Pointer'".to_owned();
                    return Stays::new(reason, "make it in the thread that uses it");
                }
                "Task" => {
                    let reason = format!("a '{ty}' stays in the thread that started it");
                    return Stays::new(reason, "wait for it here, and give the result");
                }
                "Cell" if is_shared => {
                    let reason = format!("two threads could use a '{ty}' at the same time");
                    return Stays::new(reason, STAYS);
                }
                // One thread at a time.
                "Mutex" => Between::Given,
                _ => between,
            };
            let found = args.iter().find_map(|ty| self.stays_in(ty, between, seen));
            return found.or_else(|| self.kinds_stay(ty, *decl, between, seen));
        }
        let step = (ty.clone(), between);
        if seen.contains(&step) {
            return None;
        }
        if seen.len() > 100 {
            // A type whose fields have larger and larger types.
            return Stays::new(format!("'{ty}' contains too many types"), STAYS);
        }
        seen.push(step);
        let (found, _) = self.declared_at(*decl)?;
        let mut fields = self.all_instance_fields(found, ty);
        if let DeclKind::Enum(item) = &found.kind {
            let types = item.variants.iter().flat_map(|variant| &variant.fields);
            let known = self.params(&item.type_params, None);
            fields = types
                .map(|(_, ty)| {
                    let ty = self.lower(ty, None).replace(&|param| {
                        let is_it =
                            |ty: &Ty| matches!(ty, Ty::Param { decl, .. } if *decl == param);
                        args.get(known.iter().position(is_it)?).cloned()
                    });
                    (ty, found.span)
                })
                .collect();
        }
        let mut fields = fields.iter();
        let result = fields.find_map(|(ty, _)| self.stays_in(ty, between, seen));
        result.or_else(|| self.kinds_stay(ty, *decl, between, seen))
    }

    /// The same question for the classes that an object of type `ty` can have.
    fn kinds_stay(
        &self,
        ty: &Ty,
        target: Target,
        between: Between,
        seen: &mut Vec<(Ty, Between)>,
    ) -> Option<Stays> {
        if !self.can_vary(ty) {
            return None;
        }
        self.file.declarations.iter().find_map(|decl| {
            if name_span(&decl.kind).map(Target::Type) == Some(target) {
                return None;
            }
            let own = self.own_type(&decl.kind)?;
            match self.upcast(&own, target) {
                Upcast::Yes(_) => self.named_stays(&own, between, seen),
                _ => None,
            }
        })
    }

    pub(crate) fn is_primitive(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Prim(prim) => !matches!(prim, Prim::String | Prim::Unit),
            Ty::Unknown => true,
            _ => self.has_bound(ty, "Primitive"),
        }
    }

    fn has_bound(&self, ty: &Ty, name: &str) -> bool {
        let Ty::Param { decl, .. } = ty else {
            return false;
        };
        let interfaces = self.interfaces_of(*decl);
        interfaces.iter().any(|interface| interface.is_std(&[name]))
    }

    /// The type of a task that `spawn` starts: `ty`, with the error of its work.
    pub(crate) fn task(&mut self, mut ty: Ty, args: &'a [Arg]) -> Ty {
        self.check_thread(args);
        let [arg] = args else {
            return ty;
        };
        let ExprKind::Lambda { body, .. } = &arg.value.kind else {
            return ty;
        };
        self.task_codes.insert(body.span);
        // `() -> try await f()` is refused later, with a better message than this type would give.
        let mut code = &**body;
        while let ExprKind::Unary {
            op: UnaryOp::Try | UnaryOp::Await,
            operand,
        } = &code.kind
        {
            code = operand;
        }
        let ExprKind::Call { callee, .. } = &code.kind else {
            return ty;
        };
        let Some(error) = self.throwing.get(&call_span(callee)).cloned() else {
            return ty;
        };
        if let Some(stays) = self.stays(&error, Between::Given) {
            let reason = stays.reason;
            let message = format!("a task cannot throw a '{error}': {reason}");
            self.error(Code::ThreadConflict, body.span, message).help = Some(stays.help);
        }
        if let Ty::Named { args, .. } = &mut ty {
            args.truncate(1);
            args.push(error.clone());
        }
        self.task_errors.insert(arg.value.span, error);
        ty
    }

    /// Checks what the code given to `spawn` takes from outside.
    fn check_thread(&mut self, args: &'a [Arg]) {
        let [arg] = args else {
            return;
        };
        let code = &arg.value;
        let ExprKind::Lambda { body, .. } = &code.kind else {
            if !matches!(self.types.get(&code.span), None | Some(Ty::Unknown)) {
                let message = "this code can use values that are not known".to_owned();
                let error = self.error(Code::ThreadConflict, code.span, message);
                error.help = Some("write the lambda in the call of 'spawn'".to_owned());
            }
            return;
        };
        let mut found: Vec<(String, Ty, Span)> = Vec::new();
        walk_expr(body, &mut |node| {
            let Node::Expr(expr) = node else {
                return true;
            };
            let target = self.resolved.targets.get(&expr.span);
            let value = match (&expr.kind, target) {
                (ExprKind::Ident(name), Some(Target::Local(at))) => {
                    let is_inside = code.span.start <= at.start && at.end <= code.span.end;
                    let value = self.values.get(at).filter(|_| !is_inside);
                    value.map(|value| (name.clone(), value.ty.clone()))
                }
                (ExprKind::This | ExprKind::Super, _) => self.taken_object(),
                (ExprKind::Ident(_), Some(Target::Field(at))) if !self.is_static_field(*at) => {
                    self.taken_object()
                }
                (ExprKind::Call { callee, .. }, _) if self.is_own_call(callee) => {
                    self.taken_object()
                }
                _ => None,
            };
            if let Some((name, ty)) = value {
                if !found.iter().any(|(known, ..)| *known == name) {
                    found.push((name, ty, expr.span));
                }
            }
            true
        });
        for (name, ty, span) in found {
            if let Some(stays) = self.stays(&ty, Between::Given) {
                let message = format!("'{name}' cannot go to a thread: {}", stays.reason);
                self.error(Code::ThreadConflict, span, message).help = Some(stays.help);
            }
        }
    }

    fn taken_object(&self) -> Option<(String, Ty)> {
        Some(("this".to_owned(), self.this.clone()?))
    }

    /// `f()` on the object of the current method.
    fn is_own_call(&self, callee: &Expr) -> bool {
        let is_name = matches!(callee.kind, ExprKind::Ident(_));
        is_name && (self.calls.get(&callee.span)).is_some_and(|call| call.receiver.is_some())
    }

    /// Notes a value that every function can use, if only one thread can.
    pub(crate) fn global(&mut self, name: Span, ty: &Ty, is_changed: bool) {
        let stays = match is_changed {
            true => Stays::new(
                "two threads could change it at the same time".to_owned(),
                STAYS,
            ),
            false => self.stays(ty, Between::Shared),
        };
        if let Some(Stays { reason, help }) = stays {
            self.of_one_thread.insert(name, (reason, help));
        }
    }
}
