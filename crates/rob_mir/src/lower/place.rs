//! Expressions that name a value: variables, fields, and what they contain.

use rob_ast::{Expr, ExprKind, UnaryOp};
use rob_ownership::Owned;
use rob_resolve::Target;
use rob_types::Ty;

use super::types::value_function;
use super::{Body, Typed, Want};
use crate::world::replace;
use crate::{End, LocalId, Operand, Place, Root, Step, Type, Value};

/// A place whose type is known.
#[derive(Debug, Clone)]
pub(super) struct Spot {
    pub place: Place,
    pub ty: Type,
    /// The value that the function owns, and the fields that lead here.
    pub origin: Option<(Owned, Vec<String>)>,
}

/// The number of `?` in a type.
pub(super) fn options(ty: &Type) -> usize {
    match ty {
        Type::Option(inner) => 1 + options(inner),
        Type::Value(Ty::Option(inner)) => 1 + options(&Type::Value((**inner).clone())),
        // The whole optional value is lent, to change it.
        Type::Ref { ty, .. } => options(&Type::Value(ty.clone())),
        _ => 0,
    }
}

impl Spot {
    pub(super) fn local(local: LocalId, ty: Type) -> Self {
        Self {
            place: Place::local(local),
            ty,
            origin: None,
        }
    }

    pub(super) fn step(self, step: Step, ty: Type) -> Self {
        let name = step.name();
        // What is behind a handle has other owners.
        let is_handle = step == Step::Deref && !matches!(self.ty, Type::Ref { .. });
        let origin = self.origin.filter(|_| !is_handle);
        let origin = origin.map(|(owner, mut path)| {
            path.extend(name);
            (owner, path)
        });
        Self {
            place: self.place.step(step),
            ty,
            origin,
        }
    }

    /// The content of an optional value.
    pub(super) fn some(self) -> Self {
        let spot = self.follow();
        let ty = match &spot.ty {
            Type::Option(inner) => (**inner).clone(),
            Type::Value(Ty::Option(inner)) => Type::Value((**inner).clone()),
            ty => ty.clone(),
        };
        spot.step(Step::Some, ty)
    }

    /// Follows the reference, if there is one.
    pub(super) fn follow(self) -> Self {
        match self.ty.clone() {
            Type::Ref { ty, .. } => self.step(Step::Deref, Type::Value(ty)),
            _ => self,
        }
    }

    /// The object itself, behind the references and the handles.
    pub(super) fn object(self) -> Self {
        let spot = self.follow();
        match spot.ty.clone() {
            Type::Value(Ty::Shared(ty)) => spot.step(Step::Deref, Type::Value(*ty)).object(),
            _ => spot,
        }
    }
}

impl<'a> Body<'_, 'a> {
    /// The place that an expression names. `None` if it creates a value.
    pub(super) fn spot(&mut self, expr: &'a Expr) -> Option<Spot> {
        if let Some((_, spot)) = self.ready.as_ref().filter(|(span, _)| *span == expr.span) {
            return Some(spot.clone());
        }
        let spot = self.declared_spot(expr)?;
        // The type can be more precise here: `T` after a test of a `T?`.
        let known = self.world().checked.types.get(&expr.span);
        let Some(known) = known.map(|ty| replace(ty, &self.types)) else {
            return Some(spot);
        };
        if crate::world::is_unknown(&known) || known == Ty::Prim(rob_types::Prim::Nothing) {
            return Some(spot);
        }
        let mut spot = spot;
        while options(&spot.ty) > options(&Type::Value(known.clone())) {
            spot = spot.some();
        }
        Some(spot)
    }

    /// Like `spot`, with the type of the declaration.
    pub(super) fn declared_spot(&mut self, expr: &'a Expr) -> Option<Spot> {
        if let Some(spot) = self.captured(expr) {
            return Some(spot);
        }
        let resolved = self.world().resolved;
        match &expr.kind {
            ExprKind::This | ExprKind::Super => self.this.clone(),
            ExprKind::Ident(text) => match resolved.targets.get(&expr.span)? {
                Target::Local(name) => self.variables.get(name).cloned(),
                Target::Field(name) => match self.global_name(*name) {
                    Some(name) => self.global_spot(expr, name),
                    None => {
                        let this = self.this.clone()?;
                        self.field_spot(this, text, expr)
                    }
                },
                Target::Constant(_) => {
                    let target = resolved.targets[&expr.span];
                    let name = resolved.name(target).unwrap_or(text).to_owned();
                    self.global_spot(expr, name)
                }
                _ => None,
            },
            ExprKind::NonNull(value) => {
                let spot = self.spot(value)?;
                Some(self.exists(spot))
            }
            ExprKind::Member { object, name, safe } if !safe => {
                if resolved.targets.contains_key(&name.span) {
                    return None; // a variant
                }
                if let Some(owner) = self.type_name(object) {
                    return self.global_spot(expr, format!("{owner}.{}", name.text));
                }
                let object = self.spot_of(object);
                self.field_spot(object, &name.text, expr)
            }
            ExprKind::TupleIndex { tuple, index } => {
                let spot = self.spot_of(tuple).object();
                let index = *index as usize;
                let ty = match &spot.ty {
                    Type::Value(Ty::Tuple(items)) => Type::Value(items[index].clone()),
                    Type::Tuple(items) => items[index].clone(),
                    ty => ty.clone(),
                };
                Some(spot.step(Step::Item(index), ty))
            }
            _ => None,
        }
    }

    /// Where the value is. A new one goes in a local.
    pub(super) fn spot_of(&mut self, expr: &'a Expr) -> Spot {
        if let Some((_, spot)) = self.ready.as_ref().filter(|(span, _)| *span == expr.span) {
            return spot.clone();
        }
        if let Some(spot) = self.spot(expr) {
            if self.more_precise(&spot.ty, expr).is_none() {
                return spot;
            }
            let value = self.value(expr, Want::Change);
            return self.typed_spot(value);
        }
        if let ExprKind::NonNull(value) = &expr.kind {
            // The value inside can be taken too.
            let spot = self.spot_of(value);
            return self.exists(spot);
        }
        let creates = match &expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Try,
                operand,
            } => operand,
            _ => expr,
        };
        let is_call = matches!(
            creates.kind,
            ExprKind::Call { .. }
                | ExprKind::Tuple(_)
                | ExprKind::Unary {
                    op: UnaryOp::Await,
                    ..
                }
        );
        if is_call && !self.is_lent(expr) && !self.lends_changes(creates) {
            // Its parts can be taken.
            let span = creates.span;
            let value = self.value(expr, Want::Own);
            let ty = value.ty.clone();
            let local = self.local("", ty.clone());
            self.store(local, value);
            return self.keep(local, ty, span);
        }
        let value = self.value(expr, Want::Read);
        self.typed_spot(value)
    }

    /// Whether a call gives a `mut view`. What changes is then the value itself, even if its type is
    /// `Copy`.
    fn lends_changes(&self, expr: &'a Expr) -> bool {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return false;
        };
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        let passing = self.world().checked.calls.get(&name);
        passing.is_some_and(|passing| passing.lends_changes)
    }

    pub(super) fn typed_spot(&mut self, value: Typed) -> Spot {
        match value.operand {
            Operand::Copy(place) | Operand::Move(place) => Spot {
                place,
                ty: value.ty,
                origin: None,
            },
            operand => {
                let local = self.temporary(value.ty.clone(), Value::Use(operand));
                Spot::local(local, value.ty)
            }
        }
    }

    pub(super) fn field_spot(&mut self, object: Spot, name: &str, expr: &Expr) -> Option<Spot> {
        let object = object.object();
        let world = self.world();
        let mut label = name.to_owned();
        let ty = match &object.ty {
            Type::Value(ty) => match &self.class {
                // In a constructor, the code of a base class only knows its own fields.
                Some(class) if object.place == Place::local(LocalId(0)) => {
                    let mut classes = world.classes(class).into_iter();
                    let is_it =
                        |ty: &Ty| world.own_fields(ty).iter().any(|field| field.name == name);
                    let owner = classes.find(|(ty, _, _)| is_it(ty));
                    if let Some((owner, _, _)) = owner {
                        label = world.label(ty, &owner, name);
                    }
                    world.field(class, name)
                }
                _ => world.field(ty, name),
            },
            _ => None,
        };
        match ty {
            Some(ty) => Some(object.step(Step::Field(label), Type::Value(ty))),
            None => {
                self.unsupported("this field", expr.span);
                None
            }
        }
    }

    /// The full name of a static field, from its declaration.
    pub(super) fn global_name(&self, name: rob_span::Span) -> Option<String> {
        let world = self.world();
        world.file.declarations.iter().find_map(|decl| {
            let mut fields = crate::world::members(decl).iter();
            let is_it = |member: &&rob_ast::Decl| {
                matches!(&member.kind, rob_ast::DeclKind::Field(f) if f.name.span == name)
                    && crate::world::has_modifier(&member.modifiers, rob_ast::ModifierKind::Static)
            };
            fields.find(is_it)?;
            Some(format!("{}.{}", world.type_text(decl), world.text(name)))
        })
    }

    fn global_spot(&mut self, expr: &Expr, name: String) -> Option<Spot> {
        let ty = self.ty(expr);
        self.builder.note_use(&value_function(&name));
        Some(Spot {
            place: Place {
                root: Root::Global(name),
                path: Vec::new(),
            },
            ty: Type::Value(ty),
            origin: None,
        })
    }

    /// The name of a type, as in `Config.path`.
    pub(super) fn type_name(&self, expr: &'a Expr) -> Option<&'a str> {
        let ExprKind::Ident(name) = &expr.kind else {
            return None;
        };
        let target = self.world().resolved.targets.get(&expr.span)?;
        let is_type = match target {
            Target::Type(_) => true,
            Target::Std { .. } => self
                .world()
                .decl(*target)
                .is_some_and(|(decl, _)| !matches!(decl.kind, rob_ast::DeclKind::Function(_))),
            _ => false,
        };
        is_type.then(|| self.world().resolved.name(*target).unwrap_or(name))
    }

    /// Stops the program if an optional value is absent.
    pub(super) fn exists(&mut self, spot: Spot) -> Spot {
        let spot = spot.follow();
        let ty = Type::Value(Ty::Prim(rob_types::Prim::Bool));
        let test = self.temporary(ty, Value::IsSome(spot.place.clone()));
        let (then, otherwise) = self.branch(Operand::Copy(Place::local(test)));
        self.current = otherwise;
        self.end(End::Panic("the value is absent".to_owned()));
        self.current = then;
        spot.some()
    }

    // Uses

    /// Borrows the value of a place.
    pub(super) fn lend(&mut self, spot: Spot, mutable: bool) -> Typed {
        let copy = |spot: Spot| Typed {
            operand: Operand::Copy(spot.place),
            ty: spot.ty,
        };
        match &spot.ty {
            Type::Ref { ty, .. } if !mutable && self.world().is_plain(ty) => copy(spot.follow()),
            Type::Value(ty) => {
                let lent = self.world().lent(ty, mutable);
                if matches!(lent, Type::Value(_)) {
                    return copy(spot);
                }
                self.lend_as(spot.place, lent)
            }
            _ => copy(spot),
        }
    }

    /// Borrows the whole value, even if it is optional: `f(mut x)` can replace it.
    pub(super) fn lend_whole(&mut self, spot: Spot) -> Typed {
        let spot = spot.follow();
        let ty = match &spot.ty {
            Type::Value(ty) => ty.clone(),
            _ => {
                let (operand, ty) = (Operand::Copy(spot.place), spot.ty);
                return Typed { operand, ty };
            }
        };
        self.lend_as(spot.place, Type::Ref { mutable: true, ty })
    }

    pub(super) fn lend_as(&mut self, place: Place, ty: Type) -> Typed {
        fn is_mutable(ty: &Type) -> bool {
            match ty {
                Type::Ref { mutable, .. } => *mutable,
                Type::Option(inner) => is_mutable(inner),
                Type::Tuple(items) => items.iter().any(is_mutable),
                Type::Value(_)
                | Type::Iterator { .. }
                | Type::Generator(_)
                | Type::Body(_)
                | Type::Lock(_) => false,
            }
        }
        let mutable = is_mutable(&ty);
        // A reference that is there already.
        if let (Root::Local(id), [Step::Deref]) = (&place.root, &place.path[..]) {
            if self.locals[id.0].ty == ty {
                let operand = Operand::Copy(Place::local(*id));
                return Typed { operand, ty };
            }
        }
        let local = self.temporary(ty.clone(), Value::Lend { place, mutable });
        let operand = Operand::Copy(Place::local(local));
        Typed { operand, ty }
    }

    /// Takes the value that the source names at `span`. A value of type `T` is always moved, even if
    /// this version of the code has handles, which can be copied: the rest of the code counts on it.
    pub(super) fn take_named(&mut self, spot: Spot, span: rob_span::Span) -> Typed {
        let is_param = |ty: &Ty| ty.replace(&|_| Some(Ty::Unknown)) != *ty;
        let checked = self.world().checked;
        let is_moved = checked.types.get(&span).is_some_and(is_param);
        let spot = spot.follow();
        match &spot.ty {
            Type::Value(ty)
                if is_moved && !checked.copied.contains(&span) && !self.world().is_plain(ty) =>
            {
                self.move_out(spot)
            }
            _ => self.take(spot),
        }
    }

    /// Takes the value of a place: moves it, or copies it.
    pub(super) fn take(&mut self, spot: Spot) -> Typed {
        let spot = spot.follow();
        let Type::Value(ty) = &spot.ty else {
            let owned = spot.ty.owned();
            if matches!(spot.ty, Type::Option(_) | Type::Tuple(_)) && !self.world().is_plain(&owned)
            {
                // Each handle inside gets one more owner.
                return self.made(Type::Value(owned), Value::Share(spot.place));
            }
            let (operand, ty) = (Operand::Copy(spot.place), spot.ty);
            return Typed { operand, ty };
        };
        if self.world().is_plain(ty) {
            let (operand, ty) = (Operand::Copy(spot.place), spot.ty);
            return Typed { operand, ty };
        }
        if self.world().is_copied(ty) {
            let local = self.temporary(spot.ty.clone(), Value::Share(spot.place));
            let operand = Operand::Move(Place::local(local));
            return Typed {
                operand,
                ty: spot.ty,
            };
        }
        self.move_out(spot)
    }

    fn move_out(&mut self, spot: Spot) -> Typed {
        let ty = spot.ty.clone();
        self.moved(&spot);
        let operand = Operand::Move(spot.place);
        Typed { operand, ty }
    }
}
