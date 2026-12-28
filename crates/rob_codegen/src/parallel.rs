//! `parallel for`: the loops whose turns several threads share.
//!
//! The body is a function of its own, as in `generator.rs`. The threads read the same variables of the
//! function around. Those that a turn writes, such as the error that it throws, are only made by the
//! compiler: each thread has its own copies, in a `state` that starts with its frame.
//!
//! `runtime.c` shares the turns out with three functions:
//! - `run` does some turns, in their order, and gives the number of the one that stops the loop, or the
//!   end if there is none;
//! - `share` prepares the state of a thread;
//! - `settle` ends the state of a thread that a turn stopped. If this turn is the first one of all, what
//!   it wrote goes to the function around. Otherwise, its error is destroyed.

use std::collections::BTreeSet;

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum, StructType};
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};
use rob_mir::{BlockId, End, LocalId, Operand, Place, Root, StatementKind, Type};

use crate::function::{done, Writer};
use crate::layout::{element, is_range};

/// What a parallel loop reads.
pub(crate) struct Share<'c> {
    first: IntValue<'c>,
    end: IntValue<'c>,
    /// The first element and the type of each one, unless it only counts.
    list: Option<(PointerValue<'c>, Type)>,
}

/// The state of a thread.
struct State<'c> {
    /// The block that starts the loop. A function can have several ones.
    head: BlockId,
    /// The frame, then the copies.
    layout: StructType<'c>,
    /// How many places the frame has.
    count: usize,
    /// The variables that have a copy, with their place in the frame.
    copies: Vec<(LocalId, usize)>,
}

impl<'c> Writer<'c, '_> {
    pub(crate) fn turns_of(&mut self, values: &Operand) -> Option<Share<'c>> {
        let (Operand::Copy(place) | Operand::Move(place)) = values else {
            return self.unsupported("this loop");
        };
        let (address, ty) = self.place(place)?;
        let (address, ty) = self.followed(address, &ty);
        let long = self.context.i64_type();
        if matches!(&ty, Type::Value(ty) if is_range(ty)) {
            let part = |index| {
                let int = self.context.i32_type().into();
                let number = self.load(self.part(address, &ty, index), int);
                done(
                    self.builder
                        .build_int_s_extend(number.into_int_value(), long, ""),
                )
            };
            return Some(Share {
                first: part(0),
                end: part(1),
                list: None,
            });
        }
        let Some(element) = element(&ty) else {
            return self.unsupported("this loop");
        };
        let list = self.as_list(address, &ty);
        Some(Share {
            first: long.const_zero(),
            end: self.size(list),
            list: Some((self.data(list), element)),
        })
    }

    /// Runs a parallel loop. `head` is the block that ends here.
    pub(crate) fn read_together(
        &mut self,
        share: Share<'c>,
        head: BlockId,
        from: LocalId,
        item: LocalId,
        next: BlockId,
        end: BlockId,
    ) -> Option<()> {
        let turns = self.turns.clone();
        let turn = turns.iter().find(|turn| turn.head == head)?;
        let shared: Vec<LocalId> = turn.shared.iter().copied().collect();
        let lists = shared.iter().copied();
        let lists: Vec<LocalId> = lists.filter(|id| self.lists.contains_key(id)).collect();
        let code = self.code?;
        let mut written = BTreeSet::new();
        for id in &turn.blocks {
            written.extend(code.blocks[id.0].written(from));
        }
        let copies = shared.iter().copied().enumerate();
        let copies = copies.filter(|(_, id)| written.contains(id));
        let copies: Vec<_> = copies.map(|(index, id)| (id, index)).collect();
        if copies.iter().any(|(id, _)| lists.contains(id)) {
            return self.unsupported("this parallel loop");
        }

        // The last place is the first element of the list.
        let count = shared.len() + lists.len() + 1;
        let (body, exits) = self.write_turn(turn, from, item, next, &shared, &lists, count);
        self.has_only_frame(body);
        let mut parts: Vec<BasicTypeEnum> = vec![self.frame_type(count).into()];
        parts.extend(
            copies
                .iter()
                .map(|(id, _)| self.layout(&self.types[id.0].ty)),
        );
        let state = State {
            head,
            layout: self.context.struct_type(&parts, false),
            count,
            copies,
        };
        let element = share.list.as_ref().map(|(_, element)| element);
        let run = self.write_run(body, item, element, &state);
        let prepare = self.write_share(&state);
        let settle = self.write_settle(&state, &exits);

        let frame = self.new_frame(&shared, &lists, count);
        if let Some((data, _)) = share.list {
            self.store(self.frame_part(frame, count, count - 1), data);
        }
        let own = self.memory(state.layout.into(), "");
        let size = self.unit.data.get_abi_size(&state.layout);
        let size = self.context.i64_type().const_int(size, false);
        let address = |function: FunctionValue<'c>| function.as_global_value().as_pointer_value();
        let args: [BasicValueEnum; 8] = [
            share.first.into(),
            share.end.into(),
            frame.into(),
            own.into(),
            size.into(),
            address(run).into(),
            address(prepare).into(),
            address(settle).into(),
        ];
        self.runtime("rob_parallel", &args);
        self.go_on(frame, exits, self.block(end));
        Some(())
    }

    /// During a turn, nothing else reaches the frame. So LLVM does not read the addresses again.
    fn has_only_frame(&self, function: FunctionValue<'c>) {
        let kind = Attribute::get_named_enum_kind_id("noalias");
        let noalias = self.context.create_enum_attribute(kind, 0);
        function.add_attribute(AttributeLoc::Param(0), noalias);
    }

    /// Starts one of the functions for `runtime.c`.
    fn for_runtime(
        &self,
        what: &str,
        params: &[BasicMetadataTypeEnum<'c>],
        result: Option<BasicTypeEnum<'c>>,
        write: impl FnOnce(&mut Self, &[BasicValueEnum<'c>]) -> Option<()>,
    ) -> (FunctionValue<'c>, Vec<String>) {
        use inkwell::types::BasicType;
        let name = format!("rob.{}#{what}", self.code.map_or("", |code| &code.name));
        let ty = match result {
            Some(result) => result.fn_type(params, false),
            None => self.context.void_type().fn_type(params, false),
        };
        let linkage = Some(Linkage::Internal);
        let function = self.unit.module.add_function(&name, ty, linkage);
        let mut writer = Writer::new(self.unit, function, self.name);
        writer.types = self.types;
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let params: Vec<BasicValueEnum> = function.get_param_iter().collect();
        let _ = write(&mut writer, &params);
        let missing = writer.finish(first).err().unwrap_or_default();
        (function, missing)
    }

    fn report(
        &mut self,
        (function, missing): (FunctionValue<'c>, Vec<String>),
    ) -> FunctionValue<'c> {
        for what in missing {
            let _ = self.unsupported::<()>(&what);
        }
        function
    }

    fn write_run(
        &mut self,
        body: FunctionValue<'c>,
        item: LocalId,
        element: Option<&Type>,
        state: &State<'c>,
    ) -> FunctionValue<'c> {
        let long = self.context.i64_type();
        let pointer = self.context.ptr_type(AddressSpace::default());
        let params = [pointer.into(), long.into(), long.into()];
        let wanted = self.types[item.0].ty.clone();
        let count = state.count;
        let what = format!("run {}", state.head.0);
        let written = self.for_runtime(&what, &params, Some(long.into()), |writer, params| {
            let frame = params[0].into_pointer_value();
            let (first, end) = (params[1].into_int_value(), params[2].into_int_value());
            let data = element.map(|_| {
                let place = writer.frame_part(frame, count, count - 1);
                writer.load(place, pointer.into()).into_pointer_value()
            });
            let place = writer.memory(long.into(), "");
            writer.store(place, first);
            let (test, inside) = (writer.new_block("test"), writer.new_block("inside"));
            let (after, leave) = (writer.new_block("after"), writer.new_block("leave"));
            writer.goto(test);
            writer.builder.position_at_end(test);
            let number = writer.load(place, long.into()).into_int_value();
            let is_inside = writer.compare(IntPredicate::SLT, number, end);
            writer.branch(is_inside, inside, leave);
            writer.builder.position_at_end(inside);
            let value = match (element, data) {
                (Some(element), Some(data)) => {
                    let from = writer.item_at(data, number, element);
                    writer.adapt(from, element, &wanted, false)?
                }
                _ => {
                    let int = writer.context.i32_type();
                    done(writer.builder.build_int_truncate(number, int, "")).into()
                }
            };
            let args = [frame.into(), value.into()];
            let goes_on = done(writer.builder.build_call(body, &args, ""));
            let goes_on = goes_on.try_as_basic_value().basic()?.into_int_value();
            writer.branch(goes_on, after, leave);
            writer.builder.position_at_end(after);
            let one = long.const_int(1, false);
            let next = done(writer.builder.build_int_nsw_add(number, one, ""));
            writer.store(place, next);
            writer.goto(test);
            writer.builder.position_at_end(leave);
            done(writer.builder.build_return(Some(&number)));
            Some(())
        });
        let function = self.report(written);
        self.has_only_frame(function);
        function
    }

    fn write_share(&mut self, state: &State<'c>) -> FunctionValue<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let what = format!("share {}", state.head.0);
        let written = self.for_runtime(&what, &[pointer.into(); 2], None, |writer, params| {
            let (to, frame) = (
                params[0].into_pointer_value(),
                params[1].into_pointer_value(),
            );
            let whole = writer.load(frame, writer.frame_type(state.count).into());
            writer.store(to, whole);
            for (place, (id, index)) in state.copies.iter().enumerate() {
                let layout = writer.layout(&writer.types[id.0].ty);
                let from = writer.frame_part(frame, state.count, *index);
                let from = writer.load(from, pointer.into()).into_pointer_value();
                let copy = writer.copy_in(state, to, place);
                writer.store(copy, writer.load(from, layout));
                writer.store(writer.frame_part(to, state.count, *index), copy);
            }
            done(writer.builder.build_return(None));
            Some(())
        });
        self.report(written)
    }

    fn copy_in(&self, state: &State<'c>, at: PointerValue<'c>, place: usize) -> PointerValue<'c> {
        let place = u32::try_from(place + 1).expect("a function has few variables");
        done(self.builder.build_struct_gep(state.layout, at, place, ""))
    }

    fn write_settle(&mut self, state: &State<'c>, exits: &[(BlockId, usize)]) -> FunctionValue<'c> {
        let pointer = self.context.ptr_type(AddressSpace::default());
        let int = self.context.i32_type();
        let params = [
            pointer.into(),
            pointer.into(),
            self.context.bool_type().into(),
        ];
        let errors = exits
            .iter()
            .map(|(id, first)| self.error_at(*id, *first, state));
        let errors: Vec<Option<(LocalId, usize)>> = errors.collect();
        let what = format!("settle {}", state.head.0);
        let written = self.for_runtime(&what, &params, None, |writer, params| {
            let (from, frame) = (
                params[0].into_pointer_value(),
                params[1].into_pointer_value(),
            );
            let (first, other) = (writer.new_block("first"), writer.new_block("other"));
            let after = writer.new_block("after");
            writer.branch(params[2].into_int_value(), first, other);
            writer.builder.position_at_end(first);
            writer.store(frame, writer.load(from, int.into()));
            for (place, (id, index)) in state.copies.iter().enumerate() {
                let layout = writer.layout(&writer.types[id.0].ty);
                let to = writer.frame_part(frame, state.count, *index);
                let to = writer.load(to, pointer.into()).into_pointer_value();
                let copy = writer.copy_in(state, from, place);
                writer.store(to, writer.load(copy, layout));
            }
            writer.goto(after);

            writer.builder.position_at_end(other);
            let number = writer.load(from, int.into()).into_int_value();
            for (exit, error) in (1..).zip(&errors) {
                let Some((id, index)) = error else {
                    continue;
                };
                let is_it = int.const_int(exit, false);
                let is_it = writer.compare(IntPredicate::EQ, number, is_it);
                writer.when(is_it, |writer| {
                    let error = writer.frame_part(from, state.count, *index);
                    let error = writer.load(error, pointer.into()).into_pointer_value();
                    writer.drop(error, &writer.types[id.0].ty.clone(), &[])
                })?;
            }
            writer.goto(after);
            writer.builder.position_at_end(after);
            done(writer.builder.build_return(None));
            Some(())
        });
        self.report(written)
    }

    /// The error that the code which continues from this place gives to a `catch`, or to the caller.
    fn error_at(&self, id: BlockId, first: usize, state: &State) -> Option<(LocalId, usize)> {
        let code = self.code?;
        let mut seen = BTreeSet::new();
        let mut todo = vec![(id, first)];
        while let Some((id, first)) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            let block = &code.blocks[id.0];
            let values = block.statements[first.min(block.statements.len())..]
                .iter()
                .filter_map(|item| match &item.kind {
                    StatementKind::Set(_, value) => Some(value.operands()),
                    _ => None,
                });
            let last = match &block.end {
                End::Throw(error) => Some(error),
                _ => None,
            };
            let given = values.flatten().chain(last).find_map(|value| match value {
                Operand::Move(Place {
                    root: Root::Local(local),
                    path,
                }) if path.is_empty() => {
                    let mut copies = state.copies.iter();
                    copies.find(|(id, _)| id == local).copied()
                }
                _ => None,
            });
            if given.is_some() {
                return given;
            }
            todo.extend(block.after().into_iter().map(|id| (id, 0)));
        }
        None
    }
}
