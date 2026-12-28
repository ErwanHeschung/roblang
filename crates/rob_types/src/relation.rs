//! Relations between types.

use rob_resolve::Target;

use crate::member::{substitute, type_decl};
use crate::{Checker, Prim, Ty};

/// Whether a type has a given supertype.
pub(crate) enum Upcast {
    /// With these type arguments.
    Yes(Vec<Ty>),
    No,
    Unknown,
}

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
                Ty::Function {
                    modes,
                    params,
                    result,
                    lends,
                    throws,
                },
                Ty::Function {
                    modes: to_modes,
                    params: to_params,
                    result: to_result,
                    lends: to_lends,
                    throws: to_throws,
                },
            ) => {
                modes == to_modes
                    && lends == to_lends
                    && params.len() == to_params.len()
                    && params.iter().zip(to_params).all(|(a, b)| same(a, b))
                    // `B` and `A` can have different forms in memory, even if `B` extends `A`.
                    && same(result, to_result)
                    // The code that calls it reads the error in the result.
                    && same(throws, to_throws)
            }
            (_, Ty::Named { name, decl, .. })
                if name == "Any" && matches!(decl, Target::Std { .. }) =>
            {
                true
            }
            (Ty::Named { .. } | Ty::Prim(_) | Ty::Param { .. }, Ty::Named { decl, args, .. }) => {
                match self.upcast(from, *decl) {
                    Upcast::Yes(found) => {
                        found.len() != args.len() || found.iter().zip(args).all(|(a, b)| same(a, b))
                    }
                    Upcast::Unknown => true,
                    Upcast::No => false,
                }
            }
            _ => false,
        }
    }

    /// Reads a type as one of its supertypes.
    pub(crate) fn upcast(&self, from: &Ty, to: Target) -> Upcast {
        self.upcast_unseen(from, to, &mut Vec::new())
    }

    fn upcast_unseen(&self, from: &Ty, to: Target, seen: &mut Vec<Target>) -> Upcast {
        if let Ty::Param { decl, .. } = from {
            if *decl == Target::SelfType {
                return Upcast::Unknown;
            }
            // `T : U` and `U : T`
            if seen.contains(decl) {
                return Upcast::No;
            }
            seen.push(*decl);
            let mut result = Upcast::No;
            for interface in self.interfaces_of(*decl) {
                match self.upcast_unseen(&interface, to, seen) {
                    Upcast::Yes(args) => return Upcast::Yes(args),
                    Upcast::Unknown => result = Upcast::Unknown,
                    Upcast::No => {}
                }
            }
            return result;
        }
        let Some((target, args)) = self.nominal(from) else {
            return Upcast::Unknown; // declared in a file that is not read
        };
        if target == to {
            return Upcast::Yes(args);
        }
        if seen.contains(&target) {
            return Upcast::No;
        }
        seen.push(target);
        let declaration = self.declaration(target);
        let Some((decl, origin)) = declaration.and_then(|(kind, o)| Some((type_decl(kind)?, o)))
        else {
            return Upcast::Unknown;
        };
        let mut result = Upcast::No;
        for ty in decl.supertypes {
            let ty = self.lower(ty, origin);
            let ty = substitute(&ty, decl.type_params, origin, &args);
            match self.upcast_unseen(&ty, to, seen) {
                Upcast::Yes(args) => return Upcast::Yes(args),
                Upcast::Unknown => result = Upcast::Unknown,
                Upcast::No => {}
            }
        }
        result
    }

    /// Whether `<` can compare two values of this type.
    pub(crate) fn is_ordered(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Prim(prim) => prim.is_numeric() || matches!(prim, Prim::Char | Prim::String),
            Ty::Named { .. } | Ty::Param { .. } => self.has_interface(ty, "Comparable"),
            Ty::Unknown => true,
            _ => false,
        }
    }

    /// The type of two values that can replace each other, such as two branches.
    pub(crate) fn common(&self, a: &Ty, b: &Ty) -> Option<Ty> {
        match (a, b) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Some(Ty::Unknown),
            // `None` and `T`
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
            Ty::Function {
                modes,
                params,
                result,
                lends,
                throws,
            },
            Ty::Function {
                modes: m,
                params: p,
                result: r,
                lends: l,
                throws: t,
            },
        ) => modes == m && lends == l && all(params, p) && same(result, r) && same(throws, t),
        (Ty::Option(a), Ty::Option(b))
        | (Ty::Shared(a), Ty::Shared(b))
        | (Ty::Weak(a), Ty::Weak(b)) => same(a, b),
        _ => a == b,
    }
}
