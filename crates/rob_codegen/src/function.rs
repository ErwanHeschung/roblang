//! Writes the LLVM code of one function: its locals, its blocks and how they follow each other.
//!
//! Each local has a place in the memory of the function. LLVM moves it to a register when it
//! optimizes.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::{BasicValue, BasicValueEnum, FunctionValue};
use inkwell::values::{IntValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};
use rob_mir::{BlockId, Callee, End, Function, Local, LocalId, Operand, Place, Root, Statement};
use rob_mir::{StatementKind, Step, Type, TypeInfo, TypeKind, Value};
use rob_types::{Prim, Ty};

use crate::boxes::Slot;
use crate::debug::Scope;
use crate::generator::{Ready, Turn};
use crate::layout::{behind, collection, content, element, is_range, items, Collection, Unit};
use crate::parallel::Share;
use crate::value::TEXT;

/// The builder only fails if it has no position.
pub(crate) fn done<T>(result: Result<T, BuilderError>) -> T {
    result.expect("the builder is inside a block")
}

pub(crate) struct Writer<'c, 'p> {
    pub(crate) unit: &'p Unit<'c, 'p>,
    pub(crate) context: &'c Context,
    pub(crate) builder: Builder<'c>,
    pub(crate) function: FunctionValue<'c>,
    /// What a panic names.
    pub(crate) name: &'p str,
    /// Runs once, before the first block. All the memory of the function is asked there.
    pub(crate) start: BasicBlock<'c>,
    pub(crate) types: &'p [Local],
    pub(crate) throws: Option<&'p Ty>,
    pub(crate) locals: Vec<PointerValue<'c>>,
    /// The locals whose value leaves them.
    pub(crate) given: HashSet<LocalId>,
    /// The locals whose list stays at the same address, in a program that must run fast.
    pub(crate) steady: Rc<HashSet<LocalId>>,
    /// Copies of the address and of the size of these lists.
    pub(crate) lists: HashMap<LocalId, PointerValue<'c>>,
    pub(crate) blocks: Vec<BasicBlock<'c>>,
    /// The number of the one that is being written, in `code`.
    pub(crate) block: usize,
    /// Where the code is, for a debugger.
    pub(crate) scopes: Vec<Scope<'c>>,
    /// The function whose blocks are being written.
    pub(crate) code: Option<&'p Function>,
    /// The blocks of its loops that read a function which yields.
    pub(crate) turns: Rc<Vec<rob_mir::Turn>>,
    /// The blocks that start a loop which goes back to them from several places.
    pub(crate) again: Rc<HashSet<BlockId>>,
    /// The calls that wait for their loop.
    pub(crate) calls: HashMap<LocalId, Ready<'c>>,
    /// What the parallel loops that start next read.
    pub(crate) shares: HashMap<LocalId, Share<'c>>,
    /// The loop whose turns are being written.
    pub(crate) turn: Option<Turn<'c>>,
    /// What cannot be translated yet.
    pub(crate) missing: Vec<String>,
}

/// Adds a function to the module, without its code. Fails if it uses a type that cannot be
/// compiled yet.
pub(crate) fn declare<'c>(
    unit: &Unit<'c, '_>,
    code: &Function,
) -> Result<FunctionValue<'c>, Vec<String>> {
    let mut missing = Vec::new();
    let error = code.throws.clone().map(Type::Value);
    let mut types = Vec::new();
    for ty in code.locals.iter().map(|local| &local.ty).chain(&error) {
        match unit.layout(ty) {
            Ok(ty) => types.push(ty),
            Err(what) if missing.contains(&what) => {}
            Err(what) => missing.push(what),
        }
    }
    if !missing.is_empty() {
        return Err(missing);
    }
    let params = types[1..=code.params].iter().map(|ty| (*ty).into());
    let mut params: Vec<BasicMetadataTypeEnum> = params.collect();
    if unit.names.lambdas.contains_key(&code.name[..]) {
        params.insert(0, unit.context.ptr_type(AddressSpace::default()).into());
    }
    let result = unit.result(&code.locals[0].ty, code.throws.as_ref());
    let ty = result.map_err(|what| vec![what])?.fn_type(&params, false);
    // `main` is the function that the system calls, so the one of the program has another name.
    let name = format!("rob.{}", code.name);
    let function = unit.module.add_function(&name, ty, None);
    unit.share(function.as_global_value());
    let first = u32::from(unit.names.lambdas.contains_key(&code.name[..]));
    for (index, local) in (first..).zip(&code.locals[1..=code.params]) {
        if !unit.is_alone(&local.ty) {
            continue;
        }
        let is_read = matches!(local.ty, Type::Ref { mutable: false, .. });
        let names = ["noalias", "nonnull", "noundef", "readonly"];
        // The next request sees what a panic leaves, so LLVM has to write every change before.
        let start = usize::from(unit.names.has_server);
        for name in &names[start..3 + usize::from(is_read)] {
            let kind = Attribute::get_named_enum_kind_id(name);
            let attribute = unit.context.create_enum_attribute(kind, 0);
            function.add_attribute(AttributeLoc::Param(index), attribute);
        }
    }
    Ok(function)
}

/// Writes the code of a function, or says what it cannot translate.
pub(crate) fn translate<'c, 'p>(
    unit: &'p Unit<'c, 'p>,
    code: &'p Function,
) -> Result<(), Vec<String>> {
    let declared = unit.functions.borrow().get(&code.name[..]).copied();
    let function = match declared.flatten() {
        Some(function) => function,
        None => {
            let function = declare(unit, code)?;
            let mut functions = unit.functions.borrow_mut();
            functions.insert(&code.name, Some(function));
            function
        }
    };
    let mut writer = Writer::new(unit, function, &code.name);
    writer.code = Some(code);
    writer.turns = Rc::new(code.turns());
    if unit.is_release {
        writer.again = Rc::new(code.starts_again());
        writer.steady = Rc::new(code.steady());
    }
    writer.types = &code.locals;
    writer.throws = code.throws.as_ref();
    let mine = writer.own_blocks((0..code.blocks.len()).map(BlockId).collect(), None);
    for index in 0..code.blocks.len() {
        writer.blocks.push(match mine.contains(&BlockId(index)) {
            true => writer.new_block(&format!("b{index}")),
            false => writer.start, // nothing goes there from here
        });
    }
    let turns = writer.turns.clone();
    for id in (0..code.locals.len()).map(LocalId) {
        writer.add_local(!turns.iter().any(|turn| turn.own.contains(&id)));
    }
    writer.builder.position_at_end(writer.start);
    if let Some(debug) = &unit.debug {
        writer.scopes = debug.describe(unit, function, code, &writer.locals, writer.start, None);
    }
    // No place in the source for what follows: a debugger stops after it, once the parameters have
    // their values.
    writer.given = code.given();
    let mut params = function.get_param_iter();
    if let Some(kept) = unit.names.lambdas.get(&code.name[..]) {
        let lambda = params.next().expect("the lambda").into_pointer_value();
        for (index, from) in kept.iter().enumerate() {
            let (to, ty) = writer.local(LocalId(1 + code.params + index));
            let place = writer.kept_part(lambda, kept, index);
            if let Some(value) = writer.adapt(place, from, ty, false) {
                writer.store(to, value);
                writer.remember(LocalId(1 + code.params + index), None);
            }
        }
    }
    for (index, value) in params.enumerate() {
        writer.set(LocalId(index + 1), value);
    }
    let first = writer.blocks[0];
    writer.write_blocks(&mine);
    writer.finish(first)
}

/// The functions that return an `Option` give `None` after something that cannot be translated,
/// which they add to `missing`. The code is thrown away then.
impl<'c, 'p> Writer<'c, 'p> {
    pub(crate) fn new(unit: &'p Unit<'c, 'p>, function: FunctionValue<'c>, name: &'p str) -> Self {
        Self {
            unit,
            context: unit.context,
            builder: unit.context.create_builder(),
            function,
            name,
            start: unit.context.append_basic_block(function, "start"),
            types: &[],
            throws: None,
            locals: Vec::new(),
            given: HashSet::new(),
            steady: Rc::default(),
            lists: HashMap::new(),
            blocks: Vec::new(),
            block: 0,
            scopes: Vec::new(),
            code: None,
            turns: Rc::default(),
            again: Rc::default(),
            calls: HashMap::new(),
            shares: HashMap::new(),
            turn: None,
            missing: Vec::new(),
        }
    }

    /// Writes these blocks, in their order.
    pub(crate) fn write_blocks(&mut self, blocks: &BTreeSet<BlockId>) {
        for id in blocks {
            self.builder.position_at_end(self.block(*id));
            if self.again.contains(id) && !self.turns.iter().any(|turn| turn.head == *id) {
                // LLVM would make several loops of one that starts again from several places.
                let start = self.block(*id);
                let place = self.new_block("again");
                self.builder.position_at_end(place);
                self.goto(start);
                self.builder.position_at_end(start);
                // Only what comes from here on goes back.
                self.blocks[id.0] = place;
            }
            self.write_block(*id, 0);
        }
    }

    /// Writes a block, from one of its statements.
    pub(crate) fn write_block(&mut self, id: BlockId, first: usize) {
        let block = &self.code.expect("a function with blocks").blocks[id.0];
        self.block = id.0;
        for (index, statement) in block.statements.iter().enumerate().skip(first) {
            self.at(statement.at);
            if let StatementKind::Leave(from) = &statement.kind {
                if self.stop_turn(*from, id, index + 1) {
                    return;
                }
            }
            self.note_taken(statement, block.statements.get(index + 1));
            let _ = self.statement(statement);
        }
        self.at(block.end_at);
        self.note_taken_by(&block.end);
        let _ = self.end(id, &block.end);
    }

    /// Gives its memory to the next local.
    pub(crate) fn add_local(&mut self, is_there: bool) {
        let id = LocalId(self.locals.len());
        let types = self.types;
        let local = &types[id.0];
        if !is_there {
            let pointer = self.context.ptr_type(AddressSpace::default());
            self.locals.push(pointer.const_null());
            return;
        }
        self.locals
            .push(self.memory(self.layout(&local.ty), &local.name));
        if self.is_remembered(id) {
            let copy = self.memory(self.layout(&TEXT), "");
            self.lists.insert(id, copy);
        }
    }

    /// Whether the local is the view of a list whose address and size are kept.
    pub(crate) fn is_remembered(&self, local: LocalId) -> bool {
        let (true, Type::Ref { mutable, ty }) = (self.unit.is_release, self.local(local).1) else {
            return false;
        };
        if *mutable && !self.steady.contains(&local) {
            return false;
        }
        let ty = Type::Value(ty.clone());
        match collection(&ty) {
            Some(Collection::Array) => self.unit.inline(&ty).is_none(),
            kind => kind == Some(Collection::List),
        }
    }

    /// The next instructions come from this place of the source.
    pub(crate) fn at(&self, at: usize) {
        if let Some(debug) = &self.unit.debug {
            if let Some(place) = debug.place(self.context, &self.scopes, at) {
                self.builder.set_current_debug_location(place);
            }
        }
    }

    /// Whether the function returns a view of a `shared` handle, which must stay where it is.
    pub(crate) fn lends_handle(&self) -> bool {
        fn is_handle(ty: &Type) -> bool {
            match ty {
                Type::Ref { ty, .. } => matches!(ty, Ty::Shared(_) | Ty::Weak(_)),
                Type::Option(inner) => is_handle(inner),
                Type::Tuple(items) => items.iter().any(is_handle),
                _ => false,
            }
        }
        let is_kept = |local: &LocalId| is_handle(&self.types[local.0].ty);
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.shared.iter().any(is_kept))
        {
            return true;
        }
        self.types.first().is_some_and(|local| is_handle(&local.ty))
    }

    /// Joins what runs once to the first block.
    pub(crate) fn finish(self, first: BasicBlock<'c>) -> Result<(), Vec<String>> {
        self.builder.position_at_end(self.start);
        // A debugger would show the last place that was written.
        self.builder.unset_current_debug_location();
        self.goto(first);
        match self.missing.is_empty() {
            true => Ok(()),
            false => Err(self.missing),
        }
    }

    /// Notes what cannot be translated yet, once.
    pub(crate) fn unsupported<T>(&mut self, what: &str) -> Option<T> {
        if !self.missing.iter().any(|known| known == what) {
            self.missing.push(what.to_owned());
        }
        None
    }

    // Statements

    fn statement(&mut self, statement: &Statement) -> Option<()> {
        match &statement.kind {
            StatementKind::Set(
                Place {
                    root: Root::Local(from),
                    ..
                },
                Value::Each(callee, args),
            ) => {
                if let (Callee::Built(_), [values]) = (callee, &args[..]) {
                    let share = self.turns_of(values)?;
                    self.shares.insert(*from, share);
                    return Some(());
                }
                let call = self.ready(callee, args)?;
                self.calls.insert(*from, call);
            }
            // The function that yields already ended.
            StatementKind::Leave(_) => {}
            StatementKind::Set(place, value) => {
                let viewed = value.viewed();
                let slot = self.changed_slot(place)?;
                let stays = match (&place.root, &place.path[..]) {
                    (Root::Local(local), []) => !self.given.contains(local),
                    _ => false,
                };
                let value = self.value(value, &slot.ty, stays)?;
                if slot.is_boxed {
                    return self.fill_slot(&slot, value);
                }
                match place.path.last() {
                    Some(Step::Field(_)) => self.store_item(slot.address, &slot.ty, value),
                    _ => self.store(slot.address, value),
                }
                if let (Root::Local(local), []) = (&place.root, &place.path[..]) {
                    self.remember(*local, viewed);
                }
            }
            StatementKind::Drop(drop) => {
                let (place, ty) = self.place(&drop.place)?;
                // They start from the local, as the place does.
                let start = drop.place.path.len();
                let parts = drop.parts.iter();
                let parts = parts.map(|(path, gone)| (&path[start..], *gone));
                let parts: Vec<_> = parts.collect();
                self.unless(drop.gone, |writer| writer.drop(place, &ty, &parts))?;
            }
        }
        Some(())
    }

    fn end(&mut self, id: BlockId, end: &End) -> Option<()> {
        match end {
            End::Goto(to) => self.goto(self.block(*to)),
            End::If(test, yes, no) => {
                let test = self.operand(test, &Type::Value(Ty::Prim(Prim::Bool)))?;
                self.branch(test.into_int_value(), self.block(*yes), self.block(*no));
            }
            End::Call {
                callee,
                args,
                result,
                next,
                error,
            } => {
                let types = self.types;
                let value = self.call(callee, args, &types[result.0].ty)?;
                let next = self.block(*next);
                let Some((error, failed)) = error else {
                    self.set(*result, value);
                    self.goto(next);
                    return Some(());
                };
                let part = |index| {
                    let value = value.into_struct_value();
                    done(self.builder.build_extract_value(value, index, ""))
                };
                let parts = [part(0), part(1), part(2)];
                let right = self.new_block("right");
                let wrong = self.new_block("wrong");
                self.branch(parts[0].into_int_value(), wrong, right);
                self.builder.position_at_end(right);
                self.set(*result, parts[1]);
                self.goto(next);
                self.builder.position_at_end(wrong);
                self.store(self.locals[error.0], parts[2]);
                self.goto(self.block(*failed));
            }
            End::Next {
                from,
                item,
                next,
                end,
            } => {
                if let Some(share) = self.shares.remove(from) {
                    return self.read_together(share, id, *from, *item, *next, *end);
                }
                if let Type::Generator(_) = &self.types[from.0].ty {
                    return self.read_generator(id, *from, *item, *next, *end);
                }
                let int = self.context.i32_type().into();
                let range = self.types[from.0].ty.clone();
                if !matches!(&range, Type::Iterator { from, .. } if is_range(from)) {
                    let (inside, end) = (self.block(*next), self.block(*end));
                    self.next_element(self.locals[from.0], &range, *item, inside, end)?;
                    return Some(());
                }
                let first = self.part(self.locals[from.0], &range, 0);
                let last = self.part(self.locals[from.0], &range, 1);
                let value = self.load(first, int).into_int_value();
                let last = self.load(last, int).into_int_value();
                let is_inside = self.compare(IntPredicate::SLT, value, last);
                let inside = self.new_block("next");
                self.branch(is_inside, inside, self.block(*end));
                self.builder.position_at_end(inside);
                self.store(self.locals[item.0], value);
                let one = value.get_type().const_int(1, false);
                // It is at most the last one, so it fits.
                let after = done(self.builder.build_int_nsw_add(value, one, ""));
                self.store(first, after);
                self.goto(self.block(*next));
            }
            End::Return => {
                let result = self.load(self.locals[0], self.layout(&self.types[0].ty));
                self.give(false, result);
            }
            End::Throw(error) => {
                let throws = Type::Value(self.throws?.clone());
                let error = self.operand(error, &throws)?;
                self.give(true, error);
            }
            End::Unreachable => {
                done(self.builder.build_unreachable());
            }
            End::Panic(message) => self.panic(message),
        }
        Some(())
    }

    /// Leaves the function with its result, or its error.
    fn give(&self, is_error: bool, value: BasicValueEnum<'c>) {
        if self.throws.is_none() {
            done(self.builder.build_return(Some(&value)));
            return;
        }
        let whole = self.unit.result(&self.types[0].ty, self.throws);
        let whole = whole.expect("the types were checked before");
        let whole = whole.into_struct_type().get_undef();
        let failed = self
            .context
            .bool_type()
            .const_int(u64::from(is_error), false);
        let whole = done(self.builder.build_insert_value(whole, failed, 0, ""));
        let index = if is_error { 2 } else { 1 };
        let whole = done(self.builder.build_insert_value(whole, value, index, ""));
        done(self.builder.build_return(Some(&whole.into_struct_value())));
    }

    fn call(
        &mut self,
        callee: &Callee,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        match callee {
            Callee::Function(name) => {
                let ready = self.ready_function(name, args)?;
                self.call_ready(ready)
            }
            Callee::Built(name) => self.built(name, args, result),
            Callee::Native(name, params) => self.call_native(name, params, args, result),
            Callee::Virtual(name) => self.call_virtual(name, args, result),
            Callee::Value(code, types) => self.call_lambda(code, types, args, result),
            Callee::Body(body) => self.call_body(*body, args),
        }
    }

    // Places

    pub(crate) fn local(&self, id: LocalId) -> (PointerValue<'c>, &'p Type) {
        (self.locals[id.0], &self.types[id.0].ty)
    }

    /// Gives its value to a local.
    pub(crate) fn set(&mut self, local: LocalId, value: BasicValueEnum<'c>) {
        self.store(self.locals[local.0], value);
        self.remember(local, None);
    }

    /// Where a place is, and its type. Nothing changes there: `None` can be a constant.
    pub(crate) fn place(&mut self, place: &Place) -> Option<(PointerValue<'c>, Type)> {
        self.follow(&place.root, &place.path, false)
    }

    /// Where a place that changes is, and its type.
    pub(crate) fn changed_place(&mut self, place: &Place) -> Option<(PointerValue<'c>, Type)> {
        self.follow(&place.root, &place.path, true)
    }

    /// Where a place that receives a value is.
    fn changed_slot(&mut self, place: &Place) -> Option<Slot<'c>> {
        let Some((last, path)) = place.path.split_last() else {
            let (address, ty) = self.changed_place(place)?;
            return Some(Slot {
                address,
                ty,
                is_boxed: false,
            });
        };
        let (address, ty) = self.follow(&place.root, path, true)?;
        self.slot(address, &ty, last)
    }

    fn follow(
        &mut self,
        root: &Root,
        path: &[Step],
        is_changed: bool,
    ) -> Option<(PointerValue<'c>, Type)> {
        let (mut address, mut ty) = match root {
            Root::Local(local) => {
                let (address, ty) = self.local(*local);
                (address, ty.clone())
            }
            Root::Global(name) => match self.unit.global(name) {
                Ok((place, ty)) => (place.as_pointer_value(), ty),
                Err(_) => return self.unsupported("this constant"),
            },
        };
        for (index, step) in path.iter().enumerate() {
            let slot = self.slot(address, &ty, step)?;
            address = self.open_slot(&slot, path.get(index + 1), is_changed)?;
            ty = slot.ty;
        }
        Some((address, ty))
    }

    /// Where a part of a value is.
    pub(crate) fn slot(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        step: &Step,
    ) -> Option<Slot<'c>> {
        let (address, ty) = match (step, ty) {
            (Step::Deref, Type::Ref { .. }) => self.followed(address, ty),
            (Step::Deref, _) if behind(ty).is_some() => self.opened(address, ty)?,
            (Step::Some, _) if content(ty).is_some() => {
                let inner = content(ty)?;
                (self.part(address, ty, 1), inner)
            }
            (Step::Item(index), _) if items(ty).is_some() => {
                let item = items(ty)?.swap_remove(*index);
                (self.part(address, ty, *index), item)
            }
            (Step::Field(name), ty) => match self.unit.info(ty) {
                Some(
                    info @ TypeInfo {
                        kind: TypeKind::Class(fields),
                        ..
                    },
                ) => {
                    let index = fields.iter().position(|(field, _)| field == name)?;
                    let object = match info.varies {
                        true => self.object_of(address),
                        false => address,
                    };
                    return Some(self.field(info, object, index, &fields[index].1));
                }
                _ => return self.unsupported("this field"),
            },
            (Step::Variant(name, index), ty) => {
                let (Some(info), Some((number, types))) =
                    (self.unit.info(ty), self.variant(ty, name))
                else {
                    return self.unsupported("this enum");
                };
                return Some(self.variant_part(info, address, (number, types), *index));
            }
            _ => return self.unsupported("this part of a value"),
        };
        Some(Slot {
            address,
            ty,
            is_boxed: false,
        })
    }

    /// The object behind a handle.
    pub(crate) fn opened(
        &self,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<(PointerValue<'c>, Type)> {
        let object = behind(ty)?;
        // If its class is not known, a handle is made like the value itself.
        let address = match self.varies(&object) {
            true => address,
            false => self.shared_object(address, &object),
        };
        Some((address, object))
    }

    /// The address of the object behind a handle, without its table.
    pub(crate) fn shared_object(
        &self,
        address: PointerValue<'c>,
        object: &Type,
    ) -> PointerValue<'c> {
        if self.varies(object) {
            return self.object_of(address);
        }
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        self.load(address, pointer).into_pointer_value()
    }

    /// A field of an object, whose class is known.
    pub(crate) fn field(
        &self,
        info: &TypeInfo,
        object: PointerValue<'c>,
        index: usize,
        ty: &Ty,
    ) -> Slot<'c> {
        let place = u32::try_from(index).expect("a value has few parts");
        let layout = self.object_layout(info);
        Slot {
            address: done(self.builder.build_struct_gep(layout, object, place, "")),
            ty: Type::Value(ty.clone()),
            is_boxed: self.unit.is_boxed(info, 0, index),
        }
    }

    /// What is behind a reference, or the place itself.
    pub(crate) fn followed(
        &self,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> (PointerValue<'c>, Type) {
        match ty {
            Type::Ref { mutable, ty } => {
                let pointer = self.context.ptr_type(AddressSpace::default()).into();
                let address = match (self.unit.varies(ty), mutable) {
                    (true, true) => self.changed(address),
                    (true, false) => address,
                    _ if self.unit.is_lent_handle(ty, *mutable) => address,
                    _ => self.load(address, pointer).into_pointer_value(),
                };
                (address, Type::Value(ty.clone()))
            }
            ty => (address, ty.clone()),
        }
    }

    /// The address of a field of a value of type `ty`.
    pub(crate) fn part(
        &self,
        address: PointerValue<'c>,
        ty: &Type,
        index: usize,
    ) -> PointerValue<'c> {
        let index = u32::try_from(index).expect("a value has few parts");
        let whole = self.layout(ty);
        if whole.is_pointer_type() {
            return address; // the content of an optional value that is only an address
        }
        done(self.builder.build_struct_gep(whole, address, index, ""))
    }

    /// The number of a variant, and the types of its values.
    fn variant(&self, ty: &Type, name: &str) -> Option<(usize, &'p [Ty])> {
        let TypeKind::Enum(variants) = &self.unit.info(ty)?.kind else {
            return None;
        };
        let number = variants.iter().position(|(variant, _)| variant == name)?;
        Some((number, &variants[number].1))
    }

    /// A value of a variant, which has a number and types.
    pub(crate) fn variant_part(
        &self,
        info: &TypeInfo,
        address: PointerValue<'c>,
        (number, types): (usize, &[Ty]),
        index: usize,
    ) -> Slot<'c> {
        let place = u32::try_from(index + 1).expect("a variant has few values");
        let variant = self.unit.variant(info, number, types);
        let variant = variant.expect("the types were checked before");
        Slot {
            address: done(self.builder.build_struct_gep(variant, address, place, "")),
            ty: Type::Value(types[index].clone()),
            is_boxed: self.unit.is_boxed(info, number, index),
        }
    }

    /// Whether an enum is this variant.
    pub(crate) fn is_variant(&self, address: PointerValue<'c>, number: usize) -> IntValue<'c> {
        let int = self.context.i32_type();
        let found = self.load(address, int.into()).into_int_value();
        let number = int.const_int(number as u64, false);
        self.compare(IntPredicate::EQ, found, number)
    }

    /// Whether an optional value exists.
    pub(crate) fn is_some(&self, address: PointerValue<'c>, ty: &Type) -> IntValue<'c> {
        if let BasicTypeEnum::PointerType(layout) = self.layout(ty) {
            let content = self.load(address, layout.into()).into_pointer_value();
            return done(self.builder.build_is_not_null(content, ""));
        }
        let bool = self.context.bool_type().into();
        self.load(self.part(address, ty, 0), bool).into_int_value()
    }

    // Short names for the builder

    /// All the types of the function were checked before.
    pub(crate) fn layout(&self, ty: &Type) -> BasicTypeEnum<'c> {
        self.unit
            .layout(ty)
            .expect("the types of the locals are known")
    }

    pub(crate) fn object_layout(&self, info: &TypeInfo) -> BasicTypeEnum<'c> {
        let layout = self.unit.object_layout(info);
        layout.expect("the types were checked before")
    }

    /// Asks for memory that lasts until the end of the function.
    pub(crate) fn memory(&self, ty: BasicTypeEnum<'c>, name: &str) -> PointerValue<'c> {
        let builder = self.context.create_builder();
        // Before the rest, so that a loop does not ask again.
        match self.start.get_first_instruction() {
            Some(first) => builder.position_before(&first),
            None => builder.position_at_end(self.start),
        }
        done(builder.build_alloca(ty, name))
    }

    pub(crate) fn load(&self, from: PointerValue<'c>, ty: BasicTypeEnum<'c>) -> BasicValueEnum<'c> {
        done(self.builder.build_load(ty, from, ""))
    }

    pub(crate) fn store(&self, to: PointerValue<'c>, value: impl BasicValue<'c>) {
        done(self.builder.build_store(to, value));
    }

    pub(crate) fn compare(
        &self,
        test: IntPredicate,
        a: IntValue<'c>,
        b: IntValue<'c>,
    ) -> IntValue<'c> {
        done(self.builder.build_int_compare(test, a, b, ""))
    }

    pub(crate) fn block(&self, id: BlockId) -> BasicBlock<'c> {
        self.blocks[id.0]
    }

    pub(crate) fn new_block(&self, name: &str) -> BasicBlock<'c> {
        self.context.append_basic_block(self.function, name)
    }

    pub(crate) fn goto(&self, to: BasicBlock<'c>) {
        done(self.builder.build_unconditional_branch(to));
    }

    pub(crate) fn branch(&self, test: IntValue<'c>, yes: BasicBlock<'c>, no: BasicBlock<'c>) {
        done(self.builder.build_conditional_branch(test, yes, no));
    }

    /// Writes code that only runs if `test` is true.
    pub(crate) fn when(
        &mut self,
        test: IntValue<'c>,
        write: impl FnOnce(&mut Self) -> Option<()>,
    ) -> Option<()> {
        let (yes, after) = (self.new_block("then"), self.new_block("after"));
        self.branch(test, yes, after);
        self.builder.position_at_end(yes);
        write(self)?;
        self.goto(after);
        self.builder.position_at_end(after);
        Some(())
    }

    /// Writes code for some cases of an enum, from their numbers. Nothing runs for the others.
    pub(crate) fn for_variants(
        &mut self,
        address: PointerValue<'c>,
        numbers: &[usize],
        mut write: impl FnMut(&mut Self, usize) -> Option<()>,
    ) -> Option<()> {
        let int = self.context.i32_type();
        let found = self.load(address, int.into()).into_int_value();
        let after = self.new_block("after");
        let case = |number: &usize| (int.const_int(*number as u64, false), self.new_block("case"));
        let cases: Vec<_> = numbers.iter().map(case).collect();
        done(self.builder.build_switch(found, after, &cases));
        for (number, (_, block)) in numbers.iter().zip(cases) {
            self.builder.position_at_end(block);
            write(self, *number)?;
            self.goto(after);
        }
        self.builder.position_at_end(after);
        Some(())
    }

    /// Writes code that does not run if the flag is true.
    pub(crate) fn unless(
        &mut self,
        flag: Option<LocalId>,
        write: impl FnOnce(&mut Self) -> Option<()>,
    ) -> Option<()> {
        let Some(flag) = flag else {
            return write(self);
        };
        let bool = self.context.bool_type().into();
        let flag = self.load(self.local(flag).0, bool).into_int_value();
        let is_there = done(self.builder.build_not(flag, ""));
        self.when(is_there, write)
    }

    /// The first value for `each of` a collection.
    pub(crate) fn iterate(&mut self, from: &Operand, to: &Type) -> Option<BasicValueEnum<'c>> {
        match from {
            Operand::Copy(place) | Operand::Move(place) => {
                let (address, ty) = self.place(place)?;
                let (address, ty) = self.followed(address, &ty);
                match &ty {
                    Type::Value(ty) if is_range(ty) => Some(self.load(address, self.layout(to))),
                    Type::Value(_) if ty == crate::value::TEXT || element(&ty).is_some() => {
                        let is_owner = matches!(to, Type::Iterator { is_owner: true, .. });
                        let whole = match self.unit.inline(&ty) {
                            Some(_) if !is_owner => address.into(),
                            _ => self.load(address, self.layout(&ty)),
                        };
                        let iterator = self.layout(to).into_struct_type().const_zero();
                        let iterator = self.builder.build_insert_value(iterator, whole, 0, "");
                        Some(done(iterator).into_struct_value().into())
                    }
                    _ => self.unsupported("this loop"),
                }
            }
            _ => self.unsupported("this loop"),
        }
    }

    pub(crate) fn set_variant(&self, address: PointerValue<'c>, number: usize) {
        let number = self.context.i32_type().const_int(number as u64, false);
        self.store(address, number);
    }

    /// The value of a statement, for a place of type `ty`. It `stays` there if nothing else
    /// receives it.
    fn value(&mut self, value: &Value, ty: &Type, stays: bool) -> Option<BasicValueEnum<'c>> {
        match value {
            Value::Use(operand) => self.operand(operand, ty),
            Value::Lend { place, mutable } => {
                let path = match place.path.split_last() {
                    // From a reference to another one: it can have no other place.
                    Some((Step::Deref, path)) => path,
                    _ => &place.path,
                };
                let (from, found) = self.follow(&place.root, path, *mutable)?;
                self.adapt(from, &found, ty, false)
            }
            Value::Unary(op, operand) => self.unary(*op, operand, ty),
            Value::Binary(op, a, b) => self.binary(*op, a, b, ty),
            Value::Convert(operand) => self.convert(operand, ty),
            Value::IsSome(place) => {
                let (place, ty) = self.place(place)?;
                Some(self.is_some(place, &ty).into())
            }
            Value::Tuple(parts) => {
                let mut whole = self.layout(ty).into_struct_type().get_undef();
                for (index, (part, ty)) in parts.iter().zip(items(ty)?).enumerate() {
                    let part = self.operand(part, &ty)?;
                    let index = u32::try_from(index).expect("a tuple has few parts");
                    let filled = self.builder.build_insert_value(whole, part, index, "");
                    whole = done(filled).into_struct_value();
                }
                Some(whole.into())
            }
            Value::Text(parts) => self.interpolate(parts),
            Value::Iterate(from) => self.iterate(from, ty),
            Value::Cast(operand) => self.cast(operand, ty),
            Value::IsType(operand, ty) => {
                let (Operand::Copy(place) | Operand::Move(place)) = operand else {
                    return self.unsupported("a test of type");
                };
                let (address, found) = self.place(place)?;
                Some(self.is_type(address, &found, ty)?.into())
            }
            Value::IsVariant(place, name) => {
                let (place, ty) = self.place(place)?;
                let (number, _) = self.variant(&ty, name)?;
                Some(self.is_variant(place, number).into())
            }
            Value::Variant(name, values) => {
                let (number, types) = self.variant(ty, name)?;
                let info = self.unit.info(ty)?;
                let layout = self.layout(ty);
                let whole = self.memory(layout, "");
                self.set_variant(whole, number);
                for (index, (value, ty)) in values.iter().zip(types).enumerate() {
                    let value = self.operand(value, &Type::Value(ty.clone()))?;
                    let slot = self.variant_part(info, whole, (number, types), index);
                    self.start_slot(&slot, value)?;
                }
                Some(self.load(whole, layout))
            }
            // The next statements give a value to each field.
            Value::Empty(_) => self.empty(ty),
            Value::Share(place) => {
                let (address, found) = self.place(place)?;
                self.clone(address, &found)
            }
            Value::Shared(operand) => {
                let object = behind(ty)?;
                let value = self.operand(operand, &object)?;
                // An object whose class is not known has its own memory already.
                match self.varies(&object) {
                    true => Some(value),
                    false => Some(self.in_memory(value)?.into()),
                }
            }
            Value::Weak(operand) => {
                let (address, found) = self.address(operand)?;
                let object = self.shared_object(address, &behind(&found)?);
                self.runtime("rob_watch", &[object.into()]);
                self.adapt(address, &found, ty, false)
            }
            Value::Lambda(name, kept) => self.lambda(name, kept, stays),
            Value::Each(..) => self.unsupported("this loop"),
        }
    }
}
