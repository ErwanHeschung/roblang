//! Calls to the functions of C.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, FunctionType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue};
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
        for (arg, param) in args.iter().zip(params) {
            let is_optional = content(param).is_some_and(|inner| inner.owned() == TEXT.owned());
            let is_text = !is_changed(param) && param.owned() == TEXT.owned();
            let value = if is_text || is_optional {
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
