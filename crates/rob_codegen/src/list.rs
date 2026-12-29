//! Lists, and what the other collections share with them: loops, copies, texts...
//!
//! A list has the address of its elements, their number, and how many there is room for. Before the
//! elements, the memory has a header that `runtime.c` uses to destroy them.

use inkwell::basic_block::BasicBlock;
use inkwell::module::Linkage;
use inkwell::values::{BasicValue, BasicValueEnum, InstructionValue, IntValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};
use rob_mir::{LocalId, Operand, Place, Root, Type, KEEP_LIST};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::layout::{array, collection, content, element, items, Collection};
use crate::value::TEXT;

mod array;
mod map;
mod queue;

const INT: Type = Type::Value(Ty::Prim(Prim::Int));

/// How many bytes the header of the elements has.
const HEADER: i64 = 16;

/// What is at an address. Two different ones are never at the same place.
#[derive(Clone, Copy)]
enum Memory {
    /// The address or the size of a list.
    Header,
    Number,
}

impl<'c> Writer<'c, '_> {
    // Parts of a list

    pub(crate) fn data(&self, list: PointerValue<'c>) -> PointerValue<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let data = self.load(list, pointer);
        self.mark(data.as_instruction_value(), Memory::Header);
        data.into_pointer_value()
    }

    fn size_place(&self, list: PointerValue<'c>) -> PointerValue<'c> {
        self.part(list, &TEXT, 1)
    }

    pub(crate) fn size(&self, list: PointerValue<'c>) -> IntValue<'c> {
        let long = self.context.i64_type().into();
        let size = self.load(self.size_place(list), long);
        self.mark(size.as_instruction_value(), Memory::Header);
        size.into_int_value()
    }

    /// Copies the address and the size of a list. They cannot change as long as the variable is used, so
    /// a loop does not have to read them again. If it is the list of another variable, its copy is
    /// enough.
    pub(crate) fn remember(&mut self, local: LocalId, viewed: Option<LocalId>) {
        let Some(copy) = self.lists.get(&local).copied() else {
            return;
        };
        let known = viewed.and_then(|from| self.lists.get(&from).copied());
        let list = known.unwrap_or_else(|| {
            let (place, _) = self.local(local);
            let pointer = self.context.ptr_type(AddressSpace::default()).into();
            self.load(place, pointer).into_pointer_value()
        });
        let (data, size) = (self.data(list), self.size(list));
        self.store(copy, data);
        self.store(self.size_place(copy), size);
    }

    /// The copy of the list, if this method only needs its address and its size.
    pub(crate) fn remembered(&self, list: &Operand, method: &str) -> Option<PointerValue<'c>> {
        match list {
            Operand::Copy(Place {
                root: Root::Local(local),
                path,
            }) if path.is_empty() => {
                let copy = self.lists.get(local).copied();
                copy.filter(|_| KEEP_LIST.contains(&method))
            }
            _ => None,
        }
    }

    /// Puts a value in the memory of a list, or in a field.
    pub(crate) fn store_item(
        &self,
        item: PointerValue<'c>,
        element: &Type,
        value: BasicValueEnum<'c>,
    ) {
        let value = match value {
            // LLVM knows more about bytes than about bits: it can fill a list with a single call.
            BasicValueEnum::IntValue(bit) if bit.get_type().get_bit_width() == 1 => {
                let byte = self.context.i8_type();
                done(self.builder.build_int_z_extend(bit, byte, "")).into()
            }
            value => value,
        };
        let store = done(self.builder.build_store(item, value));
        // There is never a list in the memory of a number. An enum can put one there later, but it
        // writes its whole value, which is not marked.
        let is_number = matches!(element, Type::Value(Ty::Prim(prim)) if *prim != Prim::String);
        if is_number {
            self.mark(Some(store), Memory::Number);
        }
    }

    /// Tells LLVM what an instruction reads or writes. It then knows that a new number in a list
    /// or in an object changes neither the size nor the address of a list, so a loop reads these only
    /// once.
    fn mark(&self, instruction: Option<InstructionValue<'c>>, memory: Memory) {
        let context = self.context;
        let text = |text: &str| context.metadata_string(text).into();
        let root = context.metadata_node(&[text("rob")]);
        let name = match memory {
            Memory::Header => "header of a list",
            Memory::Number => "number",
        };
        let zero = self.long(0).into();
        let kind = context.metadata_node(&[text(name), root.into(), zero]);
        let access = context.metadata_node(&[kind.into(), kind.into(), zero]);
        if let Some(instruction) = instruction {
            instruction
                .set_metadata(access, context.get_kind_id("tbaa"))
                .expect("this instruction uses the memory");
        }
    }

    fn long(&self, value: u64) -> IntValue<'c> {
        self.context.i64_type().const_int(value, false)
    }

    fn width(&self, element: &Type) -> IntValue<'c> {
        self.long(self.unit.data.get_abi_size(&self.layout(element)))
    }

    /// The address of an element. The index is inside.
    pub(crate) fn item_at(
        &self,
        data: PointerValue<'c>,
        index: IntValue<'c>,
        element: &Type,
    ) -> PointerValue<'c> {
        let bytes = done(self.builder.build_int_mul(index, self.width(element), ""));
        self.after(data, bytes)
    }

    fn after(&self, data: PointerValue<'c>, bytes: IntValue<'c>) -> PointerValue<'c> {
        let byte = self.context.i8_type();
        // SAFETY: LLVM only writes the calculation. The address is inside the memory of the list.
        done(unsafe { self.builder.build_gep(byte, data, &[bytes], "") })
    }

    fn new_list(&self) -> PointerValue<'c> {
        let layout = self.layout(&TEXT);
        let list = self.memory(layout, "");
        self.store(list, layout.const_zero());
        list
    }

    fn whole_list(&self, list: PointerValue<'c>) -> BasicValueEnum<'c> {
        self.load(list, self.layout(&TEXT))
    }

    fn grow(&mut self, list: PointerValue<'c>, element: &Type, more: IntValue<'c>) {
        // The function works on a copy. If it knew where the list is, LLVM would think that any
        // other function can change it, and would read it again and again.
        let long = self.context.i64_type().into();
        let copy = self.memory(self.layout(&TEXT), "");
        self.store(copy, self.whole_list(list));
        let args = [copy.into(), self.width(element).into(), more.into()];
        self.runtime("rob_list_grow", &args);
        self.store(list, self.data(copy));
        let capacity = self.load(self.part(copy, &TEXT, 2), long);
        self.store(self.part(list, &TEXT, 2), capacity);
    }

    /// Adds an element at the end.
    fn push(&mut self, list: PointerValue<'c>, element: &Type, value: BasicValueEnum<'c>) {
        let long = self.context.i64_type().into();
        let capacity = self.load(self.part(list, &TEXT, 2), long).into_int_value();
        let is_full = self.compare(IntPredicate::SGE, self.size(list), capacity);
        self.when(is_full, |writer| {
            writer.grow(list, element, writer.long(1));
            Some(())
        });
        let size = self.size(list);
        self.store_item(self.item_at(self.data(list), size, element), element, value);
        let size = done(self.builder.build_int_add(size, self.long(1), ""));
        self.store(self.size_place(list), size);
    }

    /// Writes code that runs for each number from `first`, before `end`.
    fn count(
        &mut self,
        first: IntValue<'c>,
        end: IntValue<'c>,
        write: impl FnOnce(&mut Self, IntValue<'c>) -> Option<()>,
    ) -> Option<()> {
        let long = self.context.i64_type().into();
        let place = self.memory(long, "");
        self.store(place, first);
        let (head, body) = (self.new_block("each"), self.new_block("one"));
        let after = self.new_block("after");
        self.goto(head);
        self.builder.position_at_end(head);
        let index = self.load(place, long).into_int_value();
        let is_inside = self.compare(IntPredicate::SLT, index, end);
        self.branch(is_inside, body, after);
        self.builder.position_at_end(body);
        write(self, index)?;
        let next = done(self.builder.build_int_add(index, self.long(1), ""));
        self.store(place, next);
        self.goto(head);
        self.builder.position_at_end(after);
        Some(())
    }

    /// Writes code that runs for each element, with its address.
    fn each(
        &mut self,
        list: PointerValue<'c>,
        element: &Type,
        write: impl FnOnce(&mut Self, PointerValue<'c>, IntValue<'c>) -> Option<()>,
    ) -> Option<()> {
        let (data, size) = (self.data(list), self.size(list));
        self.count(self.long(0), size, |writer, index| {
            let item = writer.item_at(data, index, element);
            write(writer, item, index)
        })
    }

    /// An index of the program. Stops it if there is no such element.
    fn index(&mut self, index: &Operand, end: IntValue<'c>) -> Option<IntValue<'c>> {
        let index = self.operand(index, &INT)?.into_int_value();
        let long = self.context.i64_type();
        // A size fits in an `Int`, and a negative number is a very large one here.
        let short = done(self.builder.build_int_truncate(end, index.get_type(), ""));
        let is_inside = self.compare(IntPredicate::ULT, index, short);
        self.check_index(is_inside, index, end);
        // It is not negative: the computer has nothing to do for this one.
        Some(done(self.builder.build_int_z_extend(index, long, "")))
    }

    fn check_index(&mut self, is_inside: IntValue<'c>, index: IntValue<'c>, size: IntValue<'c>) {
        let (wrong, right) = (self.new_block("panic"), self.new_block("ok"));
        self.branch(is_inside, right, wrong);
        self.builder.position_at_end(wrong);
        let name = format!("{}\0", self.name);
        let name = self.context.const_string(name.as_bytes(), false);
        let name = self.fixed(name.into());
        let long = self.context.i64_type();
        let index = done(self.builder.build_int_s_extend_or_bit_cast(index, long, ""));
        self.runtime("rob_panic_index", &[name.into(), index.into(), size.into()]);
        done(self.builder.build_unreachable());
        self.builder.position_at_end(right);
    }

    /// How a value is given to a parameter that only reads it. See `World::lent`.
    fn lent(&self, ty: &Type) -> Type {
        if self.is_plain(ty) {
            return ty.clone();
        }
        if let Some(inner) = content(ty) {
            return Type::Option(Box::new(self.lent(&inner)));
        }
        if let Some(items) = items(ty) {
            return Type::Tuple(items.iter().map(|ty| self.lent(ty)).collect());
        }
        match ty {
            Type::Value(ty) => Type::Ref {
                mutable: false,
                ty: ty.clone(),
            },
            ty => ty.clone(),
        }
    }

    fn is_plain(&self, ty: &Type) -> bool {
        if let Some(inner) = content(ty) {
            return self.is_plain(&inner);
        }
        if let Some(items) = items(ty) {
            return items.iter().all(|ty| self.is_plain(ty));
        }
        match (self.unit.info(ty), ty) {
            (Some(info), _) => info.is_plain,
            (None, Type::Value(Ty::Prim(prim))) => *prim != Prim::String,
            (None, Type::Value(ty)) => crate::layout::is_range(ty),
            _ => false,
        }
    }

    /// Whether the references are inside a lent value: an optional value or a tuple.
    fn is_made(&self, ty: &Type) -> bool {
        let lent = self.lent(ty);
        content(&lent).is_some() || items(&lent).is_some()
    }

    /// The address of a value to find, whose type is `lent(ty)` if `is_made(ty)`, and else `ty`.
    fn wanted(&mut self, operand: &Operand, ty: &Type) -> Option<PointerValue<'c>> {
        if !self.is_made(ty) {
            return self.other(operand, ty);
        }
        let value = self.operand(operand, &self.lent(ty))?;
        Some(self.kept(value))
    }

    /// The same for a value of the collection.
    fn as_wanted(&mut self, item: PointerValue<'c>, ty: &Type) -> Option<PointerValue<'c>> {
        if !self.is_made(ty) {
            return Some(item);
        }
        let value = self.adapt(item, ty, &self.lent(ty), false)?;
        Some(self.kept(value))
    }

    fn is_wanted(
        &mut self,
        item: PointerValue<'c>,
        wanted: PointerValue<'c>,
        ty: &Type,
    ) -> Option<IntValue<'c>> {
        let item = self.as_wanted(item, ty)?;
        match self.is_made(ty) {
            true => self.equal(item, wanted, &self.lent(ty)),
            false => self.equal(item, wanted, ty),
        }
    }

    fn kept(&self, value: BasicValueEnum<'c>) -> PointerValue<'c> {
        let place = self.memory(value.get_type(), "");
        self.store(place, value);
        place
    }

    /// Calls a lambda that reads these values.
    pub(crate) fn ask(
        &mut self,
        lambda: PointerValue<'c>,
        args: &[(PointerValue<'c>, &Type)],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let mut values = Vec::new();
        for (address, ty) in args {
            values.push(self.adapt(*address, ty, &self.lent(ty), false)?);
        }
        self.call_with(lambda, &values, result)
    }

    pub(crate) fn lambda_of(&mut self, operand: &Operand) -> Option<(PointerValue<'c>, Type)> {
        let (address, ty) = self.address(operand)?;
        let lambda = self.load(address, self.layout(&ty)).into_pointer_value();
        match ty {
            Type::Value(Ty::Function { result, .. }) => Some((lambda, Type::Value(*result))),
            _ => self.unsupported("this lambda"),
        }
    }

    // Methods

    /// The methods of `T?`.
    pub(crate) fn option_method(
        &mut self,
        method: &str,
        option: PointerValue<'c>,
        ty: &Type,
        lambda: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let inner = content(ty)?;
        let layout = self.layout(result);
        let to = self.memory(layout, "");
        self.store(to, layout.const_zero());
        let is_some = self.is_some(option, ty);
        let (lambda, wanted) = self.lambda_of(lambda)?;
        let item = self.part(option, ty, 1);
        self.when(is_some, |writer| {
            let value = writer.ask(lambda, &[(item, &inner)], &wanted)?;
            match method {
                "flatMap" => writer.store(to, value),
                "map" => {
                    let some = writer.some(value, result);
                    writer.store(to, some);
                }
                _ => writer.when(value.into_int_value(), |writer| {
                    let copy = writer.clone(item, &inner)?;
                    let some = writer.some(copy, result);
                    writer.store(to, some);
                    Some(())
                })?,
            }
            Some(())
        })?;
        Some(self.load(to, layout))
    }

    pub(crate) fn list_of(
        &mut self,
        items: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let element = element(result)?;
        let list = self.new_list();
        self.grow(list, &element, self.long(items.len() as u64));
        let data = self.data(list);
        for (index, item) in (0..).zip(items) {
            let value = self.operand(item, &element)?;
            self.store_item(
                self.item_at(data, self.long(index), &element),
                &element,
                value,
            );
        }
        self.store(self.size_place(list), self.long(items.len() as u64));
        Some(self.whole_list(list))
    }

    /// A list with copies of the same value.
    pub(crate) fn list_filled(
        &mut self,
        size: &Operand,
        value: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let element = element(result)?;
        let size = self.operand(size, &INT)?.into_int_value();
        let zero = size.get_type().const_zero();
        let is_wrong = self.compare(IntPredicate::SLT, size, zero);
        self.panic_if(is_wrong, "a list needs a size that is not negative");
        let long = self.context.i64_type();
        let size = done(self.builder.build_int_s_extend(size, long, ""));
        let value = self.other(value, &element)?;
        let list = self.new_list();
        self.grow(list, &element, size);
        let data = self.data(list);
        self.count(self.long(0), size, |writer, index| {
            let copy = writer.clone(value, &element)?;
            writer.store_item(writer.item_at(data, index, &element), &element, copy);
            Some(())
        })?;
        self.store(self.size_place(list), size);
        Some(self.whole_list(list))
    }

    pub(crate) fn list_method(
        &mut self,
        method: &str,
        list: PointerValue<'c>,
        ty: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let element = element(ty)?;
        let list = self.as_list(list, ty);
        let nothing = self.layout(result).const_zero();
        let size = self.size(list);
        let width = self.width(&element);
        let int = self.context.i32_type();
        match (method, others) {
            ("size", []) => Some(done(self.builder.build_int_truncate(size, int, "")).into()),
            ("isEmpty", []) => Some(self.compare(IntPredicate::EQ, size, self.long(0)).into()),
            ("clear", []) => {
                if self.is_owner(&element) {
                    self.each(list, &element, |writer, item, _| {
                        writer.drop(item, &element, &[])
                    })?;
                }
                if let Some(Collection::Set | Collection::Map) = collection(ty) {
                    self.runtime("rob_map_clear", &[list.into(), width.into()]);
                }
                self.store(self.size_place(list), self.long(0));
                Some(nothing)
            }
            _ if collection(ty) == Some(Collection::Queue) => {
                self.queue_method(method, list, &element, others, result)
            }
            ("map", [transform]) if array(ty).is_some() => {
                self.map_array(list, &element, transform, result)
            }
            _ if !matches!(collection(ty), Some(Collection::List | Collection::Array)) => {
                self.map_method(method, list, ty, others, result)
            }
            ("get" | "getMut", [index]) => {
                let index = self.index(index, size)?;
                let item = self.item_at(self.data(list), index, &element);
                self.adapt(item, &element, result, false)
            }
            ("set", [index, value]) => {
                let index = self.index(index, size)?;
                let value = self.operand(value, &element)?;
                let item = self.item_at(self.data(list), index, &element);
                let old = self.load(item, self.layout(&element));
                self.store_item(item, &element, value);
                Some(old)
            }
            ("swap", [a, b]) => {
                let (a, b) = (self.index(a, size)?, self.index(b, size)?);
                let data = self.data(list);
                let (a, b) = (
                    self.item_at(data, a, &element),
                    self.item_at(data, b, &element),
                );
                let layout = self.layout(&element);
                let (first, second) = (self.load(a, layout), self.load(b, layout));
                self.store_item(a, &element, second);
                self.store_item(b, &element, first);
                Some(nothing)
            }
            ("removeAt" | "removeLast", _) => {
                let index = match others {
                    [index] => self.index(index, size)?,
                    _ => {
                        let is_there = self.compare(IntPredicate::SGT, size, self.long(0));
                        self.check_index(is_there, self.long(0), size);
                        done(self.builder.build_int_sub(size, self.long(1), ""))
                    }
                };
                let item = self.item_at(self.data(list), index, &element);
                let value = self.load(item, self.layout(&element));
                let is_new = self.context.bool_type().const_zero();
                let args = [list.into(), width.into(), index.into(), is_new.into()];
                self.runtime("rob_list_shift", &args);
                Some(value)
            }
            ("add", [value]) => {
                let value = self.operand(value, &element)?;
                self.push(list, &element, value);
                Some(nothing)
            }
            ("insert", [index, value]) => {
                let end = done(self.builder.build_int_add(size, self.long(1), ""));
                let index = self.operand(index, &INT)?.into_int_value();
                let long = self.context.i64_type();
                let index = done(self.builder.build_int_s_extend(index, long, ""));
                let is_inside = self.compare(IntPredicate::ULT, index, end);
                self.check_index(is_inside, index, size);
                let value = self.operand(value, &element)?;
                self.grow(list, &element, self.long(1));
                let is_new = self.context.bool_type().const_int(1, false);
                let args = [list.into(), width.into(), index.into(), is_new.into()];
                self.runtime("rob_list_shift", &args);
                self.store(self.item_at(self.data(list), index, &element), value);
                Some(nothing)
            }
            ("append", [value]) => {
                let value = self.operand(value, &element)?;
                self.push(list, &element, value);
                Some(self.whole_list(list))
            }
            ("appendAll", [other]) => {
                let other = self.operand(other, ty)?;
                let place = self.memory(other.get_type(), "");
                self.store(place, other);
                let args = [list.into(), place.into(), width.into()];
                self.runtime("rob_list_join", &args);
                Some(self.whole_list(list))
            }
            ("addAll", [other]) => {
                let other = self.other(other, ty)?;
                let more = self.size(other);
                self.copy_part(list, other, &element, self.long(0), more)?;
                Some(nothing)
            }
            ("contains", [wanted]) => {
                let wanted = self.wanted(wanted, &element)?;
                let bool = self.context.bool_type();
                let result = self.memory(bool.into(), "");
                self.store(result, bool.const_zero());
                let after = self.new_block("found");
                self.each(list, &element, |writer, item, _| {
                    let is_same = writer.is_wanted(item, wanted, &element)?;
                    writer.store(result, is_same);
                    let next = writer.new_block("other");
                    writer.branch(is_same, after, next);
                    writer.builder.position_at_end(next);
                    Some(())
                })?;
                self.goto(after);
                self.builder.position_at_end(after);
                Some(self.load(result, bool.into()))
            }
            _ => self.list_copy(method, list, &element, others, result),
        }
    }

    /// Adds copies of the elements from `start`, before `end`, at the end of the list `to`.
    fn copy_part(
        &mut self,
        to: PointerValue<'c>,
        from: PointerValue<'c>,
        element: &Type,
        start: IntValue<'c>,
        end: IntValue<'c>,
    ) -> Option<()> {
        let more = done(self.builder.build_int_sub(end, start, ""));
        self.grow(to, element, more);
        let size = self.size(to);
        let (data, new) = (self.data(from), self.item_at(self.data(to), size, element));
        self.count(self.long(0), more, |writer, index| {
            let item = done(writer.builder.build_int_add(start, index, ""));
            let copy = writer.clone(writer.item_at(data, item, element), element)?;
            writer.store_item(writer.item_at(new, index, element), element, copy);
            Some(())
        })?;
        let size = done(self.builder.build_int_add(size, more, ""));
        self.store(self.size_place(to), size);
        Some(())
    }

    /// The methods that read a whole list to make something new.
    fn list_copy(
        &mut self,
        method: &str,
        list: PointerValue<'c>,
        element: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let size = self.size(list);
        match (method, others) {
            ("drop", [count]) => {
                let count = self.operand(count, &INT)?.into_int_value();
                let zero = count.get_type().const_zero();
                let is_wrong = self.compare(IntPredicate::SLT, count, zero);
                self.panic_if(is_wrong, "'drop' needs a number that is not negative");
                let long = self.context.i64_type();
                let count = done(self.builder.build_int_s_extend(count, long, ""));
                let is_inside = self.compare(IntPredicate::SLT, count, size);
                let start = done(self.builder.build_select(is_inside, count, size, ""));
                let to = self.new_list();
                self.copy_part(to, list, element, start.into_int_value(), size)?;
                Some(self.whole_list(to))
            }
            ("slice", [start, end]) => {
                let long = self.context.i64_type();
                let mut place = |operand| {
                    let place = self.operand(operand, &INT)?.into_int_value();
                    Some(done(self.builder.build_int_s_extend(place, long, "")))
                };
                let (start, end) = (place(start)?, place(end)?);
                // A negative number is a very large one here.
                let is_wrong = done(self.builder.build_or(
                    self.compare(IntPredicate::UGT, start, end),
                    self.compare(IntPredicate::UGT, end, size),
                    "",
                ));
                self.panic_if(is_wrong, "this part is not in the list");
                let to = self.new_list();
                self.copy_part(to, list, element, start, end)?;
                Some(self.whole_list(to))
            }
            ("toList", []) => {
                let to = self.new_list();
                self.grow(to, element, size);
                self.each(list, element, |writer, item, _| {
                    let copy = writer.clone(item, element)?;
                    writer.push(to, element, copy);
                    Some(())
                })?;
                Some(self.whole_list(to))
            }
            ("filter", [keep]) => {
                let (keep, bool) = self.lambda_of(keep)?;
                let to = self.new_list();
                self.each(list, element, |writer, item, _| {
                    let is_kept = writer.ask(keep, &[(item, element)], &bool)?;
                    writer.when(is_kept.into_int_value(), |writer| {
                        let copy = writer.clone(item, element)?;
                        writer.push(to, element, copy);
                        Some(())
                    })
                })?;
                Some(self.whole_list(to))
            }
            ("any" | "all" | "find", [test]) => self.search(method, list, element, test, result),
            ("last", []) => {
                let is_there = self.compare(IntPredicate::SGT, size, self.long(0));
                let layout = self.layout(result);
                let place = self.memory(layout, "");
                self.store(place, layout.const_zero());
                self.when(is_there, |writer| {
                    let index = done(writer.builder.build_int_sub(size, writer.long(1), ""));
                    let item = writer.item_at(writer.data(list), index, element);
                    writer.keep_some(place, item, element, result)
                })?;
                Some(self.load(place, layout))
            }
            ("map", [transform]) => {
                let (transform, wanted) = self.lambda_of(transform)?;
                let to = self.new_list();
                self.grow(to, &wanted, size);
                self.each(list, element, |writer, item, _| {
                    let value = writer.ask(transform, &[(item, element)], &wanted)?;
                    writer.push(to, &wanted, value);
                    Some(())
                })?;
                Some(self.whole_list(to))
            }
            ("reduce", [initial, combine]) => {
                let (combine, _) = self.lambda_of(combine)?;
                let layout = self.layout(result);
                let so_far = self.memory(layout, "");
                let initial = self.operand(initial, result)?;
                self.store(so_far, initial);
                self.each(list, element, |writer, item, _| {
                    let args = [(so_far, result), (item, element)];
                    let value = writer.ask(combine, &args, result)?;
                    writer.drop(so_far, result, &[])?;
                    writer.store(so_far, value);
                    Some(())
                })?;
                Some(self.load(so_far, layout))
            }
            ("sum", []) => {
                let layout = self.layout(result);
                let total = self.memory(layout, "");
                self.store(total, layout.const_zero());
                self.each(list, element, |writer, item, _| {
                    let sum = match (writer.load(total, layout), writer.load(item, layout)) {
                        (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => {
                            writer.checked("sadd", a, b).into()
                        }
                        (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => {
                            done(writer.builder.build_float_add(a, b, "")).into()
                        }
                        _ => return writer.unsupported("this sum"),
                    };
                    let sum: BasicValueEnum = sum;
                    writer.store(total, sum);
                    Some(())
                })?;
                Some(self.load(total, layout))
            }
            ("join", [separator]) => {
                let (separator, _) = self.address(separator)?;
                let text = self.new_text();
                self.each(list, element, |writer, item, index| {
                    let is_next = writer.compare(IntPredicate::NE, index, writer.long(0));
                    writer.when(is_next, |writer| {
                        writer.runtime("rob_text_add", &[text.into(), separator.into()]);
                        Some(())
                    })?;
                    writer.add_text(text, item, element)
                })?;
                Some(self.load(text, self.layout(&TEXT)))
            }
            ("sorted", []) => self.sorted(list, element, None),
            ("sortedBy", [key]) => self.sorted(list, element, Some(key)),
            _ => None,
        }
    }

    /// `any`, `all` and `find`: they stop at the first element that gives the answer.
    fn search(
        &mut self,
        method: &str,
        list: PointerValue<'c>,
        element: &Type,
        test: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (test, bool) = self.lambda_of(test)?;
        let layout = self.layout(result);
        let place = self.memory(layout, "");
        let start = match method {
            "all" => self.context.bool_type().const_int(1, false).into(),
            _ => layout.const_zero(),
        };
        self.store(place, start);
        let after = self.new_block("found");
        self.each(list, element, |writer, item, _| {
            let is_true = writer.ask(test, &[(item, element)], &bool)?;
            let (found, next) = (writer.new_block("answer"), writer.new_block("other"));
            match method {
                "all" => writer.branch(is_true.into_int_value(), next, found),
                _ => writer.branch(is_true.into_int_value(), found, next),
            }
            writer.builder.position_at_end(found);
            match method {
                "find" => writer.keep_some(place, item, element, result)?,
                _ => writer.store(place, is_true),
            }
            writer.goto(after);
            writer.builder.position_at_end(next);
            Some(())
        })?;
        self.goto(after);
        self.builder.position_at_end(after);
        Some(self.load(place, layout))
    }

    /// Writes `Some` with a view of this element at `place`.
    fn keep_some(
        &mut self,
        place: PointerValue<'c>,
        item: PointerValue<'c>,
        element: &Type,
        result: &Type,
    ) -> Option<()> {
        let value = self.adapt(item, element, &content(result)?, false)?;
        let value = self.some(value, result);
        self.store(place, value);
        Some(())
    }

    /// Each key is only calculated once. Without one, the elements are compared.
    fn sorted(
        &mut self,
        list: PointerValue<'c>,
        element: &Type,
        key: Option<&Operand>,
    ) -> Option<BasicValueEnum<'c>> {
        let key = match key {
            Some(key) => Some(self.lambda_of(key)?),
            None => None,
        };
        let key_type = key.as_ref().map_or(element, |(_, ty)| ty).clone();
        let Type::Value(key_name) = &key_type else {
            return None;
        };
        let size = self.size(list);
        let keys = match key {
            Some((key, _)) => {
                let keys = self.new_list();
                self.grow(keys, &key_type, size);
                self.each(list, element, |writer, item, _| {
                    let value = writer.ask(key, &[(item, element)], &key_type)?;
                    writer.push(keys, &key_type, value);
                    Some(())
                })?;
                keys
            }
            None => list,
        };
        // Called with no key only to have its address.
        let compare = self.order_of(key_name)?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let width = self.width(&key_type);
        // As in `runtime.c`: numbers are sorted without a call for each comparison.
        let kind = match key_name {
            Ty::Prim(Prim::String) => 1,
            Ty::Prim(Prim::Byte | Prim::Short | Prim::Int | Prim::Long | Prim::Char) => 2,
            Ty::Prim(Prim::Float | Prim::Double) => 3,
            _ => 0,
        };
        let args = [
            self.data(keys).into(),
            width.into(),
            size.into(),
            self.context.i32_type().const_int(kind, false).into(),
            compare.into(),
        ];
        let order = self.runtime_as("rob_sort", &args, Some(pointer.into()))?;
        let order = order.into_pointer_value();
        let to = self.new_list();
        self.grow(to, element, size);
        let data = self.data(list);
        self.count(self.long(0), size, |writer, index| {
            let int = writer.context.i32_type();
            let bytes = writer.builder.build_int_mul(index, writer.long(4), "");
            let place = writer.after(order, done(bytes));
            let from = writer.load(place, int.into()).into_int_value();
            let long = writer.context.i64_type();
            let from = done(writer.builder.build_int_s_extend(from, long, ""));
            let copy = writer.clone(writer.item_at(data, from, element), element)?;
            writer.push(to, element, copy);
            Some(())
        })?;
        self.runtime("rob_sort_end", &[order.into()]);
        if key.is_some() {
            self.drop_list(
                keys,
                &Type::Value(list_type(key_name)),
                &key_type,
                self.long(0),
            )?;
        }
        Some(self.whole_list(to))
    }

    /// The function that says which of two values comes first.
    fn order_of(&mut self, ty: &Ty) -> Option<PointerValue<'c>> {
        let name = format!("rob.{ty}#order");
        let known = self.unit.helpers.borrow().get(&name).copied();
        if let Some(function) = known {
            return Some(function.as_global_value().as_pointer_value());
        }
        let int = self.context.i32_type();
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let function_type = int.fn_type(&[pointer, pointer], false);
        let linkage = Some(Linkage::Internal);
        let module = &self.unit.module;
        let function = module.add_function(&name, function_type, linkage);
        self.unit.helpers.borrow_mut().insert(name, function);
        let mut writer = Writer::new(self.unit, function, self.name);
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let params: Vec<_> = function.get_param_iter().collect();
        let (a, b) = (
            params[0].into_pointer_value(),
            params[1].into_pointer_value(),
        );
        if let Some(value) = writer.order_values(a, b, &Type::Value(ty.clone())) {
            done(writer.builder.build_return(Some(&value)));
        }
        for what in writer.finish(first).err().into_iter().flatten() {
            let _ = self.unsupported::<()>(&what);
        }
        Some(function.as_global_value().as_pointer_value())
    }

    /// Like `compareTo`.
    fn order_values(
        &mut self,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
        ty: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        if crate::layout::behind(ty).is_some() {
            let ((a, _), (b, ty)) = (self.opened(a, ty)?, self.opened(b, ty)?);
            return self.order_values(a, b, &ty);
        }
        if *ty == TEXT {
            return Some(self.order(a, b)?.into());
        }
        if let Some(info) = self.unit.info(ty) {
            return match self.written(info, "compareTo", &[(a, ty), (b, ty)]) {
                Some(value) => value,
                None => self.unsupported("this order"),
            };
        }
        let layout = self.layout(ty);
        self.compare_plain(self.load(a, layout), self.load(b, layout))
    }

    // What every type can do. A list can contain another one of the same type, so each of these is
    // a function.

    pub(crate) fn clone_list(
        &mut self,
        list: PointerValue<'c>,
        ty: &Type,
        element: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(ty);
        self.helper_for("clone", &ty.owned(), &[list], layout, |writer, args| {
            if array(ty).is_some() {
                let from = writer.as_list(args[0], ty);
                let (to, items) = writer.new_array(ty)?;
                writer.each(from, element, |writer, item, index| {
                    let copy = writer.clone(item, element)?;
                    writer.store_item(writer.item_at(items, index, element), element, copy);
                    Some(())
                })?;
                return Some(writer.load(to, layout));
            }
            let to = writer.new_list();
            let size = writer.size(args[0]);
            match collection(ty) {
                Some(Collection::Set | Collection::Map) => {
                    let width = writer.width(element).into();
                    writer.runtime("rob_map_copy", &[to.into(), args[0].into(), width]);
                }
                _ => writer.grow(to, element, size),
            }
            let data = writer.data(to);
            writer.each(args[0], element, |writer, item, index| {
                let copy = writer.clone(item, element)?;
                writer.store(writer.item_at(data, index, element), copy);
                Some(())
            })?;
            writer.store(writer.size_place(to), size);
            Some(writer.whole_list(to))
        })
    }

    pub(crate) fn equal_lists(
        &mut self,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
        ty: &Type,
        element: &Type,
    ) -> Option<IntValue<'c>> {
        let bool = self.context.bool_type();
        let write = |writer: &mut Self, args: &[PointerValue<'c>]| {
            let give = |writer: &Self, value: bool| {
                let value = bool.const_int(u64::from(value), false);
                done(writer.builder.build_return(Some(&value)));
            };
            let args = [writer.as_list(args[0], ty), writer.as_list(args[1], ty)];
            let (a, b) = (writer.size(args[0]), writer.size(args[1]));
            let is_same = writer.compare(IntPredicate::EQ, a, b);
            let (same, other) = (writer.new_block("same"), writer.new_block("other"));
            writer.branch(is_same, same, other);
            writer.builder.position_at_end(other);
            give(writer, false);
            writer.builder.position_at_end(same);
            let others = writer.data(args[1]);
            writer.each(args[0], element, |writer, item, index| {
                // The order of a map or of a set does not matter.
                let index = match collection(ty) {
                    Some(Collection::Set | Collection::Map) => {
                        let index = writer.find_key_of(args[1], ty, item)?;
                        let found = writer.new_block("found");
                        writer.branch(writer.is_found(index), found, other);
                        writer.builder.position_at_end(found);
                        index
                    }
                    _ => index,
                };
                let same = writer.item_at(others, index, element);
                let is_same = writer.equal(item, same, element)?;
                let next = writer.new_block("next");
                writer.branch(is_same, next, other);
                writer.builder.position_at_end(next);
                Some(())
            })?;
            Some(bool.const_int(1, false).into())
        };
        let result = self.helper_for("equals", &ty.owned(), &[a, b], bool.into(), write);
        result.map(BasicValueEnum::into_int_value)
    }

    pub(crate) fn hash_list(
        &mut self,
        to: PointerValue<'c>,
        list: PointerValue<'c>,
        ty: &Type,
        element: &Type,
    ) -> Option<()> {
        let nothing = self.context.bool_type();
        let write = |writer: &mut Self, args: &[PointerValue<'c>]| {
            let list = writer.as_list(args[1], ty);
            let size = writer.size(list);
            writer.runtime("rob_hash_add", &[args[0].into(), size.into()]);
            writer.each(list, element, |writer, item, _| {
                writer.hash(args[0], item, element)
            })?;
            Some(nothing.const_zero().into())
        };
        self.helper_for("hash", &ty.owned(), &[to, list], nothing.into(), write)?;
        Some(())
    }

    /// `[1, 2, 3]`, `{1, 2, 3}` for a set, and `{a: 1, b: 2}` for a map.
    pub(crate) fn add_list_text(
        &mut self,
        to: PointerValue<'c>,
        list: PointerValue<'c>,
        ty: &Type,
        element: &Type,
    ) -> Option<()> {
        let nothing = self.context.bool_type();
        let write = |writer: &mut Self, args: &[PointerValue<'c>]| {
            let to = args[0];
            let (open, close) = match collection(ty) {
                Some(Collection::Set | Collection::Map) => ("{", "}"),
                _ => ("[", "]"),
            };
            writer.add_fixed(to, open);
            writer.each(
                writer.as_list(args[1], ty),
                element,
                |writer, item, index| {
                    let is_next = writer.compare(IntPredicate::NE, index, writer.long(0));
                    writer.when(is_next, |writer| {
                        writer.add_fixed(to, ", ");
                        Some(())
                    })?;
                    if let (Some(Collection::Map), Some(parts)) = (collection(ty), items(element)) {
                        writer.add_text(to, writer.part(item, element, 0), &parts[0])?;
                        writer.add_fixed(to, ": ");
                        return writer.add_text(to, writer.part(item, element, 1), &parts[1]);
                    }
                    writer.add_text(to, item, element)
                },
            )?;
            writer.add_fixed(to, close);
            Some(nothing.const_zero().into())
        };
        self.helper_for("toString", &ty.owned(), &[to, list], nothing.into(), write)?;
        Some(())
    }

    /// Destroys the elements from `first`, and the memory of the list.
    pub(crate) fn drop_list(
        &mut self,
        list: PointerValue<'c>,
        ty: &Type,
        element: &Type,
        first: IntValue<'c>,
    ) -> Option<()> {
        let destroy = match self.is_owner(element) {
            true => self.elements_end(ty, element),
            false => list.get_type().const_null(),
        };
        let mut args = vec![list.into(), first.into(), destroy.into()];
        if collection(ty) == Some(Collection::Queue) {
            args.push(self.width(element).into());
            self.runtime("rob_queue_end", &args);
        } else {
            self.runtime("rob_list_end", &args);
        }
        Some(())
    }

    /// The function that destroys the elements that the header says, and their memory.
    fn elements_end(&mut self, ty: &Type, element: &Type) -> PointerValue<'c> {
        let name = format!("rob.{ty}#items");
        let known = self.unit.helpers.borrow().get(&name).copied();
        let function = known.unwrap_or_else(|| {
            let bool = self.context.bool_type();
            let long = self.context.i64_type();
            let pointer = self.context.ptr_type(AddressSpace::default()).into();
            let linkage = Some(Linkage::Internal);
            let function_type = bool.fn_type(&[pointer], false);
            let module = &self.unit.module;
            let function = module.add_function(&name, function_type, linkage);
            // Before its code, which can need itself.
            self.unit.helpers.borrow_mut().insert(name, function);
            let mut writer = Writer::new(self.unit, function, self.name);
            let start = writer.new_block("first");
            writer.builder.position_at_end(start);
            let data = function.get_nth_param(0).expect("the elements");
            let data = data.into_pointer_value();
            let number = |writer: &Self, bytes: i64| {
                let bytes = long.const_int(bytes.cast_unsigned(), true);
                let place = writer.after(data, bytes);
                let number = writer.load(place, self.context.i32_type().into());
                done(
                    writer
                        .builder
                        .build_int_s_extend(number.into_int_value(), long, ""),
                )
            };
            let first = number(&writer, -HEADER);
            let end = number(&writer, 4 - HEADER);
            let _ = writer.count(first, end, |writer, index| {
                writer.drop(writer.item_at(data, index, element), element, &[])
            });
            writer.runtime("rob_list_free", &[data.into()]);
            done(writer.builder.build_return(Some(&bool.const_zero())));
            for what in writer.finish(start).err().into_iter().flatten() {
                let _ = self.unsupported::<()>(&what);
            }
            function
        });
        function.as_global_value().as_pointer_value()
    }

    // Loops. The iterator has the collection, then the next position.

    /// Goes to `inside` with the next element, or to `end`.
    pub(crate) fn next_element(
        &mut self,
        iterator: PointerValue<'c>,
        ty: &Type,
        to: LocalId,
        inside: BasicBlock<'c>,
        end: BasicBlock<'c>,
    ) -> Option<()> {
        let Type::Iterator { from, .. } = ty else {
            return self.unsupported("this loop");
        };
        let from = Type::Value(from.clone());
        let place = self.part(iterator, ty, 1);
        let iterator = match (self.unit.inline(&from), ty) {
            (Some(_), Type::Iterator { is_owner, .. }) => {
                let pointer = self.context.ptr_type(AddressSpace::default()).into();
                let items = match is_owner {
                    true => iterator,
                    false => self.load(iterator, pointer).into_pointer_value(),
                };
                self.as_list(items, &from)
            }
            _ => iterator,
        };
        let long = self.context.i64_type();
        let index = self.load(place, long.into()).into_int_value();
        let is_inside = self.compare(IntPredicate::SLT, index, self.size(iterator));
        let read = self.new_block("next");
        self.branch(is_inside, read, end);
        self.builder.position_at_end(read);
        let data = self.data(iterator);
        let (_, wanted) = self.local(to);
        let value = match element(&from) {
            Some(element) => {
                let next = done(self.builder.build_int_add(index, self.long(1), ""));
                self.store(place, next);
                let item = self.item_at(data, index, &element);
                self.adapt(item, &element, wanted, false)?
            }
            None => self.next_character(data, place, index)?,
        };
        self.set(to, value);
        self.goto(inside);
        Some(())
    }

    /// The character at `index`, that `place` contains. Most of them have a single byte.
    fn next_character(
        &mut self,
        data: PointerValue<'c>,
        place: PointerValue<'c>,
        index: IntValue<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let int = self.context.i32_type();
        let args = [data.into(), place.into()];
        if !self.unit.is_release {
            return self.runtime_as("rob_text_next", &args, Some(int.into()));
        }
        let byte = self.context.i8_type();
        // SAFETY: LLVM only writes the calculation. The place is in the text.
        let address = done(unsafe { self.builder.build_gep(byte, data, &[index], "") });
        let first = self.load(address, byte.into()).into_int_value();
        let first = done(self.builder.build_int_z_extend(first, int, ""));
        let is_byte = self.compare(IntPredicate::ULT, first, int.const_int(0x80, false));
        let (simple, other) = (self.new_block("byte"), self.new_block("character"));
        let after = self.new_block("read");
        self.branch(is_byte, simple, other);
        self.builder.position_at_end(simple);
        let next = done(self.builder.build_int_add(index, self.long(1), ""));
        self.store(place, next);
        self.goto(after);
        self.builder.position_at_end(other);
        let value = self.runtime_as("rob_text_next", &args, Some(int.into()))?;
        self.goto(after);
        self.builder.position_at_end(after);
        let result = done(self.builder.build_phi(int, ""));
        result.add_incoming(&[(&first, simple), (&value, other)]);
        Some(result.as_basic_value())
    }

    /// Destroys the elements that a loop did not read.
    pub(crate) fn drop_iterator(
        &mut self,
        iterator: PointerValue<'c>,
        from: &Type,
        ty: &Type,
    ) -> Option<()> {
        let Some(element) = element(from) else {
            return self.drop(iterator, from, &[]);
        };
        let long = self.context.i64_type().into();
        let first = self.load(self.part(iterator, ty, 1), long);
        if self.unit.inline(from).is_some() {
            return self.drop_items(iterator, from, first.into_int_value());
        }
        self.drop_list(iterator, from, &element, first.into_int_value())
    }
}

/// The type of a list of these elements, for the name of the function that destroys them.
fn list_type(element: &Ty) -> Ty {
    Ty::Named {
        name: "List".to_owned(),
        decl: rob_resolve::std_type("List").expect("the standard library has it"),
        args: vec![element.clone()],
    }
}
