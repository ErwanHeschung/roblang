//! What the program receives from the system.

use inkwell::values::BasicValueEnum;
use rob_mir::{Operand, Type};
use rob_types::{Prim, Ty};

use crate::function::Writer;
use crate::value::TEXT;

impl<'c> Writer<'c, '_> {
    pub(crate) fn arguments(&mut self, result: &Type) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(result);
        let to = self.memory(layout, "");
        self.store(to, layout.const_zero());
        self.runtime("rob_arguments", &[to.into()]);
        Some(self.load(to, layout))
    }

    pub(crate) fn env(&mut self, name: &Operand, result: &Type) -> Option<BasicValueEnum<'c>> {
        let (name, _) = self.address(name)?;
        let to = self.new_text();
        let bool = self.context.bool_type().into();
        let is_there = self.runtime_as("rob_env", &[name.into(), to.into()], Some(bool))?;
        let value = self.load(to, self.layout(&TEXT));
        Some(self.some_if(is_there.into_int_value(), value, result))
    }

    /// `Log.wants(level)`, `Log.info(message)` or `Log.at(level, message)`.
    pub(crate) fn log(
        &mut self,
        method: &str,
        level: &[Operand],
        last: &Operand,
    ) -> Option<BasicValueEnum<'c>> {
        let int = Type::Value(Ty::Prim(Prim::Int));
        if method == "wants" {
            let rank = match last {
                Operand::Literal(_) => self.operand(last, &int)?,
                _ => {
                    let (level, ty) = self.address(last)?;
                    let rank = self.part(level, &ty, 1);
                    self.load(rank, self.layout(&int))
                }
            };
            let bool = self.context.bool_type().into();
            return self.runtime_as("rob_wants_log", &[rank], Some(bool));
        }
        let name = match level {
            [level] => {
                let (level, ty) = self.address(level)?;
                self.part(level, &ty, 0)
            }
            _ => self.address(&Operand::Text(method.to_uppercase()))?.0,
        };
        let (message, _) = self.address(last)?;
        self.runtime("rob_log", &[name.into(), message.into()]);
        Some(self.context.struct_type(&[], false).const_zero().into())
    }
}
