//! Queues. They have free places at both ends, and their elements stay side by side.

use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::IntPredicate;
use rob_mir::{Operand, Type};

use crate::function::{done, Writer};
use crate::layout::content;

impl<'c> Writer<'c, '_> {
    pub(super) fn queue_method(
        &mut self,
        method: &str,
        queue: PointerValue<'c>,
        element: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(result);
        let is_first = method.ends_with("irst");
        let at_start = self.context.bool_type();
        let at_start = at_start.const_int(u64::from(is_first), false);
        let width = self.width(element);
        match (method, others) {
            ("addFirst" | "addLast", [value]) => {
                let value = self.operand(value, element)?;
                let args = [queue.into(), width.into(), at_start.into()];
                self.runtime("rob_queue_add", &args);
                self.store(self.end_of(queue, element, is_first), value);
                Some(layout.const_zero())
            }
            ("first" | "last" | "removeFirst" | "removeLast", []) => {
                let is_there = self.compare(IntPredicate::SGT, self.size(queue), self.long(0));
                let place = self.memory(layout, "");
                self.store(place, layout.const_zero());
                self.when(is_there, |writer| {
                    let item = writer.end_of(queue, element, is_first);
                    let value = writer.adapt(item, element, &content(result)?, false)?;
                    let value = writer.some(value, result);
                    writer.store(place, value);
                    if method.starts_with("remove") {
                        let args = [queue.into(), width.into(), at_start.into()];
                        writer.runtime("rob_queue_remove", &args);
                    }
                    Some(())
                })?;
                Some(self.load(place, layout))
            }
            _ => None,
        }
    }

    /// The address of the first or of the last element.
    fn end_of(&self, queue: PointerValue<'c>, element: &Type, is_first: bool) -> PointerValue<'c> {
        let index = match is_first {
            true => self.long(0),
            false => {
                let size = self.size(queue);
                done(self.builder.build_int_sub(size, self.long(1), ""))
            }
        };
        self.item_at(self.data(queue), index, element)
    }
}
