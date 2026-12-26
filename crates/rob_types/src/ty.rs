//! Types, and how they are written in messages.

use std::fmt;

use rob_ast::Mode;
use rob_resolve::Target;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prim {
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    Bool,
    Char,
    String,
    Unit,
    Nothing,
}

/// A type. `view T` is `T` here: borrowing is checked after the types.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Prim(Prim),
    /// A class, an interface or an enum.
    Named {
        name: String,
        decl: Target,
        args: Vec<Ty>,
    },
    /// A type parameter, or `This` with `Target::SelfType`.
    Param {
        name: String,
        decl: Target,
    },
    Tuple(Vec<Ty>),
    /// The number in `Array<Int, 8>`. It is only an argument, never the type of a value.
    Size(u64),
    Function {
        /// One for each parameter.
        modes: Vec<Mode>,
        params: Vec<Ty>,
        result: Box<Ty>,
        /// The result is a `view`.
        lends: bool,
        /// `Nothing` if it cannot throw.
        throws: Box<Ty>,
    },
    /// `T?`. The type of `None` is `Nothing?`.
    Option(Box<Ty>),
    Shared(Box<Ty>),
    Weak(Box<Ty>),
    /// Not known, so compatible with everything: after an error, or for what is not
    /// checked yet.
    Unknown,
}

impl Prim {
    pub const ALL: [Prim; 11] = [
        Prim::Byte,
        Prim::Short,
        Prim::Int,
        Prim::Long,
        Prim::Float,
        Prim::Double,
        Prim::Bool,
        Prim::Char,
        Prim::String,
        Prim::Unit,
        Prim::Nothing,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Prim::Byte => "Byte",
            Prim::Short => "Short",
            Prim::Int => "Int",
            Prim::Long => "Long",
            Prim::Float => "Float",
            Prim::Double => "Double",
            Prim::Bool => "Bool",
            Prim::Char => "Char",
            Prim::String => "String",
            Prim::Unit => "Unit",
            Prim::Nothing => "Nothing",
        }
    }

    pub(crate) fn is_float(self) -> bool {
        matches!(self, Prim::Float | Prim::Double)
    }

    pub(crate) fn is_numeric(self) -> bool {
        self.is_float() || self.max_integer().is_some()
    }

    /// The largest value of an integer type.
    pub(crate) fn max_integer(self) -> Option<u64> {
        Some(match self {
            Prim::Byte => i8::MAX as u64,
            Prim::Short => i16::MAX as u64,
            Prim::Int => i32::MAX as u64,
            Prim::Long => i64::MAX as u64,
            _ => return None,
        })
    }

    /// Whether every value of `self` exists in `other`.
    pub(crate) fn widens_to(self, other: Prim) -> bool {
        let digits = |prim| match prim {
            Prim::Byte => 7,
            Prim::Short => 15,
            Prim::Float => 24,
            Prim::Int => 31,
            Prim::Double => 53,
            _ => 63,
        };
        let is_possible = other.is_float() || !self.is_float();
        self.is_numeric() && other.is_numeric() && is_possible && digits(self) < digits(other)
    }
}

impl Ty {
    /// Whether a copy of the value still uses the original: a handle is borrowed by a parameter.
    pub fn has_handle(&self) -> bool {
        match self {
            Ty::Shared(_) | Ty::Weak(_) => true,
            Ty::Option(inner) => inner.has_handle(),
            Ty::Tuple(items) => items.iter().any(Ty::has_handle),
            _ => false,
        }
    }

    pub(crate) const UNIT: Ty = Ty::Prim(Prim::Unit);
    pub(crate) const BOOL: Ty = Ty::Prim(Prim::Bool);
    pub(crate) const STRING: Ty = Ty::Prim(Prim::String);
    pub const NOTHING: Ty = Ty::Prim(Prim::Nothing);

    pub(crate) fn none() -> Ty {
        Ty::Option(Box::new(Ty::NOTHING))
    }

    /// Whether this is one of these types of the standard library.
    pub(crate) fn is_std(&self, names: &[&str]) -> bool {
        matches!(self, Ty::Named { name, decl: Target::Std { .. }, .. } if names.contains(&&name[..]))
    }

    /// The type of a literal number where `self` is expected.
    pub(crate) fn as_numeric(&self) -> Option<Prim> {
        match self {
            Ty::Prim(prim) if prim.is_numeric() => Some(*prim),
            Ty::Option(inner) => inner.as_numeric(),
            _ => None,
        }
    }

    /// Replaces the type parameters for which `is_erased` is true with `Unknown`.
    pub(crate) fn erase(&self, is_erased: &impl Fn(Target) -> bool) -> Ty {
        self.replace(&|decl| is_erased(decl).then_some(Ty::Unknown))
    }

    /// Replaces the type parameters for which `with` gives a type.
    pub fn replace(&self, with: &impl Fn(Target) -> Option<Ty>) -> Ty {
        let one = |ty: &Ty| Box::new(ty.replace(with));
        let all = |types: &[Ty]| types.iter().map(|ty| ty.replace(with)).collect();
        match self {
            Ty::Param { decl, .. } => with(*decl).unwrap_or_else(|| self.clone()),
            Ty::Named { name, decl, args } => Ty::Named {
                name: name.clone(),
                decl: *decl,
                args: all(args),
            },
            Ty::Tuple(items) => Ty::Tuple(all(items)),
            Ty::Function {
                modes,
                params,
                result,
                lends,
                throws,
            } => Ty::Function {
                modes: modes.clone(),
                params: all(params),
                result: one(result),
                lends: *lends,
                throws: one(throws),
            },
            Ty::Option(inner) => Ty::Option(one(inner)),
            Ty::Shared(inner) => Ty::Shared(one(inner)),
            Ty::Weak(inner) => Ty::Weak(one(inner)),
            Ty::Prim(_) | Ty::Size(_) | Ty::Unknown => self.clone(),
        }
    }
}

/// A mode as it is written before a parameter.
pub(crate) fn mode_text(mode: Mode) -> &'static str {
    match mode {
        Mode::Read => "",
        Mode::Mut => "mut ",
        Mode::Move => "move ",
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, types: &[Ty]| {
            for (i, ty) in types.iter().enumerate() {
                let comma = if i == 0 { "" } else { ", " };
                write!(f, "{comma}{ty}")?;
            }
            Ok(())
        };
        match self {
            Ty::Prim(prim) => f.write_str(prim.name()),
            Ty::Param { name, .. } => f.write_str(name),
            Ty::Named { name, args, .. } => {
                f.write_str(name)?;
                let args = match &args[..] {
                    // A task that throws nothing.
                    [value, Ty::NOTHING] if self.is_std(&["Task"]) => std::slice::from_ref(value),
                    args => args,
                };
                if !args.is_empty() {
                    f.write_str("<")?;
                    list(f, args)?;
                    f.write_str(">")?;
                }
                Ok(())
            }
            Ty::Tuple(items) => {
                f.write_str("(")?;
                list(f, items)?;
                f.write_str(")")
            }
            Ty::Function {
                modes,
                params,
                result,
                lends,
                throws,
            } => {
                f.write_str("(")?;
                for (i, (mode, ty)) in modes.iter().zip(params).enumerate() {
                    let comma = if i == 0 { "" } else { ", " };
                    write!(f, "{comma}{}{ty}", mode_text(*mode))?;
                }
                let view = if *lends { "view " } else { "" };
                write!(f, ") -> {view}")?;
                match (&**result, &**throws) {
                    (_, &Ty::NOTHING) => write!(f, "{result}"),
                    // `() -> () -> Int throws E` is about the last one.
                    (Ty::Function { .. }, _) => write!(f, "({result}) throws {throws}"),
                    _ => write!(f, "{result} throws {throws}"),
                }
            }
            Ty::Option(inner) => match **inner {
                Ty::Prim(Prim::Nothing) => f.write_str("None"),
                Ty::Function { .. } => write!(f, "({inner})?"),
                _ => write!(f, "{inner}?"),
            },
            Ty::Shared(inner) => write!(f, "shared {inner}"),
            Ty::Weak(inner) => write!(f, "weak {inner}"),
            Ty::Size(size) => write!(f, "{size}"),
            Ty::Unknown => f.write_str("_"),
        }
    }
}
