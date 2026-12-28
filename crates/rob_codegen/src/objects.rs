//! The values whose class is only known when the program runs.
//!
//! A `Shape` is two addresses: the table of its class, and the object. The table contains the
//! functions of the class, always in the same order. A borrowed one is the same thing, and `&mut`
//! adds the address of the value itself, so that it can be replaced.

use std::collections::{HashMap, HashSet};

use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType, StructType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue};
use inkwell::values::{GlobalValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};
use rob_mir::{LocalId, Object, Operand, Program, Step, Type, TypeKind};
use rob_types::Ty;

use crate::function::{done, Writer};
use crate::generator::{Called, Ready};
use crate::layout::{behind, cell, content, element, items, Unit};
use crate::thread::{atomic, mutex};

/// What the compiler can do with any object. The tables start with them, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Action {
    Drop,
    Clone,
    Equals,
    Hash,
    ToString,
}

const ACTIONS: usize = 5;

/// Gives a place in the tables to each method that depends on the object. Two methods can have the
/// same one if no object has both.
pub(crate) fn places(program: &Program) -> HashMap<&str, usize> {
    let mut places: HashMap<&str, usize> = HashMap::new();
    let mut taken: Vec<HashSet<usize>> = Vec::new();
    for method in &program.virtuals {
        let has_it = |object: &Object| object.methods.iter().any(|(name, _)| *name == method.name);
        let owners = program.objects.iter().enumerate();
        let owners = owners
            .filter(|(_, object)| has_it(object))
            .map(|(id, _)| id);
        let owners: Vec<usize> = owners.collect();
        let is_free = |taken: &HashSet<usize>| owners.iter().all(|id| !taken.contains(id));
        let place = taken.iter().position(is_free).unwrap_or(taken.len());
        if place == taken.len() {
            taken.push(HashSet::new());
        }
        taken[place].extend(owners);
        places.insert(&method.name, place);
    }
    places
}

impl<'c, 'p> Unit<'c, 'p> {
    /// Whether the values of this type can have several classes.
    pub(crate) fn varies(&self, ty: &Ty) -> bool {
        self.names.types.get(ty).is_some_and(|info| info.varies)
    }

    /// Whether nothing else changes what this reference leads to while a function has it. The
    /// ownership checker verifies it, except for a `Cell` and what threads share.
    pub(crate) fn is_alone(&self, ty: &Type) -> bool {
        match ty {
            Type::Ref { ty, .. } if self.varies(ty) => false, // more than an address
            Type::Ref { mutable: true, .. } => true,
            Type::Ref { ty, .. } => !self.has_cell(&Type::Value(ty.clone())),
            _ => false,
        }
    }

    /// Whether a value has a `Cell`, a `Mutex` or an `Atomic` in its own memory, or can be one that another owner has.
    fn has_cell(&self, ty: &Type) -> bool {
        let is_changed = cell(ty).or(mutex(ty)).or(atomic(ty)).is_some();
        if is_changed || behind(ty).is_some() || self.is_open(ty) {
            return true;
        }
        if let Some((element, _)) = self.inline(ty) {
            return self.has_cell(&element);
        }
        if element(ty).is_some() {
            return false; // the elements are somewhere else
        }
        if let Some(inner) = content(ty) {
            return self.has_cell(&inner);
        }
        if let Some(items) = items(ty) {
            return items.iter().any(|item| self.has_cell(item));
        }
        let has_cell = |ty: &Ty| self.has_cell(&Type::Value(ty.clone()));
        // A part that has its own memory is somewhere else.
        let parts = self.info(ty).map_or(Vec::new(), |info| self.parts(info));
        let mut parts = parts.into_iter();
        parts.any(|(ty, is_boxed)| !is_boxed && has_cell(ty))
    }

    fn is_open(&self, ty: &Type) -> bool {
        matches!(ty, Type::Value(ty) if self.varies(ty))
    }

    /// Whether what is lent is the `shared` handle itself, which is as small as its address.
    pub(crate) fn is_lent_handle(&self, ty: &Ty, mutable: bool) -> bool {
        !mutable && matches!(ty, Ty::Shared(object) if !self.varies(object))
    }

    /// The table and the object. If it can change, also where this value is, or nothing if it has
    /// a precise type there.
    pub(crate) fn object_type(&self, is_changed: bool) -> StructType<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let count = if is_changed { 3 } else { 2 };
        self.context.struct_type(&vec![pointer; count], false)
    }

    /// The table of a class.
    fn table(&self, ty: &Ty) -> Option<GlobalValue<'c>> {
        if !self.names.objects.contains_key(ty) {
            return None;
        }
        let name = format!("rob.{ty}#table");
        Some(self.module.get_global(&name).unwrap_or_else(|| {
            let pointer = self.context.ptr_type(AddressSpace::default());
            let count = ACTIONS + self.names.places.values().max().map_or(0, |last| last + 1);
            let count = u32::try_from(count).expect("a program has fewer methods");
            let table = self
                .module
                .add_global(pointer.array_type(count), None, &name);
            self.share(table);
            table.set_constant(true);
            table
        }))
    }

    /// Writes the content of all the tables, and what it needs.
    pub(crate) fn fill_tables(&'p self) -> Vec<(String, String)> {
        let mut missing = Vec::new();
        let mut contents: HashMap<&Ty, HashMap<usize, FunctionValue<'c>>> = HashMap::new();
        let mut objects: Vec<&'p Object> = self.names.objects.values().copied().collect();
        objects.sort_by_key(|object| object.ty.to_string());
        let mut has_changed = true;
        while has_changed {
            has_changed = false;
            for object in &objects {
                let content = contents.entry(&object.ty).or_default();
                let mut wanted = vec![Action::Drop];
                // A copy, because the functions written below can use more of them.
                let used = self.used_actions.borrow().clone();
                let used = used.iter();
                wanted.extend(
                    used.filter(|(_, ty)| object.supertypes.contains(ty))
                        .map(|(action, _)| *action),
                );
                for action in wanted {
                    content.entry(action as usize).or_insert_with(|| {
                        has_changed = true;
                        self.action(object, action, &mut missing)
                    });
                }
            }
        }
        let pointer = self.context.ptr_type(AddressSpace::default());
        for object in objects {
            let content = contents.entry(&object.ty).or_default();
            for (method, function) in &object.methods {
                if let Some(function) = self.entry(&object.ty, function, &mut missing) {
                    content.insert(ACTIONS + self.names.places[&method[..]], function);
                }
            }
            let table = self.table(&object.ty).expect("it is an object");
            let count = table.get_value_type().into_array_type().len() as usize;
            let content = (0..count).map(|place| match content.get(&place) {
                Some(function) => function.as_global_value().as_pointer_value(),
                None => pointer.const_null(),
            });
            table.set_initializer(&pointer.const_array(&content.collect::<Vec<_>>()));
        }
        self.write_tests();
        missing
    }

    fn action_type(&self, action: Action) -> FunctionType<'c> {
        let pointer: BasicMetadataTypeEnum = self.context.ptr_type(AddressSpace::default()).into();
        let bool = self.context.bool_type();
        match action {
            Action::Drop => bool.fn_type(&[pointer], false),
            Action::Clone => self.object_type(false).fn_type(&[pointer], false),
            Action::Equals | Action::Hash | Action::ToString => {
                bool.fn_type(&[pointer, pointer], false)
            }
        }
    }

    /// The function that does this for the objects of one class.
    fn action(
        &'p self,
        object: &'p Object,
        action: Action,
        missing: &mut Vec<(String, String)>,
    ) -> FunctionValue<'c> {
        let name = format!("rob.{}#{action:?} object", object.ty);
        let ty = self.action_type(action);
        let function = self.module.add_function(&name, ty, Some(Linkage::Internal));
        let mut writer = Writer::new(self, function, "an object");
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let params = function.get_param_iter();
        let params: Vec<_> = params.map(BasicValueEnum::into_pointer_value).collect();
        if let Some(value) = writer.act(object, action, &params) {
            done(writer.builder.build_return(Some(&value)));
        }
        let what = writer.finish(first).err().into_iter().flatten();
        missing.extend(what.map(|what| (object.ty.to_string(), what)));
        function
    }

    /// The function of a table that runs `name`. It receives the address of the object.
    fn entry(
        &'p self,
        ty: &Ty,
        name: &str,
        missing: &mut Vec<(String, String)>,
    ) -> Option<FunctionValue<'c>> {
        // If it is not there, what it misses is already reported.
        let (function, code) = self.function(name)?;
        let this = &code.locals[1].ty;
        if matches!(this, Type::Ref { ty, .. } if !self.varies(ty)) {
            return Some(function);
        }
        let mut params: Vec<BasicMetadataTypeEnum> = function.get_type().get_param_types();
        params[0] = self.context.ptr_type(AddressSpace::default()).into();
        let result = function.get_type().get_return_type();
        let result = result.expect("every function gives a value");
        let entry_type = result.fn_type(&params, false);
        let entry_name = format!("rob.{name}#object of {ty}");
        if let Some(entry) = self.module.get_function(&entry_name) {
            return Some(entry); // several methods can run the same function
        }
        let linkage = Some(Linkage::Internal);
        let entry = self.module.add_function(&entry_name, entry_type, linkage);
        let mut writer = Writer::new(self, entry, "an object");
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let object = entry.get_nth_param(0).expect("the object");
        let object = object.into_pointer_value();
        let this = match this {
            Type::Ref { mutable, .. } => writer.pair(ty, object, mutable.then_some(None))?,
            _ if self.varies(ty) => writer.pair(ty, object, None)?,
            this => {
                let value = writer.load(object, writer.layout(this));
                writer.runtime("rob_free", &[object.into()]);
                value
            }
        };
        let mut args: Vec<BasicMetadataValueEnum> = vec![this.into()];
        args.extend(
            entry
                .get_param_iter()
                .skip(1)
                .map(BasicMetadataValueEnum::from),
        );
        let call = done(writer.builder.build_call(function, &args, ""));
        let value = call.try_as_basic_value().basic()?;
        done(writer.builder.build_return(Some(&value)));
        let what = writer.finish(first).err().into_iter().flatten();
        missing.extend(what.map(|what| (name.to_owned(), what)));
        Some(entry)
    }

    /// The function that says whether a table is the one of a subtype of `ty`.
    fn test(&self, ty: &Ty) -> FunctionValue<'c> {
        let name = format!("rob.{ty}#is");
        let mut tests = self.tests.borrow_mut();
        if let Some((_, function)) = tests.get(&name) {
            return *function;
        }
        let pointer = self.context.ptr_type(AddressSpace::default());
        let function = self.context.bool_type().fn_type(&[pointer.into()], false);
        let linkage = Some(Linkage::Internal);
        let function = self.module.add_function(&name, function, linkage);
        tests.insert(name, (ty.clone(), function));
        function
    }

    /// Writes the functions that `test` gave.
    pub(crate) fn write_tests(&self) {
        for (ty, function) in self.tests.borrow().values() {
            let builder = self.context.create_builder();
            builder.position_at_end(self.context.append_basic_block(*function, "first"));
            let found = function.get_nth_param(0).expect("the table");
            let found = found.into_pointer_value();
            let mut result = self.context.bool_type().const_zero();
            let mut objects: Vec<_> = self.names.objects.values().collect();
            objects.sort_by_key(|object| object.ty.to_string());
            for object in objects {
                if object.ty == *ty || object.supertypes.contains(ty) {
                    let table = self.table(&object.ty).expect("it is an object");
                    let table = table.as_pointer_value();
                    let test = builder.build_int_compare(IntPredicate::EQ, found, table, "");
                    result = done(builder.build_or(result, done(test), ""));
                }
            }
            done(builder.build_return(Some(&result)));
        }
    }
}

impl<'c, 'p> Writer<'c, 'p> {
    pub(crate) fn varies(&self, ty: &Type) -> bool {
        matches!(ty, Type::Value(ty) if self.unit.varies(ty))
    }

    /// An object of the class `ty`, as a value whose class is not known. `place` is for a value
    /// that can change: where it is, if it can be replaced there.
    pub(crate) fn pair(
        &mut self,
        ty: &Ty,
        object: PointerValue<'c>,
        place: Option<Option<PointerValue<'c>>>,
    ) -> Option<BasicValueEnum<'c>> {
        let Some(table) = self.unit.table(ty) else {
            return self.unsupported(&format!("'{ty}' as another type"));
        };
        let whole = self.unit.object_type(place.is_some()).get_undef();
        let table = table.as_pointer_value();
        let mut whole = done(self.builder.build_insert_value(whole, table, 0, ""));
        whole = done(self.builder.build_insert_value(whole, object, 1, ""));
        if let Some(place) = place {
            let pointer = self.context.ptr_type(AddressSpace::default());
            let place = place.unwrap_or(pointer.const_null());
            whole = done(self.builder.build_insert_value(whole, place, 2, ""));
        }
        Some(whole.into_struct_value().into())
    }

    /// Puts an object in memory that lasts until its owner destroys it.
    pub(crate) fn boxed(
        &mut self,
        ty: &Ty,
        value: BasicValueEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let object = self.in_memory(value)?;
        self.pair(ty, object, None)
    }

    /// Gives its own memory to a value.
    pub(crate) fn in_memory(&mut self, value: BasicValueEnum<'c>) -> Option<PointerValue<'c>> {
        let size = self.unit.data.get_abi_size(&value.get_type());
        let size = self.context.i64_type().const_int(size, false);
        let object = self.runtime("rob_new", &[size.into()])?;
        self.store(object.into_pointer_value(), value);
        Some(object.into_pointer_value())
    }

    /// One of the addresses of a value whose class is not known.
    fn half(&self, address: PointerValue<'c>, index: u32) -> PointerValue<'c> {
        let pointer: BasicTypeEnum = self.context.ptr_type(AddressSpace::default()).into();
        let place = self.half_place(address, index);
        self.load(place, pointer).into_pointer_value()
    }

    fn half_place(&self, address: PointerValue<'c>, index: u32) -> PointerValue<'c> {
        let whole = self.unit.object_type(true);
        done(self.builder.build_struct_gep(whole, address, index, ""))
    }

    /// Where the address of the object is.
    pub(crate) fn second(&self, address: PointerValue<'c>) -> PointerValue<'c> {
        self.half_place(address, 1)
    }

    pub(crate) fn table_of(&self, address: PointerValue<'c>) -> PointerValue<'c> {
        self.half(address, 0)
    }

    pub(crate) fn object_of(&self, address: PointerValue<'c>) -> PointerValue<'c> {
        self.half(address, 1)
    }

    /// Where the value behind a `&mut` is. If it has a precise type there, the reference itself is
    /// used as the value.
    pub(crate) fn changed(&self, reference: PointerValue<'c>) -> PointerValue<'c> {
        let place = self.half(reference, 2);
        let is_precise = done(self.builder.build_is_null(place, ""));
        let place = self.builder.build_select(is_precise, reference, place, "");
        done(place).into_pointer_value()
    }

    /// The function at this place in a table.
    pub(crate) fn in_table(&self, table: PointerValue<'c>, place: usize) -> PointerValue<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let index = self.context.i64_type().const_int(place as u64, false);
        // The place is inside, because all the tables have the same size.
        let function = unsafe { self.builder.build_gep(pointer, table, &[index], "") };
        self.load(done(function), pointer.into())
            .into_pointer_value()
    }

    /// Runs what the class of an object does. `ty` is what the code knows about it.
    pub(crate) fn run_action(
        &mut self,
        action: Action,
        ty: &Type,
        table: PointerValue<'c>,
        args: &[PointerValue<'c>],
    ) -> Option<BasicValueEnum<'c>> {
        if let Type::Value(ty) = ty {
            let mut used = self.unit.used_actions.borrow_mut();
            if !used.contains(&(action, ty.clone())) {
                used.push((action, ty.clone()));
            }
        }
        let function = self.in_table(table, action as usize);
        let args: Vec<BasicMetadataValueEnum> = args.iter().map(|arg| (*arg).into()).collect();
        let ty = self.unit.action_type(action);
        let call = done(self.builder.build_indirect_call(ty, function, &args, ""));
        call.try_as_basic_value().basic()
    }

    /// Calls a method that depends on the object, which is the first argument.
    pub(crate) fn call_virtual(
        &mut self,
        name: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        if !self.unit.names.virtuals.contains_key(name) {
            // The compiler writes it for every class.
            return self.built(name, args, result);
        }
        let ready = self.ready_virtual(name, args)?;
        self.call_ready(ready)
    }

    /// The function of the object, with the arguments.
    pub(crate) fn ready_virtual(&mut self, name: &str, args: &[Operand]) -> Option<Ready<'c>> {
        let method = *self.unit.names.virtuals.get(name)?;
        let (this, _) = self.address(args.first()?)?;
        let (table, object) = (self.table_of(this), self.object_of(this));
        let mut types: Vec<BasicMetadataTypeEnum> = vec![object.get_type().into()];
        let mut values: Vec<BasicMetadataValueEnum> = vec![object.into()];
        types.extend(
            method.params[1..]
                .iter()
                .map(|ty| BasicMetadataTypeEnum::from(self.layout(ty))),
        );
        for (arg, param) in args.iter().zip(&method.params).skip(1) {
            values.push(self.operand(arg, param)?.into());
        }
        let result = self.unit.result(&method.result, method.throws.as_ref());
        let result = match result {
            Ok(result) => result,
            Err(what) => return self.unsupported(&what),
        };
        let function = self.in_table(table, ACTIONS + self.unit.names.places[name]);
        let ty = result.fn_type(&types, false);
        Some(Ready {
            function: Called::Address(ty, function),
            values,
        })
    }

    /// `x is T`
    pub(crate) fn is_type(
        &mut self,
        address: PointerValue<'c>,
        found: &Type,
        ty: &Ty,
    ) -> Option<IntValue<'c>> {
        let (address, found) = self.followed(address, found);
        let bool = self.context.bool_type();
        if let Some(inner) = content(&found) {
            let result = self.memory(bool.into(), "");
            self.store(result, bool.const_zero());
            let is_some = self.is_some(address, &found);
            self.when(is_some, |writer| {
                let part = writer.part(address, &found, 1);
                let is_it = writer.is_type(part, &inner, ty)?;
                writer.store(result, is_it);
                Some(())
            })?;
            return Some(self.load(result, bool.into()).into_int_value());
        }
        if behind(&found).is_some() {
            let (address, object) = self.opened(address, &found)?;
            return self.is_type(address, &object, ty);
        }
        match found {
            Type::Value(known) if !self.unit.varies(&known) => {
                // The MIR only asks if the answer is not already no.
                Some(bool.const_int(1, false))
            }
            Type::Value(_) => {
                let test = self.unit.test(ty);
                let table = self.table_of(address);
                let call = done(self.builder.build_call(test, &[table.into()], ""));
                let result = call.try_as_basic_value().basic()?;
                Some(result.into_int_value())
            }
            _ => self.unsupported("a test of type"),
        }
    }

    /// `x as T`
    pub(crate) fn cast(&mut self, operand: &Operand, to: &Type) -> Option<BasicValueEnum<'c>> {
        let (Operand::Copy(place) | Operand::Move(place)) = operand else {
            return self.unsupported("a change of type");
        };
        let (address, found) = self.place(place)?;
        let (Type::Value(ty) | Type::Ref { ty, .. }) = to else {
            return self.unsupported("a change of type");
        };
        let object = match ty {
            Ty::Shared(object) => object,
            ty => ty,
        };
        let is_it = self.is_type(address, &found, object)?;
        let is_wrong = done(self.builder.build_not(is_it, ""));
        self.panic_if(is_wrong, &format!("this object is not a '{ty}'"));
        self.adapt(address, &found, to, true)
    }

    /// An object with these fields, which have no value yet.
    pub(crate) fn empty(&mut self, ty: &Type) -> Option<BasicValueEnum<'c>> {
        match (ty, self.unit.info(ty)) {
            (Type::Value(class), Some(info)) if info.varies => {
                let layout = self.object_layout(info);
                self.boxed(class, layout.const_zero())
            }
            _ => Some(self.layout(ty).const_zero()),
        }
    }

    pub(crate) fn drop_object(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        kept: &[(&[Step], Option<LocalId>)],
    ) -> Option<()> {
        // The parts that are gone become zeros, which have nothing to destroy.
        for (path, gone) in kept {
            self.when_gone(*gone, |writer| writer.forget(address, ty, path))?;
        }
        let table = self.table_of(address);
        let is_there = done(self.builder.build_is_not_null(table, ""));
        self.when(is_there, |writer| {
            let object = writer.object_of(address);
            let destroy = writer.in_table(table, Action::Drop as usize);
            writer.runtime("rob_end", &[object.into(), destroy.into()]);
            Some(())
        })
    }

    fn when_gone(
        &mut self,
        flag: Option<LocalId>,
        write: impl FnOnce(&mut Self) -> Option<()>,
    ) -> Option<()> {
        let Some(flag) = flag else {
            return write(self);
        };
        let bool = self.context.bool_type().into();
        let flag = self.load(self.local(flag).0, bool).into_int_value();
        self.when(flag, write)
    }

    /// Replaces a part of a value with zeros.
    fn forget(&mut self, address: PointerValue<'c>, ty: &Type, path: &[Step]) -> Option<()> {
        let Some((step, rest)) = path.split_first() else {
            self.store(address, self.layout(ty).const_zero());
            return Some(());
        };
        if let (Step::Variant(name, _), Some(TypeKind::Enum(variants))) =
            (step, self.unit.info(ty).map(|info| &info.kind))
        {
            let number = variants.iter().position(|(variant, _)| variant == name)?;
            let is_it = self.is_variant(address, number);
            return self.when(is_it, |writer| writer.forget_part(address, ty, step, rest));
        }
        self.forget_part(address, ty, step, rest)
    }

    fn forget_part(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        step: &Step,
        rest: &[Step],
    ) -> Option<()> {
        let slot = self.slot(address, ty, step)?;
        self.in_slot(&slot, |writer, address| {
            writer.forget(address, &slot.ty, rest)
        })
    }

    /// What a table does with an object of its class.
    fn act(
        &mut self,
        object: &'p Object,
        action: Action,
        params: &[PointerValue<'c>],
    ) -> Option<BasicValueEnum<'c>> {
        let ty = Type::Value(object.ty.clone());
        let info = self.unit.info(&ty);
        // An open class whose class is known here.
        let open = info.filter(|info| info.varies);
        let yes = self.context.bool_type().const_int(1, false).into();
        match action {
            Action::Drop => {
                match open {
                    Some(info) => self.drop_parts(info, params[0], &|_| Vec::new())?,
                    None => self.drop(params[0], &ty, &[])?,
                }
                self.runtime("rob_free", &[params[0].into()]);
                Some(yes)
            }
            Action::Clone => match open {
                Some(info) => self.clone_object(info, params[0]),
                None => {
                    let copy = self.clone(params[0], &ty)?;
                    self.boxed(&object.ty, copy)
                }
            },
            Action::Equals => match open {
                Some(info) => Some(self.equal_objects(info, params[0], params[1])?.into()),
                None => Some(self.equal(params[0], params[1], &ty)?.into()),
            },
            Action::Hash => {
                match open {
                    Some(info) => self.hash_object(info, params[0], params[1])?,
                    None => self.hash(params[0], params[1], &ty)?,
                }
                Some(yes)
            }
            Action::ToString => {
                match open {
                    Some(info) => self.add_object_text(info, params[0], params[1])?,
                    None => self.add_text(params[0], params[1], &ty)?,
                }
                Some(yes)
            }
        }
    }
}
