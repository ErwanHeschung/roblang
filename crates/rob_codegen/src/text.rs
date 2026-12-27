//! The methods of `String`.

use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};

const INT: Type = Type::Value(Ty::Prim(Prim::Int));
const CHAR: Type = Type::Value(Ty::Prim(Prim::Char));

impl<'c> Writer<'c, '_> {
    pub(crate) fn text_method(
        &mut self,
        method: &str,
        text: PointerValue<'c>,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let bool = self.context.bool_type();
        let long = self.context.i64_type();
        match (method, others) {
            ("length", []) => {
                let length = self.runtime_as("rob_text_length", &[text.into()], Some(long.into()));
                Some(self.to_int(length?.into_int_value()).into())
            }
            ("isEmpty", []) => {
                let length = self.load(self.part(text, &crate::value::TEXT, 1), long.into());
                let zero = long.const_zero();
                let test = self.compare(IntPredicate::EQ, length.into_int_value(), zero);
                Some(test.into())
            }
            ("contains" | "indexOf", [part]) => {
                let (part, _) = self.address(part)?;
                let args = [text.into(), part.into()];
                let found = self.runtime_as("rob_text_find", &args, Some(long.into()))?;
                let found = found.into_int_value();
                let is_there = self.compare(IntPredicate::SGE, found, long.const_zero());
                match method {
                    "contains" => Some(is_there.into()),
                    _ => {
                        let found = self.to_int(found);
                        Some(self.some_if(is_there, found.into(), result))
                    }
                }
            }
            ("startsWith" | "endsWith", [part]) => {
                let (part, _) = self.address(part)?;
                let name = match method {
                    "startsWith" => "rob_text_starts",
                    _ => "rob_text_ends",
                };
                self.runtime_as(name, &[text.into(), part.into()], Some(bool.into()))
            }
            ("trim" | "trimStart" | "trimEnd", []) => {
                let to = self.new_text();
                let sides = [method != "trimEnd", method != "trimStart"];
                let [start, end] = sides.map(|side| bool.const_int(u64::from(side), false).into());
                self.runtime("rob_text_trim", &[to.into(), text.into(), start, end]);
                Some(self.load(to, self.layout(result)))
            }
            ("toLowerCase" | "toUpperCase", []) => {
                let name = match method {
                    "toLowerCase" => "rob_text_lower",
                    _ => "rob_text_upper",
                };
                let to = self.new_text();
                self.runtime(name, &[to.into(), text.into()]);
                Some(self.load(to, self.layout(result)))
            }
            ("substring", [start, end]) => {
                let (start, end) = (self.operand(start, &INT)?, self.operand(end, &INT)?);
                let to = self.new_text();
                let args = [to.into(), text.into(), start, end];
                let is_there = self.runtime_as("rob_text_part", &args, Some(bool.into()))?;
                let is_wrong = done(self.builder.build_not(is_there.into_int_value(), ""));
                self.panic_if(is_wrong, "this part is not in the text");
                Some(self.load(to, self.layout(result)))
            }
            ("toChars", []) => {
                let layout = self.layout(result);
                let to = self.memory(layout, "");
                self.store(to, layout.const_zero());
                self.runtime("rob_text_characters", &[to.into(), text.into()]);
                Some(self.load(to, layout))
            }
            ("split", [separator]) => {
                let (separator, _) = self.address(separator)?;
                let layout = self.layout(result);
                let to = self.memory(layout, "");
                self.store(to, layout.const_zero());
                let args = [to.into(), text.into(), separator.into()];
                self.runtime("rob_text_split", &args);
                Some(self.load(to, layout))
            }
            ("replace", [old, new]) => {
                let ((old, _), (new, _)) = (self.address(old)?, self.address(new)?);
                let to = self.new_text();
                let args = [to.into(), text.into(), old.into(), new.into()];
                self.runtime("rob_text_replace", &args);
                Some(self.load(to, self.layout(result)))
            }
            ("repeat", [count]) => {
                let count = self.operand(count, &INT)?;
                let zero = self.context.i32_type().const_zero();
                let is_wrong = self.compare(IntPredicate::SLT, count.into_int_value(), zero);
                self.panic_if(is_wrong, "'repeat' needs a number that is not negative");
                let to = self.new_text();
                self.runtime("rob_text_repeat", &[to.into(), text.into(), count]);
                Some(self.load(to, self.layout(result)))
            }
            ("padStart" | "padEnd", [width, fill @ ..]) => {
                let width = self.operand(width, &INT)?;
                let fill = match fill {
                    [fill] => self.operand(fill, &CHAR)?,
                    _ => self
                        .context
                        .i32_type()
                        .const_int(u64::from(' '), false)
                        .into(),
                };
                let is_before = bool.const_int(u64::from(method == "padStart"), false);
                let to = self.new_text();
                let args = [to.into(), text.into(), width, fill, is_before.into()];
                self.runtime("rob_text_pad", &args);
                Some(self.load(to, self.layout(result)))
            }
            ("isNumeric", []) => Some(self.read_integer(text, 32)?.0.into()),
            ("toInt", []) => {
                let (is_right, value) = self.read_integer(text, 32)?;
                let is_wrong = done(self.builder.build_not(is_right, ""));
                self.panic_if(is_wrong, "this text is not an 'Int'");
                Some(self.to_int(value).into())
            }
            ("toIntOrNone", []) => {
                let (is_right, value) = self.read_integer(text, 32)?;
                let value = self.to_int(value);
                Some(self.some_if(is_right, value.into(), result))
            }
            ("toLongOrNone", []) => {
                let (is_right, value) = self.read_integer(text, 64)?;
                Some(self.some_if(is_right, value.into(), result))
            }
            ("toDoubleOrNone", []) => {
                let double = self.context.f64_type();
                let place = self.memory(double.into(), "");
                self.store(place, double.const_zero());
                let args = [text.into(), place.into()];
                let is_right = self.runtime_as("rob_text_to_double", &args, Some(bool.into()))?;
                let value = self.load(place, double.into());
                Some(self.some_if(is_right.into_int_value(), value, result))
            }
            _ => None,
        }
    }

    /// Whether the text is an integer of this number of bits, and which one.
    fn read_integer(
        &mut self,
        text: PointerValue<'c>,
        bits: u64,
    ) -> Option<(IntValue<'c>, IntValue<'c>)> {
        let long = self.context.i64_type();
        let place = self.memory(long.into(), "");
        self.store(place, long.const_zero());
        let bits = self.context.i32_type().const_int(bits, false);
        let bool = self.context.bool_type().into();
        let args = [text.into(), bits.into(), place.into()];
        let is_right = self.runtime_as("rob_text_to_integer", &args, Some(bool))?;
        let value = self.load(place, long.into());
        Some((is_right.into_int_value(), value.into_int_value()))
    }

    /// A number that fits in an `Int`.
    fn to_int(&self, value: IntValue<'c>) -> IntValue<'c> {
        let int = self.context.i32_type();
        done(self.builder.build_int_truncate(value, int, ""))
    }

    /// An optional value of type `ty`, which exists if `test` is true.
    pub(crate) fn some_if(
        &self,
        test: IntValue<'c>,
        value: BasicValueEnum<'c>,
        ty: &Type,
    ) -> BasicValueEnum<'c> {
        let some = self.some(value, ty);
        let none = self.layout(ty).const_zero();
        done(self.builder.build_select(test, some, none, ""))
    }
}
