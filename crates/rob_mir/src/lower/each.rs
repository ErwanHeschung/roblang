//! The functions that yield, and the loops that read them.
//!
//! Such a function receives the code of the loop as its last parameter, and calls it for each value.
//! Its result says whether it reached its end: it stops early if the loop does.

use rob_ast::{Block, Expr, ExprKind, Mode, Name, StmtKind, Type as Written};
use rob_ownership::Exit;
use rob_types::Ty;

use super::drops::Stays;
use super::expr::BOOL;
use super::place::Spot;
use super::{Body, Reading, Receiver, Typed, Want};
use crate::{Callee, End, LocalId, Operand, Place, StatementKind, Type, Value};

/// What a loop reads.
#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    /// A collection of the standard library.
    Collection(&'a Expr),
    /// The elements of a list, each one after its index.
    Indexed(&'a Expr),
    /// The call of a function that yields.
    Call(&'a Expr),
    /// Another object, which has an `each`.
    Object(&'a Expr),
}

impl<'a> Body<'_, 'a> {
    pub(super) fn source(&mut self, values: &'a Expr) -> Source<'a> {
        if let ExprKind::Call { callee, .. } = &values.kind {
            let world = self.world();
            let name = match &callee.kind {
                ExprKind::Member { name, .. } => name.span,
                _ => callee.span,
            };
            let passing = world.checked.calls.get(&name);
            if let Some(passing) = passing.filter(|passing| passing.yields) {
                let method = passing.function.and_then(|target| world.method(target));
                let is_std = |class: &str, name: &str| {
                    let known = world.std_method(class, name).zip(method);
                    known.is_some_and(|(a, b)| std::ptr::eq(a.function, b.function))
                };
                return match &callee.kind {
                    ExprKind::Member { object, .. }
                        if is_std("Iterable", "each") && self.is_collection(object) =>
                    {
                        Source::Collection(object)
                    }
                    ExprKind::Member { object, .. }
                        if is_std("List", "indexed") || is_std("Array", "indexed") =>
                    {
                        Source::Indexed(object)
                    }
                    _ => Source::Call(values),
                };
            }
        }
        match self.is_collection(values) {
            true => Source::Collection(values),
            false => Source::Object(values),
        }
    }

    fn is_collection(&mut self, expr: &Expr) -> bool {
        let mut ty = self.ty(expr);
        while let Ty::Option(inner) | Ty::Shared(inner) = ty {
            ty = *inner;
        }
        self.world().is_collection(&ty)
    }

    /// The type of the values that a function yields to a loop.
    fn yielded(&mut self, source: Source<'a>) -> Option<Type> {
        let expr = match source {
            Source::Collection(_) | Source::Indexed(_) => return None,
            Source::Call(expr) | Source::Object(expr) => expr,
        };
        let mut ty = self.ty(expr);
        while let Ty::Option(inner) | Ty::Shared(inner) = ty {
            ty = *inner;
        }
        let world = self.world();
        let element = world.element(&ty)?;
        let (Source::Call(_), ExprKind::Call { callee, .. }) = (source, &expr.kind) else {
            return Some(world.lent(&element, false));
        };
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        let passing = world.checked.calls.get(&name)?;
        let view = passing.lends.then_some(passing.lends_changes);
        Some(world.yielded(element, view))
    }

    /// Calls the function that yields, or prepares the call for a loop.
    fn call_source(&mut self, source: Source<'a>, receiver: Receiver) -> Option<Typed> {
        let item = self.yielded(source)?;
        match source {
            Source::Collection(_) | Source::Indexed(_) => None,
            Source::Call(expr) => {
                let ExprKind::Call { callee, args, .. } = &expr.kind else {
                    return None;
                };
                self.receiver = Some((receiver, item));
                let value = self.call(expr, callee, args, Want::Read);
                self.receiver = None;
                Some(value)
            }
            Source::Object(expr) => {
                let spot = self.spot_of(expr).object();
                let mut ty = spot.ty.owned();
                while let Ty::Shared(inner) = ty {
                    ty = *inner;
                }
                let each = self.world().std_method("Iterable", "each")?;
                let (callee, this) = self.builder.callee(&ty, &each, &[], false);
                let value = self.lend(spot, false);
                let value = self.convert(value, &self.world().lent(&this, false));
                Some(self.yielding(callee, vec![value.operand], item, receiver))
            }
        }
    }

    pub(super) fn yielding(
        &mut self,
        callee: Callee,
        mut args: Vec<Operand>,
        item: Type,
        receiver: Receiver,
    ) -> Typed {
        match receiver {
            Receiver::Loop => self.made(Type::Generator(Box::new(item)), Value::Each(callee, args)),
            Receiver::Around(body) => {
                args.push(Operand::Copy(Place::local(body)));
                self.end_call(callee, args, BOOL, None)
            }
        }
    }

    /// A loop that reads a function that yields.
    pub(super) fn read_generator(
        &mut self,
        source: Source<'a>,
        mode: Mode,
        name: &Name,
        ty: &Written,
        iterable: &'a Expr,
        body: &'a Block,
    ) {
        let value = self.call_source(source, Receiver::Loop);
        let Some(Typed {
            operand:
                Operand::Copy(Place {
                    root: crate::Root::Local(from),
                    ..
                }),
            ty: Type::Generator(item),
        }) = value
        else {
            return self.unsupported("this loop", iterable.span);
        };
        let known = self.written(ty);
        let view = !matches!(*item, Type::Value(_));
        let known = self
            .world()
            .yielded(known, view.then_some(mode == Mode::Mut));
        let reading = Reading {
            from,
            name: name.span,
            iterable: iterable.span,
            body: body.span,
        };
        let head = self.new_block();
        let then = self.new_block();
        let end = self.new_block();
        self.goto(head);
        self.current = head;
        let is_same = known == *item;
        let read = self.local(if is_same { &name.text } else { "" }, (*item).clone());
        self.end(End::Next {
            from,
            item: read,
            next: then,
            end,
        });
        self.current = then;
        self.open_loop(head, end, Some(reading));
        let local = match is_same {
            true => read,
            false => {
                let local = self.local(&name.text, known.clone());
                let value = self.read_local(read);
                self.store(local, value);
                local
            }
        };
        self.variable(name.span, local, known);
        self.turn(body, head);
        self.current = end;
    }

    /// `yield value`, or the block that `yield each values` means.
    pub(super) fn yield_value(&mut self, value: &'a Expr, expr: &'a Expr) {
        let Some(around) = self.yields else {
            self.failed("'yield'", expr);
            return;
        };
        let Type::Body(item) = self.locals[around.0].ty.clone() else {
            unreachable!("the last parameter of a function that yields");
        };
        if value.yielded_values().is_some() {
            if !self.yield_directly(value, around, &item) {
                self.ignore(value);
            }
            return;
        }
        let value = match &*item {
            Type::Ref { mutable: true, .. } => {
                let spot = self.spot_of(value);
                let value = self.lend_whole(spot);
                self.convert(value, &item)
            }
            item => self.value_as(value, item),
        };
        if value.ty != *item {
            self.failed("this value", expr);
            return;
        }
        let goes_on = self.end_call(Callee::Body(around), vec![value.operand], BOOL, None);
        self.stop_unless(goes_on, expr);
    }

    /// Leaves the function if the loop around stops. `expr` is the `yield`.
    fn stop_unless(&mut self, goes_on: Typed, expr: &Expr) {
        let (then, otherwise) = self.branch(goes_on.operand);
        self.current = otherwise;
        self.set_flag(LocalId(0), false);
        self.leave(expr.span, Exit::Jump, Stays::default(), None);
        self.end(End::Return);
        self.current = then;
    }

    /// Gives the loop around to the function that `yield each` calls. Without this, each value would go
    /// through all the functions of a recursive call.
    fn yield_directly(&mut self, value: &'a Expr, around: LocalId, item: &Type) -> bool {
        let ExprKind::Block(block) = &value.kind else {
            return false;
        };
        let Some(StmtKind::For { iterable, body, .. }) =
            block.statements.first().map(|statement| &statement.kind)
        else {
            return false;
        };
        let source = self.source(iterable);
        if self.yielded(source).as_ref() != Some(item) {
            return false;
        }
        let Some(StmtKind::Expr(one)) = body.statements.first().map(|statement| &statement.kind)
        else {
            return false;
        };
        self.whole(|this| {
            if let Some(goes_on) = this.call_source(source, Receiver::Around(around)) {
                this.stop_unless(goes_on, one);
            }
        });
        self.leave_block(block.span, Exit::End);
        true
    }

    /// Gives each value that a loop reads to the loop around the function, and ends the function.
    pub(super) fn pass_on(&mut self, from: LocalId, item: Type, around: LocalId) {
        let Type::Body(wanted) = self.locals[around.0].ty.clone() else {
            unreachable!("the last parameter of a function that yields");
        };
        let head = self.new_block();
        let next = self.new_block();
        let end = self.new_block();
        self.goto(head);
        self.current = head;
        let is_generator = matches!(self.locals[from.0].ty, Type::Generator(_));
        let read = self.local("", item.clone());
        self.end(End::Next {
            from,
            item: read,
            next,
            end,
        });
        self.current = next;
        let value = self.read_local(read);
        let value = match (&item, &*wanted) {
            // A value that is copied.
            (Type::Ref { .. }, Type::Value(_)) => self.taken(Spot::local(read, item)),
            _ => value,
        };
        let value = self.convert(value, &wanted);
        let goes_on = self.end_call(Callee::Body(around), vec![value.operand], BOOL, None);
        let (then, otherwise) = self.branch(goes_on.operand);
        self.current = then;
        self.goto(head);
        self.current = otherwise;
        if is_generator {
            self.statement(StatementKind::Leave(from));
        }
        self.set_flag(LocalId(0), false);
        self.end(End::Return);
        self.current = end;
        self.set_flag(LocalId(0), true);
        self.end(End::Return);
    }
}
