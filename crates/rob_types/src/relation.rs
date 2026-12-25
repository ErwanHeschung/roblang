//! Relations between types.

use rob_ast::{DeclKind, Type, TypeKind};
use rob_resolve::Target;

use crate::{globalize, Checker, Prim, Ty};

impl Checker<'_> {
    /// Whether a value of type `from` can be used where `to` is expected.
    pub(crate) fn is_assignable(&self, from: &Ty, to: &Ty) -> bool {
        if same(from, to) || *from == Ty::NOTHING {
            return true;
        }
        match (from, to) {
            (Ty::Option(from_inner), Ty::Option(inner)) => {
                **from_inner == Ty::NOTHING
                    || same(from_inner, inner)
                    || self.is_assignable(from, inner)
            }
            (_, Ty::Option(inner)) => self.is_assignable(from, inner),
            (Ty::Shared(from), Ty::Shared(to)) | (Ty::Weak(from), Ty::Weak(to)) => {
                self.is_assignable(from, to)
            }
            // Reading a shared value. The ownership checker refuses to move out of it.
            (Ty::Shared(from), _) => self.is_assignable(from, to),
            (Ty::Tuple(from), Ty::Tuple(to)) => {
                from.len() == to.len()
                    && from
                        .iter()
                        .zip(to)
                        .all(|(from, to)| self.is_assignable(from, to))
            }
            (
                Ty::Function { params, result },
                Ty::Function {
                    params: to_params,
                    result: to_result,
                },
            ) => {
                params.len() == to_params.len()
                    && params.iter().zip(to_params).all(|(a, b)| same(a, b))
                    && self.is_assignable(result, to_result)
            }
            (_, Ty::Named { name, decl, .. })
                if name == "Any" && matches!(decl, Target::Std { .. }) =>
            {
                true
            }
            // Its bounds are not checked yet.
            (Ty::Param { .. }, Ty::Named { .. }) => true,
            (Ty::Named { decl: from, .. }, Ty::Named { decl: to, .. }) => {
                self.inherits(*from, *to, &mut Vec::new())
            }
            (Ty::Prim(prim), Ty::Named { decl: to, .. }) => {
                let from = rob_resolve::std_type(prim.name());
                from.is_some_and(|from| self.inherits(from, *to, &mut Vec::new()))
            }
            _ => false,
        }
    }

    /// Whether the type `from` declares `to` as a supertype, directly or not.
    fn inherits(&self, from: Target, to: Target, seen: &mut Vec<Target>) -> bool {
        if from == to {
            return true;
        }
        if seen.contains(&from) {
            return false;
        }
        seen.push(from);
        let Some((kind, origin)) = self.declaration(from) else {
            return true; // declared in a file that is not read
        };
        let supertypes: Vec<&Type> = match kind {
            DeclKind::Class(class) => class.supertypes.iter().map(|s| &s.ty).collect(),
            DeclKind::Interface(interface) => interface.supertypes.iter().collect(),
            DeclKind::Enum(item) => item.supertypes.iter().collect(),
            _ => return false,
        };
        supertypes.into_iter().any(|ty| {
            let TypeKind::Named { path, .. } = &ty.kind else {
                return false;
            };
            let resolved = match origin {
                Some(file) => &rob_resolve::std_resolved()[file],
                None => self.resolved,
            };
            let target = path
                .last()
                .and_then(|name| resolved.targets.get(&name.span));
            target.is_none_or(|target| self.inherits(globalize(*target, origin), to, seen))
        })
    }

    /// Whether `<` can compare two values of this type.
    pub(crate) fn is_ordered(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Prim(prim) => prim.is_numeric() || matches!(prim, Prim::Char | Prim::String),
            Ty::Named { decl, .. } => rob_resolve::std_type("Comparable")
                .is_some_and(|to| self.inherits(*decl, to, &mut Vec::new())),
            Ty::Param { .. } | Ty::Unknown => true,
            _ => false,
        }
    }

    /// The type of two values that can replace each other, such as two branches.
    pub(crate) fn common(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        match (a, b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Some(Ty::Unknown),
            // `null` and `T`
            (Ty::Option(inner), other) | (other, Ty::Option(inner))
                if **inner == Ty::NOTHING && !matches!(other, Ty::Option(_)) =>
            {
                Some(Ty::Option(Box::new(other.clone())))
            }
            _ if self.is_assignable(a, b) => Some(b.clone()),
            _ if self.is_assignable(b, a) => Some(a.clone()),
            _ => None,
        }
    }
}

/// Whether two types are the same, as far as they are known.
pub(crate) fn same(a: &Ty, b: &Ty) -> bool {
    let all = |a: &[Ty], b: &[Ty]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b));
    match (a, b) {
        (Ty::Unknown, _) | (_, Ty::Unknown) => true,
        (
            Ty::Named { decl, args, .. },
            Ty::Named {
                decl: d, args: b, ..
            },
        ) => decl == d && all(args, b),
        (Ty::Tuple(a), Ty::Tuple(b)) => all(a, b),
        (
            Ty::Function { params, result },
            Ty::Function {
                params: p,
                result: r,
            },
        ) => all(params, p) && same(result, r),
        (Ty::Option(a), Ty::Option(b))
        | (Ty::Shared(a), Ty::Shared(b))
        | (Ty::Weak(a), Ty::Weak(b)) => same(a, b),
        _ => a == b,
    }
}
