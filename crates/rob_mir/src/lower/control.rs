//! Blocks, statements and constructors.

use rob_ast::{
    Arg, BinOp, Block, Catch, Class, DeclKind, Expr, ExprKind, Function, Literal, Mode, Name,
    StmtKind, Type as Written,
};
use rob_ownership::{Exit, Owned};
use rob_span::Span;
use rob_types::{Prim, Ty};

use super::drops::Stays;
use super::each::Source;
use super::expr::INT;
use super::place::Spot;
use super::{Body, Catcher, Handler, Loop, Reading, Typed, Want};
use crate::{BlockId, Callee, End, LocalId, Operand, Place, Step, Type, Value, PARALLEL};

impl<'a> Body<'_, 'a> {
    /// A variable that has its value.
    pub(super) fn variable(&mut self, name: Span, local: LocalId, ty: Type) {
        self.locals[local.0].at = Some(self.at);
        let mut spot = Spot::local(local, ty);
        spot.origin = Some((Owned::Variable(name), Vec::new()));
        self.variables.insert(name, spot);
        self.arrive(Owned::Variable(name));
    }

    /// Puts the value of an expression in the result of the function.
    pub(super) fn result(&mut self, value: &'a Expr) {
        let is_unit = self.locals[0].ty == Type::Value(Ty::Prim(Prim::Unit));
        self.whole(|body| match is_unit {
            true => body.ignore(value),
            false => body.into(value, LocalId(0)),
        });
    }

    /// The code of a function.
    pub(super) fn code(&mut self, code: &'a Block) {
        let is_unit = self.locals[0].ty == Type::Value(Ty::Prim(Prim::Unit));
        let has_result = !is_unit && self.yields.is_none();
        let result = has_result.then_some(LocalId(0));
        self.whole(|body| body.block(code, result));
        self.leave_block(code.span, Exit::Around);
        if self.yields.is_some() {
            self.set_flag(LocalId(0), true);
        }
        self.end(End::Return);
    }

    pub(super) fn block(&mut self, block: &'a Block, to: Option<LocalId>) {
        let before = self.at;
        self.scopes.push(block.span);
        for statement in &block.statements {
            if let StmtKind::For { .. } = &statement.kind {
                self.scopes.push(statement.span);
            }
            self.at = statement.span.start;
            self.whole(|body| body.stmt(&statement.kind));
        }
        if let Some(value) = &block.value {
            match to {
                Some(to) => self.into(value, to),
                None => self.whole(|body| body.ignore(value)),
            }
        }
        self.leave_block(block.span, Exit::End);
        self.at = before;
    }

    fn stmt(&mut self, statement: &'a StmtKind) {
        match statement {
            StmtKind::Let {
                name, ty, value, ..
            } => self.let_value(name, ty, value.as_ref()),
            StmtKind::Expr(expr) => self.ignore(expr),
            StmtKind::While { condition, body } => self.while_loop(condition, body),
            StmtKind::For {
                is_parallel,
                mode,
                name,
                ty,
                iterable,
                body,
                ..
            } => self.for_loop(*is_parallel, *mode, name, ty, iterable, body),
            StmtKind::Try {
                body,
                catches,
                finally,
            } => self.try_block(body, catches, finally.as_ref()),
        }
    }

    fn let_value(&mut self, name: &Name, ty: &Written, value: Option<&'a Expr>) {
        let known = self.written(ty);
        let known = match ty.view_parts() {
            Some((mutable, _)) => {
                self.views.insert(name.span);
                self.world().lent(&known, mutable)
            }
            None => Type::Value(known),
        };
        let local = self.local(&name.text, known.clone());
        if let Some(value) = value {
            self.into(value, local);
        }
        self.variable(name.span, local, known);
        if value.is_none() {
            self.absent(Owned::Variable(name.span), &[]);
        }
    }

    // Loops

    pub(super) fn open_loop(&mut self, next: BlockId, end: BlockId, reading: Option<Reading>) {
        self.loops.push(Loop {
            next,
            end,
            handlers: self.handlers.len(),
            pending: self.pending.len(),
            reading,
        });
    }

    /// The body of a loop, then its next turn.
    pub(super) fn turn(&mut self, body: &'a Block, next: BlockId) {
        self.block(body, None);
        self.leave_block(body.span, Exit::Around);
        self.loops.pop();
        self.goto(next);
    }

    /// The value of a condition. The new values that it creates end before what depends on it.
    pub(super) fn condition(&mut self, condition: &'a Expr) -> Operand {
        self.whole(|body| {
            let before = body.pending();
            let test = body.value(condition, Want::Read);
            let test = body.behind(test);
            if body.pending() == before {
                return test.operand;
            }
            let result = body.local("", Type::Value(Ty::Prim(Prim::Bool)));
            body.store(result, test);
            Operand::Copy(Place::local(result))
        })
    }

    fn while_loop(&mut self, condition: &'a Expr, body: &'a Block) {
        let head = self.new_block();
        self.goto(head);
        self.current = head;
        let end = self.new_block();
        if !matches!(condition.kind, ExprKind::Literal(Literal::Bool(true))) {
            let test = self.condition(condition);
            let then = self.new_block();
            self.end(End::If(test, then, end));
            self.current = then;
        }
        self.open_loop(head, end, None);
        self.turn(body, head);
        self.current = end;
    }

    fn for_loop(
        &mut self,
        is_parallel: bool,
        mode: Mode,
        name: &Name,
        ty: &Written,
        iterable: &'a Expr,
        body: &'a Block,
    ) {
        let (iterable, is_indexed) = match self.source(iterable) {
            Source::Collection(collection) => (collection, false),
            Source::Indexed(list) => (list, true),
            source => return self.read_generator(source, mode, name, ty, iterable, body),
        };
        let (source, list) = match mode {
            Mode::Move => {
                let value = self.value(iterable, Want::Own);
                let ty = value.ty.clone();
                (value, ty)
            }
            _ => {
                let spot = self.spot_of(iterable).object();
                let ty = spot.ty.clone();
                let value = match mode {
                    Mode::Mut => self.lend_whole(spot),
                    _ => self.lend(spot, false),
                };
                (value, ty)
            }
        };
        let (Type::Value(list) | Type::Ref { ty: list, .. }) = list else {
            return self.unsupported("this loop", iterable.span);
        };
        let Some(element) = self.world().element(&list) else {
            return self.unsupported("this loop", iterable.span);
        };
        let item = self.world().passed(mode, &element);
        let is_owner = mode == Mode::Move && !self.world().is_plain(&list);
        let from = match is_parallel {
            // Its turns are a function too, that several threads call.
            true => {
                let turns = Callee::Built(PARALLEL.to_owned());
                let turns = Value::Each(turns, vec![source.operand]);
                self.temporary(Type::Generator(Box::new(item.clone())), turns)
            }
            false => {
                let iterator = Type::Iterator {
                    item: Box::new(item.clone()),
                    from: list.clone(),
                    is_owner,
                };
                self.temporary(iterator, Value::Iterate(source.operand))
            }
        };
        let reading = is_parallel.then_some(Reading {
            from,
            name: name.span,
            iterable: iterable.span,
            body: body.span,
        });
        self.iterators.insert(iterable.span, from);

        let index = is_indexed.then(|| {
            let zero = Operand::Literal(Literal::Int(0));
            self.temporary(INT, Value::Use(zero))
        });
        let known = self.written(ty);
        let known = self.world().passed(mode, &known);
        let head = self.new_block();
        let then = self.new_block();
        let end = self.new_block();
        self.goto(head);
        self.current = head;
        let is_same = known == item && !is_indexed;
        let read = self.local(if is_same { &name.text } else { "" }, item.clone());
        self.end(End::Next {
            from,
            item: read,
            next: then,
            end,
        });
        self.current = then;
        self.open_loop(head, end, reading);
        let local = match is_same {
            true => read,
            false => {
                let local = self.local(&name.text, known.clone());
                let spot = Spot::local(read, item);
                let value = self.taken(spot);
                let value = match index {
                    Some(index) => self.with_index(index, value, &element, &known),
                    None => value,
                };
                self.store(local, value);
                local
            }
        };
        self.variable(name.span, local, known);
        self.turn(body, head);
        self.current = end;
        if mode == Mode::Move {
            self.leave_block(iterable.span, Exit::Around);
        }
    }

    /// The next index, and the element.
    fn with_index(&mut self, index: LocalId, element: Typed, of: &Ty, known: &Type) -> Typed {
        let now = Operand::Copy(Place::local(index));
        let now = self.temporary(INT, Value::Use(now));
        let one = Operand::Literal(Literal::Int(1));
        let next = Value::Binary(BinOp::Add, Operand::Copy(Place::local(index)), one);
        let next = self.made(INT, next);
        self.store(index, next);
        let both = Ty::Tuple(vec![Ty::Prim(Prim::Int), of.clone()]);
        let both = self.world().lent(&both, false);
        let parts = vec![Operand::Copy(Place::local(now)), element.operand];
        let both = self.made(both, Value::Tuple(parts));
        self.convert(both, known)
    }

    // Early exits

    pub(super) fn leave_turn(&mut self, is_break: bool, span: Span) {
        let Some(turn) = self.loops.last() else {
            return;
        };
        let to = if is_break { turn.end } else { turn.next };
        let stays = Stays {
            loops: self.loops.len() - usize::from(is_break),
            handlers: turn.handlers,
            pending: turn.pending,
        };
        self.leave(span, Exit::Jump, stays, None);
        self.goto(to);
    }

    pub(super) fn return_value(&mut self, value: Option<&'a Expr>, span: Span) {
        let is_unit = self.locals[0].ty == Type::Value(Ty::Prim(Prim::Unit));
        let is_code = self.constructor_end.is_none();
        match value {
            Some(value) if is_code && !is_unit => {
                self.into(value, LocalId(0));
                self.returned = self.locals[0].is_owned.then_some(LocalId(0));
            }
            Some(value) => self.ignore(value),
            None => {}
        }
        if self.yields.is_some() {
            self.set_flag(LocalId(0), true);
        }
        let stays = self.constructor_end.map(|(_, stays)| stays);
        self.leave(span, Exit::Jump, stays.unwrap_or_default(), None);
        self.returned = None;
        match self.constructor_end {
            Some((end, _)) => self.goto(end),
            None => self.end(End::Return),
        }
    }

    fn try_block(&mut self, body: &'a Block, catches: &'a [Catch], finally: Option<&'a Block>) {
        let end = self.new_block();
        let mut catchers = Vec::new();
        for catch in catches {
            let ty = self.world().read(&catch.ty, None, &self.types);
            let error = self.local(&catch.name.text, Type::Value(ty.clone()));
            let block = self.new_block();
            catchers.push(Catcher { ty, error, block });
        }
        let handler = Handler {
            body: body.span,
            catches: catchers.clone(),
            finally,
            pending: self.pending.len(),
        };
        self.handlers.push(handler.clone());
        self.block(body, None);
        self.handlers.pop();
        self.after_try(finally, end);
        for (catch, catcher) in catches.iter().zip(catchers) {
            self.current = catcher.block;
            self.handlers.push(Handler {
                catches: Vec::new(),
                ..handler.clone()
            });
            let ty = Type::Value(catcher.ty);
            let span = Span::new(catch.name.span.start, catch.body.span.end);
            self.scopes.push(span);
            self.at(span.start, |body| {
                body.variable(catch.name.span, catcher.error, ty);
                body.block(&catch.body, None);
                body.leave_block(catch.body.span, Exit::Around);
            });
            self.handlers.pop();
            self.after_try(finally, end);
        }
        self.current = end;
    }

    fn after_try(&mut self, finally: Option<&'a Block>, end: BlockId) {
        if let Some(finally) = finally {
            self.block(finally, None);
        }
        self.goto(end);
    }

    // Constructors

    /// The function that creates an object, from the values of its parameters. `written` is `None`
    /// for the constructor of a `data class`, and when there is nothing to do.
    pub(super) fn constructor(&mut self, ty: &Ty, written: Option<&'a Function>) -> usize {
        let world = self.world();
        let params = self.constructor_locals(ty, written);
        let count = params.len();
        let all = world.all_fields(ty).into_iter().map(|(name, _)| name);
        self.set(Place::local(LocalId(0)), Value::Empty(all.collect()));
        self.built = Some(ty.clone());
        self.construct(ty, written, params);
        self.end(End::Return);
        count
    }

    fn constructor_locals(&mut self, ty: &Ty, written: Option<&'a Function>) -> Vec<LocalId> {
        let params = self.world().constructor_params(ty, written).into_iter();
        params
            .map(|(name, ty)| self.local(name, Type::Value(ty)))
            .collect()
    }

    /// The place of a field of `class`, in the object that the constructor makes.
    fn built_field(&self, class: &Ty, name: &str) -> Place {
        let whole = self.built.as_ref().expect("a constructor makes an object");
        let label = self.world().label(whole, class, name);
        Place::local(LocalId(0)).step(Step::Field(label))
    }

    /// The code of a constructor of `class`.
    fn construct(&mut self, class: &Ty, written: Option<&'a Function>, params: Vec<LocalId>) {
        let world = self.world();
        let Some((decl, origin)) = world.declared(class) else {
            return;
        };
        let DeclKind::Class(item) = &decl.kind else {
            return;
        };
        let whole = self.built.clone().expect("a constructor makes an object");
        let mut this = Spot::local(LocalId(0), Type::Value(whole));
        this.origin = Some((Owned::This, Vec::new()));
        self.this = Some(this);
        self.types = world.types_of(class);
        self.class = Some(class.clone());
        // Each constructor tests its own fields.
        self.gone.retain(|(owner, _), _| *owner != Owned::This);

        let Some((function, body)) = written.and_then(|f| Some((f, f.body.as_ref()?))) else {
            for (param, local) in item.header().zip(&params) {
                let ty = Type::Value(world.read(&param.ty, origin, &self.types));
                let value = self.taken(Spot::local(*local, ty.clone()));
                let place = self.built_field(class, &param.name.text);
                self.set(place.clone(), Value::Use(value.operand));
                let mut spot = Spot::local(LocalId(0), ty);
                spot.place = place;
                self.variables.insert(param.name.span, spot);
            }
            self.base_without_arguments(class, item);
            return self.first_values(class);
        };
        self.find_exits(body.span);
        for (param, local) in function.params.iter().zip(&params) {
            let ty = world.read(&param.ty, origin, &self.types);
            self.variable(param.name.span, *local, Type::Value(ty));
        }
        if function.first_call().is_none() {
            self.base_without_arguments(class, item);
            self.first_values(class);
        }
        let end = self.new_block();
        let stays = Stays {
            loops: self.loops.len(),
            handlers: self.handlers.len(),
            pending: self.pending.len(),
        };
        self.constructor_end = Some((end, stays));
        self.whole(|this| this.block(body, None));
        self.leave_block(body.span, Exit::Around);
        self.goto(end);
        self.current = end;
        self.constructor_end = None;
    }

    /// The base class, when no `super(...)` makes it.
    fn base_without_arguments(&mut self, class: &Ty, item: &'a Class) {
        let world = self.world();
        let Some(base) = world.base(class) else {
            return;
        };
        for supertype in &item.supertypes {
            if world.checked.calls.contains_key(&supertype.span) {
                self.other_constructor(&base, supertype.span, &[]);
            }
        }
    }

    /// `super(...)` or `this(...)`
    pub(super) fn first_call(&mut self, callee: &'a Expr, args: &'a [Arg]) -> Typed {
        let is_this = matches!(callee.kind, ExprKind::This);
        let class = self.class.clone().expect("a constructor is in a class");
        let base = match is_this {
            true => Some(class.clone()),
            false => self.world().base(&class),
        };
        if let Some(base) = base {
            self.other_constructor(&base, callee.span, args);
        }
        if !is_this {
            self.first_values(&class);
        }
        Typed {
            operand: Operand::Literal(Literal::Unit),
            ty: Type::Value(Ty::Prim(Prim::Unit)),
        }
    }

    /// Runs the constructor of `class` that the call at `span` chooses, on the same object.
    fn other_constructor(&mut self, class: &Ty, span: Span, args: &'a [Arg]) {
        let world = self.world();
        let Some(passing) = world.checked.calls.get(&span) else {
            return;
        };
        let written = passing
            .function
            .and_then(|target| world.constructor(target));
        let locals = self.constructor_locals(class, written);
        self.whole(|body| {
            for (arg, to) in args.iter().zip(&passing.params) {
                body.into(&arg.value, locals[*to]);
            }
        });
        for (index, local) in locals.iter().enumerate() {
            if !passing.params.contains(&index) {
                self.default_field(class, written, index, *local, span);
            }
        }
        let (types, this, own) = (self.types.clone(), self.this.clone(), self.class.clone());
        let (gone, end) = (self.gone.clone(), self.constructor_end);
        self.construct(class, written, locals);
        (self.types, self.this, self.class) = (types, this, own);
        (self.gone, self.constructor_end) = (gone, end);
    }

    /// The values that the fields of a class have before the code of its constructor.
    fn first_values(&mut self, class: &Ty) {
        let world = self.world();
        let header = match world.declared(class).map(|(decl, _)| &decl.kind) {
            Some(DeclKind::Class(item)) => item.header().count(),
            _ => 0,
        };
        for field in world.own_fields(class).iter().skip(header) {
            match field.value {
                Some(value) => {
                    self.find_exits(value.span);
                    let ty = Type::Value(field.ty.clone());
                    let value = self.whole(|body| {
                        let value = body.value_as(value, &ty);
                        body.convert(value, &ty)
                    });
                    let place = self.built_field(class, field.name);
                    self.set(place, Value::Use(value.operand));
                }
                None => self.absent(Owned::This, &[field.name.to_owned()]),
            }
        }
    }

    /// A parameter of a base class that receives its default value.
    fn default_field(
        &mut self,
        class: &Ty,
        written: Option<&'a Function>,
        index: usize,
        local: LocalId,
        span: Span,
    ) {
        let world = self.world();
        let class = world.declared(class).map(|(decl, _)| &decl.kind);
        let default = match class {
            _ if written.is_some() => {
                let param = written.and_then(|function| function.params.get(index));
                param.and_then(|param| param.default.as_ref())
            }
            Some(DeclKind::Class(class)) => {
                let mut params = class.constructor.iter().flatten();
                params.nth(index).and_then(|param| param.default.as_ref())
            }
            _ => None,
        };
        match default {
            Some(default) => self.whole(|body| body.into(default, local)),
            None => self.unsupported("this argument", span),
        }
    }
}
