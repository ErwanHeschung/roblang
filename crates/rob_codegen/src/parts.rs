//! What the compiler does with each part of a value: `clone`, `==`, `hash`, `toString` and `drop`.
//!
//! Each class and each enum has one function for each of them. If the program writes it, that one
//! runs.

use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, IntValue, PointerValue};
use inkwell::{AddressSpace, FloatPredicate, IntPredicate};
use rob_mir::{LocalId, Step, Type, TypeInfo, TypeKind};
use rob_types::{Prim, Ty};

use crate::boxes::Slot;
use crate::function::{done, Writer};
use crate::lambda::is_function;
use crate::layout::{behind, cell, content, element, is_file, is_pointer, is_range, items};
use crate::objects::Action;
use crate::thread::{atomic, mutex, task};
use crate::value::TEXT;

/// The parts of a value that `drop` must keep: always, or only if the flag is true.
type Parts<'a> = [Kept<'a>];
pub(crate) type Kept<'a> = (&'a [Step], Option<LocalId>);

impl<'c, 'p> Writer<'c, 'p> {
    /// Runs the function that does `what` for a class or an enum. `write` writes it, once: it
    /// receives the addresses of the objects.
    fn helper(
        &mut self,
        what: &str,
        info: &'p TypeInfo,
        args: &[PointerValue<'c>],
        result: BasicTypeEnum<'c>,
        write: impl FnOnce(&mut Self, &[PointerValue<'c>]) -> Option<BasicValueEnum<'c>>,
    ) -> Option<BasicValueEnum<'c>> {
        self.helper_for(what, &info.ty, args, result, write)
    }

    /// The same for any type.
    pub(crate) fn helper_for(
        &mut self,
        what: &str,
        ty: &Ty,
        args: &[PointerValue<'c>],
        result: BasicTypeEnum<'c>,
        write: impl FnOnce(&mut Self, &[PointerValue<'c>]) -> Option<BasicValueEnum<'c>>,
    ) -> Option<BasicValueEnum<'c>> {
        let name = format!("rob.{ty}#{what}");
        let known = self.unit.helpers.borrow().get(&name).copied();
        let function = match known {
            Some(function) => function,
            None => {
                let pointer = self.context.ptr_type(AddressSpace::default());
                let params: Vec<BasicMetadataTypeEnum> = vec![pointer.into(); args.len()];
                let ty = result.fn_type(&params, false);
                let linkage = Some(Linkage::Internal);
                let function = self.unit.module.add_function(&name, ty, linkage);
                // Before its code, which can need itself.
                self.unit.helpers.borrow_mut().insert(name, function);
                let mut writer = Writer::new(self.unit, function, self.name);
                let first = writer.new_block("first");
                writer.builder.position_at_end(first);
                let params = function.get_param_iter();
                let params: Vec<_> = params.map(BasicValueEnum::into_pointer_value).collect();
                if let Some(value) = write(&mut writer, &params) {
                    done(writer.builder.build_return(Some(&value)));
                }
                for what in writer.finish(first).err().into_iter().flatten() {
                    let _ = self.unsupported::<()>(&what);
                }
                function
            }
        };
        let args: Vec<BasicMetadataValueEnum> = args.iter().map(|arg| (*arg).into()).collect();
        let call = done(self.builder.build_call(function, &args, ""));
        call.try_as_basic_value().basic()
    }

    /// Runs the function that the program writes for this method, if there is one. `None` in the
    /// first place without one.
    pub(crate) fn written(
        &mut self,
        info: &TypeInfo,
        method: &str,
        args: &[(PointerValue<'c>, &Type)],
    ) -> Option<Option<BasicValueEnum<'c>>> {
        let (_, name) = info.written.iter().find(|(known, _)| *known == method)?;
        let Some((function, code)) = self.unit.function(name) else {
            // What it misses is already reported.
            return Some(None);
        };
        let mut values: Vec<BasicMetadataValueEnum> = Vec::new();
        for ((address, ty), param) in args.iter().zip(&code.locals[1..]) {
            match self.adapt(*address, ty, &param.ty, false) {
                Some(value) => values.push(value.into()),
                None => return Some(None),
            }
        }
        let call = done(self.builder.build_call(function, &values, ""));
        Some(call.try_as_basic_value().basic())
    }

    /// Writes code for each part of an object, or for each part of the variant that it is. With
    /// several objects, they are the same variant, and `write` receives the same part of each one.
    /// `start` runs before, with the name.
    fn each_part(
        &mut self,
        info: &'p TypeInfo,
        objects: &[PointerValue<'c>],
        mut start: impl FnMut(&mut Self, &str, usize) -> Option<()>,
        mut write: impl FnMut(&mut Self, usize, &[Slot<'c>]) -> Option<()>,
        mut end: impl FnMut(&mut Self, usize) -> Option<()>,
    ) -> Option<()> {
        match &info.kind {
            TypeKind::Interface => self.unsupported("this object"),
            TypeKind::Class(fields) => {
                let name = match &info.ty {
                    // A text such as `User(1)` has the name without its package.
                    Ty::Named { name, .. } => name.rsplit('.').next().unwrap_or(name),
                    _ => return None,
                };
                start(self, name, 0)?;
                for (index, (_, field)) in fields.iter().enumerate() {
                    let slots = objects.iter();
                    let slots = slots.map(|object| self.field(info, *object, index, field));
                    let slots: Vec<_> = slots.collect();
                    write(self, index, &slots)?;
                }
                end(self, fields.len())
            }
            TypeKind::Enum(variants) => {
                let all: Vec<_> = (0..variants.len()).collect();
                self.for_variants(objects[0], &all, |writer, number| {
                    let (name, types) = &variants[number];
                    start(writer, name, number)?;
                    for index in 0..types.len() {
                        let slots = objects.iter().map(|object| {
                            writer.variant_part(info, *object, (number, types), index)
                        });
                        let slots: Vec<_> = slots.collect();
                        write(writer, index, &slots)?;
                    }
                    end(writer, types.len())
                })
            }
        }
    }

    // Copies

    /// A copy of a value, that shares nothing with it. If it is borrowed, or its parts are, the
    /// copy has the values themselves.
    pub(crate) fn clone(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (address, ty) = self.followed(address, ty);
        let owned = Type::Value(ty.owned());
        let layout = self.layout(&owned);
        if ty == TEXT {
            let text = self.new_text();
            self.runtime("rob_text_add", &[text.into(), address.into()]);
            return Some(self.load(text, layout));
        }
        if let Some(element) = element(&ty) {
            return self.clone_list(address, &ty, &element);
        }
        if self.varies(&ty) {
            let (table, object) = (self.table_of(address), self.object_of(address));
            return self.run_action(Action::Clone, &ty, table, &[object]);
        }
        if let Some(object) = behind(&ty) {
            // Another handle for the same object.
            let place = self.shared_object(address, &object);
            match ty {
                Type::Value(Ty::Weak(_)) => {
                    self.runtime("rob_watch", &[place.into()]);
                }
                _ => {
                    self.count_owners(place, 1, self.unit.is_for_threads(&object));
                }
            }
            return Some(self.load(address, layout));
        }
        if let Some(info) = self.unit.info(&ty) {
            return self.clone_object(info, address);
        }
        if let (Some(inner), Some(_)) = (content(&ty), content(&owned)) {
            let copy = self.memory(layout, "");
            self.store(copy, layout.const_zero());
            let is_some = self.is_some(address, &ty);
            self.when(is_some, |writer| {
                let value = writer.clone(writer.part(address, &ty, 1), &inner)?;
                let some = writer.some(value, &owned);
                writer.store(copy, some);
                Some(())
            })?;
            return Some(self.load(copy, layout));
        }
        if let Some(parts) = items(&ty) {
            let mut whole = layout.into_struct_type().get_undef();
            for (index, item) in parts.iter().enumerate() {
                let value = self.clone(self.part(address, &ty, index), item)?;
                let index = u32::try_from(index).expect("a tuple has few parts");
                let filled = self.builder.build_insert_value(whole, value, index, "");
                whole = done(filled).into_struct_value();
            }
            return Some(whole.into());
        }
        match self.is_owner(&ty) {
            true => self.unsupported("this copy"),
            false => Some(self.load(address, layout)),
        }
    }

    /// Copies an object whose class is known. The copy of an open class is a complete value, with
    /// its table.
    pub(crate) fn clone_object(
        &mut self,
        info: &'p TypeInfo,
        address: PointerValue<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let (whole, ty) = self.whole(info, address)?;
        if let Some(value) = self.written(info, "clone", &[(whole, &ty)]) {
            return value;
        }
        let layout = self.object_layout(info);
        if !self.is_owner(&ty) {
            return Some(self.load(address, layout));
        }
        let copy = self.helper("clone", info, &[address], layout, |writer, args| {
            let copy = writer.memory(layout, "");
            writer.each_part(
                info,
                &[args[0], copy],
                |writer, _, number| {
                    if let TypeKind::Enum(_) = info.kind {
                        writer.set_variant(copy, number);
                    }
                    Some(())
                },
                |writer, _, slots| {
                    let value = writer.clone(writer.read_slot(&slots[0]), &slots[0].ty)?;
                    writer.start_slot(&slots[1], value)
                },
                |_, _| Some(()),
            )?;
            Some(writer.load(copy, layout))
        })?;
        match info.varies {
            true => self.boxed(&info.ty, copy),
            false => Some(copy),
        }
    }

    /// The value that contains an object whose class is known, for the methods of the program.
    fn whole(
        &mut self,
        info: &'p TypeInfo,
        object: PointerValue<'c>,
    ) -> Option<(PointerValue<'c>, Type)> {
        let ty = Type::Value(info.ty.clone());
        if !info.varies {
            return Some((object, ty));
        }
        let value = self.pair(&info.ty, object, None)?;
        let place = self.memory(value.get_type(), "");
        self.store(place, value);
        Some((place, ty))
    }

    // Comparisons

    /// Whether two values of the same type are equal.
    pub(crate) fn equal(
        &mut self,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
        ty: &Type,
    ) -> Option<IntValue<'c>> {
        let (a, _) = self.followed(a, ty);
        let (b, ty) = self.followed(b, ty);
        if let Type::Value(Ty::Shared(_)) = &ty {
            let ((a, _), (b, ty)) = (self.opened(a, &ty)?, self.opened(b, &ty)?);
            return self.equal(a, b, &ty);
        }
        if let Some(element) = element(&ty) {
            return self.equal_lists(a, b, &ty, &element);
        }
        let bool = self.context.bool_type();
        let yes = bool.const_int(1, false);
        if self.varies(&ty) {
            // Two objects of different classes are different.
            let result = self.memory(bool.into(), "");
            let (table, other) = (self.table_of(a), self.table_of(b));
            let test = self
                .builder
                .build_int_compare(IntPredicate::EQ, table, other, "");
            let is_same = done(test);
            self.store(result, is_same);
            self.when(is_same, |writer| {
                let objects = [writer.object_of(a), writer.object_of(b)];
                let is_same = writer.run_action(Action::Equals, &ty, table, &objects)?;
                writer.store(result, is_same);
                Some(())
            })?;
            return Some(self.load(result, bool.into()).into_int_value());
        }
        if let Some(info) = self.unit.info(&ty) {
            return self.equal_objects(info, a, b);
        }
        if let Some(inner) = content(&ty) {
            let is_a = self.is_some(a, &ty);
            let is_b = self.is_some(b, &ty);
            let result = self.memory(bool.into(), "");
            let is_same = self.compare(IntPredicate::EQ, is_a, is_b);
            self.store(result, is_same);
            let are_both = done(self.builder.build_and(is_a, is_b, ""));
            self.when(are_both, |writer| {
                let (a, b) = (writer.part(a, &ty, 1), writer.part(b, &ty, 1));
                let is_same = writer.equal(a, b, &inner)?;
                writer.store(result, is_same);
                Some(())
            })?;
            return Some(self.load(result, bool.into()).into_int_value());
        }
        if let Some(items) = items(&ty) {
            let mut all = yes;
            for (index, item) in items.iter().enumerate() {
                let (a, b) = (self.part(a, &ty, index), self.part(b, &ty, index));
                let is_same = self.equal(a, b, item)?;
                all = done(self.builder.build_and(all, is_same, ""));
            }
            return Some(all);
        }
        if matches!(&ty, Type::Value(ty) if is_range(ty)) {
            let is_same = [0, 1].map(|index| {
                let ends = [a, b].map(|range| self.end_of_range(range, &ty, index));
                self.compare(IntPredicate::EQ, ends[0], ends[1])
            });
            return Some(done(self.builder.build_and(is_same[0], is_same[1], "")));
        }
        if ty == TEXT {
            return self.equal_texts(a, b);
        }
        if ty == Type::Value(Ty::Prim(Prim::Unit)) {
            return Some(yes);
        }
        let layout = self.layout(&ty);
        match (self.load(a, layout), self.load(b, layout)) {
            // A lambda is only equal to itself.
            (BasicValueEnum::PointerValue(a), BasicValueEnum::PointerValue(b)) => {
                let test = IntPredicate::EQ;
                Some(done(self.builder.build_int_compare(test, a, b, "")))
            }
            (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => {
                Some(self.compare(IntPredicate::EQ, a, b))
            }
            (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => {
                let test = FloatPredicate::OEQ;
                Some(done(self.builder.build_float_compare(test, a, b, "")))
            }
            _ => self.unsupported("this comparison"),
        }
    }

    fn end_of_range(&self, range: PointerValue<'c>, ty: &Type, index: usize) -> IntValue<'c> {
        let int = self.context.i32_type().into();
        let end = self.part(range, ty, index);
        self.load(end, int).into_int_value()
    }

    /// Most texts that are different do not have the same size, and LLVM knows how to compare a few
    /// bytes without a call.
    fn equal_texts(&mut self, a: PointerValue<'c>, b: PointerValue<'c>) -> Option<IntValue<'c>> {
        let bool = self.context.bool_type();
        let long = self.context.i64_type();
        let pointer = self.context.ptr_type(AddressSpace::default());
        let result = self.memory(bool.into(), "");
        let size = |writer: &Self, text| writer.load(writer.part(text, &TEXT, 1), long.into());
        let data = |writer: &Self, text| writer.load(writer.part(text, &TEXT, 0), pointer.into());
        let (first, second) = (size(self, a), size(self, b));
        let (first, second) = (first.into_int_value(), second.into_int_value());
        let is_same = self.compare(IntPredicate::EQ, first, second);
        self.store(result, is_same);
        self.when(is_same, |writer| {
            let args = [data(writer, a), data(writer, b), first.into()];
            let int = writer.context.i32_type();
            let order = writer.runtime_as("memcmp", &args, Some(int.into()))?;
            let is_same =
                writer.compare(IntPredicate::EQ, order.into_int_value(), int.const_zero());
            writer.store(result, is_same);
            Some(())
        })?;
        Some(self.load(result, bool.into()).into_int_value())
    }

    /// Whether two objects whose class is known are equal.
    pub(crate) fn equal_objects(
        &mut self,
        info: &'p TypeInfo,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
    ) -> Option<IntValue<'c>> {
        let bool = self.context.bool_type();
        let yes = bool.const_int(1, false);
        let ((whole, ty), (other, _)) = (self.whole(info, a)?, self.whole(info, b)?);
        if let Some(value) = self.written(info, "equals", &[(whole, &ty), (other, &ty)]) {
            return value.map(BasicValueEnum::into_int_value);
        }
        let is_same = self.helper("equals", info, &[a, b], bool.into(), |writer, args| {
            let result = writer.memory(bool.into(), "");
            writer.store(result, yes);
            if let TypeKind::Enum(_) = info.kind {
                let int = writer.context.i32_type().into();
                let a = writer.load(args[0], int).into_int_value();
                let b = writer.load(args[1], int).into_int_value();
                let is_same = writer.compare(IntPredicate::EQ, a, b);
                let (same, other) = (writer.new_block("same"), writer.new_block("other"));
                writer.branch(is_same, same, other);
                writer.builder.position_at_end(other);
                done(writer.builder.build_return(Some(&bool.const_zero())));
                writer.builder.position_at_end(same);
            }
            writer.each_part(
                info,
                args,
                |_, _, _| Some(()),
                |writer, _, slots| {
                    // Stops at the first difference.
                    let so_far = writer.load(result, bool.into()).into_int_value();
                    writer.when(so_far, |writer| {
                        let (a, b) = (writer.read_slot(&slots[0]), writer.read_slot(&slots[1]));
                        let is_same = writer.equal(a, b, &slots[0].ty)?;
                        writer.store(result, is_same);
                        Some(())
                    })
                },
                |_, _| Some(()),
            )?;
            Some(writer.load(result, bool.into()))
        });
        is_same.map(BasicValueEnum::into_int_value)
    }

    /// Which text comes first: see `rob_text_compare`.
    pub(crate) fn order(
        &mut self,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
    ) -> Option<IntValue<'c>> {
        let order = self.runtime("rob_text_compare", &[a.into(), b.into()])?;
        Some(order.into_int_value())
    }

    // Hashes

    /// Adds a value to the hash at `to`, which is a `Long`. Two equal values add the same thing.
    pub(crate) fn hash(
        &mut self,
        to: PointerValue<'c>,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<()> {
        let (address, ty) = self.followed(address, ty);
        if let Type::Value(Ty::Shared(_)) = &ty {
            let (address, ty) = self.opened(address, &ty)?;
            return self.hash(to, address, &ty);
        }
        if let Some(element) = element(&ty) {
            return self.hash_list(to, address, &ty, &element);
        }
        let long = self.context.i64_type();
        if self.varies(&ty) {
            let (table, object) = (self.table_of(address), self.object_of(address));
            self.run_action(Action::Hash, &ty, table, &[to, object])?;
            return Some(());
        }
        if let Some(info) = self.unit.info(&ty) {
            return self.hash_object(info, to, address);
        }
        if let Some(inner) = content(&ty) {
            let is_some = self.is_some(address, &ty);
            let number = done(self.builder.build_int_z_extend(is_some, long, ""));
            self.runtime("rob_hash_add", &[to.into(), number.into()]);
            return self.when(is_some, |writer| {
                writer.hash(to, writer.part(address, &ty, 1), &inner)
            });
        }
        if let Some(items) = items(&ty) {
            for (index, item) in items.iter().enumerate() {
                self.hash(to, self.part(address, &ty, index), item)?;
            }
            return Some(());
        }
        if ty == TEXT {
            self.runtime("rob_hash_add_text", &[to.into(), address.into()]);
            return Some(());
        }
        match self.load(address, self.layout(&ty)) {
            BasicValueEnum::IntValue(value) => {
                let value = done(self.builder.build_int_cast_sign_flag(value, long, true, ""));
                self.runtime("rob_hash_add", &[to.into(), value.into()]);
                Some(())
            }
            _ if ty == Type::Value(Ty::Prim(Prim::Unit)) => Some(()),
            _ => self.unsupported("this hash"),
        }
    }

    /// Adds the hash of an object whose class is known.
    pub(crate) fn hash_object(
        &mut self,
        info: &'p TypeInfo,
        to: PointerValue<'c>,
        address: PointerValue<'c>,
    ) -> Option<()> {
        let long = self.context.i64_type();
        let (whole, ty) = self.whole(info, address)?;
        if let Some(value) = self.written(info, "hash", &[(whole, &ty)]) {
            self.runtime("rob_hash_add", &[to.into(), value?]);
            return Some(());
        }
        let nothing = self.context.bool_type();
        self.helper(
            "hash",
            info,
            &[to, address],
            nothing.into(),
            |writer, args| {
                writer.each_part(
                    info,
                    &args[1..],
                    |writer, _, number| {
                        let number = long.const_int(number as u64, false);
                        writer.runtime("rob_hash_add", &[args[0].into(), number.into()]);
                        Some(())
                    },
                    |writer, _, slots| {
                        writer.hash(args[0], writer.read_slot(&slots[0]), &slots[0].ty)
                    },
                    |_, _| Some(()),
                )?;
                Some(nothing.const_zero().into())
            },
        )?;
        Some(())
    }

    // Texts

    /// Adds a value at the end of a text.
    pub(crate) fn add_text(
        &mut self,
        to: PointerValue<'c>,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<()> {
        let (address, ty) = self.followed(address, ty);
        if let Type::Value(Ty::Shared(_)) = &ty {
            let (address, ty) = self.opened(address, &ty)?;
            return self.add_text(to, address, &ty);
        }
        if let Some(content) = cell(&ty) {
            self.add_fixed(to, "Cell(");
            self.add_text(to, address, &content)?;
            self.add_fixed(to, ")");
            return Some(());
        }
        if let Some(content) = atomic(&ty) {
            let value = self.load_atomic(address, &content);
            self.add_fixed(to, "Atomic(");
            let copy = self.memory(value.get_type(), "");
            self.store(copy, value);
            self.add_text(to, copy, &content)?;
            self.add_fixed(to, ")");
            return Some(());
        }
        if let Some(element) = element(&ty) {
            return self.add_list_text(to, address, &ty, &element);
        }
        if self.varies(&ty) {
            let (table, object) = (self.table_of(address), self.object_of(address));
            self.run_action(Action::ToString, &ty, table, &[to, object])?;
            return Some(());
        }
        if let Some(info) = self.unit.info(&ty) {
            return self.add_object_text(info, to, address);
        }
        if let Some(inner) = content(&ty) {
            let is_some = self.is_some(address, &ty);
            let is_none = done(self.builder.build_not(is_some, ""));
            self.when(is_none, |writer| {
                writer.add_fixed(to, "None");
                Some(())
            })?;
            return self.when(is_some, |writer| {
                writer.add_fixed(to, "Some(");
                writer.add_text(to, writer.part(address, &ty, 1), &inner)?;
                writer.add_fixed(to, ")");
                Some(())
            });
        }
        if let Some(items) = items(&ty) {
            for (index, item) in items.iter().enumerate() {
                self.add_fixed(to, if index == 0 { "(" } else { ", " });
                self.add_text(to, self.part(address, &ty, index), item)?;
            }
            self.add_fixed(to, ")");
            return Some(());
        }
        if matches!(&ty, Type::Value(ty) if is_range(ty)) {
            let int = Type::Value(Ty::Prim(Prim::Int));
            self.add_text(to, self.part(address, &ty, 0), &int)?;
            self.add_fixed(to, "..");
            return self.add_text(to, self.part(address, &ty, 1), &int);
        }
        // The text of the object could contain this handle, without end.
        let is_weak = matches!(ty, Type::Value(Ty::Weak(_)));
        // The thread that writes this text could have locked the mutex.
        let is_closed = mutex(&ty).or(task(&ty)).is_some();
        if is_weak || is_closed || is_function(&ty) || is_file(&ty) || is_pointer(&ty) {
            self.add_fixed(to, &ty.to_string());
            return Some(());
        }
        let Type::Value(Ty::Prim(prim)) = ty else {
            return self.unsupported("the text of this value");
        };
        let (name, value) = match prim {
            Prim::Unit | Prim::Nothing => {
                self.add_fixed(to, "()");
                return Some(());
            }
            Prim::String => ("rob_text_add", address.into()),
            Prim::Bool => {
                let bool = self.context.bool_type();
                let value = self.load(address, bool.into()).into_int_value();
                let yes = self.fixed(self.text("true"));
                let no = self.fixed(self.text("false"));
                let text = done(self.builder.build_select(value, yes, no, ""));
                ("rob_text_add", text)
            }
            Prim::Byte | Prim::Short | Prim::Int | Prim::Long => {
                let value = self.load(address, self.layout(&ty)).into_int_value();
                let long = self.context.i64_type();
                let value = done(self.builder.build_int_cast_sign_flag(value, long, true, ""));
                ("rob_text_add_int", value.into())
            }
            Prim::Char => ("rob_text_add_char", self.load(address, self.layout(&ty))),
            Prim::Float => ("rob_text_add_float", self.load(address, self.layout(&ty))),
            Prim::Double => ("rob_text_add_double", self.load(address, self.layout(&ty))),
        };
        if name == "rob_text_add_char" && self.unit.is_release {
            return self.add_char(to, value.into_int_value());
        }
        self.runtime(name, &[to.into(), value]);
        Some(())
    }

    /// Adds a character to a text. Most of them have a single byte, and there is often a place.
    fn add_char(&mut self, to: PointerValue<'c>, c: IntValue<'c>) -> Option<()> {
        let long = self.context.i64_type();
        let part = |writer: &Self, index| {
            let value = writer.load(writer.part(to, &TEXT, index), long.into());
            value.into_int_value()
        };
        let (size, capacity) = (part(self, 1), part(self, 2));
        let has_place = self.compare(IntPredicate::SLT, size, capacity);
        let is_byte = self.compare(IntPredicate::ULT, c, c.get_type().const_int(0x80, false));
        let is_simple = done(self.builder.build_and(has_place, is_byte, ""));
        let (simple, other) = (self.new_block("byte"), self.new_block("character"));
        let after = self.new_block("added");
        self.branch(is_simple, simple, other);
        self.builder.position_at_end(simple);
        let pointer = self.context.ptr_type(AddressSpace::default());
        let data = self.load(self.part(to, &TEXT, 0), pointer.into());
        let byte = self.context.i8_type();
        // SAFETY: LLVM only writes the calculation. The place is in the memory of the text.
        let place = unsafe {
            self.builder
                .build_gep(byte, data.into_pointer_value(), &[size], "")
        };
        let c_byte = done(self.builder.build_int_truncate(c, byte, ""));
        self.store_item(
            done(place),
            &Type::Value(Ty::Prim(Prim::Byte)),
            c_byte.into(),
        );
        let more = done(
            self.builder
                .build_int_add(size, long.const_int(1, false), ""),
        );
        self.store(self.part(to, &TEXT, 1), more);
        self.goto(after);
        self.builder.position_at_end(other);
        self.runtime("rob_text_add_char", &[to.into(), c.into()]);
        self.goto(after);
        self.builder.position_at_end(after);
        Some(())
    }

    /// Adds the text of an object whose class is known.
    pub(crate) fn add_object_text(
        &mut self,
        info: &'p TypeInfo,
        to: PointerValue<'c>,
        address: PointerValue<'c>,
    ) -> Option<()> {
        let (whole, ty) = self.whole(info, address)?;
        if let Some(value) = self.written(info, "toString", &[(whole, &ty)]) {
            let text = self.memory(self.layout(&TEXT), "");
            self.store(text, value?);
            self.runtime("rob_text_add", &[to.into(), text.into()]);
            self.runtime("rob_text_free", &[text.into()]);
            return Some(());
        }
        let nothing = self.context.bool_type();
        self.helper(
            "toString",
            info,
            &[to, address],
            nothing.into(),
            |writer, args| {
                let to = args[0];
                writer.each_part(
                    info,
                    &args[1..],
                    |writer, name, _| {
                        writer.add_fixed(to, name);
                        Some(())
                    },
                    |writer, index, slots| {
                        writer.add_fixed(to, if index == 0 { "(" } else { ", " });
                        writer.add_text(to, writer.read_slot(&slots[0]), &slots[0].ty)
                    },
                    |writer, count| {
                        if count > 0 {
                            writer.add_fixed(to, ")");
                        }
                        Some(())
                    },
                )?;
                Some(nothing.const_zero().into())
            },
        )?;
        Some(())
    }

    // The end of a value

    /// Whether a value of this type has something to destroy.
    pub(crate) fn is_owner(&self, ty: &Type) -> bool {
        if let Some(inner) = content(ty) {
            return self.is_owner(&inner);
        }
        if let Some(items) = items(ty) {
            return items.iter().any(|ty| self.is_owner(ty));
        }
        if let Some((element, _)) = self.unit.inline(ty) {
            return self.is_owner(&element);
        }
        if let Type::Iterator { is_owner, .. } = ty {
            return *is_owner;
        }
        if self.varies(ty) || behind(ty).is_some() || element(ty).is_some() {
            return true;
        }
        if let Some(content) = cell(ty).or(mutex(ty)) {
            return self.is_owner(&content);
        }
        if matches!(ty, Type::Lock(_)) || task(ty).is_some() {
            return true;
        }
        let info = self.unit.info(ty);
        if info.is_some_and(|info| info.written.iter().any(|(name, _)| *name == "drop")) {
            return true;
        }
        match info.map(|info| &info.kind) {
            Some(TypeKind::Interface) => true,
            Some(TypeKind::Class(_) | TypeKind::Enum(_)) => {
                let parts = info.map_or(Vec::new(), |info| self.unit.parts(info));
                let mut parts = parts.into_iter();
                parts.any(|(ty, is_boxed)| is_boxed || self.is_owner(&Type::Value(ty.clone())))
            }
            None => *ty == TEXT || is_function(ty) || is_file(ty),
        }
    }

    /// Destroys a value, without some of its parts.
    pub(crate) fn drop(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        kept: &Parts,
    ) -> Option<()> {
        if !self.is_owner(ty) {
            return Some(());
        }
        let mut flag = None;
        for (path, gone) in kept {
            if path.is_empty() {
                match gone {
                    None => return Some(()),
                    // At most one: a value is given away once.
                    gone => flag = *gone,
                }
            }
        }
        if flag.is_some() {
            let rest = kept.iter().filter(|(path, _)| !path.is_empty()).copied();
            let rest: Vec<_> = rest.collect();
            return self.unless(flag, |writer| writer.drop(address, ty, &rest));
        }
        let inside = |step: &Step| -> Vec<_> {
            let kept = kept.iter().filter(|(path, _)| path[0] == *step);
            kept.map(|(path, gone)| (&path[1..], *gone)).collect()
        };
        if *ty == TEXT {
            // A debugger would stop twice at the line where the text ends.
            if !self.unit.is_release {
                self.runtime("rob_text_free", &[address.into()]);
                return Some(());
            }
            let long = self.context.i64_type();
            let capacity = self.load(self.part(address, &TEXT, 2), long.into());
            let zero = long.const_zero();
            let has_memory = self.compare(IntPredicate::NE, capacity.into_int_value(), zero);
            self.when(has_memory, |writer| {
                writer.runtime("rob_text_free", &[address.into()]);
                Some(())
            })?;
        } else if self.unit.inline(ty).is_some() {
            self.drop_items(address, ty, self.context.i64_type().const_zero())?;
        } else if let Some(element) = element(ty) {
            let long = self.context.i64_type();
            self.drop_list(address, ty, &element, long.const_zero())?;
        } else if let Type::Iterator { from, .. } = ty {
            self.drop_iterator(address, &Type::Value(from.clone()), ty)?;
        } else if is_file(ty) {
            let file = self.load(address, self.layout(ty));
            self.runtime("rob_file_close", &[file]);
        } else if is_function(ty) {
            let lambda = self.load(address, self.layout(ty));
            self.runtime("rob_lambda_end", &[lambda]);
        } else if let Some(object) = behind(ty) {
            self.drop_handle(address, ty, &object)?;
        } else if let Type::Lock(content) = ty {
            let mutex = self.load(address, self.layout(ty)).into_pointer_value();
            self.unlock(mutex, &Type::Value(content.clone()), true);
        } else if task(ty).is_some() {
            self.drop_task(address, ty)?;
        // The content of a mutex is its first part.
        } else if let Some(content) = cell(ty).or(mutex(ty)) {
            self.drop(address, &content, kept)?;
        } else if self.varies(ty) {
            self.drop_object(address, ty, kept)?;
        } else if let Some(info) = self.unit.info(ty) {
            if kept.is_empty() {
                let nothing = self.context.bool_type();
                self.helper("drop", info, &[address], nothing.into(), |writer, args| {
                    writer.drop_parts(info, args[0], &|_| Vec::new())?;
                    Some(nothing.const_zero().into())
                })?;
            } else {
                self.drop_parts(info, address, &inside)?;
            }
        } else if let Some(inner) = content(ty) {
            let is_some = self.is_some(address, ty);
            let kept = inside(&Step::Some);
            self.when(is_some, |writer| {
                writer.drop(writer.part(address, ty, 1), &inner, &kept)
            })?;
        } else if let Some(items) = items(ty) {
            for (index, item) in items.iter().enumerate() {
                let kept = inside(&Step::Item(index));
                self.drop(self.part(address, ty, index), item, &kept)?;
            }
        }
        Some(())
    }

    /// The function that destroys an object that has its own memory, or a field that has one.
    pub(crate) fn destroyer(&mut self, ty: &Type, is_field: bool) -> PointerValue<'c> {
        let name = format!("rob.{ty}#{}", if is_field { "field end" } else { "end" });
        let known = self.unit.helpers.borrow().get(&name).copied();
        let function = known.unwrap_or_else(|| {
            let bool = self.context.bool_type();
            let pointer = self.context.ptr_type(AddressSpace::default()).into();
            let linkage = Some(Linkage::Internal);
            let function_type = bool.fn_type(&[pointer], false);
            let function = self.unit.module.add_function(&name, function_type, linkage);
            // Before its code, which can need itself.
            self.unit.helpers.borrow_mut().insert(name, function);
            let mut writer = Writer::new(self.unit, function, self.name);
            let first = writer.new_block("first");
            writer.builder.position_at_end(first);
            let object = function.get_nth_param(0).expect("the object");
            if writer.drop(object.into_pointer_value(), ty, &[]).is_some() {
                match is_field {
                    true => writer.free_field(object.into_pointer_value(), ty),
                    false => {
                        writer.runtime("rob_free", &[object]);
                    }
                }
                let yes = bool.const_int(1, false);
                done(writer.builder.build_return(Some(&yes)));
            }
            for what in writer.finish(first).err().into_iter().flatten() {
                let _ = self.unsupported::<()>(&what);
            }
            function
        });
        function.as_global_value().as_pointer_value()
    }

    /// The last owner of a `shared` object destroys it.
    fn drop_handle(&mut self, address: PointerValue<'c>, ty: &Type, object: &Type) -> Option<()> {
        let place = self.shared_object(address, object);
        if let Type::Value(Ty::Weak(_)) = ty {
            self.runtime("rob_free", &[place.into()]);
            return Some(());
        }
        let is_last = self.leave(place, self.unit.is_for_threads(object));
        self.when(is_last, |writer| {
            let destroy = match writer.varies(object) {
                true => writer.in_table(writer.table_of(address), Action::Drop as usize),
                false => writer.destroyer(object, false),
            };
            writer.runtime("rob_end", &[place.into(), destroy.into()]);
            Some(())
        })
    }

    /// Destroys what an object contains. Its class is known.
    pub(crate) fn drop_parts<'a>(
        &mut self,
        info: &'p TypeInfo,
        address: PointerValue<'c>,
        kept: &dyn Fn(&Step) -> Vec<Kept<'a>>,
    ) -> Option<()> {
        if info.written.iter().any(|(name, _)| *name == "drop") {
            let int = self.context.i32_type().into();
            let before = self.runtime_as("rob_drop_starts", &[], Some(int))?;
            let (whole, ty) = self.whole(info, address)?;
            self.written(info, "drop", &[(whole, &ty)]);
            self.runtime("rob_drop_ends", &[before]);
        }
        match &info.kind {
            TypeKind::Interface => return self.unsupported("this object"),
            TypeKind::Class(fields) => {
                for (index, (name, field)) in fields.iter().enumerate() {
                    let kept = kept(&Step::Field(name.clone()));
                    let slot = self.field(info, address, index, field);
                    self.end_slot(&slot, &kept)?;
                }
            }
            TypeKind::Enum(variants) => {
                let owns = |number: &usize| {
                    let mut types = variants[*number].1.iter().enumerate();
                    types.any(|(index, ty)| {
                        let is_boxed = self.unit.is_boxed(info, *number, index);
                        is_boxed || self.is_owner(&Type::Value(ty.clone()))
                    })
                };
                let owners: Vec<_> = (0..variants.len()).filter(owns).collect();
                self.for_variants(address, &owners, |writer, number| {
                    let (name, types) = &variants[number];
                    for index in 0..types.len() {
                        let kept = kept(&Step::Variant(name.clone(), index));
                        let slot = writer.variant_part(info, address, (number, types), index);
                        writer.end_slot(&slot, &kept)?;
                    }
                    Some(())
                })?;
            }
        }
        Some(())
    }
}
