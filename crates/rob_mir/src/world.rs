//! The declarations of a program, and what concerns its types.

use std::collections::HashMap;

use rob_ast::{
    Decl, DeclKind, Expr, File, Function, Mode, Modifier, ModifierKind, Name, Type as Written,
    TypeParam,
};
use rob_ownership::Drops;
use rob_resolve::{std_resolved, Resolved, Target};
use rob_span::Span;
use rob_types::{read_type, Checked, Prim, Ty};

use crate::Type;

/// `None` for the program, or a file of the standard library.
type Origin = Option<usize>;

/// What the type parameters stand for.
pub(crate) type Types = HashMap<Target, Ty>;

pub(crate) struct World<'a> {
    pub source: &'a str,
    pub file: &'a File,
    pub resolved: &'a Resolved,
    pub checked: &'a Checked,
    pub drops: &'a Drops,
}

/// A method, in the type that declares it.
#[derive(Clone, Copy)]
pub(crate) struct Method<'a> {
    pub owner: &'a Decl,
    pub member: &'a Decl,
    pub function: &'a Function,
    pub origin: Origin,
}

/// A field of an object, with its first value if it has one.
pub(crate) struct Field<'a> {
    pub name: &'a str,
    pub ty: Ty,
    pub value: Option<&'a Expr>,
}

pub(crate) fn has_modifier(modifiers: &[Modifier], kind: ModifierKind) -> bool {
    modifiers.iter().any(|modifier| modifier.kind == kind)
}

pub(crate) fn name_span(kind: &DeclKind) -> Option<Span> {
    Some(match kind {
        DeclKind::Class(item) => item.name.span,
        DeclKind::Interface(item) => item.name.span,
        DeclKind::Enum(item) => item.name.span,
        DeclKind::Function(item) => item.name.span,
        DeclKind::Field(item) => item.name.span,
        DeclKind::Alias(item) => item.name.span,
        DeclKind::Constructor(item) => item.name.span,
    })
}

pub(crate) fn members(decl: &Decl) -> &[Decl] {
    match &decl.kind {
        DeclKind::Class(item) => &item.members,
        DeclKind::Interface(item) => &item.members,
        DeclKind::Enum(item) => &item.members,
        _ => &[],
    }
}

pub(crate) fn type_params(decl: &Decl) -> &[TypeParam] {
    match &decl.kind {
        DeclKind::Class(item) => &item.type_params,
        DeclKind::Interface(item) => &item.type_params,
        DeclKind::Enum(item) => &item.type_params,
        DeclKind::Function(item) => &item.type_params,
        _ => &[],
    }
}

fn supertypes(decl: &Decl) -> Vec<&Written> {
    match &decl.kind {
        DeclKind::Class(item) => item.supertypes.iter().collect(),
        DeclKind::Interface(item) => item.supertypes.iter().collect(),
        DeclKind::Enum(item) => item.supertypes.iter().collect(),
        _ => Vec::new(),
    }
}

fn globalize(target: Target, origin: Origin) -> Target {
    match (origin, target.declaration()) {
        (Some(file), Some(span)) => Target::Std { file, span },
        _ => target,
    }
}

pub(crate) fn replace(ty: &Ty, types: &Types) -> Ty {
    ty.replace(&|param| types.get(&param).cloned())
}

/// Whether the type contains something that is not known.
pub(crate) fn is_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown | Ty::Param { .. } => true,
        Ty::Prim(_) | Ty::Size(_) => false,
        Ty::Named { args, .. } | Ty::Tuple(args) => args.iter().any(is_unknown),
        Ty::Function {
            params,
            result,
            throws,
            ..
        } => {
            let mut parts = params.iter().chain([&**result, &**throws]);
            parts.any(is_unknown)
        }
        Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => is_unknown(inner),
    }
}

impl<'a> World<'a> {
    pub(crate) fn text(&self, span: Span) -> &'a str {
        &self.source[span.start..span.end]
    }

    /// The declaration of a type.
    pub(crate) fn decl(&self, target: Target) -> Option<(&'a Decl, Origin)> {
        let (declarations, origin, name): (&'a [Decl], _, _) = match target {
            Target::Std { file, span } => (
                &rob_std::files()[file].file.declarations,
                Some(file),
                Some(span),
            ),
            _ => (&self.file.declarations, None, target.declaration()),
        };
        let found = declarations
            .iter()
            .find(|decl| name_span(&decl.kind) == name)?;
        Some((found, origin))
    }

    fn nominal(ty: &Ty) -> Option<(Target, &[Ty])> {
        match ty {
            Ty::Named { decl, args, .. } => Some((*decl, args)),
            Ty::Prim(prim) => Some((rob_resolve::std_type(prim.name())?, &[])),
            Ty::Option(inner) => {
                let option = rob_resolve::std_type("Option")?;
                Some((option, std::slice::from_ref(&**inner)))
            }
            Ty::Weak(inner) => {
                let weak = rob_resolve::std_type("Weak")?;
                Some((weak, std::slice::from_ref(&**inner)))
            }
            _ => None,
        }
    }

    pub(crate) fn declared(&self, ty: &Ty) -> Option<(&'a Decl, Origin)> {
        self.decl(Self::nominal(ty)?.0)
    }

    pub(crate) fn read(&self, ty: &Written, origin: Origin, types: &Types) -> Ty {
        let resolved = match origin {
            Some(file) => &std_resolved()[file],
            None => self.resolved,
        };
        replace(&read_type(ty, resolved, origin), types)
    }

    pub(crate) fn types(&self, params: &[TypeParam], origin: Origin, args: &[Ty]) -> Types {
        let params = params.iter().zip(args);
        let params = params.map(|(param, ty)| {
            let target = globalize(Target::TypeParam(param.name.span), origin);
            (target, ty.clone())
        });
        params.collect()
    }

    /// A type, then all its supertypes.
    pub(crate) fn line(&self, ty: &Ty) -> Vec<(Ty, &'a Decl, Origin)> {
        let mut found: Vec<(Ty, &'a Decl, Origin)> = Vec::new();
        self.add_line(ty, &mut found);
        found
    }

    fn add_line(&self, ty: &Ty, found: &mut Vec<(Ty, &'a Decl, Origin)>) {
        let Some((target, args)) = Self::nominal(ty) else {
            return;
        };
        let Some((decl, origin)) = self.decl(target) else {
            return;
        };
        if found.iter().any(|(_, known, _)| std::ptr::eq(*known, decl)) {
            return;
        }
        found.push((ty.clone(), decl, origin));
        let types = self.types(type_params(decl), origin, args);
        for supertype in supertypes(decl) {
            self.add_line(&self.read(supertype, origin, &types), found);
        }
    }

    /// The types of the parameters of the declaration of `ty`.
    pub(crate) fn types_of(&self, ty: &Ty) -> Types {
        match (Self::nominal(ty), self.declared(ty)) {
            (Some((_, args)), Some((decl, origin))) => self.types(type_params(decl), origin, args),
            _ => Types::new(),
        }
    }

    pub(crate) fn implements(&self, ty: &Ty, interface: &str) -> bool {
        self.line(ty).iter().any(|(ty, _, origin)| {
            origin.is_some() && matches!(ty, Ty::Named { name, .. } if name == interface)
        })
    }

    /// Whether the value is copied byte by byte.
    pub(crate) fn is_plain(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Prim(prim) => *prim != Prim::String,
            Ty::Option(inner) => self.is_plain(inner),
            Ty::Tuple(items) => items.iter().all(|ty| self.is_plain(ty)),
            Ty::Named { .. } => self.implements(ty, "Copy") && !self.can_vary(ty),
            _ => false,
        }
    }

    /// Whether giving the value leaves it usable.
    pub(crate) fn is_copied(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Shared(_) | Ty::Weak(_) => true,
            Ty::Option(inner) => self.is_copied(inner),
            Ty::Tuple(items) => items.iter().all(|ty| self.is_copied(ty)),
            _ => self.is_plain(ty),
        }
    }

    pub(crate) fn is_owned(&self, ty: &Type) -> bool {
        match ty {
            Type::Value(ty) => !self.is_plain(ty),
            Type::Ref { .. }
            | Type::Option(_)
            | Type::Tuple(_)
            | Type::Generator(_)
            | Type::Body(_) => false,
            Type::Iterator { is_owner, .. } => *is_owner,
            Type::Lock(_) => true,
        }
    }

    /// How a value of this type is lent.
    pub(crate) fn lent(&self, ty: &Ty, mutable: bool) -> Type {
        match ty {
            _ if !mutable && self.is_plain(ty) => Type::Value(ty.clone()),
            Ty::Option(inner) => match self.lent(inner, mutable) {
                Type::Value(_) => Type::Value(ty.clone()),
                inner => Type::Option(Box::new(inner)),
            },
            Ty::Tuple(items) => {
                Type::Tuple(items.iter().map(|ty| self.lent(ty, mutable)).collect())
            }
            _ => Type::Ref {
                mutable,
                ty: ty.clone(),
            },
        }
    }

    /// How a parameter receives its value.
    pub(crate) fn passed(&self, mode: Mode, ty: &Ty) -> Type {
        match mode {
            Mode::Read => self.lent(ty, false),
            Mode::Mut => Type::Ref {
                mutable: true,
                ty: ty.clone(),
            },
            Mode::Move => Type::Value(ty.clone()),
        }
    }

    /// What a loop receives from a function that yields. `view` says whether it can change.
    pub(crate) fn yielded(&self, ty: Ty, view: Option<bool>) -> Type {
        match view {
            None => Type::Value(ty),
            Some(false) => self.lent(&ty, false),
            // The whole value, so that the loop can replace an optional one.
            Some(true) => Type::Ref { mutable: true, ty },
        }
    }

    /// The type of the values that a loop reads.
    pub(crate) fn element(&self, ty: &Ty) -> Option<Ty> {
        self.line(ty).into_iter().find_map(|(ty, _, _)| match ty {
            Ty::Named { name, args, .. } if name == "Iterable" => args.into_iter().next(),
            _ => None,
        })
    }

    /// Whether the compiler knows how to read a collection of this type, without its `each`.
    pub(crate) fn is_collection(&self, ty: &Ty) -> bool {
        let class = self.declared(ty);
        let class = class.filter(|(_, origin)| origin.is_some());
        class.is_some_and(|(decl, _)| matches!(decl.kind, DeclKind::Class(_)))
            && self.element(ty).is_some()
    }

    // Fields

    /// The fields that a class declares itself.
    pub(crate) fn own_fields(&self, ty: &Ty) -> Vec<Field<'a>> {
        let Some((decl, origin)) = self.declared(ty) else {
            return Vec::new();
        };
        let types = self.types_of(ty);
        let mut fields = Vec::new();
        if let DeclKind::Class(class) = &decl.kind {
            for param in class.header() {
                let ty = self.read(&param.ty, origin, &types);
                let (name, value) = (&param.name.text[..], None);
                fields.push(Field { name, ty, value });
            }
        }
        for member in members(decl) {
            if let DeclKind::Field(field) = &member.kind {
                if !has_modifier(&member.modifiers, ModifierKind::Static) {
                    let ty = self.read(&field.ty, origin, &types);
                    let (name, value) = (&field.name.text[..], field.value.as_ref());
                    fields.push(Field { name, ty, value });
                }
            }
        }
        fields
    }

    /// The names and the types of all the fields of an object. Those of the base class come first.
    pub(crate) fn all_fields(&self, ty: &Ty) -> Vec<(String, Ty)> {
        let mut all = Vec::new();
        for (class, _, _) in self.classes(ty).into_iter().rev() {
            for field in self.own_fields(&class) {
                all.push((self.label(ty, &class, field.name), field.ty));
            }
        }
        all
    }

    /// A class, then its base classes.
    pub(crate) fn classes(&self, ty: &Ty) -> Vec<(Ty, &'a Decl, Origin)> {
        let mut line = self.line(ty);
        line.retain(|(_, decl, _)| matches!(decl.kind, DeclKind::Class(_)));
        line
    }

    /// The base class.
    pub(crate) fn base(&self, ty: &Ty) -> Option<Ty> {
        self.classes(ty).into_iter().nth(1).map(|(ty, _, _)| ty)
    }

    /// The constructor written at `target`. `None` for the one of a `data class`.
    pub(crate) fn constructor(&self, target: Target) -> Option<&'a Function> {
        let (declarations, name): (&'a [Decl], _) = match target {
            Target::Std { file, span } => (&rob_std::files()[file].file.declarations, span),
            _ => (&self.file.declarations, target.declaration()?),
        };
        let mut all = declarations.iter().flat_map(members);
        all.find_map(|member| match &member.kind {
            DeclKind::Constructor(function) if function.name.span == name => Some(function),
            _ => None,
        })
    }

    /// The names and the types of the parameters of a constructor.
    pub(crate) fn constructor_params(
        &self,
        ty: &Ty,
        written: Option<&'a Function>,
    ) -> Vec<(&'a str, Ty)> {
        let Some((decl, origin)) = self.declared(ty) else {
            return Vec::new();
        };
        let DeclKind::Class(class) = &decl.kind else {
            return Vec::new();
        };
        let types = self.types_of(ty);
        let read = |name: &'a Name, ty| (&name.text[..], self.read(ty, origin, &types));
        match written {
            Some(function) => {
                let params = function.params.iter();
                params.map(|param| read(&param.name, &param.ty)).collect()
            }
            None => class
                .header()
                .map(|param| read(&param.name, &param.ty))
                .collect(),
        }
    }

    /// The name of a field that `class` declares, in an object of type `ty`. A class can have a
    /// field with the same name as one of its base class.
    pub(crate) fn label(&self, ty: &Ty, class: &Ty, name: &str) -> String {
        let classes = self.classes(ty);
        let mut before = classes.iter().take_while(|(ty, _, _)| ty != class);
        let is_hidden =
            before.any(|(ty, _, _)| self.own_fields(ty).iter().any(|field| field.name == name));
        match is_hidden {
            true => format!("{class}.{name}"),
            false => name.to_owned(),
        }
    }

    pub(crate) fn field(&self, ty: &Ty, name: &str) -> Option<Ty> {
        self.line(ty).iter().find_map(|(ty, _, _)| {
            let fields = self.own_fields(ty).into_iter();
            fields.filter(|f| f.name == name).map(|f| f.ty).next()
        })
    }

    /// The types of the values of a variant.
    pub(crate) fn variant(&self, ty: &Ty, name: &str) -> Vec<(String, Ty)> {
        let Some((decl, origin)) = self.declared(ty) else {
            return Vec::new();
        };
        let types = self.types_of(ty);
        let DeclKind::Enum(item) = &decl.kind else {
            return Vec::new();
        };
        let variant = item.variants.iter().find(|v| v.name.text == name);
        let fields = variant.map_or(&[][..], |variant| &variant.fields);
        let fields = fields.iter();
        fields
            .map(|(name, ty)| (name.text.clone(), self.read(ty, origin, &types)))
            .collect()
    }

    // Methods

    /// Whether a name refers to a variant.
    pub(crate) fn is_variant(&self, target: Target) -> bool {
        match target {
            Target::Variant(_) => true,
            Target::Std { file, span } => {
                let declarations = &rob_std::files()[file].file.declarations;
                declarations.iter().any(|decl| match &decl.kind {
                    DeclKind::Enum(item) => item.variants.iter().any(|v| v.name.span == span),
                    _ => false,
                })
            }
            _ => false,
        }
    }

    pub(crate) fn type_text(&self, decl: &Decl) -> String {
        let name = match &decl.kind {
            DeclKind::Class(item) => &item.name,
            DeclKind::Interface(item) => &item.name,
            DeclKind::Enum(item) => &item.name,
            _ => return String::new(),
        };
        name.text.clone()
    }

    /// A method of a standard interface.
    pub(crate) fn std_method(&self, interface: &str, name: &str) -> Option<Method<'a>> {
        let Target::Std { file, .. } = rob_resolve::std_type(interface)? else {
            return None;
        };
        let (decl, _) = self.decl(rob_resolve::std_type(interface)?)?;
        let method = members(decl).iter().find_map(|member| match &member.kind {
            DeclKind::Function(function) if function.name.text == name => Some(function),
            _ => None,
        });
        let span = method?.name.span;
        self.method(Target::Std { file, span })
    }

    pub(crate) fn is_plain_type(&self, ty: &Type) -> bool {
        matches!(ty, Type::Value(ty) if self.is_plain(ty))
    }

    /// A function, in the program or in the standard library.
    pub(crate) fn method(&self, target: Target) -> Option<Method<'a>> {
        let (declarations, origin, name): (&'a [Decl], _, _) = match target {
            Target::Std { file, span } => {
                (&rob_std::files()[file].file.declarations, Some(file), span)
            }
            _ => (&self.file.declarations, None, target.declaration()?),
        };
        declarations.iter().find_map(|owner| {
            let own = std::slice::from_ref(owner);
            let mut all = own.iter().chain(members(owner));
            all.find_map(|member| match &member.kind {
                DeclKind::Function(function) if function.name.span == name => Some(Method {
                    owner,
                    member,
                    function,
                    origin,
                }),
                _ => None,
            })
        })
    }

    pub(crate) fn param_types(&self, method: &Method<'a>, types: &Types) -> Vec<Ty> {
        let params = method.function.params.iter();
        params
            .map(|param| self.read(&param.ty, method.origin, types))
            .collect()
    }

    /// The method that an object of type `ty` runs when `wanted` is called, and the type that
    /// `this` has in it. `None` if the program does not write it.
    pub(crate) fn implementation(&self, ty: &Ty, wanted: &Method<'a>) -> Option<(Method<'a>, Ty)> {
        let line = self.line(ty);
        let declaring = line
            .iter()
            .find(|(_, decl, _)| std::ptr::eq(*decl, wanted.owner));
        let params_in = |method: &Method<'a>, owner: &Ty, this: &Ty| {
            let mut types = self.types_of(owner);
            types.insert(Target::SelfType, this.clone());
            self.param_types(method, &types)
        };
        let expected = |this: &Ty| params_in(wanted, declaring.map_or(ty, |(ty, _, _)| ty), this);
        line.iter().find_map(|(owner_ty, owner, origin)| {
            members(owner).iter().find_map(|member| {
                let DeclKind::Function(function) = &member.kind else {
                    return None;
                };
                let method = Method {
                    owner,
                    member,
                    function,
                    origin: *origin,
                };
                let is_interface = matches!(owner.kind, DeclKind::Interface(_));
                let this = if is_interface { ty } else { owner_ty };
                let is_it = function.body.is_some()
                    && function.name.text == wanted.function.name.text
                    && function.params.len() == wanted.function.params.len()
                    && (!function.type_params.is_empty()
                        || params_in(&method, owner_ty, this) == expected(this));
                is_it.then(|| (method, this.clone()))
            })
        })
    }

    /// Whether an object of this type can have a more precise type.
    pub(crate) fn can_vary(&self, ty: &Ty) -> bool {
        self.declared(ty)
            .is_some_and(|(decl, origin)| match decl.kind {
                DeclKind::Interface(_) => true,
                _ => {
                    origin.is_none()
                        && (has_modifier(&decl.modifiers, ModifierKind::Open)
                            || has_modifier(&decl.modifiers, ModifierKind::Abstract))
                }
            })
    }

    pub(crate) fn is_virtual(&self, ty: &Ty, method: &Method<'a>) -> bool {
        let modifiers = &method.member.modifiers;
        self.can_vary(ty)
            && (matches!(method.owner.kind, DeclKind::Interface(_))
                || has_modifier(modifiers, ModifierKind::Open)
                || has_modifier(modifiers, ModifierKind::Abstract))
    }

    /// Whether `ty` is `other`, or one of its subtypes.
    pub(crate) fn is_subtype(&self, ty: &Ty, other: &Ty) -> bool {
        self.line(ty).iter().any(|(ty, _, _)| ty == other)
    }

    /// Whether `ty` is `other`, or a more precise type in the same place.
    pub(crate) fn fits(&self, ty: &Ty, other: &Ty) -> bool {
        match (ty, other) {
            (Ty::Shared(ty), Ty::Shared(other)) => self.fits(ty, other),
            (Ty::Tuple(types), Ty::Tuple(others)) => types
                .iter()
                .zip(others)
                .all(|(ty, other)| self.fits(ty, other)),
            _ => ty == other || self.is_subtype(ty, other),
        }
    }
}
