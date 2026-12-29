//! Type parameters: their bounds, and the types they stand for in a call.

use std::iter;

use rob_ast::{Arg, Class, Decl, DeclKind, ExprKind, Function, Name, Type, TypeKind, TypeParam};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::call::{contains_unknown, Signature};
use crate::inherit::{is_extensible, writes};
use crate::instance::measure;
use crate::member::{substitute, type_decl};
use crate::operator::{has_float, is_literal_number};
use crate::relation::{same, Upcast};
use crate::thread::Between;
use crate::{globalize, Checker, Dispatch, GenericCall, Origin, Ty, Want};

/// Interfaces that a tuple or an optional value implements if its parts do.
const STRUCTURAL: [&str; 4] = ["Copy", "Clonable", "Equatable", "Hashable"];

/// Interfaces that a collection implements if its elements do.
/// The size of an array is an `Int`.
const MAX_SIZE: u64 = i32::MAX as u64;

const OF_COLLECTIONS: [&str; 3] = ["Clonable", "Equatable", "Hashable"];

/// Interfaces that a `data class` implements if its fields do.
pub(crate) const IMPLIED: [&str; 3] = ["Hashable", "Equatable", "Clonable"];

/// `ty: interface`
#[derive(Clone)]
pub(crate) struct Bound {
    pub ty: Ty,
    pub interface: Ty,
    /// Declared by a class, so it is also checked where the type is written.
    pub is_of_type: bool,
}

/// The types found so far for the parameters of a call.
#[derive(Default)]
struct Solution(Vec<Solved>);

#[derive(Clone)]
struct Solved {
    param: Target,
    ty: Ty,
    /// Another type cannot be used instead, even a supertype: `T` in `List<T>`.
    is_exact: bool,
}

impl Solution {
    fn get(&self, param: Target) -> Option<Ty> {
        let solved = self.0.iter().find(|solved| solved.param == param)?;
        Some(solved.ty.clone())
    }

    /// Uses the types of `self`, then those of `other`.
    fn or(&self, other: &Solution) -> Solution {
        let all = self.0.iter().chain(&other.0);
        let mut result = Solution::default();
        for solved in all {
            if result.get(solved.param).is_none() {
                result.0.push(solved.clone());
            }
        }
        result
    }
}

impl<'a> Checker<'a> {
    // Bounds

    /// The type parameter that `name` declares or refers to.
    fn type_param(&self, name: &Name, origin: Origin) -> Ty {
        let targets = match origin {
            Some(file) => &rob_resolve::std_resolved()[file].targets,
            None => &self.resolved.targets,
        };
        let target = match targets.get(&name.span) {
            Some(target @ Target::TypeParam(_)) => *target,
            _ => Target::TypeParam(name.span),
        };
        Ty::Param {
            name: name.text.clone(),
            decl: globalize(target, origin),
        }
    }

    pub(crate) fn params(&self, params: &[TypeParam], origin: Origin) -> Vec<Ty> {
        let params = params.iter();
        params.map(|p| self.type_param(&p.name, origin)).collect()
    }

    pub(crate) fn bounds(
        &self,
        params: &[TypeParam],
        origin: Origin,
        is_of_type: bool,
    ) -> Vec<Bound> {
        let mut bounds = Vec::new();
        for param in params {
            for interface in &param.bounds {
                bounds.push(Bound {
                    ty: self.type_param(&param.name, origin),
                    interface: self.lower(interface, origin),
                    is_of_type,
                });
            }
        }
        bounds
    }

    /// The bounds of the type parameters of a function, and its `where` clause.
    pub(crate) fn function_bounds(&self, function: &Function, origin: Origin) -> Vec<Bound> {
        let mut bounds = self.bounds(&function.type_params, origin, false);
        bounds.extend(self.bounds(&function.bounds, origin, false));
        bounds
    }

    /// What the current code knows about a type parameter.
    pub(crate) fn interfaces_of(&self, param: Target) -> Vec<Ty> {
        let is_it = |bound: &&Bound| matches!(bound.ty, Ty::Param { decl, .. } if decl == param);
        let bounds = self.bounds.iter().filter(is_it);
        bounds.map(|bound| bound.interface.clone()).collect()
    }

    /// Whether `ty` can replace a type parameter that has this bound.
    pub(crate) fn satisfies(&self, ty: &Ty, interface: &Ty) -> bool {
        let Ty::Named { name, decl, args } = interface else {
            return true; // not known
        };
        let is_std = matches!(decl, Target::Std { .. });
        if is_std && name == "Any" {
            return true;
        }
        if self.can_vary(ty) && self.needs_known_class(ty, *decl) {
            return false;
        }
        let is_structural = is_std && STRUCTURAL.contains(&&name[..]);
        match ty {
            Ty::Unknown | Ty::Prim(crate::Prim::Nothing) => true,
            _ if is_std && name == "Sendable" => self.stays(ty, Between::Given).is_none(),
            _ if is_std && name == "Primitive" => self.is_primitive(ty),
            Ty::Size(_) => is_std && name == "Size",
            Ty::Tuple(items) => {
                is_structural && items.iter().all(|ty| self.satisfies(ty, interface))
            }
            Ty::Option(inner) => is_structural && self.satisfies(inner, interface),
            // Copies the handle, not the object.
            Ty::Shared(_) | Ty::Weak(_) if is_std && name == "Clonable" => true,
            Ty::Shared(inner) if name != "Copy" || !is_std => {
                self.only_reads(*decl) && self.satisfies(inner, interface)
            }
            Ty::Shared(_) | Ty::Weak(_) | Ty::Function { .. } => false,
            Ty::Named { args, .. }
                if is_std
                    && OF_COLLECTIONS.contains(&&name[..])
                    && ty.is_std(&["List", "Map", "Set", "Queue", "Array"]) =>
            {
                // Only a list has an order that is worth a hash.
                (name != "Hashable" || ty.is_std(&["List", "Array"]))
                    && args
                        .iter()
                        .all(|ty| self.is_size(ty) || self.satisfies(ty, interface))
            }
            Ty::Named { .. } | Ty::Param { .. } | Ty::Prim(_) => match self.upcast(ty, *decl) {
                Upcast::Yes(found) => {
                    found.len() != args.len() || found.iter().zip(args).all(|(a, b)| same(a, b))
                }
                Upcast::Unknown => true,
                Upcast::No => is_std && self.has_implied(ty, name),
            },
        }
    }

    fn data_class(&self, ty: &Ty) -> Option<(&'a Decl, &'a Class)> {
        let Ty::Named { decl, .. } = ty else {
            return None;
        };
        let (found, _) = self.declared_at(*decl)?;
        match &found.kind {
            DeclKind::Class(class) if class.is_data && !is_extensible(found) => {
                Some((found, class))
            }
            _ => None,
        }
    }

    /// Why a `data class` does not get this interface.
    pub(crate) fn why_not_implied(&self, ty: &Ty, interface: &str) -> Option<String> {
        let (found, class) = self.data_class(ty)?;
        if !IMPLIED.contains(&interface) {
            return None;
        }
        if interface == "Hashable" && writes(class, "equals") && !writes(class, "hash") {
            return Some("it writes 'equals', so add 'fun hash(): Long'".to_owned());
        }
        if interface == "Clonable" && self.declares(ty, "Droppable") {
            return Some("it is 'Droppable', so it must write 'clone' itself".to_owned());
        }
        let mut fields = self.all_instance_fields(found, ty).into_iter();
        let (field, _) = fields.find(|(field, _)| !self.has_interface(field, interface))?;
        Some(format!(
            "it has a field of type '{field}', which is not '{interface}'"
        ))
    }

    /// What to write to copy an object of a class or an enum of the project.
    pub(crate) fn how_to_clone(&self, ty: &Ty) -> Option<String> {
        let Ty::Named { decl, .. } = ty else {
            return None;
        };
        if matches!(decl, Target::Std { .. }) {
            return None;
        }
        let (word, name, has_supertypes) = match &self.declared_at(*decl)?.0.kind {
            DeclKind::Class(class) => ("class", &class.name, !class.supertypes.is_empty()),
            DeclKind::Enum(item) => ("enum", &item.name, !item.supertypes.is_empty()),
            _ => return None,
        };
        let others = if has_supertypes { "..., " } else { "" };
        let name = &name.text;
        Some(format!("declare it '{word} {name} : {others}Clonable'"))
    }

    /// Whether the compiler calls `drop` on this object, or on the one behind its handle.
    pub(crate) fn is_droppable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Shared(inner) => self.is_droppable(inner),
            _ => self.has_interface(ty, "Droppable"),
        }
    }

    /// Whether `ty` is a `data class` that gets this interface from its fields.
    pub(crate) fn has_implied(&self, ty: &Ty, interface: &str) -> bool {
        let Some((found, class)) = self.data_class(ty) else {
            return false;
        };
        match interface {
            "Hashable" if writes(class, "hash") => return self.has_implied(ty, "Equatable"),
            // This `equals` can ignore some fields, but the `hash` of the compiler reads them all.
            "Hashable" if writes(class, "equals") => return false,
            "Equatable" if writes(class, "equals") => return true,
            "Clonable" if writes(class, "clone") => return true,
            // The copy would close the same thing.
            "Clonable" if self.declares(ty, "Droppable") => return false,
            "Hashable" | "Equatable" | "Clonable" => {}
            _ => return false,
        }
        // `data class Tree(children: List<Tree>)`: it is for the other fields to decide.
        // `data class A<T>(next: A<List<T>>?)` has no end, and is refused at its declaration.
        let is_asked = |(known, name): &(Ty, String)| {
            let grows = || match (known, ty) {
                (
                    Ty::Named {
                        decl: known_decl, ..
                    },
                    Ty::Named { decl, .. },
                ) => known_decl == decl && measure(known).0 < measure(ty).0,
                _ => false,
            };
            name == interface && (known == ty || grows())
        };
        if self.implied.borrow().iter().any(is_asked) {
            return true;
        }
        let step = (ty.clone(), interface.to_owned());
        self.implied.borrow_mut().push(step);
        let fields = self.all_instance_fields(found, ty);
        let has_all = fields
            .iter()
            .all(|(ty, _)| self.has_interface(ty, interface));
        self.implied.borrow_mut().pop();
        has_all
    }

    /// The methods of an interface, with those that it inherits. A class has none here.
    fn interface_methods(&self, interface: Target) -> impl Iterator<Item = &'a Function> {
        let all = iter::once(interface).chain(self.ancestors(interface));
        let mut found = Vec::new();
        for target in all {
            if let Some(DeclKind::Interface(item)) = self.declared_at(target).map(|(d, _)| &d.kind)
            {
                found.extend(item.members.iter().filter_map(|member| match &member.kind {
                    DeclKind::Function(function) => Some(function),
                    _ => None,
                }));
            }
        }
        found.into_iter()
    }

    /// Whether the methods of an interface leave the object as it is. The others are not for a
    /// `shared` object.
    fn only_reads(&self, interface: Target) -> bool {
        self.interface_methods(interface)
            .all(|function| function.receiver == rob_ast::Mode::Read)
    }

    /// Whether an interface has something that an object of an unknown class cannot do: be copied
    /// without its owner, or work with another object of the same class.
    fn needs_known_class(&self, ty: &Ty, interface: Target) -> bool {
        let copy = rob_resolve::std_type("Copy").unwrap();
        interface == copy
            || self.ancestors(interface).contains(&copy)
            || self.interface_methods(interface).any(|function| {
                let methods = self.find_member(ty, &function.name.text).methods;
                methods.first().is_some_and(|method| {
                    method.signature.dispatch == Some(Dispatch::Virtual)
                        && method.signature.needs_same_class
                })
            })
    }

    /// Whether `ty` implements this interface of the standard library.
    pub(crate) fn has_interface(&self, ty: &Ty, name: &str) -> bool {
        std_interface(name).is_some_and(|interface| self.satisfies(ty, &interface))
    }

    /// Like `check_bound`, for an interface of the standard library.
    pub(crate) fn check_std_bound(&mut self, ty: &Ty, name: &str, needed_by: &str, span: Span) {
        if let Some(interface) = std_interface(name) {
            self.check_bound(ty, &interface, needed_by, span);
        }
    }

    fn check_bound(&mut self, ty: &Ty, interface: &Ty, needed_by: &str, span: Span) {
        if self.satisfies(ty, interface) {
            return;
        }
        let message = format!("'{ty}' does not implement '{interface}', needed by '{needed_by}'");
        let help = match ty {
            _ if interface.is_std(&["Primitive"]) => {
                Some("only numbers, 'Bool' and 'Char' do: use a 'Mutex' for the others".to_owned())
            }
            _ if interface.is_std(&["Sendable"]) => {
                let stays = self.stays(ty, Between::Given);
                stays.map(|stays| format!("{}: {}", stays.reason, stays.help))
            }
            Ty::Param { name, .. } => Some(format!("declare '{name}: {interface}'")),
            Ty::Named {
                decl: Target::Type(_),
                ..
            } => {
                let name = interface.to_string();
                let why = self.why_not_implied(ty, &name);
                Some(why.unwrap_or(format!("add ': {name}' to the declaration of '{ty}'")))
            }
            _ if interface.is_std(&["Size"]) => Some("write a number: 'Array<Int, 8>'".to_owned()),
            _ => None,
        };
        self.error(Code::UnsatisfiedBound, span, message).help = help;
    }

    /// Checks that a type can be thrown.
    pub(crate) fn check_error(&mut self, ty: &Ty, needed_by: &str, span: Span) {
        if let Some(interface) = std_interface("Error") {
            self.check_bound(ty, &interface, needed_by, span);
        }
    }

    /// Checks the type arguments in a written type.
    pub(crate) fn check_type(&mut self, ty: &Type) {
        match &ty.kind {
            TypeKind::Named { args, .. } => {
                let lowered = self.lower(ty, None);
                if self.is_size(&lowered) {
                    return self.wrong_size(&lowered, ty.span);
                }
                self.check_args(args);
                self.check_type_args(ty, args);
            }
            TypeKind::Function {
                params,
                result,
                throws,
            } => {
                params.iter().for_each(|(_, ty)| self.check_type(ty));
                self.check_type(result);
                if let Some(throws) = throws {
                    self.check_type(throws);
                    let ty = self.lower(throws, None);
                    self.check_error(&ty, "throws", throws.span);
                }
            }
            TypeKind::Tuple(items) => items.iter().for_each(|ty| self.check_type(ty)),
            TypeKind::Size(size) => self.wrong_size(&Ty::Size(*size), ty.span),
            TypeKind::Inferred => {}
            TypeKind::Optional(inner)
            | TypeKind::Shared(inner)
            | TypeKind::Weak(inner)
            | TypeKind::View { inner, .. } => self.check_type(inner),
        }
    }

    /// Checks written type arguments, which can be sizes.
    pub(crate) fn check_args(&mut self, args: &[Type]) {
        for arg in args {
            let ty = self.lower(arg, None);
            match ty {
                Ty::Size(size) if size > MAX_SIZE => {
                    let message = format!("an array has at most {MAX_SIZE} elements");
                    self.error(Code::LiteralOutOfRange, arg.span, message);
                }
                ty if self.is_size(&ty) => {}
                _ => self.check_type(arg),
            }
        }
    }

    /// Whether this is the size of an array: a number, or a type parameter for one.
    pub(crate) fn is_size(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Size(_) => true,
            Ty::Param { decl, .. } => {
                let mut interfaces = self.interfaces_of(*decl).into_iter();
                interfaces.any(|interface| interface.is_std(&["Size"]))
            }
            _ => false,
        }
    }

    /// Checks that the type parameters of a call that receive a size are for one.
    pub(crate) fn check_sizes(&mut self, signatures: &[Signature], types: &[Ty], written: &[Type]) {
        for (index, ty) in types.iter().enumerate() {
            let wants_size = signatures.iter().any(|signature| {
                let own = signature.generics.get(index);
                let mut bounds = signature.bounds.iter();
                bounds.any(|bound| {
                    let is_own = matches!(&bound.ty, Ty::Param { decl, .. }
                        if own.is_some_and(|(_, own)| own == decl));
                    is_own && bound.interface.is_std(&["Size"])
                })
            });
            if !wants_size && self.is_size(ty) {
                self.wrong_size(ty, written[index].span);
            }
        }
    }

    /// Reports a size where only a type is possible.
    pub(crate) fn wrong_size(&mut self, ty: &Ty, span: Span) {
        let message = format!("'{ty}' is the size of an array, not a type");
        self.error(Code::WrongArguments, span, message);
    }

    fn check_type_args(&mut self, ty: &Type, args: &[Type]) {
        let TypeKind::Named { path, .. } = &ty.kind else {
            return;
        };
        let Some(name) = path.last() else {
            return;
        };
        let Some(target) = self.resolved.targets.get(&name.span) else {
            return;
        };
        let Some((kind, origin)) = self.declaration(*target) else {
            return;
        };
        let Some(decl) = type_decl(kind) else {
            return;
        };
        let expected = decl.type_params.len();
        // `Task<Int>` throws nothing.
        let is_short_task = args.len() == 1 && self.lower(ty, None).is_std(&["Task"]);
        if expected != args.len() && !is_short_task {
            return self.wrong_type_args(&name.text, expected, args.len(), name.span);
        }
        if args.is_empty() {
            return;
        }
        let types: Vec<Ty> = args.iter().map(|arg| self.lower(arg, None)).collect();
        for (i, param) in decl.type_params.iter().enumerate().take(args.len()) {
            let mut bounds = param.bounds.iter();
            let wants_size = bounds.any(|bound| self.lower(bound, origin).is_std(&["Size"]));
            if !wants_size && self.is_size(&types[i]) {
                self.wrong_size(&types[i], args[i].span);
            }
            for interface in &param.bounds {
                let interface = self.lower(interface, origin);
                let interface = substitute(&interface, decl.type_params, origin, &types);
                self.check_bound(&types[i], &interface, &name.text, args[i].span);
            }
        }
        let lowered = self.lower(ty, None);
        self.written.push((ty.span, lowered));
    }

    pub(crate) fn wrong_type_args(
        &mut self,
        name: &str,
        expected: usize,
        found: usize,
        span: Span,
    ) {
        let plural = if expected == 1 { "" } else { "s" };
        let message = format!("'{name}' has {expected} type parameter{plural}, found {found}");
        self.error(Code::WrongArguments, span, message);
    }

    // Calls

    /// Calls a signature whose type parameters are not written. `known` has the types of the
    /// arguments that are already read.
    pub(crate) fn call_generic(
        &mut self,
        signature: &Signature,
        bound: &[usize],
        span: Span,
        args: &'a [Arg],
        known: Option<Vec<Ty>>,
        hint: Option<&Ty>,
    ) -> Ty {
        let is_var = |ty: &Ty| signature.mentions_generics(ty);
        // A loop expects a collection, and this function gives its elements one by one.
        let hint = match hint {
            Some(Ty::Named { args, .. }) if signature.yields => args.first(),
            _ => hint,
        };
        // What the code around expects.
        let mut expected = Solution::default();
        if let Some(hint) = hint {
            self.unify(signature, &signature.result, hint, true, &mut expected);
        }

        // The literal numbers last, because they can take the type of the others.
        let order = |arg: &Arg| match &arg.value.kind {
            _ if is_literal_number(&arg.value) => 3 - usize::from(has_float(&arg.value)),
            ExprKind::Lambda { .. } => 1,
            _ => 0,
        };
        let mut found = Solution::default();
        let mut types = known
            .clone()
            .unwrap_or_else(|| vec![Ty::Unknown; args.len()]);
        // The written types of a lambda say more than its body, and than `Some(3)`.
        for (arg, index) in args.iter().zip(bound) {
            let param = &signature.params[*index].ty;
            if let (ExprKind::Lambda { params, .. }, Ty::Function { params: to, .. }) =
                (&arg.value.kind, param)
            {
                for (written, param) in params.iter().zip(to) {
                    let written = self.lower(&written.ty, None);
                    self.unify(signature, param, &written, false, &mut found);
                }
            }
        }
        for step in 0..=3 {
            for (i, arg) in args.iter().enumerate() {
                if order(arg) != step {
                    continue;
                }
                let param = &signature.params[bound[i]].ty;
                if known.is_none() || is_literal_number(&arg.value) {
                    // `None` alone does not say what the next arguments are.
                    let clear = found.0.iter().filter(|solved| solved.ty != Ty::none());
                    let guess = Solution(clear.cloned().collect());
                    let guess = self.apply(signature, param, &guess.or(&expected));
                    types[i] = self.infer(&arg.value, Some(&guess));
                }
                self.unify(signature, param, &types[i], true, &mut found);
            }
        }

        let fits = |solution: &Solution| {
            let mut args = bound.iter().zip(&types);
            args.all(|(index, ty)| {
                let param = self.apply(signature, &signature.params[*index].ty, solution);
                self.is_assignable(ty, &param)
            }) && signature.bounds.iter().all(|bound| {
                let ty = self.apply(signature, &bound.ty, solution);
                self.satisfies(&ty, &self.apply(signature, &bound.interface, solution))
            })
        };
        let from_args = found.or(&expected);
        let from_hint = expected.or(&found);
        // `x: Int? = first(ints)`: a more precise result is always accepted.
        let is_param = matches!(signature.result, Ty::Param { .. });
        let is_from_args = is_param
            || !fits(&from_hint) && {
                let result = self.apply(signature, &signature.result, &from_args);
                fits(&from_args) && hint.is_none_or(|hint| self.is_assignable(&result, hint))
            };
        let solution = if is_from_args { from_args } else { from_hint };

        for ((arg, index), ty) in args.iter().zip(bound).zip(&types) {
            let param = &signature.params[*index].ty;
            let wanted = self.apply(signature, param, &solution);
            if is_literal_number(&arg.value) && !self.is_assignable(ty, &wanted) {
                // It was read with the type of another argument, which is the wrong one.
                self.expr(&arg.value, Want::Type(&wanted));
            } else {
                self.expect_type(&arg.value, ty, &wanted);
                self.check_changed(arg, &wanted, signature.params[*index].is_wide);
            }
        }
        let is_unclear = types.iter().any(contains_unknown) || hint.is_some_and(contains_unknown);
        for (name, decl) in &signature.generics {
            let is_missing = match solution.get(*decl) {
                None => true,
                Some(ty) => ty == Ty::none(),
            };
            if is_missing && !is_unclear {
                let message = format!("the type '{name}' of '{}' is not known", signature.name);
                let error = self.error(Code::UnknownTypeArgument, span, message);
                error.help = Some(match signature.is_static {
                    true => "put the result in a variable, whose type is written".to_owned(),
                    false => format!("write it: '{}<...>(...)'", signature.name),
                });
                break;
            }
        }
        let is_expected = |ty: &Ty| match ty {
            Ty::Param { decl, .. } => !is_from_args && expected.get(*decl).is_some(),
            _ => !is_var(ty),
        };
        for bound in &signature.bounds {
            // Already reported where the type is written.
            if !(bound.is_of_type && is_expected(&bound.ty)) {
                let ty = self.apply(signature, &bound.ty, &solution);
                let interface = self.apply(signature, &bound.interface, &solution);
                self.check_bound(&ty, &interface, &signature.name, span);
            }
        }
        if let Some(throws) = &signature.throws {
            let throws = self.apply(signature, throws, &solution);
            match throws {
                Ty::NOTHING => self.throwing.remove(&span),
                throws => self.throwing.insert(span, throws),
            };
        }
        let type_args = signature.type_args.iter();
        let type_args = type_args.map(|ty| self.apply(signature, ty, &solution));
        let type_args = type_args.collect();
        self.record_generic_call(signature, type_args, span);
        self.apply(signature, &signature.result, &solution)
    }

    /// Checks the bounds of a signature whose types are all known.
    pub(crate) fn check_known_bounds(&mut self, signature: &Signature, span: Span) {
        for bound in &signature.bounds {
            self.check_bound(&bound.ty, &bound.interface, &signature.name, span);
        }
        if signature.is_generic {
            self.record_generic_call(signature, signature.type_args.clone(), span);
        }
    }

    fn record_generic_call(&mut self, signature: &Signature, args: Vec<Ty>, span: Span) {
        let function = signature.target;
        let call = GenericCall {
            function,
            args,
            receiver: None,
        };
        self.generic_calls.insert(span, call);
    }

    /// Replaces the type parameters of a call. Those without a type become unknown.
    fn apply(&self, signature: &Signature, ty: &Ty, solution: &Solution) -> Ty {
        ty.replace(&|decl| {
            let is_var = signature.generics.iter().any(|(_, var)| *var == decl);
            is_var.then(|| solution.get(decl).unwrap_or(Ty::Unknown))
        })
    }

    /// Like `unify`, for an error, where `Nothing` is a type like any other: it cannot throw.
    fn unify_error(&self, signature: &Signature, param: &Ty, found: &Ty, solution: &mut Solution) {
        match param {
            Ty::Param { decl, .. }
                if *found == Ty::NOTHING && signature.mentions_generics(param) =>
            {
                self.solve(*decl, found, false, solution);
            }
            _ => self.unify(signature, param, found, false, solution),
        }
    }

    /// Finds the type parameters of `signature` that make `param` the type `found`.
    /// `is_loose` says that `param` can also be a supertype of `found`.
    fn unify(
        &self,
        signature: &Signature,
        param: &Ty,
        found: &Ty,
        is_loose: bool,
        solution: &mut Solution,
    ) {
        if !signature.mentions_generics(param) {
            return;
        }
        let all = |a: &[Ty], b: &[Ty], is_loose, solution: &mut Solution| {
            for (a, b) in a.iter().zip(b) {
                self.unify(signature, a, b, is_loose, solution);
            }
        };
        match (param, found) {
            (_, Ty::Unknown | Ty::Prim(crate::Prim::Nothing)) => {}
            (Ty::Param { decl, .. }, _) => self.solve(*decl, found, is_loose, solution),
            (Ty::Option(param), Ty::Option(found)) => {
                self.unify(signature, param, found, is_loose, solution);
            }
            (Ty::Option(param), _) => self.unify(signature, param, found, is_loose, solution),
            (_, Ty::Option(found)) => self.unify(signature, param, found, is_loose, solution),
            (Ty::Shared(param), Ty::Shared(found)) | (Ty::Weak(param), Ty::Weak(found)) => {
                self.unify(signature, param, found, is_loose, solution);
            }
            (_, Ty::Shared(found)) => self.unify(signature, param, found, is_loose, solution),
            (Ty::Tuple(a), Ty::Tuple(b)) => all(a, b, is_loose, solution),
            (
                Ty::Function {
                    params,
                    result,
                    throws,
                    ..
                },
                Ty::Function {
                    params: found,
                    result: found_result,
                    throws: found_throws,
                    ..
                },
            ) => {
                self.unify_error(signature, throws, found_throws, solution);
                all(params, found, false, solution);
                self.unify(signature, result, found_result, is_loose, solution);
            }
            (Ty::Named { decl, args, .. }, _) => {
                if let Upcast::Yes(found) = self.upcast(found, *decl) {
                    all(args, &found, false, solution);
                    if let (true, [_, error], [_, found]) =
                        (param.is_std(&["Task"]), &args[..], &found[..])
                    {
                        self.unify_error(signature, error, found, solution);
                    }
                } else if let Ty::Named {
                    decl, args: found, ..
                } = found
                {
                    if let Upcast::Yes(args) = self.upcast(param, *decl) {
                        all(&args, found, false, solution);
                    }
                }
            }
            _ => {}
        }
    }

    fn solve(&self, param: Target, ty: &Ty, is_loose: bool, solution: &mut Solution) {
        let known = solution.0.iter_mut().find(|solved| solved.param == param);
        let Some(known) = known else {
            solution.0.push(Solved {
                param,
                ty: ty.clone(),
                is_exact: !is_loose,
            });
            return;
        };
        if contains_unknown(&known.ty) && same(&known.ty, ty) {
            known.ty = ty.clone();
            known.is_exact |= !is_loose;
        } else if known.is_exact || contains_unknown(ty) {
            // The arguments are checked against it later.
        } else if !is_loose {
            known.ty = ty.clone();
            known.is_exact = true;
        } else if let Some(common) = self.common(&known.ty, ty) {
            known.ty = common;
        }
    }
}

pub(crate) fn std_interface(name: &str) -> Option<Ty> {
    Some(Ty::Named {
        name: name.to_owned(),
        decl: rob_resolve::std_type(name)?,
        args: Vec::new(),
    })
}
