//! Maps and sets. The elements are side by side, and a table in the same memory finds them.

use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;
use rob_mir::{Operand, Type};

use crate::function::{done, Writer};
use crate::layout::{collection, content, element, items, Collection};

impl<'c> Writer<'c, '_> {
    pub(crate) fn is_found(&self, index: IntValue<'c>) -> IntValue<'c> {
        self.compare(IntPredicate::SGE, index, self.long(0))
    }

    /// The types of a key and of its value. The value of an element of a set is itself.
    fn key_and_value(ty: &Type) -> Option<(Type, Type)> {
        let element = element(ty)?;
        match (collection(ty)?, items(&element)) {
            (Collection::Map, Some(parts)) => Some((parts[0].clone(), parts[1].clone())),
            _ => Some((element.clone(), element)),
        }
    }

    /// The part of an element that is its key, or its value.
    fn entry_part(&self, item: PointerValue<'c>, ty: &Type, index: usize) -> PointerValue<'c> {
        match (collection(ty), element(ty)) {
            (Some(Collection::Map), Some(element)) => self.part(item, &element, index),
            _ => item,
        }
    }

    /// The index of a key, or -1. Writes its hash at `hash`.
    fn find(
        &mut self,
        map: PointerValue<'c>,
        ty: &Type,
        key: PointerValue<'c>,
        hash: PointerValue<'c>,
    ) -> Option<IntValue<'c>> {
        let long = self.context.i64_type();
        let (element, (key_type, _)) = (element(ty)?, Self::key_and_value(ty)?);
        let args = [map, key, hash];
        let write = |writer: &mut Self, args: &[PointerValue<'c>]| {
            let (map, key, hash) = (args[0], args[1], args[2]);
            let given = match writer.is_made(&key_type) {
                true => writer.lent(&key_type),
                false => key_type.clone(),
            };
            writer.store(hash, long.const_zero());
            writer.hash(hash, key, &given)?;
            let number = writer.load(hash, long.into());
            let tries = writer.kept(long.const_zero().into());
            let (head, end) = (writer.new_block("look"), writer.new_block("end"));
            writer.goto(head);
            writer.builder.position_at_end(head);
            let width = writer.width(&element).into();
            let args = [map.into(), width, number, tries.into()];
            let index = writer.runtime_as("rob_map_next", &args, Some(long.into()))?;
            let index = index.into_int_value();
            let compare = writer.new_block("compare");
            writer.branch(writer.is_found(index), compare, end);
            writer.builder.position_at_end(compare);
            let item = writer.item_at(writer.data(map), index, &element);
            let is_same = writer.is_wanted(writer.entry_part(item, ty, 0), key, &key_type)?;
            writer.branch(is_same, end, head);
            writer.builder.position_at_end(end);
            Some(index.into())
        };
        let found = self.helper_for("find", &ty.owned(), &args, long.into(), write)?;
        Some(found.into_int_value())
    }

    /// The index in `map` of the key of an element of another map.
    pub(crate) fn find_key_of(
        &mut self,
        map: PointerValue<'c>,
        ty: &Type,
        item: PointerValue<'c>,
    ) -> Option<IntValue<'c>> {
        let (key_type, _) = Self::key_and_value(ty)?;
        let key = self.as_wanted(self.entry_part(item, ty, 0), &key_type)?;
        let hash = self.memory(self.context.i64_type().into(), "");
        self.find(map, ty, key, hash)
    }

    /// Adds an element whose key is not there, and gives its address.
    fn add_new(
        &mut self,
        map: PointerValue<'c>,
        ty: &Type,
        hash: PointerValue<'c>,
        parts: &[BasicValueEnum<'c>],
    ) -> Option<PointerValue<'c>> {
        let element = element(ty)?;
        let index = self.size(map);
        let hash = self.load(hash, self.context.i64_type().into());
        let args = [map.into(), self.width(&element).into(), hash];
        self.runtime("rob_map_add", &args);
        let item = self.item_at(self.data(map), index, &element);
        for (index, part) in parts.iter().enumerate() {
            self.store(self.entry_part(item, ty, index), *part);
        }
        Some(item)
    }

    /// An optional value, which is `None` unless `write` runs.
    fn maybe(
        &mut self,
        test: IntValue<'c>,
        result: &Type,
        write: impl FnOnce(&mut Self, &Type) -> Option<BasicValueEnum<'c>>,
    ) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(result);
        let place = self.memory(layout, "");
        self.store(place, layout.const_zero());
        let inner = content(result)?;
        self.when(test, |writer| {
            let value = write(writer, &inner)?;
            let value = writer.some(value, result);
            writer.store(place, value);
            Some(())
        })?;
        Some(self.load(place, layout))
    }

    pub(super) fn map_method(
        &mut self,
        method: &str,
        map: PointerValue<'c>,
        ty: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let element = element(ty)?;
        let (key_type, value_type) = Self::key_and_value(ty)?;
        let hash = self.memory(self.context.i64_type().into(), "");
        match (method, others) {
            ("contains", [key]) => {
                let key = self.wanted(key, &key_type)?;
                let index = self.find(map, ty, key, hash)?;
                Some(self.is_found(index).into())
            }
            ("get" | "getMut", [key]) => {
                let key = self.wanted(key, &key_type)?;
                let index = self.find(map, ty, key, hash)?;
                self.maybe(self.is_found(index), result, |writer, wanted| {
                    let item = writer.item_at(writer.data(map), index, &element);
                    writer.adapt(writer.entry_part(item, ty, 1), &value_type, wanted, false)
                })
            }
            ("remove", [key]) => {
                let key = self.wanted(key, &key_type)?;
                let index = self.find(map, ty, key, hash)?;
                let is_there = self.is_found(index);
                let remove = |writer: &mut Self| {
                    let item = writer.item_at(writer.data(map), index, &element);
                    let value = writer.entry_part(item, ty, 1);
                    let value = writer.load(value, writer.layout(&value_type));
                    writer.drop(writer.entry_part(item, ty, 0), &key_type, &[])?;
                    let args = [map.into(), writer.width(&element).into(), index.into()];
                    writer.runtime("rob_map_remove", &args);
                    Some(value)
                };
                if collection(ty) == Some(Collection::Map) {
                    return self.maybe(is_there, result, |writer, _| remove(writer));
                }
                self.when(is_there, |writer| remove(writer).map(|_| ()))?;
                Some(is_there.into())
            }
            ("put", [key, value]) => {
                let key = self.operand(key, &key_type)?;
                let value = self.operand(value, &value_type)?;
                let (index, key_place) = self.find_owned(map, ty, key, hash)?;
                let is_there = self.is_found(index);
                let old = self.maybe(is_there, result, |writer, _| {
                    let item = writer.item_at(writer.data(map), index, &element);
                    let place = writer.entry_part(item, ty, 1);
                    let old = writer.load(place, writer.layout(&value_type));
                    writer.store(place, value);
                    writer.drop(key_place, &key_type, &[])?;
                    Some(old)
                })?;
                let is_new = done(self.builder.build_not(is_there, ""));
                self.when(is_new, |writer| {
                    writer.add_new(map, ty, hash, &[key, value]).map(|_| ())
                })?;
                Some(old)
            }
            ("add", [item]) => {
                let item = self.operand(item, &element)?;
                let (index, place) = self.find_owned(map, ty, item, hash)?;
                let is_there = self.is_found(index);
                self.when(is_there, |writer| writer.drop(place, &element, &[]))?;
                let is_new = done(self.builder.build_not(is_there, ""));
                self.when(is_new, |writer| {
                    writer.add_new(map, ty, hash, &[item]).map(|_| ())
                })?;
                Some(is_new.into())
            }
            ("getOrPut", [key, make]) => {
                let key = self.operand(key, &key_type)?;
                let (make, _) = self.lambda_of(make)?;
                let (index, key_place) = self.find_owned(map, ty, key, hash)?;
                let is_there = self.is_found(index);
                let found = self.kept(index.into());
                self.when(is_there, |writer| writer.drop(key_place, &key_type, &[]))?;
                let is_new = done(self.builder.build_not(is_there, ""));
                self.when(is_new, |writer| {
                    let value = writer.call_with(make, &[], &value_type)?;
                    writer.store(found, writer.size(map));
                    writer.add_new(map, ty, hash, &[key, value]).map(|_| ())
                })?;
                let index = self.load(found, self.context.i64_type().into());
                let item = self.item_at(self.data(map), index.into_int_value(), &element);
                self.adapt(self.entry_part(item, ty, 1), &value_type, result, false)
            }
            ("keys" | "values" | "entries", []) => {
                let to = self.new_list();
                let copied = match method {
                    "keys" => &key_type,
                    "values" => &value_type,
                    _ => &element,
                };
                self.grow(to, copied, self.size(map));
                self.each(map, &element, |writer, item, _| {
                    let part = match method {
                        "keys" => writer.entry_part(item, ty, 0),
                        "values" => writer.entry_part(item, ty, 1),
                        _ => item,
                    };
                    let copy = writer.clone(part, copied)?;
                    writer.push(to, copied, copy);
                    Some(())
                })?;
                Some(self.whole_list(to))
            }
            _ => None,
        }
    }

    /// Finds a key that the map receives. Also gives where the key is.
    fn find_owned(
        &mut self,
        map: PointerValue<'c>,
        ty: &Type,
        key: BasicValueEnum<'c>,
        hash: PointerValue<'c>,
    ) -> Option<(IntValue<'c>, PointerValue<'c>)> {
        let (key_type, _) = Self::key_and_value(ty)?;
        let place = self.kept(key);
        let wanted = self.as_wanted(place, &key_type)?;
        Some((self.find(map, ty, wanted, hash)?, place))
    }
}
