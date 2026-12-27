//! What the program receives from the system.

use inkwell::values::BasicValueEnum;
use rob_mir::{Operand, Type};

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

    pub(crate) fn variable(&mut self, name: &Operand, result: &Type) -> Option<BasicValueEnum<'c>> {
        let (name, _) = self.address(name)?;
        let to = self.new_text();
        let bool = self.context.bool_type().into();
        let is_there = self.runtime_as("rob_variable", &[name.into(), to.into()], Some(bool))?;
        let value = self.load(to, self.layout(&TEXT));
        Some(self.some_if(is_there.into_int_value(), value, result))
    }
}
