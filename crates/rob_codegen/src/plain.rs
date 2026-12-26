//! The methods of numbers and characters.

use inkwell::intrinsics::Intrinsic;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FloatValue, IntValue};
use inkwell::{FloatPredicate, IntPredicate};
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};

impl<'c> Writer<'c, '_> {
    pub(crate) fn plain_method(
        &mut self,
        method: &str,
        value: BasicValueEnum<'c>,
        ty: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        match value {
            BasicValueEnum::IntValue(value) if *ty == Type::Value(Ty::Prim(Prim::Char)) => {
                self.char_method(method, value)
            }
            BasicValueEnum::IntValue(value) => {
                let other = match others {
                    [] => None,
                    [other] => Some(self.operand(other, ty)?.into_int_value()),
                    _ => return None,
                };
                self.integer_method(method, value, other, result)
            }
            BasicValueEnum::FloatValue(value) => {
                self.real_method(method, value, ty, others, result)
            }
            _ => None,
        }
    }

    fn char_method(&mut self, method: &str, c: IntValue<'c>) -> Option<BasicValueEnum<'c>> {
        let bool = self.context.bool_type().into();
        let int = self.context.i32_type();
        let (name, result) = match method {
            "isDigit" => {
                let zero = int.const_int(u64::from('0'), false);
                let from = done(self.builder.build_int_sub(c, zero, ""));
                let ten = int.const_int(10, false);
                return Some(self.compare(IntPredicate::ULT, from, ten).into());
            }
            "isLetter" => ("rob_char_is_letter", bool),
            "isWhitespace" => ("rob_char_is_space", bool),
            "toLowerCase" => ("rob_char_lower", int.into()),
            "toUpperCase" => ("rob_char_upper", int.into()),
            _ => return None,
        };
        self.runtime_as(name, &[c.into()], Some(result))
    }

    /// Calls a function that LLVM knows for each type of number.
    fn intrinsic(&mut self, name: &str, args: &[BasicValueEnum<'c>]) -> Option<BasicValueEnum<'c>> {
        let function = Intrinsic::find(name).expect("LLVM has this function");
        let function = function.get_declaration(&self.unit.module, &[args[0].get_type()]);
        let function = function.expect("it exists for every number");
        let args: Vec<BasicMetadataValueEnum> = args.iter().map(|arg| (*arg).into()).collect();
        let call = done(self.builder.build_call(function, &args, ""));
        call.try_as_basic_value().basic()
    }

    fn integer_method(
        &mut self,
        method: &str,
        value: IntValue<'c>,
        other: Option<IntValue<'c>>,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let ty = value.get_type();
        let zero = ty.const_zero();
        let Some(other) = other else {
            if method != "abs" {
                return None;
            }
            let is_negative = self.compare(IntPredicate::SLT, value, zero);
            let factor = self.builder.build_select(
                is_negative,
                ty.const_all_ones(),
                ty.const_int(1, false),
                "",
            );
            // The smallest number has no opposite.
            let factor = done(factor).into_int_value();
            return Some(self.checked("smul", value, factor).into());
        };
        if let "min" | "max" = method {
            let name = format!("llvm.s{method}");
            return self.intrinsic(&name, &[value.into(), other.into()]);
        }
        let builder = &self.builder;
        let operator = &method[..method.len().min(3)];
        if method == format!("{operator}Wrapping") {
            let result = match operator {
                "add" => builder.build_int_add(value, other, ""),
                "sub" => builder.build_int_sub(value, other, ""),
                "mul" => builder.build_int_mul(value, other, ""),
                _ => return None,
            };
            return Some(done(result).into());
        }
        if !["add", "sub", "mul"].contains(&operator) {
            return None;
        }
        let name = format!("llvm.s{operator}.with.overflow");
        let both = self.intrinsic(&name, &[value.into(), other.into()])?;
        let both = both.into_struct_value();
        let found = done(self.builder.build_extract_value(both, 0, ""));
        let is_wrong = done(self.builder.build_extract_value(both, 1, "")).into_int_value();
        match &method[operator.len()..] {
            "Checked" => {
                let is_right = done(self.builder.build_not(is_wrong, ""));
                Some(self.some_if(is_right, found, result))
            }
            "Saturating" => {
                // The sign of the real result: the one of `value` for a sum or a difference.
                let sign = match operator {
                    "mul" => done(self.builder.build_xor(value, other, "")),
                    _ => value,
                };
                let is_negative = self.compare(IntPredicate::SLT, sign, zero);
                let smallest = ty.const_int(1 << (ty.get_bit_width() - 1), false);
                let largest = smallest.const_not();
                let limit = self
                    .builder
                    .build_select(is_negative, smallest, largest, "");
                let limit = done(limit).into_int_value();
                let result = self
                    .builder
                    .build_select(is_wrong, limit, found.into_int_value(), "");
                Some(done(result))
            }
            _ => None,
        }
    }

    fn real_method(
        &mut self,
        method: &str,
        value: FloatValue<'c>,
        ty: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let double = self.context.f64_type();
        match (method, others) {
            ("isNaN", []) => {
                let test = FloatPredicate::UNO;
                let test = self.builder.build_float_compare(test, value, value, "");
                Some(done(test).into())
            }
            ("isInfinite", []) => {
                let size = self.intrinsic("llvm.fabs", &[value.into()])?;
                let size = size.into_float_value();
                let infinite = value.get_type().const_float(f64::INFINITY);
                let test = FloatPredicate::OEQ;
                let test = self.builder.build_float_compare(test, size, infinite, "");
                Some(done(test).into())
            }
            ("format", [decimals]) => {
                let int = Type::Value(Ty::Prim(Prim::Int));
                let decimals = self.operand(decimals, &int)?;
                let zero = self.context.i32_type().const_zero();
                let is_wrong = self.compare(IntPredicate::SLT, decimals.into_int_value(), zero);
                self.panic_if(is_wrong, "'format' needs a number that is not negative");
                let value = done(self.builder.build_float_cast(value, double, ""));
                let text = self.new_text();
                let args = [text.into(), value.into(), decimals];
                self.runtime("rob_text_add_decimals", &args);
                Some(self.load(text, self.layout(result)))
            }
            ("min" | "max", [other]) => {
                let other = self.operand(other, ty)?;
                let name = format!("llvm.{method}imum");
                self.intrinsic(&name, &[value.into(), other])
            }
            ("pow", [other]) => {
                let other = self.operand(other, ty)?;
                self.intrinsic("llvm.pow", &[value.into(), other])
            }
            ("tan", []) => {
                // LLVM 18 does not have this one.
                let wide = done(self.builder.build_float_cast(value, double, ""));
                let found = self.runtime_as("tan", &[wide.into()], Some(double.into()))?;
                let found = found.into_float_value();
                let to = value.get_type();
                Some(done(self.builder.build_float_cast(found, to, "")).into())
            }
            ("abs", []) => self.intrinsic("llvm.fabs", &[value.into()]),
            ("floor" | "ceil" | "round" | "sqrt" | "exp" | "log" | "sin" | "cos", []) => {
                self.intrinsic(&format!("llvm.{method}"), &[value.into()])
            }
            _ => None,
        }
    }
}
