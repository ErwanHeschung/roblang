//! Calls to functions, constructors of variants, and overloads.

use rob_ast::{Arg, DeclKind, Expr, ExprKind, Function, Mode, ModifierKind, Type, Variant};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::generic::Bound;
use crate::member::has_modifier;
use crate::operator::{is_literal_number, literal_fits};
use crate::relation::same;
use crate::{globalize, Checker, Dispatch, Lenders, Origin, Passing, Source, Ty, Want};

pub(crate) struct Param {
    pub name: String,
    pub declaration: Target,
    pub ty: Ty,
    /// Its objects can have several classes, whatever the type parameters are.
    pub is_wide: bool,
    pub mode: Mode,
    pub has_default: bool,
}

pub(crate) struct Signature {
    pub name: String,
    pub target: Target,
    /// The method itself, if `target` is its class.
    pub function: Target,
    pub is_constructor: bool,
    pub params: Vec<Param>,
    pub result: Ty,
    /// The error that the call can throw.
    pub throws: Option<Ty>,
    /// The result is a `view`.
    pub lends: bool,
    /// The result is a `mut view`.
    pub lends_changes: bool,
    /// `result` is what each turn of a loop receives.
    pub yields: bool,
    pub is_async: bool,
    /// The names in `view(a, b) T`.
    /// `None` if the signature does not name its sources.
    pub sources: Option<Lenders>,
    /// The parameters that a view can come from.
    pub borrowed: Vec<usize>,
    /// `Mode::Mut` for a `mut fun`.
    pub receiver: Mode,
    /// It is written with `This`, for something else than its whole result.
    pub needs_same_class: bool,
    /// For a method of an object.
    pub dispatch: Option<Dispatch>,
    /// The type parameters to find for each call. Those of a method come first, then those of
    /// its class if it is static.
    pub generics: Vec<(String, Target)>,
    /// How many of `generics` belong to the class.
    pub class_generics: usize,
    pub is_generic: bool,
    /// Called on the name of a type.
    pub is_static: bool,
    pub bounds: Vec<Bound>,
    /// The arguments of the class, then those of the method.
    pub type_args: Vec<Ty>,
}

impl Signature {
    /// What the returned view can come from. Without names, a method lends a part of its object.
    pub(crate) fn lenders(&self, has_this: bool) -> Lenders {
        match &self.sources {
            Some(sources) => sources.clone(),
            None if has_this => Lenders {
                this: true,
                params: Vec::new(),
            },
            None => Lenders {
                this: false,
                params: self.borrowed.clone(),
            },
        }
    }

    pub(crate) fn mentions_generics(&self, ty: &Ty) -> bool {
        let is_var = |decl| self.generics.iter().any(|(_, var)| *var == decl);
        ty.erase(&is_var) != *ty
    }

    fn erased(&self, ty: &Ty) -> Ty {
        ty.erase(&|decl| self.generics.iter().any(|(_, var)| *var == decl))
    }

    /// Makes the type parameters of a call unknown.
    pub(crate) fn erase_generics(&mut self) {
        let generics = std::mem::take(&mut self.generics);
        self.map(&|ty| ty.erase(&|decl| generics.iter().any(|(_, var)| *var == decl)));
    }

    /// `Array.of(a, b)` gives an `Array<T, 2>`: the result already says what `N` is.
    pub(crate) fn fix_sizes(&mut self, class: Target, params: &[Ty]) {
        let sizes: Vec<(Target, Ty)> = match &self.result {
            Ty::Named { decl, args, .. } if *decl == class => params
                .iter()
                .zip(args)
                .filter_map(|(param, arg)| match (param, arg) {
                    (Ty::Param { decl, .. }, Ty::Size(_)) => Some((*decl, arg.clone())),
                    _ => None,
                })
                .collect(),
            _ => return,
        };
        let find = |param: Target| sizes.iter().find(|(decl, _)| *decl == param);
        self.generics.retain(|(_, var)| find(*var).is_none());
        self.class_generics -= sizes.len();
        self.map(&|ty| ty.replace(&|decl| find(decl).map(|(_, size)| size.clone())));
    }

    /// Gives the first type parameters their written types.
    pub(crate) fn specialize(&mut self, args: &[Ty]) {
        let vars: Vec<_> = self.generics.drain(..args.len()).collect();
        self.map(&|ty| {
            ty.replace(&|decl| {
                let index = vars.iter().position(|(_, var)| *var == decl)?;
                Some(args[index].clone())
            })
        });
    }

    /// The parameter of each argument, or what is wrong.
    pub(crate) fn bind(&self, args: &[Arg]) -> Result<Vec<usize>, String> {
        let count = self.params.len();
        let mut bound = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let index = match &arg.name {
                None if i < count => i,
                None => {
                    let plural = if count == 1 { "" } else { "s" };
                    let found = args.len();
                    return Err(format!("expected {count} argument{plural}, found {found}"));
                }
                Some(name) => {
                    let mut params = self.params.iter();
                    match params.position(|param| param.name == name.text) {
                        Some(index) => index,
                        None => return Err(format!("there is no parameter '{}'", name.text)),
                    }
                }
            };
            if bound.contains(&index) {
                let name = &self.params[index].name;
                return Err(format!("the parameter '{name}' has two values"));
            }
            bound.push(index);
        }
        for (i, param) in self.params.iter().enumerate() {
            if !param.has_default && !bound.contains(&i) {
                return Err(format!("the argument '{}' is missing", param.name));
            }
        }
        Ok(bound)
    }

    /// Changes each type.
    pub(crate) fn map(&mut self, change: &impl Fn(Ty) -> Ty) {
        for param in &mut self.params {
            param.ty = change(param.ty.clone());
        }
        self.result = change(self.result.clone());
        self.throws = self.throws.take().map(change);
        for bound in &mut self.bounds {
            bound.ty = change(bound.ty.clone());
            bound.interface = change(bound.interface.clone());
        }
        for ty in &mut self.type_args {
            *ty = change(ty.clone());
        }
    }

    pub(crate) fn has_same_params(&self, other: &Signature) -> bool {
        let mut pairs = self.params.iter().zip(&other.params);
        self.params.len() == other.params.len()
            && pairs.all(|(a, b)| same(&self.erased(&a.ty), &other.erased(&b.ty)))
    }

    /// Whether the signature says `This`. A result of this type is always right.
    pub(crate) fn names_this(&self) -> bool {
        fn is_inside(ty: &Ty) -> bool {
            match ty {
                Ty::Option(inner) => is_inside(inner),
                Ty::Tuple(items) => items.iter().any(is_inside),
                Ty::Param { .. } => false,
                ty => names_this(ty),
            }
        }
        self.params.iter().any(|param| names_this(&param.ty)) || is_inside(&self.result)
    }

    fn show(&self) -> String {
        let params = self.params.iter();
        let params: Vec<_> = params.map(|p| format!("{}: {}", p.name, p.ty)).collect();
        format!("({})", params.join(", "))
    }
}

fn names_this(ty: &Ty) -> bool {
    ty.erase(&|param| param == Target::SelfType) != *ty
}

/// The type parameters to find.
pub(crate) fn variables(params: &[Ty]) -> Vec<(String, Target)> {
    let variable = |ty: &Ty| match ty {
        Ty::Param { name, decl } => Some((name.clone(), *decl)),
        _ => None,
    };
    params.iter().filter_map(variable).collect()
}

/// What is written in a call, and the type that the code around expects.
#[derive(Clone, Copy)]
pub(crate) struct Call<'a, 'c> {
    pub span: Span,
    pub type_args: &'c [Type],
    pub args: &'a [Arg],
    pub hint: Option<&'c Ty>,
}

impl<'a> Checker<'a> {
    pub(crate) fn call(
        &mut self,
        callee: &'a Expr,
        type_args: &[Type],
        args: &'a [Arg],
        hint: Option<&Ty>,
    ) -> Ty {
        let name_span = match &callee.kind {
            ExprKind::Ident(_) => callee.span,
            ExprKind::Member { object, name, safe } => {
                if let Some(ty) = self.variant(name.span, args, hint) {
                    return ty;
                }
                return self.call_member(object, name, *safe, type_args, args, hint);
            }
            ExprKind::This | ExprKind::Super => return self.call_constructor(callee, args),
            _ => {
                let ty = self.expr(callee, Want::Any);
                return self.call_value(&ty, callee.span, args);
            }
        };
        if let Some(ty) = self.variant(name_span, args, hint) {
            return ty;
        }
        let ExprKind::Ident(name) = &callee.kind else {
            return Ty::Unknown;
        };
        let target = self.resolved.targets.get(&name_span).copied();
        // An import can give another name to a function or a type.
        let resolved = self.resolved;
        let declared = target.and_then(|target| resolved.name(target));
        let name = declared.unwrap_or(name);
        let call = Call {
            span: name_span,
            type_args,
            args,
            hint,
        };
        match target {
            Some(Target::Local(_) | Target::Field(_) | Target::Constant(_)) => {
                let ty = self.expr(callee, Want::Any);
                self.call_value(&ty, callee.span, args)
            }
            Some(Target::Function(_)) => {
                // A private overload only exists in its file.
                let files = &self.resolved.files;
                let here = files.index(name_span.start);
                let functions = self.file.declarations.iter().filter(|decl| {
                    !has_modifier(&decl.modifiers, ModifierKind::Private)
                        || files.index(decl.span.start) == here
                });
                self.call_function(name, functions.map(|decl| &decl.kind), None, call)
            }
            Some(Target::Method(_)) => self.call_own_method(name, call),
            Some(decl @ (Target::Type(_) | Target::Std { .. })) => match self.declaration(decl) {
                Some((DeclKind::Function(_), Some(file))) => {
                    let functions = &rob_std::files()[file].file.declarations;
                    let kinds = functions.iter().map(|decl| &decl.kind);
                    let ty = self.call_function(name, kinds, Some(file), call);
                    match name == "spawn" {
                        true => self.task(ty, args),
                        false => ty,
                    }
                }
                Some(_) => self.construct(name, decl, call),
                // Inherited from a standard interface.
                None => self.call_own_method(name, call),
            },
            _ => self.unknown_call(args),
        }
    }

    /// Reads the arguments of a call that cannot be checked yet.
    pub(crate) fn unknown_call(&mut self, args: &'a [Arg]) -> Ty {
        for arg in args {
            self.expr(&arg.value, Want::Any);
        }
        Ty::Unknown
    }

    /// Calls a value, such as a lambda.
    pub(crate) fn call_value(&mut self, ty: &Ty, span: Span, args: &'a [Arg]) -> Ty {
        let (modes, params, result, lends, throws) = match ty {
            Ty::Function {
                modes,
                params,
                result,
                lends,
                throws,
            } => (modes, params, result, *lends, throws),
            Ty::Unknown => return self.unknown_call(args),
            _ => {
                let message = format!("'{ty}' is not a function");
                self.error(Code::NotCallable, span, message);
                return self.unknown_call(args);
            }
        };
        if params.len() != args.len() {
            let (expected, found) = (params.len(), args.len());
            let message = format!("expected {expected} arguments, found {found}");
            self.error(Code::WrongArguments, span, message);
            self.unknown_call(args);
        } else {
            let passing = Passing {
                target: None,
                function: None,
                params: (0..args.len()).collect(),
                args: modes.clone(),
                receiver: None,
                lends,
                lends_changes: false,
                // A function type does not say it.
                sources: match lends {
                    true => {
                        let args = modes.iter().zip(params).enumerate();
                        let args = args.filter(|(_, (mode, param))| {
                            **mode != Mode::Move && !self.is_plain(param)
                        });
                        args.map(|(i, _)| Source::Arg(i)).collect()
                    }
                    false => Vec::new(),
                },
                yields: false,
                is_async: false,
            };
            self.calls.insert(span, passing);
            if **throws != Ty::NOTHING {
                self.throwing.insert(span, (**throws).clone());
            }
            for (arg, param) in args.iter().zip(params) {
                self.expr(&arg.value, Want::Type(param));
                self.check_changed(arg, param, false);
            }
        }
        (**result).clone()
    }

    fn call_function<'d>(
        &mut self,
        name: &str,
        declarations: impl Iterator<Item = &'d DeclKind>,
        origin: Origin,
        call: Call<'a, '_>,
    ) -> Ty {
        let functions = declarations.filter_map(|kind| match kind {
            DeclKind::Function(function) if function.name.text == name => Some(function),
            _ => None,
        });
        let signatures: Vec<_> = functions.map(|f| self.signature(f, origin)).collect();
        self.call_signatures(name, signatures, call)
    }

    /// Calls the signature that accepts the arguments.
    pub(crate) fn call_signatures(
        &mut self,
        name: &str,
        mut signatures: Vec<Signature>,
        call: Call<'a, '_>,
    ) -> Ty {
        let args = call.args;
        if !call.type_args.is_empty() {
            self.check_args(call.type_args);
            let types = call.type_args.iter();
            let types: Vec<Ty> = types.map(|ty| self.lower(ty, None)).collect();
            // A static function cannot receive the arguments of its class here.
            let count = |s: &Signature| s.generics.len() - s.class_generics;
            let expected = signatures.first().map_or(0, count);
            signatures.retain(|signature| count(signature) == types.len());
            if signatures.is_empty() {
                self.wrong_type_args(name, expected, types.len(), call.span);
                return self.unknown_call(args);
            }
            self.check_sizes(&signatures, &types, call.type_args);
            for signature in &mut signatures {
                signature.specialize(&types);
            }
        }
        self.calls_here(&signatures, args);
        match signatures.len() {
            0 => self.unknown_call(args),
            1 => self.call_signature(&signatures[0], call),
            _ => {
                if name == "of" && args.is_empty() && is_list_of(&signatures[0]) {
                    let edits = vec![Edit::replace(call.span, "empty")];
                    let fix = Fix::safe("write 'empty()'", edits);
                    let message = "'List.of()' has no elements";
                    self.error(Code::NoOverload, call.span, message).fixes = vec![fix];
                    return Ty::Unknown;
                }
                let all: Vec<_> = signatures.iter().map(Signature::show).collect();
                signatures.retain(|signature| signature.bind(args).is_ok());
                if let [signature] = &signatures[..] {
                    return self.call_signature(signature, call);
                }
                self.choose_overload(name, signatures, &all, call)
            }
        }
    }

    pub(crate) fn call_signature(&mut self, signature: &Signature, call: Call<'a, '_>) -> Ty {
        let Call { span, args, .. } = call;
        self.calls_here(std::slice::from_ref(signature), args);
        match signature.bind(args) {
            Ok(bound) => {
                self.record_call(signature, &bound, args, span);
                if !signature.generics.is_empty() {
                    return self.call_generic(signature, &bound, span, args, None, call.hint);
                }
                for (arg, index) in args.iter().zip(bound) {
                    let param = &signature.params[index];
                    self.expr(&arg.value, Want::Type(&param.ty));
                    self.check_changed(arg, &param.ty, param.is_wide);
                }
                self.check_known_bounds(signature, span);
            }
            Err(message) => {
                let help = format!("the parameters are: {}", signature.show());
                self.error(Code::WrongArguments, span, message).help = Some(help);
                self.unknown_call(args);
            }
        }
        signature.erased(&signature.result)
    }

    fn record_call(&mut self, signature: &Signature, bound: &[usize], args: &[Arg], span: Span) {
        // A constructor has the name of its class.
        let named = match signature.is_constructor {
            true => signature.target,
            false => signature.function,
        };
        if self.first_call != Some(span) {
            self.members.insert(span, named);
        }
        for (arg, index) in args.iter().zip(bound) {
            if let Some(name) = &arg.name {
                let target = signature.params[*index].declaration;
                self.members.insert(name.span, target);
            }
        }
        let receiver = signature.dispatch.map(|_| signature.receiver);
        let mut sources = Vec::new();
        if signature.lends {
            let lenders = signature.lenders(receiver.is_some());
            if lenders.this {
                sources.push(Source::Receiver);
            }
            let args = bound.iter().enumerate();
            let args = args.filter(|(_, index)| lenders.params.contains(index));
            sources.extend(args.map(|(i, _)| Source::Arg(i)));
        }
        let passing = Passing {
            target: Some(signature.target),
            function: Some(signature.function),
            params: bound.to_vec(),
            args: bound.iter().map(|i| signature.params[*i].mode).collect(),
            receiver,
            lends: signature.lends,
            lends_changes: signature.lends_changes,
            sources,
            yields: signature.yields,
            is_async: signature.is_async,
        };
        if signature.yields && self.generator != Some(span) {
            let name = &signature.name;
            let message = format!("'{name}' yields its values one by one, to a loop");
            let help = format!("write 'for (x: {} in {name}(...))'", signature.result);
            self.error(Code::WrongYield, span, message).help = Some(help);
        }
        self.calls.insert(span, passing);
        if let Some(throws) = signature.throws.as_ref().filter(|ty| **ty != Ty::NOTHING) {
            self.throwing.insert(span, throws.clone());
        }
        if signature.receiver == Mode::Mut {
            self.changing_calls.insert(span);
        }
        if let Some(dispatch) = signature.dispatch {
            self.dispatch.insert(span, dispatch);
            if signature.needs_same_class {
                self.same_class_calls.insert(span);
            }
        }
    }

    /// Chooses among several signatures that accept this number of arguments.
    fn choose_overload(
        &mut self,
        name: &str,
        signatures: Vec<Signature>,
        all: &[String],
        call: Call<'a, '_>,
    ) -> Ty {
        let Call { span, args, .. } = call;
        let types: Vec<Ty> = args
            .iter()
            .map(|arg| self.expr(&arg.value, Want::Any))
            .collect();
        // Whether every argument fits, then whether every one has the exact type.
        let fits = |signature: &Signature, is_exact: bool| {
            let bound = signature.bind(args).unwrap_or_default();
            bound
                .iter()
                .zip(args)
                .zip(&types)
                .all(|((index, arg), ty)| {
                    let param = &signature.erased(&signature.params[*index].ty);
                    match param {
                        Ty::Prim(prim) if is_literal_number(&arg.value) => {
                            literal_fits(&arg.value, *prim)
                        }
                        _ if is_exact => same(ty, param),
                        _ if is_literal_number(&arg.value) => match param.as_numeric() {
                            Some(prim) => literal_fits(&arg.value, prim),
                            None => self.is_assignable(ty, param),
                        },
                        _ => self.is_assignable(ty, param),
                    }
                })
        };
        let fitting: Vec<&Signature> = signatures.iter().filter(|s| fits(s, false)).collect();
        let mut exact: Vec<&Signature> = signatures.iter().filter(|s| fits(s, true)).collect();
        // Exact types win over a type parameter.
        if exact.iter().any(|signature| signature.generics.is_empty()) {
            exact.retain(|signature| signature.generics.is_empty());
        }
        if let ([signature], _) | (_, [signature]) = (&fitting[..], &exact[..]) {
            // The literals can now take their type.
            let bound = signature.bind(args).unwrap_or_default();
            self.record_call(signature, &bound, args, span);
            if !signature.generics.is_empty() {
                return self.call_generic(signature, &bound, span, args, Some(types), call.hint);
            }
            for ((arg, index), ty) in args.iter().zip(bound).zip(&types) {
                let param = &signature.params[index].ty;
                if is_literal_number(&arg.value) {
                    self.infer(&arg.value, Some(param));
                } else {
                    self.expect_type(&arg.value, ty, param);
                    self.check_changed(arg, param, signature.params[index].is_wide);
                }
            }
            self.check_known_bounds(signature, span);
            return signature.result.clone();
        }
        // An unknown type fits everywhere, so the call can be valid.
        if !fitting.is_empty() && types.iter().any(contains_unknown) {
            return Ty::Unknown;
        }
        let found: Vec<_> = types.iter().map(Ty::to_string).collect();
        let found = found.join(", ");
        let is_ambiguous = !fitting.is_empty();
        let candidates: Vec<String> = match is_ambiguous {
            true => fitting
                .iter()
                .map(|s| format!("{name}{}", s.show()))
                .collect(),
            false => all.iter().map(|s| format!("{name}{s}")).collect(),
        };
        let (code, message) = match is_ambiguous {
            true => (
                Code::AmbiguousCall,
                format!("several '{name}' accept ({found})"),
            ),
            false => (Code::NoOverload, format!("no '{name}' accepts ({found})")),
        };
        let help = format!("the choices are: {}", candidates.join(", "));
        self.error(code, span, message).help = Some(help);
        Ty::Unknown
    }

    pub(crate) fn signature(&self, function: &Function, origin: Origin) -> Signature {
        let lower = |ty| self.lower_signature(ty, origin);
        let type_args = self.params(&function.type_params, origin);
        let params = function.params.iter().map(|param| Param {
            name: param.name.text.clone(),
            declaration: globalize(Target::Local(param.name.span), origin),
            ty: lower(&param.ty),
            is_wide: self.can_vary(&lower(&param.ty)),
            mode: param.mode,
            has_default: param.default.is_some(),
        });
        let params: Vec<Param> = params.collect();
        let view = function.result.as_ref().and_then(Type::view_parts);
        let is_borrowed = |param: &Param| param.mode != Mode::Move && !self.is_plain(&param.ty);
        let borrowed = (0..params.len()).filter(|i| is_borrowed(&params[*i]));
        let named = view.map(|(_, sources)| sources).unwrap_or_default();
        let is_named = |text: &str| named.iter().any(|name| name.text == text);
        let sources = (!named.is_empty()).then(|| Lenders {
            this: is_named("this"),
            params: (0..params.len())
                .filter(|i| is_named(&params[*i].name))
                .collect(),
        });
        Signature {
            borrowed: borrowed.collect(),
            sources,
            name: function.name.text.clone(),
            target: globalize(Target::Function(function.name.span), origin),
            function: globalize(Target::Function(function.name.span), origin),
            params,
            receiver: function.receiver,
            needs_same_class: false,
            dispatch: None,
            generics: variables(&type_args),
            class_generics: 0,
            is_generic: !type_args.is_empty(),
            is_static: false,
            bounds: self.function_bounds(function, origin),
            type_args,
            result: function.result.as_ref().map_or(Ty::UNIT, lower),
            throws: function.throws.as_ref().map(lower),
            lends: view.is_some(),
            lends_changes: view.is_some_and(|(changes, _)| changes),
            yields: function.yields,
            is_async: function.is_async,
            is_constructor: false,
        }
    }

    // Variants

    /// The enum and the variant that the name at `span` refers to.
    pub(crate) fn find_variant(&self, span: Span) -> Option<(Target, Origin, &'a Variant)> {
        let (declarations, origin, name) = match self.resolved.targets.get(&span)? {
            Target::Variant(name) => (&self.file.declarations, None, *name),
            Target::Std { file, span } => (
                &rob_std::files()[*file].file.declarations,
                Some(*file),
                *span,
            ),
            _ => return None,
        };
        declarations.iter().find_map(|decl| {
            let DeclKind::Enum(item) = &decl.kind else {
                return None;
            };
            let variant = item.variants.iter().find(|v| v.name.span == name)?;
            Some((
                globalize(Target::Type(item.name.span), origin),
                origin,
                variant,
            ))
        })
    }

    /// A variant and its fields. `None` if `span` is not the name of a variant.
    pub(crate) fn variant(&mut self, span: Span, args: &'a [Arg], hint: Option<&Ty>) -> Option<Ty> {
        let (decl, origin, variant) = self.find_variant(span)?;
        if origin.is_some() {
            return Some(self.option(&variant.name.text, args, span, hint));
        }
        let fields = variant.fields.iter().map(|(name, ty)| Param {
            name: name.text.clone(),
            declaration: globalize(Target::Field(name.span), origin),
            ty: self.lower(ty, origin),
            is_wide: false,
            mode: Mode::Move,
            has_default: false,
        });
        let (kind, _) = self.declaration(decl)?;
        let DeclKind::Enum(item) = kind else {
            return None;
        };
        let type_args = self.params(&item.type_params, origin);
        let signature = Signature {
            name: variant.name.text.clone(),
            target: decl,
            function: globalize(Target::Variant(variant.name.span), origin),
            params: fields.collect(),
            receiver: Mode::Read,
            needs_same_class: false,
            dispatch: None,
            generics: variables(&type_args),
            class_generics: 0,
            is_generic: !type_args.is_empty(),
            is_static: true,
            bounds: self.bounds(&item.type_params, origin, true),
            type_args: type_args.clone(),
            result: Ty::Named {
                name: item.name.text.clone(),
                decl,
                args: type_args,
            },
            throws: None,
            lends: false,
            lends_changes: false,
            yields: false,
            is_async: false,
            is_constructor: false,
            sources: None,
            borrowed: Vec::new(),
        };
        let call = Call {
            span,
            type_args: &[],
            args,
            hint,
        };
        Some(self.call_signature(&signature, call))
    }

    /// `Some(value)` or `None`
    fn option(&mut self, name: &str, args: &'a [Arg], span: Span, hint: Option<&Ty>) -> Ty {
        let expected = usize::from(name == "Some");
        if args.len() != expected {
            let found = args.len();
            let message = format!("'{name}' takes {expected} value, found {found}");
            self.error(Code::WrongArguments, span, message);
            return self.unknown_call(args);
        }
        let Some(arg) = args.first() else {
            return Ty::none();
        };
        let passing = Passing {
            target: self.resolved.targets.get(&span).copied(),
            function: self.resolved.targets.get(&span).copied(),
            params: vec![0],
            args: vec![Mode::Move],
            receiver: None,
            lends: false,
            lends_changes: false,
            yields: false,
            is_async: false,
            sources: Vec::new(),
        };
        self.calls.insert(span, passing);
        let hint = match hint {
            Some(Ty::Option(inner)) => Some(&**inner),
            _ => None,
        };
        Ty::Option(Box::new(match hint {
            // The value says what is not known yet.
            Some(hint) if contains_unknown(hint) => self.infer(&arg.value, Some(hint)),
            Some(hint) => {
                self.expr(&arg.value, Want::Type(hint));
                hint.clone()
            }
            None => self.infer(&arg.value, None),
        }))
    }
}

/// Whether this is a function of the standard library that makes a `List`.
fn is_list_of(signature: &Signature) -> bool {
    matches!(signature.function, Target::Std { .. }) && signature.result.is_std(&["List"])
}

pub(crate) fn contains_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::Prim(_) | Ty::Size(_) | Ty::Param { .. } => false,
        Ty::Named { args, .. } => args.iter().any(contains_unknown),
        Ty::Tuple(items) => items.iter().any(contains_unknown),
        Ty::Function {
            params,
            result,
            throws,
            ..
        } => {
            let mut parts = params.iter().chain([&**result, &**throws]);
            parts.any(contains_unknown)
        }
        Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => contains_unknown(inner),
    }
}
