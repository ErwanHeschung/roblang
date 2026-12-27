//! Arrays with a fixed size: only the elements, or a list for the large ones. See `Unit::inline`.

use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use rob_mir::{Operand, Type};

use crate::function::Writer;
use crate::layout::{array, element};
use crate::value::TEXT;

impl<'c> Writer<'c, '_> {
    /// A list whose elements are those of the array, for the code that they share. LLVM only keeps
    /// the address, because it knows the size. Another type is already a list.
    pub(crate) fn as_list(&self, address: PointerValue<'c>, ty: &Type) -> PointerValue<'c> {
        let Some((_, size)) = array(ty) else {
            return address;
        };
        let list = self.memory(self.layout(&TEXT), "");
        let items = match self.unit.inline(ty) {
            Some(_) => address,
            None => self.data(address),
        };
        self.store(list, items);
        self.store(self.size_place(list), self.long(u64::from(size)));
        list
    }

    /// Memory for an array, and the address of its first element. They have no value yet.
    pub(super) fn new_array(&mut self, ty: &Type) -> Option<(PointerValue<'c>, PointerValue<'c>)> {
        let (element, size) = array(ty)?;
        if self.unit.inline(ty).is_some() {
            let array = self.memory(self.layout(ty), "");
            return Some((array, array));
        }
        let (list, size) = (self.new_list(), self.long(u64::from(size)));
        self.grow(list, &element, size);
        self.store(self.size_place(list), size);
        Some((list, self.data(list)))
    }

    pub(crate) fn array_of(
        &mut self,
        items: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let element = element(result)?;
        let (to, first) = self.new_array(result)?;
        for (index, item) in (0..).zip(items) {
            let value = self.operand(item, &element)?;
            self.store_item(
                self.item_at(first, self.long(index), &element),
                &element,
                value,
            );
        }
        Some(self.load(to, self.layout(result)))
    }

    /// Copies of the same value.
    pub(crate) fn array_filled(
        &mut self,
        value: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (element, size) = array(result)?;
        let value = self.other(value, &element)?;
        let (to, first) = self.new_array(result)?;
        let size = self.long(u64::from(size));
        self.count(self.long(0), size, |writer, index| {
            let copy = writer.clone(value, &element)?;
            writer.store_item(writer.item_at(first, index, &element), &element, copy);
            Some(())
        })?;
        Some(self.load(to, self.layout(result)))
    }

    pub(super) fn map_array(
        &mut self,
        list: PointerValue<'c>,
        from: &Type,
        transform: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (transform, wanted) = self.lambda_of(transform)?;
        let (to, first) = self.new_array(result)?;
        self.each(list, from, |writer, item, index| {
            let value = writer.ask(transform, &[(item, from)], &wanted)?;
            writer.store_item(writer.item_at(first, index, &wanted), &wanted, value);
            Some(())
        })?;
        Some(self.load(to, self.layout(result)))
    }

    /// Destroys the elements from `first`.
    pub(crate) fn drop_items(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        first: IntValue<'c>,
    ) -> Option<()> {
        let (element, size) = self.unit.inline(ty)?;
        self.count(first, self.long(u64::from(size)), |writer, index| {
            writer.drop(writer.item_at(address, index, &element), &element, &[])
        })
    }
}
