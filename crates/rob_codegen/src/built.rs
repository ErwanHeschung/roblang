//! The functions of the standard library that the compiler writes itself, and those of
//! `runtime.c`.

use inkwell::attributes::AttributeLoc;
use inkwell::intrinsics::Intrinsic;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FloatValue, IntValue, PointerValue};
use inkwell::{FloatPredicate, IntPredicate};
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::value::TEXT;

impl<'c> Writer<'c, '_> {
    /// Calls a function of `runtime.c`. `None` if it gives nothing.
    pub(crate) fn runtime(
        &mut self,
        name: &str,
        args: &[BasicValueEnum<'c>],
    ) -> Option<BasicValueEnum<'c>> {
        let function = self.unit.module.get_function(name).unwrap_or_else(|| {
            let params = args.iter().map(|arg| arg.get_type().into());
            let params: Vec<BasicMetadataTypeEnum> = params.collect();
            let ty = match name {
                "rob_text_compare" => self.context.i32_type().fn_type(&params, false),
                "rob_new" => {
                    let pointer = self.context.ptr_type(inkwell::AddressSpace::default());
                    pointer.fn_type(&params, false)
                }
                _ => self.context.void_type().fn_type(&params, false),
            };
            let function = self.unit.module.add_function(name, ty, None);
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

    /// A method that every type can have, or one of a plain value.
    fn method(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let name = name.split('(').next()?;
        let (owner, method) = name.rsplit_once('.')?;
        let (this, others) = args.split_first()?;
        let (address, ty) = match this {
            // It has the type that the name of the method gives.
            Operand::Literal(_) => {
                let prim = Prim::ALL.iter().find(|prim| prim.name() == owner)?;
                let ty = Type::Value(Ty::Prim(*prim));
                let value = self.operand(this, &ty)?;
                (self.fixed(value), ty)
            }
            _ => self.address(this)?,
        };
        let layout = self.layout(result);
        match (method, others) {
            ("clone", []) => self.clone(address, &ty),
            ("toString", []) => {
                let text = self.new_text();
                self.add_text(text, address, &ty)?;
                Some(self.load(text, layout))
            }
            ("hash", []) => {
                let hash = self.memory(layout, "");
                self.store(hash, layout.const_zero());
                self.hash(hash, address, &ty)?;
                Some(self.load(hash, layout))
            }
            ("equals", [other]) => {
                let other = self.other(other, &ty)?;
                Some(self.equal(address, other, &ty)?.into())
            }
            ("compareTo", [other]) => {
                let other = self.other(other, &ty)?;
                if ty == TEXT {
                    return Some(self.order(address, other)?.into());
                }
                let layout = self.layout(&ty);
                let (a, b) = (self.load(address, layout), self.load(other, layout));
                self.compare_plain(a, b)
            }
            ("toChar", []) => {
                let value = self.load(address, self.layout(&ty)).into_int_value();
                self.check_char(value);
                Some(value.into())
            }
            (_, []) if method.starts_with("to") => match ty {
                Type::Value(Ty::Prim(prim)) if prim != Prim::String => {
                    let value = self.load(address, self.layout(&ty));
                    self.number(value, layout)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The second value of a comparison, of the same type as the first one.
    fn other(&mut self, operand: &Operand, ty: &Type) -> Option<PointerValue<'c>> {
        match operand {
            Operand::Literal(_) => {
                let value = self.operand(operand, ty)?;
                Some(self.fixed(value))
            }
            _ => Some(self.address(operand)?.0),
        }
    }

    /// -1, 0 or 1. `NaN` is the same as everything.
    fn compare_plain(
        &mut self,
        a: BasicValueEnum<'c>,
        b: BasicValueEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let builder = &self.builder;
        let (more, less) = match (a, b) {
            (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => (
                self.compare(IntPredicate::SGT, a, b),
                self.compare(IntPredicate::SLT, a, b),
            ),
            (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => (
                done(builder.build_float_compare(FloatPredicate::OGT, a, b, "")),
                done(builder.build_float_compare(FloatPredicate::OLT, a, b, "")),
            ),
            _ => return None,
        };
        let int = self.context.i32_type();
        let more = done(builder.build_int_z_extend(more, int, ""));
        let less = done(builder.build_int_z_extend(less, int, ""));
        Some(done(builder.build_int_sub(more, less, "")).into())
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
        let function =
            function.get_declaration(&self.unit.module, &[to, value.get_type().into()])?;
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
