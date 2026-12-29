//! The members of a type: fields, methods and constructors.

use rob_ast::{
    Arg, ConstructorParam, Decl, DeclKind, Expr, ExprKind, Literal, Mode, Modifier, ModifierKind,
    Name, Type, TypeParam, UnaryOp,
};
use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_resolve::{closest, Target, HOLE};
use rob_span::Span;

use crate::call::{variables, Call, Param, Signature};
use crate::flow::Place;
use crate::foreign::{self, Instead};
use crate::generic::IMPLIED;
use crate::inherit::is_overridable;
use crate::operator::{is_literal_number, literal_fits};
use crate::{globalize, Checker, Dispatch, Mutability, Origin, Prim, Ty, Want};

/// The parts of a type declaration that matter here.
pub(crate) struct TypeDecl<'d> {
    pub type_params: &'d [TypeParam],
    pub supertypes: Vec<&'d Type>,
    pub members: &'d [Decl],
    params: Vec<&'d ConstructorParam>,
}

pub(crate) struct Field {
    pub ty: Ty,
    pub mutability: Mutability,
    /// Its name in this file, or `None` if it is in the standard library.
    pub declaration: Option<Span>,
    pub(crate) target: Target,
    pub(crate) access: Access,
}

pub(crate) struct Method {
    pub(crate) signature: Signature,
    pub(crate) access: Access,
}

#[derive(Clone, Copy)]
pub(crate) struct Access {
    pub is_static: bool,
    /// Only the type that declares it can use it.
    pub is_hidden: bool,
}

/// Everything with a given name in a type and its supertypes.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) field: Option<Field>,
    pub(crate) methods: Vec<Method>,
    /// A supertype is not known, so there can be more.
    is_partial: bool,
    /// The names of all the members, for suggestions.
    pub(crate) names: Vec<String>,
}

/// What is before the dot.
enum Receiver {
    Value(Ty),
    /// The name of a type, for a static member.
    Type(Ty),
}

pub(crate) fn has_modifier(modifiers: &[Modifier], kind: ModifierKind) -> bool {
    modifiers.iter().any(|modifier| modifier.kind == kind)
}

pub(crate) fn type_decl(kind: &DeclKind) -> Option<TypeDecl<'_>> {
    Some(match kind {
        DeclKind::Class(class) => TypeDecl {
            type_params: &class.type_params,
            supertypes: class.supertypes.iter().collect(),
            members: &class.members,
            params: class.header().collect(),
        },
        DeclKind::Interface(interface) => TypeDecl {
            type_params: &interface.type_params,
            supertypes: interface.supertypes.iter().collect(),
            members: &interface.members,
            params: Vec::new(),
        },
        DeclKind::Enum(item) => TypeDecl {
            type_params: &item.type_params,
            supertypes: item.supertypes.iter().collect(),
            members: &item.members,
            params: Vec::new(),
        },
        DeclKind::Function(_)
        | DeclKind::Field(_)
        | DeclKind::Alias(_)
        | DeclKind::Constructor(_) => return None,
    })
}

/// Replaces the type parameters `params`, declared in the file `origin`, with `args`.
pub(crate) fn substitute(ty: &Ty, params: &[TypeParam], origin: Origin, args: &[Ty]) -> Ty {
    ty.replace(&|decl| {
        let is_it =
            |param: &TypeParam| globalize(Target::TypeParam(param.name.span), origin) == decl;
        let index = params.iter().position(is_it)?;
        Some(args.get(index).cloned().unwrap_or(Ty::Unknown))
    })
}

impl<'a> Checker<'a> {
    /// The declaration of the type of a value, and its type arguments.
    pub(crate) fn nominal(&self, ty: &Ty) -> Option<(Target, Vec<Ty>)> {
        match ty {
            Ty::Named { decl, args, .. } => Some((*decl, args.clone())),
            Ty::Prim(prim) => Some((rob_resolve::std_type(prim.name())?, Vec::new())),
            Ty::Shared(inner) => self.nominal(inner),
            Ty::Weak(inner) => Some((rob_resolve::std_type("Weak")?, vec![(**inner).clone()])),
            _ => None,
        }
    }

    pub(crate) fn find_member(&self, receiver: &Ty, name: &str) -> Found {
        let mut found = Found::default();
        let mut seen = Vec::new();
        // For a method, `This` is the object and not its handle.
        let mut receiver = receiver;
        while let Ty::Shared(inner) = receiver {
            receiver = inner;
        }
        match self.nominal(receiver) {
            Some((decl, args)) => {
                self.collect(decl, &args, receiver, name, &mut found, &mut seen);
            }
            None => match receiver {
                Ty::Option(inner) => {
                    if let Some(option) = rob_resolve::std_type("Option") {
                        let args = [(**inner).clone()];
                        self.collect(option, &args, receiver, name, &mut found, &mut seen);
                    }
                }
                Ty::Param { decl, .. } if *decl != Target::SelfType => {
                    for interface in self.interfaces_of(*decl) {
                        match self.nominal(&interface) {
                            Some((decl, args)) => {
                                self.collect(decl, &args, receiver, name, &mut found, &mut seen);
                            }
                            None => found.is_partial = true,
                        }
                    }
                }
                Ty::Function { .. } | Ty::Tuple(_) => {} // only what `Any` has
                _ => found.is_partial = true,
            },
        }
        for interface in IMPLIED {
            if let Some(target) = rob_resolve::std_type(interface) {
                if !seen.contains(&target) && self.has_implied(receiver, interface) {
                    self.collect(target, &[], receiver, name, &mut found, &mut seen);
                }
            }
        }
        if let Some(any) = rob_resolve::std_type("Any") {
            self.collect(any, &[], receiver, name, &mut found, &mut seen);
        }
        found
    }

    fn collect(
        &self,
        target: Target,
        args: &[Ty],
        receiver: &Ty,
        name: &str,
        found: &mut Found,
        seen: &mut Vec<Target>,
    ) {
        if seen.contains(&target) {
            return;
        }
        seen.push(target);
        let declaration = self.declaration(target);
        let Some((decl, origin)) = declaration.and_then(|(kind, o)| Some((type_decl(kind)?, o)))
        else {
            found.is_partial = true;
            return;
        };
        let concrete = |ty: Ty| {
            let ty = substitute(&ty, decl.type_params, origin, args);
            ty.replace(&|decl| (decl == Target::SelfType).then(|| receiver.clone()))
        };
        let is_inside = target.declaration().is_some_and(|name| {
            origin.is_none() && self.decl.start <= name.start && name.end <= self.decl.end
        });
        let access = |modifiers: &[Modifier]| Access {
            is_static: has_modifier(modifiers, ModifierKind::Static),
            is_hidden: has_modifier(modifiers, ModifierKind::Private) && !is_inside,
        };
        let is_interface = matches!(self.declaration(target), Some((DeclKind::Interface(_), _)));
        let can_vary = self.can_vary(receiver);
        let mut field = |field_name: &Name, ty: &Type, mutable, modifiers: &[_]| {
            if field_name.text != name || found.field.is_some() {
                return;
            }
            found.field = Some(Field {
                ty: concrete(self.lower_signature(ty, origin)),
                mutability: match mutable {
                    true => Mutability::Mutable,
                    false => Mutability::Field,
                },
                declaration: origin.is_none().then_some(field_name.span),
                target: globalize(Target::Field(field_name.span), origin),
                access: access(modifiers),
            });
        };
        for member in decl.members {
            match &member.kind {
                DeclKind::Field(item) => {
                    found.names.push(item.name.text.clone());
                    field(&item.name, &item.ty, item.mutable, &member.modifiers);
                }
                DeclKind::Function(function) => {
                    found.names.push(function.name.text.clone());
                    if function.name.text != name {
                        continue;
                    }
                    let mut signature = self.signature(function, origin);
                    let method = Target::Method(function.name.span);
                    signature.target = globalize(method, origin);
                    signature.function = signature.target;
                    let class_args = self.params(decl.type_params, origin);
                    signature.type_args.splice(0..0, class_args);
                    let is_equality = origin.is_some() && function.name.text == "equals";
                    signature.needs_same_class = !is_equality && signature.names_this();
                    signature.map(&concrete);
                    let is_static = has_modifier(&member.modifiers, ModifierKind::Static);
                    let is_virtual = is_interface || is_overridable(member);
                    signature.dispatch = (!is_static).then_some(match is_virtual && can_vary {
                        true => Dispatch::Virtual,
                        false => Dispatch::Static,
                    });
                    // An inherited method that is redefined.
                    let mut methods = found.methods.iter();
                    if !methods.any(|method| method.signature.has_same_params(&signature)) {
                        let access = access(&member.modifiers);
                        found.methods.push(Method { signature, access });
                    }
                }
                _ => {}
            }
        }
        for param in decl.params {
            found.names.push(param.name.text.clone());
            field(&param.name, &param.ty, param.mutable, &param.modifiers);
        }
        for supertype in decl.supertypes {
            match concrete(self.lower_signature(supertype, origin)) {
                Ty::Named { decl, args, .. } => {
                    self.collect(decl, &args, receiver, name, found, seen);
                }
                _ => found.is_partial = true,
            }
        }
    }

    /// The type of the field with this name, if there is one.
    pub(crate) fn field_type(&self, ty: &Ty, name: &str) -> Option<Ty> {
        self.find_member(ty, name).field.map(|field| field.ty)
    }

    // Uses

    /// The type that `object` names, if it is the name of a type and not a value.
    fn type_name(&self, object: &Expr) -> Option<Target> {
        if !matches!(object.kind, ExprKind::Ident(_)) {
            return None;
        }
        let target = *self.resolved.targets.get(&object.span)?;
        let (kind, _) = self.declaration(target)?;
        type_decl(kind).map(|_| target)
    }

    /// Reads what is before the dot. `None` if nothing is known about it.
    fn receiver(&mut self, object: &'a Expr, name: &Name, safe: bool) -> Option<Receiver> {
        if let (Some(decl), ExprKind::Ident(text)) = (self.type_name(object), &object.kind) {
            let args = match self.declaration(decl) {
                Some((kind, origin)) => {
                    let params = type_decl(kind).map_or(&[][..], |decl| decl.type_params);
                    self.params(params, origin)
                }
                None => Vec::new(),
            };
            return Some(Receiver::Type(self.named(text, decl, args)));
        }
        let ty = self.expr(object, Want::Any);
        match ty {
            // All the members of an optional value are those of `Option`.
            Ty::Option(_) if name.text == HOLE && !safe => Some(Receiver::Value(ty)),
            Ty::Option(inner) if safe => known(*inner).map(Receiver::Value),
            Ty::Option(_) if self.has_option_method(&name.text) => Some(Receiver::Value(ty)),
            Ty::Option(inner) if *inner != Ty::NOTHING => {
                let message = format!("'{inner}?' can be absent, so it has no '{}'", name.text);
                let help = "use '?.', '?:', 'match' or a '!= None' test";
                let error = self.error(Code::UnknownMember, name.span, message);
                error.help = Some(help.to_owned());
                None
            }
            _ if safe && ty != Ty::Unknown => {
                self.not_optional("?.", &ty, object.span);
                known(ty).map(Receiver::Value)
            }
            _ => known(ty).map(Receiver::Value),
        }
    }

    /// Whether `Option` itself has this method.
    fn has_option_method(&self, name: &str) -> bool {
        let option = rob_resolve::std_type("Option").and_then(|target| self.declaration(target));
        let members = option.and_then(|(kind, _)| type_decl(kind));
        members.is_some_and(|decl| {
            decl.members.iter().any(|member| {
                matches!(&member.kind, DeclKind::Function(function) if function.name.text == name)
            })
        })
    }

    /// Reads `object.name`, without a call.
    pub(crate) fn read_member(
        &mut self,
        object: &'a Expr,
        name: &Name,
        safe: bool,
        span: Span,
    ) -> Ty {
        match self.receiver(object, name, safe) {
            Some(receiver) => {
                let field = self.field(&receiver, name);
                if let Some(field) = &field {
                    if field.mutability == Mutability::Field {
                        self.fixed_fields.insert(span, field.declaration);
                    }
                }
                let ty = field.map_or(Ty::Unknown, |field| field.ty);
                // The name of a class says nothing about its type parameters.
                let ty = match &receiver {
                    Receiver::Type(Ty::Named { args, .. }) => ty.erase(&|decl| {
                        let mut params = variables(args).into_iter();
                        params.any(|(_, param)| param == decl)
                    }),
                    _ => ty,
                };
                wrap(ty, safe)
            }
            None => Ty::Unknown,
        }
    }

    /// The field of an assignment. `None` if it is not known.
    pub(crate) fn assigned_member(&mut self, object: &'a Expr, name: &Name) -> Option<Field> {
        let receiver = self.receiver(object, name, false)?;
        self.field(&receiver, name)
    }

    fn field(&mut self, receiver: &Receiver, name: &Name) -> Option<Field> {
        let (ty, is_static) = match receiver {
            Receiver::Value(ty) => (ty, false),
            Receiver::Type(ty) => (ty, true),
        };
        if name.text == HOLE {
            self.members_here(ty, is_static);
        }
        let found = self.find_member(ty, &name.text);
        if let Some(field) = found.field {
            self.members.insert(name.span, field.target);
            self.check_access(field.access, is_static, ty, name);
            return Some(field);
        }
        if !found.methods.is_empty() {
            let message = format!("'{}' is a method", name.text);
            let edits = vec![Edit::insert(name.span.end, "()")];
            let takes_none = found.methods.iter().any(|m| m.signature.params.is_empty());
            let error = self.error(Code::UnknownMember, name.span, message);
            let fix = takes_none.then(|| Fix::safe("add '()'", edits));
            error.fixes = fix.into_iter().collect();
        } else if !found.is_partial {
            self.unknown_member(ty, name, &found.names);
        }
        None
    }

    /// The type of the number in `8.max(3)`: the one that is expected if it has this method, or
    /// `Int`. `None` for the other objects, and for a number that needs a `Long`.
    fn literal_object(&mut self, object: &Expr, name: &Name, hint: Option<&Ty>) -> Option<Ty> {
        let number = match &object.kind {
            ExprKind::Unary { operand, .. } => operand,
            _ => object,
        };
        if !matches!(number.kind, ExprKind::Literal(Literal::Int(_))) {
            return None;
        }
        let expected = hint.and_then(Ty::as_numeric).into_iter();
        let mut types = expected.chain([Prim::Int, Prim::Long]);
        let found = types.find(|prim| {
            let has_method = !self
                .find_member(&Ty::Prim(*prim), &name.text)
                .methods
                .is_empty();
            has_method && literal_fits(object, *prim)
        });
        let default = Some(Prim::Int).filter(|prim| literal_fits(object, *prim));
        found.or(default).map(Ty::Prim)
    }

    /// Reads `object.name(args)`.
    pub(crate) fn call_member(
        &mut self,
        object: &'a Expr,
        name: &Name,
        safe: bool,
        type_args: &[Type],
        args: &'a [Arg],
        hint: Option<&Ty>,
    ) -> Ty {
        let number = match safe {
            true => None,
            false => self.literal_object(object, name, hint),
        };
        let receiver = match &number {
            Some(ty) => Some(Receiver::Value(self.infer(object, Some(ty)))),
            None => self.receiver(object, name, safe),
        };
        let Some(receiver) = receiver else {
            return self.unknown_call(args);
        };
        let call = Call {
            span: name.span,
            type_args,
            args,
            hint,
        };
        let ty = match receiver {
            Receiver::Value(ty) => {
                let result = self.call_method(&ty, false, name, call);
                if !safe {
                    self.equals_call(object, name, args, &ty);
                }
                result
            }
            Receiver::Type(ty) => self.call_method(&ty, true, name, call),
        };
        let object_place = match object.kind {
            ExprKind::Super => Some(Place::THIS),
            _ => self.place(object),
        };
        if self.changing_calls.contains(&name.span) {
            self.forget_fields(object_place);
        }
        // `super.f()` calls the method of the base class.
        if matches!(object.kind, ExprKind::Super) {
            if let Some(dispatch) = self.dispatch.get_mut(&name.span) {
                *dispatch = Dispatch::Static;
            }
        }
        self.check_dispatch(name);
        wrap(ty, safe)
    }

    /// Refuses a generic method that depends on the object: its versions are not known. Also a
    /// method that needs another object of the same class, because this class is not known.
    fn check_dispatch(&mut self, name: &Name) {
        let is_virtual = self.dispatch.get(&name.span) == Some(&Dispatch::Virtual);
        if is_virtual && self.same_class_calls.contains(&name.span) {
            let text = &name.text;
            let message = format!("'{text}' needs two objects of the same known class");
            let error = self.error(Code::SameClass, name.span, message);
            let help = "use the class, or a type parameter such as 'T: Interface'";
            error.help = Some(help.to_owned());
        }
        let is_own = |call: &crate::GenericCall| !call.args.is_empty();
        if is_virtual && self.generic_calls.get(&name.span).is_some_and(is_own) {
            let text = &name.text;
            let message = format!("'{text}' is generic, so it needs an object of a known class");
            let error = self.error(Code::GenericDispatch, name.span, message);
            let help = "use the class, or a type parameter such as 'T: Interface'";
            error.help = Some(help.to_owned());
        }
    }

    fn call_method(&mut self, ty: &Ty, is_static: bool, name: &Name, call: Call<'a, '_>) -> Ty {
        let args = call.args;
        if name.text == HOLE {
            self.members_here(ty, is_static);
        }
        let found = self.find_member(ty, &name.text);
        if found.methods.is_empty() {
            if let Some(field) = found.field {
                self.members.insert(name.span, field.target);
                self.check_access(field.access, is_static, ty, name);
                if !matches!(field.ty, Ty::Function { .. } | Ty::Unknown) {
                    let message = format!("'{}' is a field, not a method", name.text);
                    let error = self.error(Code::NotCallable, name.span, message);
                    if args.is_empty() {
                        error.help = Some("remove '()'".to_owned());
                    }
                    self.unknown_call(args);
                    return field.ty;
                }
                return self.call_value(&field.ty, name.span, args);
            }
            if !found.is_partial {
                self.unknown_member(ty, name, &found.names);
            }
            return self.unknown_call(args);
        }
        // An unknown supertype can have other overloads.
        let is_partial = found.is_partial;
        // Report the access only if no overload can be used.
        let can_use = |m: &Method| !m.access.is_hidden && m.access.is_static == is_static;
        let mut methods = found.methods;
        if methods.iter().any(can_use) {
            methods.retain(can_use);
        } else {
            self.check_access(methods[0].access, is_static, ty, name);
        }
        let mut signatures: Vec<_> = methods.into_iter().map(|m| m.signature).collect();
        if let (true, Ty::Named { decl, args, .. }) = (is_static, ty) {
            let class = self.declaration(*decl);
            let class = class.and_then(|(kind, origin)| Some((type_decl(kind)?, origin)));
            let bounds = class.map_or(Vec::new(), |(class, origin)| {
                self.bounds(class.type_params, origin, true)
            });
            for signature in &mut signatures {
                // Without its own type parameters, it is compiled with its class.
                if !signature.is_generic {
                    signature.target = *decl;
                }
                signature.generics.extend(variables(args));
                signature.class_generics = args.len();
                signature.is_generic |= !args.is_empty();
                signature.is_static = true;
                signature.bounds.extend(bounds.iter().cloned());
                signature.fix_sizes(*decl, args);
            }
        }
        if is_partial && !signatures.iter().any(|s| s.bind(args).is_ok()) {
            return self.unknown_call(args);
        }
        self.check_indexes(ty, &name.text, args);
        self.check_drop(ty, &name.text, args, name.span);
        let result = self.call_signatures(&name.text, signatures, call);
        if matches!(ty, Ty::Param { .. }) {
            if let Some(call) = self.generic_calls.get_mut(&name.span) {
                call.receiver = Some(ty.clone());
            }
        }
        result
    }

    /// Refuses `array.get(8)` if there are only 8 elements.
    fn check_indexes(&mut self, ty: &Ty, method: &str, args: &'a [Arg]) {
        let count = match method {
            "get" | "getMut" | "set" => 1,
            "swap" => 2,
            _ => return,
        };
        let size = match ty {
            Ty::Named { args, .. } if ty.is_std(&["Array"]) => match args.get(1) {
                Some(Ty::Size(size)) => *size,
                _ => return,
            },
            _ => return,
        };
        for arg in args.iter().take(count) {
            let is_wrong = match &arg.value.kind {
                ExprKind::Literal(Literal::Int(index)) => *index >= size,
                ExprKind::Unary { op, operand } => {
                    *op == UnaryOp::Neg && is_literal_number(operand)
                }
                _ => false,
            };
            if is_wrong {
                let plural = if size == 1 { "" } else { "s" };
                let message = format!("this array only has {size} element{plural}");
                let error = self.error(Code::LiteralOutOfRange, arg.value.span, message);
                if size > 0 {
                    error.help = Some(format!("write an index from 0 to {}", size - 1));
                }
            }
        }
    }

    /// Calls a method of the current type, written without `this`.
    pub(crate) fn call_own_method(&mut self, name: &str, call: Call<'a, '_>) -> Ty {
        let Call { span, args, .. } = call;
        let Some(ty) = self.this.clone() else {
            return self.unknown_call(args);
        };
        let text = name.to_owned();
        let found = self.find_member(&ty, name);
        // From a static method, only the static ones can be called.
        let has_static = found.methods.iter().any(|m| m.access.is_static);
        let has_instance = found.methods.iter().any(|m| !m.access.is_static);
        if self.is_static && has_instance && !has_static {
            self.no_object(&text, span);
        }
        let mut methods = found.methods;
        if methods.iter().any(|method| !method.access.is_hidden) {
            methods.retain(|method| !method.access.is_hidden);
        } else if let Some(method) = methods.first() {
            let access = method.access;
            let name = Name {
                text: text.clone(),
                span,
            };
            self.check_access(access, access.is_static, &ty, &name);
        }
        let signatures: Vec<_> = methods.into_iter().map(|m| m.signature).collect();
        self.check_drop(&ty, name, args, span);
        let ty = self.call_signatures(name, signatures, call);
        let passing = self.calls.get(&span);
        if passing.is_some_and(|passing| passing.receiver.is_some()) {
            self.check_object(span);
        }
        if self.changing_calls.contains(&span) {
            self.forget_fields(Some(Place::THIS));
        }
        let name = Name { text, span };
        self.check_dispatch(&name);
        ty
    }

    /// Refuses `value.drop()`: the compiler calls it, once.
    fn check_drop(&mut self, ty: &Ty, method: &str, args: &[Arg], span: Span) {
        if method != "drop" || !args.is_empty() || !self.is_droppable(ty) {
            return;
        }
        let message = "'drop' runs by itself, when the object is destroyed";
        let error = self.error(Code::WrongDrop, span, message);
        let help = "end the block of the variable earlier, or give it to a function with 'move'";
        error.help = Some(help.to_owned());
    }

    /// Reports the use of `this`, or of an instance member, in a static function.
    pub(crate) fn no_object(&mut self, name: &str, span: Span) {
        let message = format!("'{name}' needs an object, and a static function has none");
        self.error(Code::StaticAccess, span, message);
    }

    /// The field of the current class that has this name.
    pub(crate) fn own_field(&self, name: &Name) -> Option<Span> {
        let Some(Ty::Named { decl, .. }) = &self.this else {
            return None;
        };
        let (kind, _) = self.declaration(*decl)?;
        type_decl(kind)?
            .members
            .iter()
            .find_map(|member| match &member.kind {
                DeclKind::Field(field) if field.name.text == name.text => Some(field.name.span),
                _ => None,
            })
    }

    /// Refuses a private field of the base class, written without `this`. `name` is where it is
    /// declared.
    pub(crate) fn check_own_field(&mut self, name: Span, span: Span) {
        if self.decl.start <= name.start && name.end <= self.decl.end {
            return;
        }
        let Some(ty) = self.this.clone() else {
            return;
        };
        let text = self.source[name.start..name.end].to_owned();
        if let Some(field) = self.find_member(&ty, &text).field {
            let is_it = field.access.is_hidden && field.declaration == Some(name);
            if is_it {
                let access = field.access;
                self.check_access(access, access.is_static, &ty, &Name { text, span });
            }
        }
    }

    /// Whether the field declared at `name` is static.
    pub(crate) fn is_static_field(&self, name: Span) -> bool {
        let members = self
            .file
            .declarations
            .iter()
            .filter_map(|decl| type_decl(&decl.kind));
        members.flat_map(|decl| decl.members).any(|member| {
            let is_static = |m: &rob_ast::Modifier| m.kind == ModifierKind::Static;
            let is_it = matches!(&member.kind, DeclKind::Field(f) if f.name.span == name);
            is_it && member.modifiers.iter().any(is_static)
        })
    }

    fn check_access(&mut self, access: Access, is_static: bool, ty: &Ty, name: &Name) {
        let text = &name.text;
        if access.is_hidden {
            let message = format!("'{text}' is private in '{ty}'");
            self.error(Code::PrivateMember, name.span, message);
        } else if access.is_static != is_static {
            let type_name = match ty {
                Ty::Named { name, .. } => name.clone(),
                _ => ty.to_string(),
            };
            let (message, help) = match is_static {
                true => (
                    format!("'{text}' needs an object of type '{type_name}'"),
                    None,
                ),
                false => (
                    format!("'{text}' is static"),
                    Some(format!("write '{type_name}.{text}'")),
                ),
            };
            self.error(Code::StaticAccess, name.span, message).help = help;
        }
    }

    fn unknown_member(&mut self, ty: &Ty, name: &Name, known: &[String]) {
        let known: Vec<&str> = known.iter().map(|name| &name[..]).collect();
        // `getName()` of Java, for the field `name`.
        let field = name.text.strip_prefix("get").map(|text| {
            let mut letters = text.chars();
            let first = letters.next().map(|c| c.to_ascii_lowercase());
            first.into_iter().chain(letters).collect::<String>()
        });
        let field = field.filter(|field| known.contains(&&field[..]));
        let instead = foreign::instead(ty, &name.text);
        let other = match instead {
            Some(Instead::Method(other)) => Some((*other).to_owned()),
            Some(Instead::Help(_)) => None,
            None => closest(&name.text, known).filter(|_| field.is_none()),
        };
        let fix = other.map(|other| {
            let edits = vec![Edit::replace(name.span, &*other)];
            Fix::suggestion(format!("write '{other}'"), edits)
        });
        let message = format!("'{ty}' has no member '{}'", name.text);
        if let Ty::Weak(object) = ty {
            let is_copy = name.text == "clone";
            let has_it = !is_copy && self.has_member(object, &name.text);
            let error = self.error(Code::UnknownMember, name.span, message);
            if is_copy {
                error.help = Some("a handle is copied without 'clone()'".to_owned());
            } else if has_it {
                let edits = vec![Edit::insert(name.span.start, "get()?.")];
                error.help =
                    Some("the object can be destroyed: 'get()' gives it, or 'None'".to_owned());
                error.fixes = vec![Fix::suggestion("add 'get()?.'", edits)];
            }
            return;
        }
        let why = match &name.text[..] {
            _ if matches!(ty, Ty::Function { .. }) => {
                Some("a function is called directly, as in 'f(...)'".to_owned())
            }
            "clone" if matches!(ty, Ty::Tuple(_)) => {
                Some("copy each element: '(pair.0.clone(), pair.1.clone())'".to_owned())
            }
            "clone" => self
                .why_not_implied(ty, "Clonable")
                .or_else(|| self.how_to_clone(ty)),
            "hash" => self.why_not_implied(ty, "Hashable"),
            _ => None,
        };
        let why = why.or(match (instead, field) {
            (Some(Instead::Help(help)), _) => Some((*help).to_owned()),
            (None, Some(field)) => Some(format!("a field is read directly: '{field}'")),
            _ => None,
        });
        let error: &mut Diagnostic = self.error(Code::UnknownMember, name.span, message);
        error.help = why;
        error.fixes = fix.into_iter().collect();
        if let (Ty::Param { name: param, .. }, None) = (ty, error.fixes.first()) {
            let interface = match &name.text[..] {
                "clone" => "Clonable",
                "hash" => "Hashable",
                _ => "SomeInterface",
            };
            let name = param;
            error.help = Some(format!("write what '{name}' needs: '{name}: {interface}'"));
        }
    }

    fn has_member(&self, ty: &Ty, name: &str) -> bool {
        let found = self.find_member(ty, name);
        found.field.is_some() || !found.methods.is_empty()
    }

    // Constructors

    fn named(&self, name: &str, decl: Target, args: Vec<Ty>) -> Ty {
        let is_std = matches!(decl, Target::Std { .. });
        let mut prims = Prim::ALL.iter();
        match prims.find(|prim| is_std && prim.name() == name) {
            Some(prim) => Ty::Prim(*prim),
            None => Ty::Named {
                name: name.to_owned(),
                decl,
                args,
            },
        }
    }

    /// Reads `Name(args)`, where `Name` is a type.
    pub(crate) fn construct(&mut self, name: &str, decl: Target, call: Call<'a, '_>) -> Ty {
        let Call { span, args, .. } = call;
        let modifiers = self.declared_at(decl).map(|(decl, _)| &decl.modifiers[..]);
        if has_modifier(modifiers.unwrap_or_default(), ModifierKind::Abstract) {
            let message =
                format!("'{name}' is abstract: create an object of a class that extends it");
            self.error(Code::NotCallable, span, message);
        }
        let Some(mut signatures) = self.constructors(name, decl, span) else {
            self.unknown_call(args);
            let kind = self.declaration(decl).and_then(|(kind, _)| type_decl(kind));
            let count = kind.map_or(0, |decl| decl.type_params.len());
            return self.named(name, decl, vec![Ty::Unknown; count]);
        };
        if signatures.len() > 1 {
            return self.call_signatures(name, signatures, call);
        }
        let mut signature = signatures.remove(0);
        if !call.type_args.is_empty() {
            let (expected, found) = (signature.generics.len(), call.type_args.len());
            if expected == found {
                self.check_args(call.type_args);
                let types = call.type_args.iter();
                let types: Vec<Ty> = types.map(|ty| self.lower(ty, None)).collect();
                self.check_sizes(std::slice::from_ref(&signature), &types, call.type_args);
                signature.specialize(&types);
            } else {
                self.wrong_type_args(name, expected, found, span);
                signature.erase_generics();
                signature.is_generic = false;
            }
        }
        self.call_signature(&signature, call)
    }

    /// Checks the arguments of the constructor of a base class.
    pub(crate) fn check_constructor(
        &mut self,
        name: &str,
        decl: Target,
        class_args: &[Ty],
        args: &'a [Arg],
        span: Span,
    ) {
        let Some(mut signatures) = self.constructors(name, decl, span) else {
            self.unknown_call(args);
            return;
        };
        for signature in &mut signatures {
            if signature.generics.len() == class_args.len() {
                signature.specialize(class_args);
            } else {
                signature.erase_generics();
            }
            // The type is written, so its bounds are already checked.
            signature.bounds.clear();
            signature.is_generic = false;
        }
        let call = Call {
            span,
            type_args: &[],
            args,
            hint: None,
        };
        self.call_signatures(name, signatures, call);
    }

    /// Checks that a base class can be made without `super(...)`. `span` is its name.
    pub(crate) fn check_base(&mut self, name: &str, decl: Target, args: &[Ty], span: Span) {
        let Some((DeclKind::Class(class), _)) = self.declaration(decl) else {
            return;
        };
        let mut own = class.constructors().peekable();
        let is_missing = match own.peek() {
            None => class.header().any(|param| param.default.is_none()),
            Some(_) => {
                own.all(|(_, function)| function.params.iter().any(|param| param.default.is_none()))
            }
        };
        if is_missing {
            let message = format!("the base class '{name}' needs arguments");
            let error = self.error(Code::WrongArguments, span, message);
            error.help = Some("begin a constructor with 'super(...)'".to_owned());
            return;
        }
        self.check_constructor(name, decl, args, &[], span);
    }

    /// The constructors of a class, at least one. Reports a type that has none.
    fn constructors(&mut self, name: &str, decl: Target, span: Span) -> Option<Vec<Signature>> {
        let (kind, origin) = self.declaration(decl)?;
        let class = match kind {
            // A standard class without parentheses is created by its functions.
            DeclKind::Class(class)
                if origin.is_none()
                    || class.constructor.is_some()
                    || class.constructors().next().is_some() =>
            {
                class
            }
            _ => {
                let message = format!("'{name}' has no constructor");
                let functions = static_functions(kind);
                let error = self.error(Code::NotCallable, span, message);
                if !functions.is_empty() {
                    let functions: Vec<_> = functions
                        .iter()
                        .map(|f| format!("{name}.{f}(...)"))
                        .collect();
                    error.help = Some(format!("use {}", functions.join(" or ")));
                }
                return None;
            }
        };
        let param = |name: &Name, target, ty, has_default| Param {
            name: name.text.clone(),
            declaration: globalize(target, origin),
            ty: self.lower(ty, origin),
            is_wide: false,
            mode: Mode::Move,
            has_default,
        };
        let type_args = self.params(&class.type_params, origin);
        let signature = |function: Target, params: Vec<Param>| Signature {
            name: name.to_owned(),
            target: decl,
            function,
            params,
            result: self.named(name, decl, type_args.clone()),
            throws: None,
            lends: false,
            lends_changes: false,
            yields: false,
            is_async: false,
            is_constructor: true,
            sources: None,
            borrowed: Vec::new(),
            receiver: Mode::Read,
            needs_same_class: false,
            dispatch: None,
            generics: variables(&type_args),
            class_generics: 0,
            is_generic: !type_args.is_empty(),
            is_static: false,
            bounds: self.bounds(&class.type_params, origin, true),
            type_args: type_args.clone(),
        };
        let own: Vec<_> = class.constructors().collect();
        if own.is_empty() {
            let params = class.header().map(|item| {
                let target = Target::Field(item.name.span);
                param(&item.name, target, &item.ty, item.default.is_some())
            });
            return Some(vec![signature(decl, params.collect())]);
        }
        let is_inside = self.this.as_ref().and_then(|ty| self.nominal(ty));
        let is_inside = is_inside.is_some_and(|(this, _)| this == decl);
        let mut found = Vec::new();
        for (member, function) in own {
            if has_modifier(&member.modifiers, ModifierKind::Private) && !is_inside {
                continue;
            }
            let params = function.params.iter().map(|item| {
                let target = Target::Local(item.name.span);
                param(&item.name, target, &item.ty, item.default.is_some())
            });
            let target = globalize(Target::Method(function.name.span), origin);
            found.push(signature(target, params.collect()));
        }
        if found.is_empty() {
            let message = format!("the constructor of '{name}' is private");
            self.error(Code::PrivateMember, span, message);
            return None;
        }
        Some(found)
    }
}

/// The names of the static functions of a type.
fn static_functions(kind: &DeclKind) -> Vec<&str> {
    let members = type_decl(kind).map_or(&[][..], |decl| decl.members);
    let mut names: Vec<&str> = Vec::new();
    for member in members {
        if let DeclKind::Function(function) = &member.kind {
            let mut modifiers = member.modifiers.iter();
            let is_static = modifiers.any(|modifier| modifier.kind == ModifierKind::Static);
            if is_static && !names.contains(&&function.name.text[..]) {
                names.push(&function.name.text);
            }
        }
    }
    names
}

fn known(ty: Ty) -> Option<Ty> {
    let is_known = !matches!(ty, Ty::Unknown | Ty::Prim(Prim::Nothing));
    is_known.then_some(ty)
}

/// The result of `?.` can be absent. If the member is already optional, it stays `T?`.
fn wrap(ty: Ty, safe: bool) -> Ty {
    match (safe, &ty) {
        (true, Ty::Unknown | Ty::Option(_)) | (false, _) => ty,
        (true, _) => Ty::Option(Box::new(ty)),
    }
}
