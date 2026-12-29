//! The fields that lead back to the type of their own object, as in `data class Node(next: Node?)`.
//!
//! The size of such an object would have no end, so the field is the address of another memory, that
//! contains its value. An optional value that is absent needs no memory: its address is zero.

use std::collections::{HashMap, HashSet};

use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{Program, Step, Type, TypeInfo, TypeKind};
use rob_resolve::Target;
use rob_types::Ty;

use crate::function::{done, Writer};
use crate::layout::content;
use crate::parts::Kept;

/// The parts that have their own memory: their type, the number of their variant, or 0 in a class,
/// and their position.
pub(crate) type Boxes<'p> = HashSet<(&'p Ty, usize, usize)>;

/// A part of an object, and the types of the program that are in the same memory.
struct Link<'p> {
    part: (&'p Ty, usize, usize),
    to: Vec<&'p Ty>,
    /// Whether an object can exist without the types that it leads to.
    can_end: bool,
}

/// Adds the types of the program that a value contains. Returns whether one of them can be absent.
fn inside<'p>(ty: &'p Ty, types: &HashMap<&'p Ty, &'p TypeInfo>, to: &mut Vec<&'p Ty>) -> bool {
    let mut all = |parts: &'p [Ty]| {
        let mut can_end = false;
        for ty in parts {
            can_end |= inside(ty, types, to);
        }
        can_end
    };
    match ty {
        Ty::Option(inner) => {
            let before = to.len();
            inside(inner, types, to);
            to.len() > before
        }
        Ty::Tuple(items) => all(items),
        // The size of an array depends on what it contains, so it is always counted.
        Ty::Named {
            name,
            decl: Target::Std { .. },
            args,
        } if ["Cell", "Mutex", "Array"].contains(&&name[..]) => all(args),
        Ty::Named { .. } => {
            // An object whose class is not known has its own memory already.
            if types.get(ty).is_some_and(|info| !info.varies) {
                to.push(ty);
            }
            false
        }
        _ => false,
    }
}

pub(crate) fn boxes<'p>(program: &'p Program, types: &HashMap<&'p Ty, &'p TypeInfo>) -> Boxes<'p> {
    let mut links = Vec::new();
    for info in &program.types {
        let mut add = |variant, index, ty, is_variant: bool| {
            let mut to = Vec::new();
            let can_end = inside(ty, types, &mut to) || is_variant;
            let part = (&info.ty, variant, index);
            links.push(Link { part, to, can_end });
        };
        match &info.kind {
            TypeKind::Class(fields) => {
                let fields = fields.iter().enumerate();
                fields.for_each(|(index, (_, ty))| add(0, index, ty, false));
            }
            TypeKind::Enum(variants) => {
                for (number, (_, types)) in variants.iter().enumerate() {
                    let types = types.iter().enumerate();
                    types.for_each(|(index, ty)| add(number, index, ty, true));
                }
            }
            TypeKind::Interface => {}
        }
    }
    let mut owners: HashMap<&Ty, Vec<&Ty>> = HashMap::new();
    for link in &links {
        for to in &link.to {
            owners.entry(to).or_default().push(link.part.0);
        }
    }
    // The types whose objects contain this one.
    let around = |ty: &'p Ty| {
        let (mut found, mut todo) = (HashSet::from([ty]), vec![ty]);
        while let Some(ty) = todo.pop() {
            for owner in owners.get(ty).into_iter().flatten() {
                if found.insert(*owner) {
                    todo.push(owner);
                }
            }
        }
        found
    };
    let mut known: HashMap<&Ty, HashSet<&Ty>> = HashMap::new();
    let mut boxes = Boxes::new();
    for link in links.iter().filter(|link| link.can_end) {
        let own = link.part.0;
        let around = known.entry(own).or_insert_with(|| around(own));
        if link.to.iter().any(|to| around.contains(to)) {
            boxes.insert(link.part);
        }
    }
    boxes
}

/// Where a part of an object is.
pub(crate) struct Slot<'c> {
    /// The place of the part, or the place of its address if it has its own memory.
    pub(crate) address: PointerValue<'c>,
    pub(crate) ty: Type,
    pub(crate) is_boxed: bool,
}

impl<'c> Writer<'c, '_> {
    fn box_at(&self, slot: PointerValue<'c>) -> PointerValue<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        self.load(slot, pointer).into_pointer_value()
    }

    fn has_memory(&self, address: PointerValue<'c>) -> IntValue<'c> {
        done(self.builder.build_is_not_null(address, ""))
    }

    /// Where the value of a part is, only to read it.
    pub(crate) fn read_slot(&self, slot: &Slot<'c>) -> PointerValue<'c> {
        if !slot.is_boxed {
            return slot.address;
        }
        let found = self.box_at(slot.address);
        if content(&slot.ty).is_none() {
            return found;
        }
        // `None` is made of zeros.
        let none = self.fixed(self.layout(&slot.ty).const_zero());
        let is_there = self.has_memory(found);
        let place = self.builder.build_select(is_there, found, none, "");
        done(place).into_pointer_value()
    }

    /// Where the value of a part is, to change it. An absent one gets its memory.
    pub(crate) fn change_slot(&mut self, slot: &Slot<'c>) -> Option<PointerValue<'c>> {
        if !slot.is_boxed {
            return Some(slot.address);
        }
        let is_absent = done(self.builder.build_is_null(self.box_at(slot.address), ""));
        self.when(is_absent, |writer| {
            let empty = writer.layout(&slot.ty).const_zero();
            let memory = writer.field_memory(empty)?;
            writer.store(slot.address, memory);
            Some(())
        })?;
        Some(self.box_at(slot.address))
    }

    /// Where the value of a part is, if the next step only exists when there is one.
    pub(crate) fn open_slot(
        &mut self,
        slot: &Slot<'c>,
        next: Option<&Step>,
        is_changed: bool,
    ) -> Option<PointerValue<'c>> {
        match next {
            Some(Step::Some) if slot.is_boxed => Some(self.box_at(slot.address)),
            _ if is_changed => self.change_slot(slot),
            _ => Some(self.read_slot(slot)),
        }
    }

    /// Gives a value to a part that has its own memory, where the old one is gone.
    pub(crate) fn fill_slot(&mut self, slot: &Slot<'c>, value: BasicValueEnum<'c>) -> Option<()> {
        let write = |writer: &mut Self| {
            let place = writer.change_slot(slot)?;
            writer.store(place, value);
            Some(())
        };
        if content(&slot.ty).is_none() {
            return write(self);
        }
        let has_memory = self.has_memory(self.box_at(slot.address));
        let is_some = self.exists(value);
        let is_needed = done(self.builder.build_or(has_memory, is_some, ""));
        self.when(is_needed, write)
    }

    /// Gives its first value to a part of a new object.
    pub(crate) fn start_slot(&mut self, slot: &Slot<'c>, value: BasicValueEnum<'c>) -> Option<()> {
        if !slot.is_boxed {
            self.store(slot.address, value);
            return Some(());
        }
        if content(&slot.ty).is_none() {
            let memory = self.field_memory(value)?;
            self.store(slot.address, memory);
            return Some(());
        }
        let pointer = self.context.ptr_type(AddressSpace::default());
        self.store(slot.address, pointer.const_null());
        let is_some = self.exists(value);
        self.when(is_some, |writer| {
            let memory = writer.field_memory(value)?;
            writer.store(slot.address, memory);
            Some(())
        })
    }

    /// Writes code for the value of a part, that only runs if it has its memory.
    pub(crate) fn in_slot(
        &mut self,
        slot: &Slot<'c>,
        write: impl FnOnce(&mut Self, PointerValue<'c>) -> Option<()>,
    ) -> Option<()> {
        if !slot.is_boxed {
            return write(self, slot.address);
        }
        let memory = self.box_at(slot.address);
        let is_there = self.has_memory(memory);
        self.when(is_there, |writer| write(writer, memory))
    }

    /// Whether this optional value is not `None`.
    fn exists(&self, value: BasicValueEnum<'c>) -> IntValue<'c> {
        match value {
            BasicValueEnum::StructValue(whole) => {
                let exists = done(self.builder.build_extract_value(whole, 0, ""));
                exists.into_int_value()
            }
            // Only an address: see `is_address`.
            value => self.has_memory(value.into_pointer_value()),
        }
    }

    fn field_memory(&mut self, value: BasicValueEnum<'c>) -> Option<PointerValue<'c>> {
        let size = self.unit.data.get_abi_size(&value.get_type());
        let size = self.context.i64_type().const_int(size, false);
        let memory = self.runtime("rob_new_field", &[size.into()])?;
        self.store(memory.into_pointer_value(), value);
        Some(memory.into_pointer_value())
    }

    pub(crate) fn free_field(&mut self, memory: PointerValue<'c>, ty: &Type) {
        let size = self.unit.data.get_abi_size(&self.layout(ty));
        let size = self.context.i64_type().const_int(size, false);
        self.runtime("rob_free_field", &[memory.into(), size.into()]);
    }

    /// Destroys a part of an object that ends, with its memory.
    pub(crate) fn end_slot(&mut self, slot: &Slot<'c>, kept: &[Kept]) -> Option<()> {
        if !slot.is_boxed {
            return self.drop(slot.address, &slot.ty, kept);
        }
        self.in_slot(slot, |writer, memory| {
            if kept.is_empty() {
                let destroy = writer.destroyer(&slot.ty, true);
                writer.runtime("rob_end", &[memory.into(), destroy.into()]);
            } else {
                // What it contained is somewhere else, but not its memory.
                writer.drop(memory, &slot.ty, kept)?;
                writer.free_field(memory, &slot.ty);
            }
            Some(())
        })
    }
}
