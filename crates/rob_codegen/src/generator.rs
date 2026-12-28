//! The loops that read a function which yields.
//!
//! The function calls the code of the loop for each value, so the body of the loop is a function of
//! its own. It receives the addresses of the variables of the function around, in a `frame`, and
//! says whether the loop goes on. If it does not, a number in the frame says where the function
//! around continues, once the one that yields has destroyed what it had.

use std::collections::BTreeSet;

use inkwell::basic_block::BasicBlock;
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum, FunctionType, StructType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{BlockId, Callee, LocalId, Operand, Type};

use crate::function::{done, Writer};

/// The number of the exit, then the addresses.
const FIRST: usize = 1;

/// A call whose arguments have their values.
pub(crate) struct Ready<'c> {
    pub(crate) function: Called<'c>,
    pub(crate) values: Vec<BasicMetadataValueEnum<'c>>,
}

pub(crate) enum Called<'c> {
    Function(FunctionValue<'c>),
    Address(FunctionType<'c>, PointerValue<'c>),
}

/// The loop whose body is being written.
pub(crate) struct Turn<'c> {
    from: LocalId,
    frame: PointerValue<'c>,
    /// The variables of the function around.
    pub(crate) shared: Vec<LocalId>,
    /// Where the function around continues, for each exit.
    exits: Vec<(BlockId, usize)>,
}

impl<'c> Writer<'c, '_> {
    pub(crate) fn ready(&mut self, callee: &Callee, args: &[Operand]) -> Option<Ready<'c>> {
        match callee {
            Callee::Function(name) => self.ready_function(name, args),
            Callee::Virtual(name) => self.ready_virtual(name, args),
            _ => self.unsupported("this loop"),
        }
    }

    pub(crate) fn ready_function(&mut self, name: &str, args: &[Operand]) -> Option<Ready<'c>> {
        // If it is not there, what it misses is already reported.
        let (function, code) = self.unit.function(name)?;
        let mut values = Vec::new();
        for (arg, param) in args.iter().zip(&code.locals[1..]) {
            values.push(self.operand(arg, &param.ty)?.into());
        }
        Some(Ready {
            function: Called::Function(function),
            values,
        })
    }

    pub(crate) fn call_ready(&self, call: Ready<'c>) -> Option<BasicValueEnum<'c>> {
        let values = &call.values;
        let call = match call.function {
            Called::Function(function) => self.builder.build_call(function, values, ""),
            Called::Address(ty, function) => {
                self.builder.build_indirect_call(ty, function, values, "")
            }
        };
        done(call).try_as_basic_value().basic()
    }

    /// Gives a value to the loop around.
    pub(crate) fn call_body(
        &mut self,
        body: LocalId,
        args: &[Operand],
    ) -> Option<BasicValueEnum<'c>> {
        let (place, ty) = self.local(body);
        let Type::Body(item) = ty else {
            return self.unsupported("this loop");
        };
        let value = self.operand(args.first()?, item)?;
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let parts = self.layout(ty);
        let part = |index| {
            let part = self.builder.build_struct_gep(parts, place, index, "");
            self.load(done(part), pointer).into_pointer_value()
        };
        let (code, frame) = (part(0), part(1));
        self.call_ready(Ready {
            function: Called::Address(self.turn_type(item), code),
            values: vec![frame.into(), value.into()],
        })
    }

    fn turn_type(&self, item: &Type) -> FunctionType<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let params: [BasicMetadataTypeEnum; 2] = [pointer.into(), self.layout(item).into()];
        self.context.bool_type().fn_type(&params, false)
    }

    /// Those of these blocks that are not a part of a loop inside, which has its own function.
    /// `around` is the block that starts the loop which has all these ones.
    pub(crate) fn own_blocks(
        &self,
        blocks: BTreeSet<BlockId>,
        around: Option<BlockId>,
    ) -> BTreeSet<BlockId> {
        let turns = self.turns.iter().filter(|turn| {
            Some(turn.head) != around && turn.blocks.iter().all(|id| blocks.contains(id))
        });
        let inside: BTreeSet<BlockId> = turns.flat_map(|turn| turn.blocks.clone()).collect();
        blocks.difference(&inside).copied().collect()
    }

    /// The number of the exit, then the addresses of the shared variables, and of the copies of
    /// those that are lists.
    pub(crate) fn frame_type(&self, count: usize) -> StructType<'c> {
        let pointer: BasicTypeEnum = self.context.ptr_type(AddressSpace::default()).into();
        let mut parts: Vec<BasicTypeEnum> = vec![self.context.i32_type().into()];
        parts.extend(vec![pointer; count]);
        self.context.struct_type(&parts, false)
    }

    pub(crate) fn frame_part(
        &self,
        frame: PointerValue<'c>,
        count: usize,
        index: usize,
    ) -> PointerValue<'c> {
        let index = u32::try_from(FIRST + index).expect("a function has few variables");
        let layout = self.frame_type(count);
        done(self.builder.build_struct_gep(layout, frame, index, ""))
    }

    /// Runs the loop whose call is ready. `head` is the block that ends here.
    pub(crate) fn read_generator(
        &mut self,
        head: BlockId,
        from: LocalId,
        item: LocalId,
        next: BlockId,
        end: BlockId,
    ) -> Option<()> {
        let mut call = self.calls.remove(&from)?;
        let turns = self.turns.clone();
        let turn = turns.iter().find(|turn| turn.head == head)?;
        let shared: Vec<LocalId> = turn.shared.iter().copied().collect();
        let lists = shared.iter().copied();
        let lists: Vec<LocalId> = lists.filter(|id| self.lists.contains_key(id)).collect();
        let count = shared.len() + lists.len();
        let (function, exits) = self.write_turn(turn, from, item, next, &shared, &lists, count);
        let code = function.as_global_value().as_pointer_value();
        let frame = self.new_frame(&shared, &lists, count);
        let mut body = self
            .layout(&Type::Body(Box::new(self.local(item).1.clone())))
            .into_struct_type()
            .get_undef();
        for (index, part) in (0..).zip([code, frame]) {
            let filled = self.builder.build_insert_value(body, part, index, "");
            body = done(filled).into_struct_value();
        }
        call.values.push(body.into());
        self.call_ready(call);
        self.go_on(frame, exits, self.block(end));
        Some(())
    }

    /// The addresses that the turns need, in a frame with `count` places.
    pub(crate) fn new_frame(
        &mut self,
        shared: &[LocalId],
        lists: &[LocalId],
        count: usize,
    ) -> PointerValue<'c> {
        let frame = self.memory(self.frame_type(count).into(), "");
        self.store(frame, self.context.i32_type().const_zero());
        let addresses = shared.iter().map(|id| self.locals[id.0]);
        let copies = lists.iter().map(|id| self.lists[id]);
        for (index, address) in addresses.chain(copies).enumerate() {
            self.store(self.frame_part(frame, count, index), address);
        }
        frame
    }

    /// After the loop: continues where its last turn says, or at `end`.
    pub(crate) fn go_on(
        &mut self,
        frame: PointerValue<'c>,
        exits: Vec<(BlockId, usize)>,
        end: BasicBlock<'c>,
    ) {
        if exits.is_empty() {
            return self.goto(end);
        }
        let int = self.context.i32_type();
        let number = self.load(frame, int.into()).into_int_value();
        let places = exits.iter().map(|_| self.new_block("left"));
        let places: Vec<_> = places.collect();
        let numbers = (1..).map(|number| int.const_int(number, false));
        let cases: Vec<_> = numbers.zip(places.iter().copied()).collect();
        done(self.builder.build_switch(number, end, &cases));
        for ((id, first), place) in exits.into_iter().zip(places) {
            self.builder.position_at_end(place);
            self.write_block(id, first);
        }
    }

    /// Writes the function that runs a turn of a loop, and gives the places where the function around
    /// can continue. `count` is the size of the frame.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_turn(
        &mut self,
        turn: &rob_mir::Turn,
        from: LocalId,
        item: LocalId,
        next: BlockId,
        shared: &[LocalId],
        lists: &[LocalId],
        count: usize,
    ) -> (FunctionValue<'c>, Vec<(BlockId, usize)>) {
        let code = self.code.expect("a function with blocks");
        let types = self.types;
        let name = format!("rob.{}#turn {}", code.name, turn.head.0);
        let ty = self.turn_type(&types[item.0].ty);
        let linkage = Some(Linkage::Internal);
        let function = self.unit.module.add_function(&name, ty, linkage);
        let mut writer = Writer::new(self.unit, function, self.name);
        writer.code = Some(code);
        writer.turns = self.turns.clone();
        writer.again = self.again.clone();
        writer.steady = self.steady.clone();
        writer.types = types;
        // What a variable of the function around receives must last longer than the turn.
        writer.given = self.given.iter().chain(shared).copied().collect();
        let param = |index| function.get_nth_param(index).expect("it has two");
        let frame = param(0).into_pointer_value();

        // The memory of the function comes first.
        let inside = turn.blocks.iter().copied().collect();
        let is_inner = |id: &LocalId| {
            let mut turns = self.turns.iter().filter(|other| other.head != turn.head);
            turns.any(|other| {
                other.own.contains(id) && other.blocks.iter().all(|id| turn.blocks.contains(id))
            })
        };
        for id in (0..types.len()).map(LocalId) {
            writer.add_local(turn.own.contains(&id) && !is_inner(&id));
        }
        writer.builder.position_at_end(writer.start);
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        for (index, id) in shared.iter().chain(lists).enumerate() {
            let address = writer.load(writer.frame_part(frame, count, index), pointer);
            let address = address.into_pointer_value();
            match index < shared.len() {
                true => writer.locals[id.0] = address,
                false => {
                    writer.lists.insert(*id, address);
                }
            }
        }
        if let Some(debug) = &self.unit.debug {
            let at = Some(code.blocks[turn.head.0].end_at);
            let (places, start) = (&writer.locals, writer.start);
            writer.scopes = debug.describe(self.unit, function, code, places, start, at);
        }
        writer.set(item, param(1));
        writer.turn = Some(Turn {
            from,
            frame,
            shared: shared.to_vec(),
            exits: Vec::new(),
        });

        let mine = writer.own_blocks(inside, Some(turn.head));
        let again = writer.new_block("next");
        for id in (0..code.blocks.len()).map(BlockId) {
            writer.blocks.push(match mine.contains(&id) {
                true => writer.new_block(&format!("b{}", id.0)),
                false if id == turn.head => again,
                false => writer.start, // nothing goes there from here
            });
        }
        let first = writer.block(next);
        writer.write_blocks(&mine);
        // What starts and ends a turn belongs to the line of the loop.
        writer.at(code.blocks[turn.head.0].end_at);
        writer.builder.position_at_end(again);
        writer.give_turn(true);
        let exits = writer.turn.take().expect("it was put there").exits;
        for what in writer.finish(first).err().into_iter().flatten() {
            let _ = self.unsupported::<()>(&what);
        }
        (function, exits)
    }

    fn give_turn(&self, goes_on: bool) {
        let result = self.context.bool_type();
        let result = result.const_int(u64::from(goes_on), false);
        done(self.builder.build_return(Some(&result)));
    }

    /// Stops the loop that reads `from`, if it is the one whose body is being written. The function
    /// around continues from this place.
    pub(crate) fn stop_turn(&mut self, from: LocalId, block: BlockId, next: usize) -> bool {
        let Some(turn) = self.turn.as_mut().filter(|turn| turn.from == from) else {
            return false;
        };
        turn.exits.push((block, next));
        let (number, frame) = (turn.exits.len() as u64, turn.frame);
        self.store(frame, self.context.i32_type().const_int(number, false));
        self.give_turn(false);
        true
    }
}
