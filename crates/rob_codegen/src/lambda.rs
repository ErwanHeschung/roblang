//! Lambdas.
//!
//! The value of a lambda is the address of a small object: its code, what destroys it, then what it
//! keeps from the function around. This object is in the memory of the function if the lambda never
//! leaves its variable, so it costs no allocation. If it keeps nothing, it is a constant.

use std::collections::HashMap;

use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, StructType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{Operand, Program, Root, StatementKind, Type, Value};
use rob_types::Ty;

use crate::function::{done, Writer};

/// The code, and what destroys the lambda.
const FIRST: usize = 2;

pub(crate) fn is_function(ty: &Type) -> bool {
    matches!(ty, Type::Value(Ty::Function { .. }))
}

/// The types of what each lambda keeps.
pub(crate) fn kept(program: &Program) -> HashMap<&str, Vec<Type>> {
    let mut lambdas = HashMap::new();
    for function in &program.functions {
        let statements = function.blocks.iter().flat_map(|block| &block.statements);
        for statement in statements {
            let StatementKind::Set(_, Value::Lambda(name, values)) = &statement.kind else {
                continue;
            };
            let types = values.iter().map(|value| match value {
                Operand::Copy(place) | Operand::Move(place) if place.path.is_empty() => {
                    match place.root {
                        Root::Local(local) => function.locals[local.0].ty.clone(),
                        Root::Global(_) => unreachable!("a lambda does not keep a constant"),
                    }
                }
                _ => unreachable!("a lambda keeps values that are in a local"),
            });
            lambdas.insert(&name[..], types.collect());
        }
    }
    lambdas
}

impl<'c> Writer<'c, '_> {
    fn lambda_type(&self, kept: &[Type]) -> StructType<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let mut parts = vec![pointer; FIRST];
        parts.extend(kept.iter().map(|ty| self.layout(ty)));
        self.context.struct_type(&parts, false)
    }

    /// The address of something that a lambda keeps.
    pub(crate) fn kept_part(
        &self,
        lambda: PointerValue<'c>,
        kept: &[Type],
        index: usize,
    ) -> PointerValue<'c> {
        let index = u32::try_from(FIRST + index).expect("a lambda keeps few values");
        let layout = self.lambda_type(kept);
        done(self.builder.build_struct_gep(layout, lambda, index, ""))
    }

    /// A new lambda. It `stays` in the variable that receives it, or it can go anywhere.
    pub(crate) fn lambda(
        &mut self,
        name: &str,
        values: &[Operand],
        stays: bool,
    ) -> Option<BasicValueEnum<'c>> {
        // If it is not there, what it misses is already reported.
        let (function, _) = *self.unit.functions.get(name)?;
        let code = function.as_global_value().as_pointer_value();
        let kept = &self.unit.lambdas[name];
        let layout = self.lambda_type(kept);
        let nothing = code.get_type().const_null();
        if kept.is_empty() {
            let constant = self
                .unit
                .module
                .add_global(layout, None, &format!("rob.{name}#it"));
            constant.set_linkage(Linkage::Internal);
            constant.set_constant(true);
            constant.set_initializer(&layout.const_named_struct(&[code.into(), nothing.into()]));
            return Some(constant.as_pointer_value().into());
        }
        let destroy = match stays && !kept.iter().any(|ty| self.is_owner(ty)) {
            true => nothing,
            false => self.lambda_end(name, kept, stays),
        };
        let mut parts: Vec<BasicValueEnum> = vec![code.into(), destroy.into()];
        for (value, ty) in values.iter().zip(kept) {
            parts.push(self.operand(value, ty)?);
        }
        let mut whole = layout.get_undef();
        for (index, part) in (0..).zip(parts) {
            let filled = self.builder.build_insert_value(whole, part, index, "");
            whole = done(filled).into_struct_value();
        }
        if !stays {
            return Some(self.in_memory(whole.into())?.into());
        }
        let place = self.memory(layout.into(), "");
        self.store(place, whole);
        Some(place.into())
    }

    /// The function that destroys what a lambda keeps, and its memory if it has its own.
    fn lambda_end(&mut self, name: &str, kept: &[Type], stays: bool) -> PointerValue<'c> {
        let bool = self.context.bool_type();
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let function_type = bool.fn_type(&[pointer], false);
        let linkage = Some(Linkage::Internal);
        let full_name = format!("rob.{name}#end");
        let module = &self.unit.module;
        let function = module.add_function(&full_name, function_type, linkage);
        let mut writer = Writer::new(self.unit, function, self.name);
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let lambda = function.get_nth_param(0).expect("the lambda");
        let lambda = lambda.into_pointer_value();
        for (index, ty) in kept.iter().enumerate() {
            // What it misses is reported below.
            let _ = writer.drop(writer.kept_part(lambda, kept, index), ty, &[]);
        }
        if !stays {
            writer.runtime("rob_free", &[lambda.into()]);
        }
        done(writer.builder.build_return(Some(&bool.const_zero())));
        for what in writer.finish(first).err().into_iter().flatten() {
            let _ = self.unsupported::<()>(&what);
        }
        function.as_global_value().as_pointer_value()
    }

    /// Calls a lambda, whose parameters have these types.
    pub(crate) fn call_lambda(
        &mut self,
        code: &Operand,
        types: &[Type],
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (address, ty) = self.address(code)?;
        let lambda = self.load(address, self.layout(&ty)).into_pointer_value();
        let args = args.iter().zip(types);
        let args = args.map(|(arg, ty)| self.operand(arg, ty));
        let args: Option<Vec<_>> = args.collect();
        let error = match &ty {
            Type::Value(Ty::Function { throws, .. }) if **throws != Ty::NOTHING => Some(&**throws),
            _ => None,
        };
        let result = self.unit.result(result, error);
        let result = result.expect("the types were checked before");
        self.call_as(lambda, &args?, result)
    }

    /// Calls a lambda with values that have the types of its parameters.
    pub(crate) fn call_with(
        &mut self,
        lambda: PointerValue<'c>,
        args: &[BasicValueEnum<'c>],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        self.call_as(lambda, args, self.layout(result))
    }

    /// Like `call_with`, for a lambda whose code gives this.
    pub(crate) fn call_as(
        &mut self,
        lambda: PointerValue<'c>,
        args: &[BasicValueEnum<'c>],
        result: BasicTypeEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let mut values: Vec<BasicMetadataValueEnum> = vec![lambda.into()];
        let mut params: Vec<BasicMetadataTypeEnum> = vec![lambda.get_type().into()];
        for arg in args {
            values.push((*arg).into());
            params.push(arg.get_type().into());
        }
        let function = result.fn_type(&params, false);
        // The code is the first part.
        let code = self
            .load(lambda, lambda.get_type().into())
            .into_pointer_value();
        let call = self
            .builder
            .build_indirect_call(function, code, &values, "");
        done(call).try_as_basic_value().basic()
    }
}
