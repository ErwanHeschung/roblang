//! Compares the parameters of functions that have the same name.

use rob_ast::{DeclKind, Function, Type, TypeKind};

/// The parameter types of a function, written the same way for two functions that a call
/// could not tell apart.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Signature(Vec<String>);

/// The signature of a function, or `None` for another declaration.
pub(crate) fn signature(kind: &DeclKind) -> Option<Signature> {
    let (DeclKind::Function(function) | DeclKind::Constructor(function)) = kind else {
        return None;
    };
    let params = function.params.iter();
    Some(Signature(params.map(|p| show(&p.ty, function)).collect()))
}

fn show(ty: &Type, function: &Function) -> String {
    let list = |types: &[Type]| -> String {
        let types: Vec<_> = types.iter().map(|ty| show(ty, function)).collect();
        types.join(",")
    };
    match &ty.kind {
        TypeKind::Named { path, args } => {
            let path: Vec<&str> = path.iter().map(|name| &name.text[..]).collect();
            let name = path.join(".");
            // The names of the type parameters do not matter: `<T>(x: T)`, `<U>(x: U)`.
            let mut params = function.type_params.iter();
            let name = match params.position(|param| param.name.text == name) {
                Some(index) => format!("#{index}"),
                None => name,
            };
            format!("{name}<{}>", list(args))
        }
        // The errors are not enough to choose a function.
        TypeKind::Function { params, result, .. } => {
            let params: Vec<_> = params
                .iter()
                .map(|(mode, ty)| format!("{mode:?} {}", show(ty, function)))
                .collect();
            format!("({})->({})", params.join(","), show(result, function))
        }
        TypeKind::Tuple(items) => format!("({})", list(items)),
        TypeKind::Size(size) => size.to_string(),
        TypeKind::Inferred => "_".to_owned(),
        TypeKind::Optional(inner) => format!("({})?", show(inner, function)),
        TypeKind::Shared(inner) => format!("shared ({})", show(inner, function)),
        TypeKind::Weak(inner) => format!("weak ({})", show(inner, function)),
        TypeKind::View { inner, .. } => format!("view ({})", show(inner, function)),
    }
}
