//! Calls to the functions of C.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, FunctionType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::layout::{content, Unit};
use crate::value::TEXT;

impl<'c> Unit<'c, '_> {
    /// The function of C with this name.
    fn native(&self, name: &str, ty: FunctionType<'c>) -> FunctionValue<'c> {
        // LLVM would give another name to the second value that asks for the same one. What is
        // written here for this module can change its name.
        if let Some(global) = self.module.get_global(name) {
            global.set_name(&format!("{name}#"));
        }
        let found = self.module.get_function(name);
        found.unwrap_or_else(|| self.module.add_function(name, ty, Some(Linkage::External)))
    }
}

impl<'c> Writer<'c, '_> {
    pub(crate) fn call_native(
        &mut self,
        name: &str,
        params: &[Type],
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let address = self.context.ptr_type(AddressSpace::default());
        let mut values: Vec<BasicMetadataValueEnum> = Vec::new();
        let mut texts = Vec::new();
        let mut lambdas = Vec::new();
        for (index, (arg, param)) in args.iter().zip(params).enumerate() {
            let is_optional = content(param).is_some_and(|inner| inner.owned() == TEXT.owned());
            let is_text = !is_changed(param) && param.owned() == TEXT.owned();
            let value = if let Some(ty) = lambda_type(param) {
                let place = match param.owned() {
                    Ty::Option(_) => self.operand(arg, param)?.into_pointer_value(),
                    _ => self.address(arg)?.0,
                };
                let (code, slot, old) = self.lambda_for_c(place, ty, index)?;
                lambdas.push((slot, old));
                code
            } else if is_text || is_optional {
                let text = match is_text {
                    true => self.address(arg)?.0.into(),
                    // Its address, or zero.
                    false => self.operand(arg, param)?,
                };
                let copy = self.runtime_as("rob_native_text", &[text], Some(address.into()))?;
                texts.push(copy);
                copy
            } else if is_changed(param) {
                self.address(arg)?.0.into()
            } else {
                self.operand(arg, param)?
            };
            values.push(value.into());
        }

        let types: Vec<BasicMetadataTypeEnum> = values.iter().map(type_of).collect();
        let has_text = content(result).is_some_and(|inner| inner == TEXT);
        let layout = self.layout(result);
        let ty = match result {
            Type::Value(Ty::Prim(Prim::Unit)) => self.context.void_type().fn_type(&types, false),
            _ if has_text => address.fn_type(&types, false),
            _ => layout.fn_type(&types, false),
        };
        let function = self.unit.native(name, ty);
        let function = function.as_global_value().as_pointer_value();
        let stops_server = !lambdas.is_empty() && self.unit.names.has_server;
        if stops_server {
            self.runtime("rob_native_begin", &[]);
        }
        // Two files can give other types to the same function, so they come with the call.
        let call = self.builder.build_indirect_call(ty, function, &values, "");
        let call = done(call);
        let places = (0..).map(AttributeLoc::Param).zip(params);
        for (place, ty) in places.chain([(AttributeLoc::Return, result)]) {
            if let Some(name) = extension(ty) {
                let kind = Attribute::get_named_enum_kind_id(name);
                call.add_attribute(place, self.context.create_enum_attribute(kind, 0));
            }
        }
        if stops_server {
            self.runtime("rob_native_end", &[]);
        }
        // The call around can use the same places.
        for (slot, old) in lambdas {
            self.store(slot, old);
        }
        let value = call.try_as_basic_value().basic();
        let value = match value {
            Some(value) if has_text => {
                // It can be a part of an argument, so it is copied before their end.
                let text = self.new_text();
                let bool = self.context.bool_type().into();
                let args = [value, text.into()];
                let is_there = self.runtime_as("rob_native_result", &args, Some(bool))?;
                let text = self.load(text, self.layout(&TEXT));
                self.some_if(is_there.into_int_value(), text, result)
            }
            Some(value) => value,
            None => layout.const_zero(),
        };
        for text in texts {
            self.runtime("rob_native_free", &[text]);
        }
        Some(value)
    }
}

/// What C cannot do with a lambda.
const LATE: &str =
    "C called a lambda after the end of the call that gave it, in another thread, or \
                    while it was running";

impl<'c> Writer<'c, '_> {
    /// Gives C the lambda that is at this address, which can be zero. C only knows the address of
    /// some code, so this code finds the lambda in a place of its own.
    ///
    /// The result is this code, this place, and what the place had before.
    fn lambda_for_c(
        &mut self,
        address: PointerValue<'c>,
        ty: &Ty,
        index: usize,
    ) -> Option<(BasicValueEnum<'c>, PointerValue<'c>, BasicValueEnum<'c>)> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let name = format!("rob.{}#c {} {index}", self.name, self.block);
        let module = &self.unit.module;
        let slot = module.add_global(pointer, None, &format!("{name}.lambda"));
        slot.set_linkage(Linkage::Internal);
        slot.set_initializer(&pointer.const_null());
        // C can have threads in a program that has none.
        slot.set_thread_local(true);
        let slot = slot.as_pointer_value();
        let code = self.code_for_c(&name, slot, ty)?;

        // Without a lambda, C receives `NULL`.
        let is_there = done(self.builder.build_is_not_null(address, ""));
        let lambda = self.memory(pointer.into(), "");
        self.store(lambda, pointer.const_null());
        self.when(is_there, |writer| {
            let value = writer.load(address, pointer.into());
            writer.store(lambda, value);
            Some(())
        })?;
        let old = self.load(slot, pointer.into());
        let value = self.load(lambda, pointer.into());
        self.store(slot, value);
        let code = done(
            self.builder
                .build_select(is_there, code, pointer.const_null(), ""),
        );
        Some((code, slot, old))
    }

    /// The code that C calls.
    fn code_for_c(
        &mut self,
        name: &str,
        slot: PointerValue<'c>,
        ty: &Ty,
    ) -> Option<PointerValue<'c>> {
        let Ty::Function { params, result, .. } = ty else {
            unreachable!("only a lambda comes here");
        };
        let pointer = self.context.ptr_type(AddressSpace::default());
        let params: Vec<Type> = params.iter().cloned().map(Type::Value).collect();
        let result = Type::Value((**result).clone());
        let is_text = |ty: &Type| content(ty).is_some_and(|inner| inner == TEXT);
        let types = params.iter().map(|ty| match is_text(ty) {
            true => pointer.into(),
            false => self.layout(ty).into(),
        });
        let types: Vec<BasicMetadataTypeEnum> = types.collect();
        let has_result = result != Type::Value(Ty::Prim(Prim::Unit));
        let function_type = match has_result {
            true => self.layout(&result).fn_type(&types, false),
            false => self.context.void_type().fn_type(&types, false),
        };
        let linkage = Some(Linkage::Internal);
        let function = self.unit.module.add_function(name, function_type, linkage);
        if let Some(name) = extension(&result) {
            let kind = Attribute::get_named_enum_kind_id(name);
            let attribute = self.context.create_enum_attribute(kind, 0);
            function.add_attribute(AttributeLoc::Return, attribute);
        }

        let mut writer = Writer::new(self.unit, function, self.name);
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let lambda = writer.load(slot, pointer.into()).into_pointer_value();
        let is_late = done(writer.builder.build_is_null(lambda, ""));
        writer.panic_if(is_late, LATE);
        // It can change what it keeps, so it never runs twice at the same time.
        writer.store(slot, pointer.const_null());
        let mut args = Vec::new();
        let mut texts = Vec::new();
        for (value, ty) in function.get_param_iter().zip(&params) {
            if !is_text(ty) {
                args.push(value);
                continue;
            }
            // The lambda reads a copy, which ends after it.
            let text = writer.new_text();
            let bool = self.context.bool_type().into();
            let is_there =
                writer.runtime_as("rob_native_result", &[value, text.into()], Some(bool))?;
            let nothing = pointer.const_null();
            let is_there = is_there.into_int_value();
            args.push(done(
                writer.builder.build_select(is_there, text, nothing, ""),
            ));
            texts.push(text);
        }
        let value = writer.call_with(lambda, &args, &result)?;
        for text in texts {
            writer.drop(text, &TEXT, &[])?;
        }
        writer.store(slot, lambda);
        done(match has_result {
            true => writer.builder.build_return(Some(&value)),
            false => writer.builder.build_return(None),
        });
        for what in writer.finish(first).err().into_iter().flatten() {
            let _ = self.unsupported::<()>(&what);
        }
        Some(function.as_global_value().as_pointer_value())
    }
}

/// The type of the lambda, if C receives one.
fn lambda_type(param: &Type) -> Option<&Ty> {
    let ty = match param {
        Type::Value(ty) | Type::Ref { ty, .. } => ty,
        Type::Option(inner) => return lambda_type(inner),
        _ => return None,
    };
    match ty {
        Ty::Option(inner) if matches!(**inner, Ty::Function { .. }) => Some(inner),
        Ty::Function { .. } => Some(ty),
        _ => None,
    }
}

fn is_changed(param: &Type) -> bool {
    matches!(param, Type::Ref { mutable: true, .. })
}

fn type_of<'c>(value: &BasicMetadataValueEnum<'c>) -> BasicMetadataTypeEnum<'c> {
    match value {
        BasicMetadataValueEnum::IntValue(value) => value.get_type().into(),
        BasicMetadataValueEnum::FloatValue(value) => value.get_type().into(),
        BasicMetadataValueEnum::PointerValue(value) => value.get_type().into(),
        _ => unreachable!("C only receives numbers and addresses"),
    }
}

/// C reads a small number as an `int`, so the rest of its register must be right.
fn extension(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Value(Ty::Prim(Prim::Bool)) => Some("zeroext"),
        Type::Value(Ty::Prim(Prim::Byte | Prim::Short)) => Some("signext"),
        _ => None,
    }
}
