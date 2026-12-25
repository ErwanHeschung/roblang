//! Calls to functions, constructors of variants, and overloads.

use rob_ast::{Arg, DeclKind, Expr, ExprKind, Function, Variant};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::operator::{is_literal_number, literal_fits};
use crate::relation::same;
use crate::{globalize, Checker, Origin, Ty, Want};

struct Param {
    name: String,
    ty: Ty,
    has_default: bool,
}

struct Signature {
    params: Vec<Param>,
    result: Ty,
}

impl Signature {
    /// The parameter of each argument, or what is wrong.
    fn bind(&self, args: &[Arg]) -> Result<Vec<usize>, String> {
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

    fn show(&self) -> String {
        let params = self.params.iter();
        let params: Vec<_> = params.map(|p| format!("{}: {}", p.name, p.ty)).collect();
        format!("({})", params.join(", "))
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn call(&mut self, callee: &'a Expr, args: &'a [Arg], hint: Option<&Ty>) -> Ty {
        let name_span = match &callee.kind {
            ExprKind::Ident(_) => callee.span,
            ExprKind::Member { object, name, .. } => {
                self.expr(object, Want::Any);
                if let Some(ty) = self.variant(name.span, args, hint) {
                    return ty;
                }
                return self.unknown_call(args);
            }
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
        match target {
            Some(Target::Local(_) | Target::Field(_) | Target::Constant(_)) => {
                let ty = self.expr(callee, Want::Any);
                self.call_value(&ty, callee.span, args)
            }
            Some(Target::Function(_)) => {
                let functions = &self.file.declarations;
                self.call_function(name, functions.iter().map(|d| &d.kind), None, callee, args)
            }
            Some(Target::Std { file, .. }) => {
                let functions = &rob_std::files()[file].file.declarations;
                let kinds = functions.iter().map(|decl| &decl.kind);
                self.call_function(name, kinds, Some(file), callee, args)
            }
            Some(decl @ Target::Type(_)) => {
                self.unknown_call(args);
                let has_params = match self.declaration(decl) {
                    Some((DeclKind::Class(class), _)) => !class.type_params.is_empty(),
                    _ => true,
                };
                match has_params {
                    true => Ty::Unknown,
                    false => Ty::Named {
                        name: name.clone(),
                        decl,
                        args: Vec::new(),
                    },
                }
            }
            _ => self.unknown_call(args),
        }
    }

    /// Reads the arguments of a call that cannot be checked yet.
    fn unknown_call(&mut self, args: &'a [Arg]) -> Ty {
        for arg in args {
            self.expr(&arg.value, Want::Any);
        }
        Ty::Unknown
    }

    /// Calls a value, such as a lambda.
    fn call_value(&mut self, ty: &Ty, span: Span, args: &'a [Arg]) -> Ty {
        let (params, result) = match ty {
            Ty::Function { params, result } => (params, result),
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
            for (arg, param) in args.iter().zip(params) {
                self.expr(&arg.value, Want::Type(param));
            }
        }
        (**result).clone()
    }

    fn call_function<'d>(
        &mut self,
        name: &str,
        declarations: impl Iterator<Item = &'d DeclKind>,
        origin: Origin,
        callee: &Expr,
        args: &'a [Arg],
    ) -> Ty {
        let functions = declarations.filter_map(|kind| match kind {
            DeclKind::Function(function) if function.name.text == name => Some(function),
            _ => None,
        });
        let mut signatures: Vec<_> = functions.map(|f| self.signature(f, origin)).collect();
        match signatures.len() {
            0 => self.unknown_call(args), // the constructor of a standard type
            1 => self.call_signature(&signatures[0], callee.span, args),
            _ => {
                let all: Vec<_> = signatures.iter().map(Signature::show).collect();
                signatures.retain(|signature| signature.bind(args).is_ok());
                if let [signature] = &signatures[..] {
                    return self.call_signature(signature, callee.span, args);
                }
                self.choose_overload(name, signatures, &all, callee.span, args)
            }
        }
    }

    fn call_signature(&mut self, signature: &Signature, span: Span, args: &'a [Arg]) -> Ty {
        match signature.bind(args) {
            Ok(bound) => {
                for (arg, index) in args.iter().zip(bound) {
                    self.expr(&arg.value, Want::Type(&signature.params[index].ty));
                }
            }
            Err(message) => {
                let help = format!("the parameters are: {}", signature.show());
                self.error(Code::WrongArguments, span, message).help = Some(help);
                self.unknown_call(args);
            }
        }
        signature.result.clone()
    }

    /// Chooses among several signatures that accept this number of arguments.
    fn choose_overload(
        &mut self,
        name: &str,
        signatures: Vec<Signature>,
        all: &[String],
        span: Span,
        args: &'a [Arg],
    ) -> Ty {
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
                    let param = &signature.params[*index].ty;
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
        let exact: Vec<&Signature> = signatures.iter().filter(|s| fits(s, true)).collect();
        if let ([signature], _) | (_, [signature]) = (&fitting[..], &exact[..]) {
            // The literals can now take their type.
            let bound = signature.bind(args).unwrap_or_default();
            for (arg, index) in args.iter().zip(bound) {
                if is_literal_number(&arg.value) {
                    self.infer(&arg.value, Some(&signature.params[index].ty));
                }
            }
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

    fn signature(&self, function: &Function, origin: Origin) -> Signature {
        // The type arguments are not computed yet.
        let lower = |ty| self.lower(ty, origin).erase(&|_| true);
        let params = function.params.iter().map(|param| Param {
            name: param.name.text.clone(),
            ty: lower(&param.ty),
            has_default: param.default.is_some(),
        });
        Signature {
            params: params.collect(),
            result: match (&function.result, function.is_async) {
                (_, true) => Ty::Unknown,
                (Some(ty), false) => lower(ty),
                (None, false) => Ty::UNIT,
            },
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
            ty: self.lower(ty, origin).erase(&|_| true),
            has_default: false,
        });
        let (kind, _) = self.declaration(decl)?;
        let DeclKind::Enum(item) = kind else {
            return None;
        };
        let signature = Signature {
            params: fields.collect(),
            result: Ty::Named {
                name: item.name.text.clone(),
                decl,
                args: item.type_params.iter().map(|_| Ty::Unknown).collect(),
            },
        };
        Some(self.call_signature(&signature, span, args))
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
            return Ty::null();
        };
        let hint = match hint {
            Some(Ty::Option(inner)) => Some(&**inner),
            _ => None,
        };
        Ty::Option(Box::new(match hint {
            Some(hint) => {
                self.expr(&arg.value, Want::Type(hint));
                hint.clone()
            }
            None => self.infer(&arg.value, None),
        }))
    }
}

fn contains_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::Prim(_) | Ty::Param { .. } => false,
        Ty::Named { args, .. } => args.iter().any(contains_unknown),
        Ty::Tuple(items) => items.iter().any(contains_unknown),
        Ty::Function { params, result } => {
            params.iter().any(contains_unknown) || contains_unknown(result)
        }
        Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => contains_unknown(inner),
    }
}
