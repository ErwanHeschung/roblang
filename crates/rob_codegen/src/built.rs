//! The functions of the standard library that the compiler writes itself, and those of
//! `runtime.c`.

use inkwell::attributes::AttributeLoc;
use inkwell::intrinsics::Intrinsic;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FloatValue, IntValue};
use inkwell::IntPredicate;
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};

impl<'c> Writer<'c, '_> {
    /// Calls a function of `runtime.c`. `None` if it gives nothing.
    pub(crate) fn runtime(
        &mut self,
        name: &str,
        args: &[BasicValueEnum<'c>],
    ) -> Option<BasicValueEnum<'c>> {
        let function = self.module.get_function(name).unwrap_or_else(|| {
            let params = args.iter().map(|arg| arg.get_type().into());
            let params: Vec<BasicMetadataTypeEnum> = params.collect();
            let ty = match name {
                "rob_text_compare" => self.context.i32_type().fn_type(&params, false),
                _ => self.context.void_type().fn_type(&params, false),
            };
            let function = self.module.add_function(name, ty, None);
            if name == "rob_panic" {
                for attribute in ["noreturn", "cold"] {
                    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(attribute);
                    let attribute = self.context.create_enum_attribute(kind, 0);
                    function.add_attribute(AttributeLoc::Function, attribute);
                }
            }
            function
        });
        let args: Vec<BasicMetadataValueEnum> = args.iter().map(|arg| (*arg).into()).collect();
        let call = done(self.builder.build_call(function, &args, ""));
        call.try_as_basic_value().basic()
    }

    /// Calls a function of the standard library.
    pub(crate) fn built(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let unit = self.layout(result).const_zero();
        match (name.split('(').next().unwrap_or(name), args) {
            ("print", [text]) => {
                let (text, _) = self.address(text)?;
                self.runtime("rob_print", &[text.into()]);
                Some(unit)
            }
            ("println", [text]) => {
                let (text, _) = self.address(text)?;
                self.runtime("rob_print", &[text.into()]);
                let (end, _) = self.address(&Operand::Text("\n".to_owned()))?;
                self.runtime("rob_print", &[end.into()]);
                Some(unit)
            }
            ("panic", [message]) => {
                let (message, _) = self.address(message)?;
                self.panic_with(message);
                // Nothing runs after, but the block needs an end.
                let after = self.new_block("never");
                self.builder.position_at_end(after);
                Some(unit)
            }
            ("assert", [test, message @ ..]) => {
                let test = self.operand(test, &Type::Value(Ty::Prim(Prim::Bool)))?;
                let is_wrong = done(self.builder.build_not(test.into_int_value(), ""));
                let default = Operand::Text("an 'assert' is false".to_owned());
                let (message, _) = self.address(message.first().unwrap_or(&default))?;
                let (wrong, right) = (self.new_block("panic"), self.new_block("ok"));
                self.branch(is_wrong, wrong, right);
                self.builder.position_at_end(wrong);
                self.panic_with(message);
                self.builder.position_at_end(right);
                Some(unit)
            }
            _ => match self.method(name, args, result) {
                Some(value) => Some(value),
                None => self.unsupported(&format!("'{name}'")),
            },
        }
    }

    /// A method of a plain value or of a text.
    fn method(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (owner, method) = name.split_once('.')?;
        let prim = *Prim::ALL.iter().find(|prim| prim.name() == owner)?;
        let (this, others) = args.split_first()?;
        let ty = Type::Value(Ty::Prim(prim));
        // A literal has the type that the name of the method gives.
        let (address, ty) = match this {
            Operand::Literal(_) => {
                let value = self.operand(this, &ty)?;
                let place = self.memory(value.get_type(), "");
                self.store(place, value);
                (place, ty)
            }
            _ => self.address(this)?,
        };
        let layout = self.layout(result);
        match (method, others) {
            ("clone", []) if prim != Prim::String => Some(self.load(address, layout)),
            ("clone" | "toString", []) => {
                let text = self.memory(layout, "");
                self.store(text, layout.const_zero());
                self.add_text(text, address, &ty)?;
                Some(self.load(text, layout))
            }
            ("toChar", []) => {
                let value = self.load(address, self.layout(&ty)).into_int_value();
                self.check_char(value);
                Some(value.into())
            }
            (_, []) if method.starts_with("to") => {
                let value = self.load(address, self.layout(&ty));
                self.number(value, layout)
            }
            _ => None,
        }
    }

    /// Between numbers. A smaller integer keeps the last bits, and a real number that does not fit
    /// becomes the closest integer.
    fn number(
        &mut self,
        value: BasicValueEnum<'c>,
        to: BasicTypeEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let builder = &self.builder;
        Some(match (value, to) {
            (BasicValueEnum::IntValue(value), BasicTypeEnum::IntType(to)) => {
                done(builder.build_int_cast_sign_flag(value, to, true, "")).into()
            }
            (BasicValueEnum::IntValue(value), BasicTypeEnum::FloatType(to)) => {
                done(builder.build_signed_int_to_float(value, to, "")).into()
            }
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::FloatType(to)) => {
                done(builder.build_float_cast(value, to, "")).into()
            }
            (BasicValueEnum::FloatValue(value), BasicTypeEnum::IntType(_)) => {
                self.truncated(value, to)?
            }
            _ => return None,
        })
    }

    fn truncated(
        &mut self,
        value: FloatValue<'c>,
        to: BasicTypeEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let function = Intrinsic::find("llvm.fptosi.sat").expect("LLVM has this function");
        let function = function.get_declaration(self.module, &[to, value.get_type().into()])?;
        let call = done(self.builder.build_call(function, &[value.into()], ""));
        call.try_as_basic_value().basic()
    }

    /// The numbers from 0xD800 to 0xDFFF are not characters, nor those after 0x10FFFF.
    fn check_char(&mut self, value: IntValue<'c>) {
        let number = |value| self.context.i32_type().const_int(value, false);
        let is_large = self.compare(IntPredicate::UGT, value, number(0x0010_FFFF));
        let from = done(self.builder.build_int_sub(value, number(0xD800), ""));
        let is_half = self.compare(IntPredicate::ULT, from, number(0x800));
        let is_wrong = done(self.builder.build_or(is_large, is_half, ""));
        self.panic_if(is_wrong, "this number is not a character");
    }
}
