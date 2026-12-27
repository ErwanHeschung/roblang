//! `Mutex`, `Atomic` and `Task`.
//!
//! A `Mutex` is its content, then the two numbers of a `Lock` in `runtime.c`. An `Atomic` is its
//! content, and a `Task` is the address of what `runtime.c` knows about it. In a program that starts
//! no thread, nothing locks and the owners are counted as usual.

use inkwell::module::Linkage;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, IntValue, PointerValue};
use inkwell::{AddressSpace, AtomicOrdering, AtomicRMWBinOp, IntPredicate};
use rob_mir::{Callee, End, Operand, Program, Statement, StatementKind, Type, TypeKind, Value};
use rob_resolve::Target;
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::lambda::is_function;
use crate::layout::{behind, cell, content, element, items, Unit};

const BOOL: Type = Type::Value(Ty::Prim(Prim::Bool));
const ORDER: AtomicOrdering = AtomicOrdering::SequentiallyConsistent;

/// What a type of the standard library contains, if it has this name.
fn inside(ty: &Type, wanted: &str) -> Option<Type> {
    match ty {
        Type::Value(Ty::Named {
            name,
            decl: Target::Std { .. },
            args,
        }) if name == wanted => args.first().cloned().map(Type::Value),
        _ => None,
    }
}

pub(crate) fn mutex(ty: &Type) -> Option<Type> {
    inside(ty, "Mutex")
}

pub(crate) fn atomic(ty: &Type) -> Option<Type> {
    inside(ty, "Atomic")
}

pub(crate) fn task(ty: &Type) -> Option<Type> {
    inside(ty, "Task")
}

/// The error that a task can throw.
pub(crate) fn task_error(ty: &Type) -> Option<Ty> {
    match ty {
        Type::Value(Ty::Named { args, .. }) if task(ty).is_some() => {
            let error = args.get(1).filter(|ty| **ty != Ty::Prim(Prim::Nothing));
            error.cloned()
        }
        _ => None,
    }
}

/// Whether the program starts a thread.
pub(crate) fn has_threads(program: &Program) -> bool {
    let mut blocks = program.functions.iter().flat_map(|f| &f.blocks);
    blocks.any(|block| {
        let spawns = matches!(&block.end, End::Call { callee: Callee::Built(name), .. }
            if name.starts_with("spawn<"));
        let is_parallel = |item: &Statement| {
            matches!(
                &item.kind,
                StatementKind::Set(_, Value::Each(Callee::Built(_), _))
            )
        };
        spawns || block.statements.iter().any(is_parallel)
    })
}

impl Unit<'_, '_> {
    /// Whether several threads can count the owners of this object. The compiler refuses to share
    /// one that contains a `Cell`, a function or a task.
    pub(crate) fn is_for_threads(&self, object: &Type) -> bool {
        self.names.has_threads && !self.stays(object, &mut Vec::new())
    }

    fn stays(&self, ty: &Type, seen: &mut Vec<Ty>) -> bool {
        if mutex(ty).is_some() || atomic(ty).is_some() {
            return false;
        }
        if cell(ty).is_some() || task(ty).is_some() || is_function(ty) {
            return true;
        }
        let parts = [behind(ty), content(ty), element(ty)];
        let mut parts = parts
            .into_iter()
            .flatten()
            .chain(items(ty).into_iter().flatten());
        if parts.any(|ty| self.stays(&ty, seen)) {
            return true;
        }
        let (Some(info), Type::Value(whole)) = (self.info(ty), ty) else {
            return false;
        };
        if info.varies || seen.contains(whole) {
            return false;
        }
        seen.push(whole.clone());
        let types: Vec<&Ty> = match &info.kind {
            TypeKind::Class(fields) => fields.iter().map(|(_, ty)| ty).collect(),
            TypeKind::Enum(variants) => variants.iter().flat_map(|(_, types)| types).collect(),
            TypeKind::Interface => Vec::new(),
        };
        types
            .iter()
            .any(|ty| self.stays(&Type::Value((*ty).clone()), seen))
    }
}

impl<'c> Writer<'c, '_> {
    // Mutex

    /// The numbers of the lock.
    fn lock_of(&self, address: PointerValue<'c>, content: &Type) -> PointerValue<'c> {
        let layout = self.mutex_layout(content);
        done(self.builder.build_struct_gep(layout, address, 1, ""))
    }

    fn mutex_layout(&self, content: &Type) -> inkwell::types::StructType<'c> {
        let int = self.context.i32_type().into();
        let parts = [self.layout(content), int, int];
        self.context.struct_type(&parts, false)
    }

    pub(crate) fn new_mutex(
        &mut self,
        value: &Operand,
        content: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let value = self.operand(value, content)?;
        let whole = self.mutex_layout(content).const_zero();
        let whole = done(self.builder.build_insert_value(whole, value, 0, ""));
        Some(whole.into_struct_value().into())
    }

    fn lock(&mut self, address: PointerValue<'c>, content: &Type) {
        if self.unit.names.has_threads {
            let lock = self.lock_of(address, content);
            self.runtime("rob_lock", &[lock.into()]);
        }
    }

    /// `has_changed` says if those that wait for a change have to look at the content.
    pub(crate) fn unlock(&mut self, address: PointerValue<'c>, content: &Type, has_changed: bool) {
        if self.unit.names.has_threads {
            let lock = self.lock_of(address, content);
            let has_changed = self
                .context
                .bool_type()
                .const_int(has_changed.into(), false);
            self.runtime("rob_unlock", &[lock.into(), has_changed.into()]);
        }
    }

    pub(crate) fn mutex_method(
        &mut self,
        method: &str,
        address: PointerValue<'c>,
        content: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let unit = self.layout(result).const_zero();
        match (method, others) {
            ("lock", conditions) => {
                self.lock(address, content);
                if let [ready] = conditions {
                    let never = self.context.i64_type().const_all_ones();
                    self.wait(address, content, ready, never)?;
                }
                Some(address.into())
            }
            // The first part of the mutex. The thread has the lock.
            ("getMut", []) => self.adapt(address, content, result, false),
            ("get", []) => {
                self.lock(address, content);
                let value = self.clone(address, content)?;
                self.unlock(address, content, false);
                Some(value)
            }
            ("set", [value]) => {
                let value = self.operand(value, content)?;
                let layout = self.layout(content);
                let old = self.memory(layout, "");
                self.lock(address, content);
                self.store(old, self.load(address, layout));
                self.store(address, value);
                self.unlock(address, content, true);
                self.drop(old, content, &[])?;
                Some(unit)
            }
            ("waitFor", [millis, ready]) => {
                let long = Type::Value(Ty::Prim(Prim::Long));
                let millis = self.operand(millis, &long)?;
                let long = self.context.i64_type().into();
                let end = self.runtime_as("rob_time_after", &[millis], Some(long))?;
                self.lock(address, content);
                let is_ready = self.wait(address, content, ready, end.into_int_value())?;
                self.unlock(address, content, false);
                Some(is_ready.into())
            }
            _ => None,
        }
    }

    /// Waits until the condition is true, or until this time. Returns whether it is true.
    fn wait(
        &mut self,
        address: PointerValue<'c>,
        content: &Type,
        ready: &Operand,
        end: IntValue<'c>,
    ) -> Option<IntValue<'c>> {
        let bool = self.context.bool_type();
        let (ready, _) = self.lambda_of(ready)?;
        let has_time = self.memory(bool.into(), "");
        self.store(has_time, bool.const_all_ones());
        let (test, wait) = (self.new_block("test"), self.new_block("wait"));
        let after = self.new_block("after");
        self.goto(test);
        self.builder.position_at_end(test);
        let is_ready = self
            .ask(ready, &[(address, content)], &BOOL)?
            .into_int_value();
        let time_left = self.load(has_time, bool.into()).into_int_value();
        let is_late = done(self.builder.build_not(time_left, ""));
        let is_done = done(self.builder.build_or(is_ready, is_late, ""));
        self.branch(is_done, after, wait);
        self.builder.position_at_end(wait);
        let lock = self.lock_of(address, content);
        let args = [lock.into(), end.into()];
        let time_left = self.runtime_as("rob_wait", &args, Some(bool.into()))?;
        self.store(has_time, time_left);
        self.goto(test);
        self.builder.position_at_end(after);
        Some(is_ready)
    }

    // Atomic

    /// The processor only changes whole integers at once.
    fn bits(&self, value: BasicValueEnum<'c>) -> IntValue<'c> {
        let builder = &self.builder;
        match value {
            BasicValueEnum::FloatValue(value) => {
                let size = self.unit.data.get_bit_size(&value.get_type());
                let int = match size {
                    32 => self.context.i32_type(),
                    _ => self.context.i64_type(),
                };
                done(builder.build_bit_cast(value, int, "")).into_int_value()
            }
            BasicValueEnum::IntValue(value) if value.get_type().get_bit_width() == 1 => {
                done(builder.build_int_z_extend(value, self.context.i8_type(), ""))
            }
            value => value.into_int_value(),
        }
    }

    fn value_of_bits(&self, bits: IntValue<'c>, content: &Type) -> BasicValueEnum<'c> {
        let layout = self.layout(content);
        match content {
            &BOOL => {
                let bool = layout.into_int_type();
                done(self.builder.build_int_truncate(bits, bool, "")).into()
            }
            _ if layout.is_float_type() => done(self.builder.build_bit_cast(bits, layout, "")),
            _ => bits.into(),
        }
    }

    pub(crate) fn atomic_method(
        &mut self,
        method: &str,
        address: PointerValue<'c>,
        content: &Type,
        others: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let mut values = Vec::new();
        for value in others {
            values.push(self.operand(value, content)?);
        }
        let bits: Vec<IntValue> = values.iter().map(|value| self.bits(*value)).collect();
        let replace = |to: PointerValue<'c>, bits| {
            let change = AtomicRMWBinOp::Xchg;
            done(self.builder.build_atomicrmw(change, to, bits, ORDER))
        };
        match (method, &bits[..]) {
            ("get", []) => Some(self.load_atomic(address, content)),
            ("set", [value]) => {
                replace(address, *value);
                Some(self.layout(result).const_zero())
            }
            ("swap", [value]) => {
                let old = replace(address, *value);
                Some(self.value_of_bits(old, content))
            }
            ("compareAndSet", [old, new]) => {
                let exchange = self
                    .builder
                    .build_cmpxchg(address, *old, *new, ORDER, ORDER);
                let is_done = done(self.builder.build_extract_value(done(exchange), 1, ""));
                Some(is_done)
            }
            ("add", [more]) => match values[0] {
                BasicValueEnum::IntValue(_) => {
                    let change = AtomicRMWBinOp::Add;
                    let old = self.builder.build_atomicrmw(change, address, *more, ORDER);
                    Some(self.checked("sadd", done(old), *more).into())
                }
                more => self.add_real(address, content, more),
            },
            _ => None,
        }
    }

    pub(crate) fn load_atomic(
        &self,
        address: PointerValue<'c>,
        content: &Type,
    ) -> BasicValueEnum<'c> {
        let bits = self.bits(self.layout(content).const_zero()).get_type();
        let value = done(self.builder.build_load(bits, address, ""));
        let load = value.as_instruction_value().expect("a load");
        load.set_atomic_ordering(ORDER).expect("an integer");
        self.value_of_bits(value.into_int_value(), content)
    }

    /// Tries again if another thread changed the number meanwhile.
    fn add_real(
        &mut self,
        address: PointerValue<'c>,
        content: &Type,
        more: BasicValueEnum<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let (again, after) = (self.new_block("again"), self.new_block("after"));
        self.goto(again);
        self.builder.position_at_end(again);
        let old = self.load_atomic(address, content);
        let (value, more) = (old.into_float_value(), more.into_float_value());
        let new = done(self.builder.build_float_add(value, more, ""));
        let (from, to) = (self.bits(old), self.bits(new.into()));
        let exchange = self.builder.build_cmpxchg(address, from, to, ORDER, ORDER);
        let is_done = done(self.builder.build_extract_value(done(exchange), 1, ""));
        self.branch(is_done.into_int_value(), after, again);
        self.builder.position_at_end(after);
        Some(new.into())
    }

    // Task

    /// What the work of a task gives: its result, and its error if it can have one.
    fn outcome(&mut self, task: &Type) -> Option<BasicTypeEnum<'c>> {
        let result = inside(task, "Task")?;
        match self.unit.result(&result, task_error(task).as_ref()) {
            Ok(layout) => Some(layout),
            Err(what) => self.unsupported(&what),
        }
    }

    pub(crate) fn spawn(&mut self, work: &Operand, task: &Type) -> Option<BasicValueEnum<'c>> {
        let (work, _) = self.lambda_of(work)?;
        let outcome = self.outcome(task)?;
        let run = self.runner(task, outcome);
        let size = self.unit.data.get_abi_size(&outcome);
        let size = self.context.i64_type().const_int(size, false);
        let pointer = self.context.ptr_type(AddressSpace::default());
        let args = [work.into(), run.into(), size.into()];
        self.runtime_as("rob_spawn", &args, Some(pointer.into()))
    }

    /// The function that runs a lambda and puts its result where the task keeps it.
    fn runner(&mut self, task: &Type, outcome: BasicTypeEnum<'c>) -> PointerValue<'c> {
        let name = format!("rob.{task}#run");
        let known = self.unit.helpers.borrow().get(&name).copied();
        let function = known.unwrap_or_else(|| {
            let bool = self.context.bool_type();
            let pointer = self.context.ptr_type(AddressSpace::default()).into();
            let ty = bool.fn_type(&[pointer, pointer], false);
            let module = &self.unit.module;
            let function = module.add_function(&name, ty, Some(Linkage::Internal));
            self.unit.helpers.borrow_mut().insert(name, function);
            let mut writer = Writer::new(self.unit, function, self.name);
            let first = writer.new_block("first");
            writer.builder.position_at_end(first);
            let mut params = function
                .get_param_iter()
                .map(BasicValueEnum::into_pointer_value);
            let (work, to) = (params.next(), params.next());
            if let (Some(work), Some(to)) = (work, to) {
                if let Some(value) = writer.call_as(work, &[], outcome) {
                    writer.store(to, value);
                }
            }
            done(writer.builder.build_return(Some(&bool.const_zero())));
            for what in writer.finish(first).err().into_iter().flatten() {
                let _ = self.unsupported::<()>(&what);
            }
            function
        });
        function.as_global_value().as_pointer_value()
    }

    /// Waits for the end of a task. Gives where its result is, until `rob_task_free`.
    fn end_task(&mut self, task: BasicValueEnum<'c>) -> Option<PointerValue<'c>> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let result = self.runtime_as("rob_join", &[task], Some(pointer.into()))?;
        Some(result.into_pointer_value())
    }

    pub(crate) fn join(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let task = self.load(address, pointer.into());
        let outcome = self.outcome(ty)?;
        let place = self.end_task(task)?;
        let value = self.load(place, outcome);
        self.runtime("rob_task_free", &[task]);
        Some(value)
    }

    pub(crate) fn drop_task(&mut self, address: PointerValue<'c>, ty: &Type) -> Option<()> {
        let result = task(ty)?;
        let pointer = self.context.ptr_type(AddressSpace::default());
        let task = self.load(address, pointer.into());
        // A value that was given away is made of zeros.
        let is_there = done(
            self.builder
                .build_is_not_null(task.into_pointer_value(), ""),
        );
        self.when(is_there, |writer| {
            let place = writer.end_task(task)?;
            match task_error(ty) {
                Some(error) => writer.drop_outcome(place, ty, &result, &Type::Value(error))?,
                None => writer.drop(place, &result, &[])?,
            }
            writer.runtime("rob_task_free", &[task]);
            Some(())
        })
    }

    /// Destroys the result of a task or its error, which nobody asked for.
    fn drop_outcome(
        &mut self,
        place: PointerValue<'c>,
        task: &Type,
        result: &Type,
        error: &Type,
    ) -> Option<()> {
        let layout = self.outcome(task)?.into_struct_type();
        let part =
            |writer: &Self, index| done(writer.builder.build_struct_gep(layout, place, index, ""));
        let failed = self.load(part(self, 0), self.context.bool_type().into());
        let failed = failed.into_int_value();
        self.when(failed, |writer| writer.drop(part(writer, 2), error, &[]))?;
        let is_right = done(self.builder.build_not(failed, ""));
        self.when(is_right, |writer| writer.drop(part(writer, 1), result, &[]))
    }

    // Owners

    /// One more owner of an object, or one less. Gives how many there are.
    pub(crate) fn count_owners(
        &self,
        object: PointerValue<'c>,
        more: i64,
        is_for_threads: bool,
    ) -> IntValue<'c> {
        let long = self.context.i64_type();
        // See `Counts` in `runtime.c`.
        let before = long.const_int(-16_i64 as u64, true);
        let byte = self.context.i8_type();
        // SAFETY: LLVM only writes the calculation. The counts are just before the object.
        let owners = done(unsafe { self.builder.build_gep(byte, object, &[before], "") });
        let change = long.const_int(more as u64, true);
        if is_for_threads {
            // The last owner must see what the others did with the object.
            let order = match more {
                1 => AtomicOrdering::Monotonic,
                _ => AtomicOrdering::AcquireRelease,
            };
            let add = AtomicRMWBinOp::Add;
            let count = self.builder.build_atomicrmw(add, owners, change, order);
            return done(self.builder.build_int_add(done(count), change, ""));
        }
        let count = self.load(owners, long.into()).into_int_value();
        let count = done(self.builder.build_int_add(count, change, ""));
        self.store(owners, count);
        count
    }

    /// One owner more, if there is still one.
    pub(crate) fn join_owners(
        &mut self,
        object: PointerValue<'c>,
        is_for_threads: bool,
    ) -> Option<IntValue<'c>> {
        let bool = self.context.bool_type();
        if is_for_threads {
            let is_there = self.runtime_as("rob_join_owners", &[object.into()], Some(bool.into()));
            return Some(is_there?.into_int_value());
        }
        let owners = self.count_owners(object, 0, false);
        let is_there = self.compare(IntPredicate::SGT, owners, owners.get_type().const_zero());
        self.when(is_there, |writer| {
            writer.count_owners(object, 1, false);
            Some(())
        })?;
        Some(is_there)
    }
}
