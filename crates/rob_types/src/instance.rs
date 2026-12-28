//! Monomorphization: the concrete versions of the generic types and functions.
//!
//! Starts from the declarations without type parameters, and follows what they use.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use rob_ast::{DeclKind, File, TypeParam};
use rob_diagnostics::{Code, Diagnostic};
use rob_resolve::Target;
use rob_span::Span;

use crate::call::contains_unknown;
use crate::member::type_decl;
use crate::{name_span, GenericCall, Ty};

/// No real program needs a type this large, or this many versions of a declaration.
const MAX_TYPE_SIZE: usize = 200;
const MAX_TYPE_DEPTH: usize = 32;
const MAX_VERSIONS: usize = 5000;

/// A version of a generic declaration, such as `Stack<Int>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub decl: Target,
    pub name: String,
    /// The arguments of the class, then those of the method.
    pub args: Vec<Ty>,
}

impl fmt::Display for Instance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let args: Vec<_> = self.args.iter().map(Ty::to_string).collect();
        write!(f, "{}<{}>", self.name, args.join(", "))
    }
}

/// A piece of code that is compiled once for each list of type arguments: a function, a type
/// with its methods, or a method that has its own type parameters.
struct Unit {
    target: Target,
    span: Span,
    params: Vec<Target>,
    uses: Vec<(Span, Use)>,
}

enum Use {
    Type(Ty),
    Call(GenericCall),
}

/// The versions that the program needs, or the first use that needs an infinite number.
pub(crate) fn instances<'t>(
    source: &str,
    file: &File,
    types: impl Iterator<Item = (Span, &'t Ty)>,
    calls: impl Iterator<Item = (Span, &'t GenericCall)>,
) -> Result<Vec<Instance>, Box<Diagnostic>> {
    let mut units = units(file);
    let types = types.filter(|(_, ty)| has_args(ty));
    let types = types.map(|(span, ty)| (span, Use::Type(ty.clone())));
    let calls = calls.map(|(span, call)| (span, Use::Call(call.clone())));
    for (span, used) in types.chain(calls) {
        // A method comes after its class, so the last one is the most precise.
        let end = units.partition_point(|unit| unit.span.start <= span.start);
        let mut before = units[..end].iter_mut().rev();
        if let Some(unit) = before.find(|unit| span.end <= unit.span.end) {
            unit.uses.push((span, used));
        }
    }

    let by_target: HashMap<Target, &Unit> = units.iter().map(|unit| (unit.target, unit)).collect();
    let mut seen: HashSet<(Target, Vec<Ty>)> = HashSet::new();
    let mut versions: HashMap<Target, usize> = HashMap::new();
    let mut result = Vec::new();
    let roots = units.iter().filter(|unit| unit.params.is_empty());
    let mut todo: VecDeque<_> = roots.map(|unit| (unit.target, Vec::new())).collect();
    while let Some((target, args)) = todo.pop_front() {
        let Some(unit) = by_target.get(&target) else {
            continue; // in the standard library, which has no code yet
        };
        for (span, used) in &unit.uses {
            let concrete = |ty: &Ty| {
                ty.replace(&|decl| {
                    let index = unit.params.iter().position(|param| *param == decl)?;
                    args.get(index).cloned()
                })
            };
            let mut needed = Vec::new();
            match used {
                Use::Type(ty) => named_types(&concrete(ty), &mut needed),
                Use::Call(call) => {
                    let args: Vec<Ty> = call.args.iter().map(concrete).collect();
                    args.iter().for_each(|ty| named_types(ty, &mut needed));
                    let receiver = call.receiver.as_ref().map(concrete);
                    let own = receiver.and_then(|ty| implementation(source, file, call, &ty));
                    needed.push(match own {
                        Some((method, count, mut class_args)) => {
                            class_args.extend(args[args.len() - count..].iter().cloned());
                            (method, class_args)
                        }
                        None => (call.function, args),
                    });
                }
            }
            for (target, args) in needed {
                if args.iter().any(|ty| !is_concrete(ty)) {
                    continue;
                }
                let name = name(source, target);
                let is_too_large = args.iter().any(|ty| {
                    let (size, depth) = measure(ty);
                    size > MAX_TYPE_SIZE || depth > MAX_TYPE_DEPTH
                });
                if is_too_large {
                    return Err(infinite(&name, *span));
                }
                if !seen.insert((target, args.clone())) {
                    continue;
                }
                let count = versions.entry(target).or_default();
                *count += 1;
                if *count > MAX_VERSIONS {
                    return Err(infinite(&name, *span));
                }
                todo.push_back((target, args.clone()));
                result.push(Instance {
                    decl: target,
                    name,
                    args,
                });
            }
        }
    }
    Ok(result)
}

/// The method of the class `receiver` that implements the one of an interface, with its number
/// of type parameters and the arguments of the class. `None` if the class uses the inherited one.
fn implementation(
    source: &str,
    file: &File,
    call: &GenericCall,
    receiver: &Ty,
) -> Option<(Target, usize, Vec<Ty>)> {
    let Ty::Named { decl, args, .. } = receiver else {
        return None;
    };
    let mut declarations = file.declarations.iter();
    let class = declarations.find(|item| name_span(&item.kind).map(Target::Type) == Some(*decl))?;
    let wanted = name(source, call.function);
    type_decl(&class.kind)?.members.iter().find_map(|member| {
        let DeclKind::Function(function) = &member.kind else {
            return None;
        };
        let count = function.type_params.len();
        let is_it = function.name.text == wanted && count > 0 && count <= call.args.len();
        is_it.then(|| (Target::Method(function.name.span), count, args.clone()))
    })
}

fn infinite(name: &str, span: Span) -> Box<Diagnostic> {
    Box::new(Diagnostic {
        code: Code::InfiniteVersions,
        message: format!("'{name}' needs an infinite number of versions"),
        span,
        help: Some(
            "generic code cannot use itself with a larger type, as 'List<T>' for 'T'".into(),
        ),
        fixes: Vec::new(),
    })
}

/// In source order.
fn units(file: &File) -> Vec<Unit> {
    let targets = |params: &[TypeParam]| -> Vec<Target> {
        let params = params.iter();
        params.map(|p| Target::TypeParam(p.name.span)).collect()
    };
    let mut units = Vec::new();
    for decl in &file.declarations {
        let Some(name) = name_span(&decl.kind) else {
            continue;
        };
        let item = type_decl(&decl.kind);
        let (target, params) = match (&decl.kind, &item) {
            (DeclKind::Function(function), _) => {
                (Target::Function(name), targets(&function.type_params))
            }
            (_, Some(item)) => (Target::Type(name), targets(item.type_params)),
            _ => (Target::Constant(name), Vec::new()),
        };
        for member in item.iter().flat_map(|item| item.members) {
            let DeclKind::Function(function) = &member.kind else {
                continue;
            };
            if !function.type_params.is_empty() {
                let mut params = params.clone();
                params.extend(targets(&function.type_params));
                units.push(Unit {
                    target: Target::Method(function.name.span),
                    span: member.span,
                    params,
                    uses: Vec::new(),
                });
            }
        }
        units.push(Unit {
            target,
            span: decl.span,
            params,
            uses: Vec::new(),
        });
    }
    units.sort_by_key(|unit| unit.span.start);
    units
}

fn name(source: &str, target: Target) -> String {
    match (target, target.declaration()) {
        (Target::Std { file, span }, _) => {
            rob_std::files()[file].source[span.start..span.end].to_owned()
        }
        (_, Some(span)) => source[span.start..span.end].to_owned(),
        _ => String::new(),
    }
}

fn parts(ty: &Ty) -> Vec<&Ty> {
    match ty {
        Ty::Named { args, .. } | Ty::Tuple(args) => args.iter().collect(),
        Ty::Function {
            params,
            result,
            throws,
            ..
        } => params.iter().chain([&**result, &**throws]).collect(),
        Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => vec![inner],
        Ty::Prim(_) | Ty::Size(_) | Ty::Param { .. } | Ty::Unknown => Vec::new(),
    }
}

/// Whether `ty` contains a generic type.
fn has_args(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { args, .. } if !args.is_empty()) || parts(ty).into_iter().any(has_args)
}

/// Adds the generic types inside `ty`.
fn named_types(ty: &Ty, types: &mut Vec<(Target, Vec<Ty>)>) {
    parts(ty).into_iter().for_each(|ty| named_types(ty, types));
    if let Ty::Named { decl, args, .. } = ty {
        if !args.is_empty() {
            types.push((*decl, args.clone()));
        }
    }
}

pub(crate) fn has_param(ty: &Ty) -> bool {
    matches!(ty, Ty::Param { .. }) || parts(ty).into_iter().any(has_param)
}

fn is_concrete(ty: &Ty) -> bool {
    !contains_unknown(ty) && !has_param(ty)
}

/// The number of types inside `ty`, and how deep they are.
pub(crate) fn measure(ty: &Ty) -> (usize, usize) {
    let parts = parts(ty).into_iter().map(measure);
    let (size, depth) = parts.fold((0, 0), |(size, depth), (s, d)| (size + s, depth.max(d)));
    (size + 1, depth + 1)
}
