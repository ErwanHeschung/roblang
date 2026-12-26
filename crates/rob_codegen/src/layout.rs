//! How each type is in memory.

use inkwell::context::Context;
use inkwell::types::{BasicTypeEnum, StructType};
use inkwell::AddressSpace;
use rob_mir::Type;
use rob_resolve::Target;
use rob_types::{Prim, Ty};

/// A type in memory, or the name of the one that cannot be compiled yet.
pub(crate) fn layout<'c>(context: &'c Context, ty: &Type) -> Result<BasicTypeEnum<'c>, String> {
    let ty = match ty {
        Type::Ref { ty, .. } => {
            // Nothing can be done yet with what it leads to.
            layout(context, &Type::Value(ty.clone()))?;
            return Ok(context.ptr_type(AddressSpace::default()).into());
        }
        Type::Iterator { .. } => return Ok(range(context).into()),
        ty => ty,
    };
    if let Some(inner) = content(ty) {
        let is_some = context.bool_type().into();
        let fields = [is_some, layout(context, &inner)?];
        return Ok(context.struct_type(&fields, false).into());
    }
    if let Some(items) = items(ty) {
        let items: Result<Vec<_>, _> = items.iter().map(|item| layout(context, item)).collect();
        return Ok(context.struct_type(&items?, false).into());
    }
    Ok(match ty {
        Type::Value(Ty::Prim(prim)) => match prim {
            Prim::Byte => context.i8_type().into(),
            Prim::Short => context.i16_type().into(),
            Prim::Int | Prim::Char => context.i32_type().into(),
            Prim::Long => context.i64_type().into(),
            Prim::Float => context.f32_type().into(),
            Prim::Double => context.f64_type().into(),
            Prim::Bool => context.bool_type().into(),
            Prim::String => text(context).into(),
            // They contain nothing.
            Prim::Unit | Prim::Nothing => context.struct_type(&[], false).into(),
        },
        Type::Value(ty) if is_range(ty) => range(context).into(),
        ty => return Err(format!("the type '{ty}'")),
    })
}

/// A `String`: see `runtime.c`.
pub(crate) fn text(context: &Context) -> StructType<'_> {
    let long = context.i64_type().into();
    let data = context.ptr_type(AddressSpace::default()).into();
    context.struct_type(&[data, long, long], false)
}

/// The first number, and the one after the last. A loop moves the first one.
fn range(context: &Context) -> StructType<'_> {
    let int = context.i32_type().into();
    context.struct_type(&[int, int], false)
}

pub(crate) fn is_range(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, decl: Target::Std { .. }, .. } if name == "Range")
}

/// What an optional type contains.
pub(crate) fn content(ty: &Type) -> Option<Type> {
    match ty {
        Type::Option(inner) => Some((**inner).clone()),
        Type::Value(Ty::Option(inner)) => Some(Type::Value((**inner).clone())),
        _ => None,
    }
}

/// The parts of a tuple.
pub(crate) fn items(ty: &Type) -> Option<Vec<Type>> {
    match ty {
        Type::Tuple(items) => Some(items.clone()),
        Type::Value(Ty::Tuple(items)) => Some(items.iter().cloned().map(Type::Value).collect()),
        _ => None,
    }
}
