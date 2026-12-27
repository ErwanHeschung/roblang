//! The web server.

use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{Callee, End, Operand, Place, Program, Statement, StatementKind, Step, TextPart};
use rob_mir::{Type, Value};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::value::TEXT;

/// In `runtime.c`.
const HAS_TAKEN: &str = "rob_has_taken";
/// Changes it, where LLVM and the C compiler do not agree on the variables of a thread.
const TAKE: &str = "rob_take";

/// Whether the program answers requests.
pub(crate) fn has_server(program: &Program) -> bool {
    let blocks = program.functions.iter().flat_map(|f| &f.blocks);
    let mut ends = blocks.map(|block| &block.end);
    ends.any(|end| {
        matches!(end, End::Call { callee: Callee::Built(name), .. }
            if name.starts_with("HttpServer.listen"))
    })
}

fn class(name: &str) -> Option<Ty> {
    Some(Ty::Named {
        name: name.to_owned(),
        decl: rob_resolve::std_type(name)?,
        args: Vec::new(),
    })
}

/// Whether a value leaves a place that can belong to another function.
fn is_taken(operand: &Operand) -> bool {
    matches!(operand, Operand::Move(place) if is_outside(place))
}

fn is_outside(place: &Place) -> bool {
    place.path.contains(&Step::Deref)
}

fn takes(value: &Value) -> bool {
    match value {
        Value::Use(from)
        | Value::Unary(_, from)
        | Value::Convert(from)
        | Value::Cast(from)
        | Value::IsType(from, _)
        | Value::Shared(from)
        | Value::Weak(from)
        | Value::Iterate(from) => is_taken(from),
        Value::Binary(_, a, b) => is_taken(a) || is_taken(b),
        Value::Variant(_, all)
        | Value::Tuple(all)
        | Value::Lambda(_, all)
        | Value::Each(_, all) => all.iter().any(is_taken),
        Value::Text(parts) => parts
            .iter()
            .any(|part| matches!(part, TextPart::Value(from) if is_taken(from))),
        Value::Lend { .. }
        | Value::Share(_)
        | Value::IsSome(_)
        | Value::IsVariant(..)
        | Value::Empty(_) => false,
    }
}

impl<'c> Writer<'c, '_> {
    /// After a panic, the server goes on only if every place that stays has a value.
    pub(crate) fn note_taken(&mut self, statement: &Statement, next: Option<&Statement>) {
        let is_empty = match &statement.kind {
            StatementKind::Set(_, value) => takes(value),
            StatementKind::Drop(drop) if is_outside(&drop.place) => {
                // `a.b = c` destroys the old value first, but nothing can stop it in between.
                !next.is_some_and(|next| {
                    matches!(&next.kind, StatementKind::Set(place, value)
                        if *place == drop.place && !matches!(value, Value::Cast(_)))
                })
            }
            _ => false,
        };
        if is_empty {
            self.taken();
        }
    }

    /// The same, for the end of a block.
    pub(crate) fn note_taken_by(&mut self, end: &End) {
        let is_empty = match end {
            End::Call { callee, args, .. } => {
                args.iter().any(is_taken)
                    || matches!(callee, Callee::Value(code, _) if is_taken(code))
            }
            End::Throw(error) => is_taken(error),
            _ => false,
        };
        if is_empty {
            self.taken();
        }
    }

    fn taken(&mut self) {
        if !self.unit.names.has_server {
            return;
        }
        let bool = self.context.i8_type();
        let module = &self.unit.module;
        if cfg!(windows) && self.unit.names.has_threads {
            let ty = self.context.void_type().fn_type(&[], false);
            let take = module.get_function(TAKE);
            let take = take.unwrap_or_else(|| module.add_function(TAKE, ty, None));
            done(self.builder.build_call(take, &[], ""));
            return;
        }
        let place = module.get_global(HAS_TAKEN).unwrap_or_else(|| {
            let place = module.add_global(bool, None, HAS_TAKEN);
            place.set_thread_local(self.unit.names.has_threads);
            place
        });
        self.store(place.as_pointer_value(), bool.const_int(1, false));
    }

    pub(crate) fn listen(
        &mut self,
        port: &Operand,
        answer: &Operand,
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let port = self.operand(port, &Type::Value(Ty::Prim(Prim::Int)))?;
        let (work, _) = self.lambda_of(answer)?;
        let run = self.answerer()?;
        let error = self.new_text();
        self.runtime("rob_serve", &[port, work.into(), run.into(), error.into()]);
        let is_right = self.context.bool_type().const_zero();
        let nothing = self.layout(result).const_zero();
        self.or_failed(is_right.into(), nothing, error, result, "HttpError")
    }

    /// The function that runs the lambda, and puts the answer where the server reads it.
    fn answerer(&mut self) -> Option<PointerValue<'c>> {
        const NAME: &str = "rob.answer#run";
        let known = self.unit.helpers.borrow().get(NAME).copied();
        if let Some(function) = known {
            return Some(function.as_global_value().as_pointer_value());
        }
        let response = Type::Value(class("HttpResponse")?);
        let pointer = self.context.ptr_type(AddressSpace::default()).into();
        let ty = self
            .context
            .void_type()
            .fn_type(&[pointer, pointer, pointer], false);
        let module = &self.unit.module;
        let function = module.add_function(NAME, ty, Some(Linkage::Internal));
        let mut helpers = self.unit.helpers.borrow_mut();
        helpers.insert(NAME.to_owned(), function);
        drop(helpers);
        let mut writer = Writer::new(self.unit, function, self.name);
        let first = writer.new_block("first");
        writer.builder.position_at_end(first);
        let param = |index| {
            let param = function.get_nth_param(index);
            param.expect("it has three").into_pointer_value()
        };
        let (work, request, to) = (param(0), param(1), param(2));
        if let Some(value) = writer.call_with(work, &[request.into()], &response) {
            writer.store(to, value);
        }
        done(writer.builder.build_return(None));
        for what in writer.finish(first).err().into_iter().flatten() {
            let _ = self.unsupported::<()>(&what);
        }
        Some(function.as_global_value().as_pointer_value())
    }

    /// An object of a standard class that only has fields.
    pub(crate) fn plain_object(
        &mut self,
        types: &[Type],
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let mut whole = self.layout(result).into_struct_type().get_undef();
        for (index, (arg, ty)) in (0..).zip(args.iter().zip(types)) {
            let part = self.operand(arg, ty)?;
            let filled = self.builder.build_insert_value(whole, part, index, "");
            whole = done(filled).into_struct_value();
        }
        Some(whole.into())
    }

    pub(crate) fn request(
        &mut self,
        method: &str,
        args: &[Operand],
        result: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let (this, others) = args.split_first()?;
        let (this, ty) = self.address(this)?;
        // In the order of the fields.
        let (field, name) = match method {
            "parts" => (1, "rob_request_parts"),
            "param" => (3, "rob_request_param"),
            "header" => (4, "rob_request_header"),
            _ => return self.unsupported(&format!("'HttpRequest.{method}'")),
        };
        let from = self.part(this, &ty, field);
        let [wanted] = others else {
            let layout = self.layout(result);
            let to = self.memory(layout, "");
            self.store(to, layout.const_zero());
            self.runtime(name, &[from.into(), to.into()]);
            return Some(self.load(to, layout));
        };
        let (wanted, _) = self.address(wanted)?;
        let to = self.new_text();
        let bool = self.context.bool_type().into();
        let args = [from.into(), wanted.into(), to.into()];
        let is_there = self.runtime_as(name, &args, Some(bool))?;
        let value = self.load(to, self.layout(&TEXT));
        Some(self.some_if(is_there.into_int_value(), value, result))
    }
}
