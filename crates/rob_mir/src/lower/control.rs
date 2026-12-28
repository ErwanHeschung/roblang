//! Blocks, statements and constructors.

use rob_ast::{
    Block, Catch, DeclKind, Expr, ExprKind, Literal, Mode, Name, StmtKind, Type as Written,
};
use rob_ownership::{Exit, Owned};
use rob_span::Span;
use rob_types::{Prim, Ty};

use super::drops::Stays;
use super::each::Source;
use super::place::Spot;
use super::{Body, Catcher, Handler, Loop, Reading, Want};
use crate::world::members;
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
        let known = self.world().read(ty, None, &self.types);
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
        let iterable = match self.source(iterable) {
            Source::Collection(collection) => collection,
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

        let known = self.world().read(ty, None, &self.types);
        let known = self.world().passed(mode, &known);
        let head = self.new_block();
        let then = self.new_block();
        let end = self.new_block();
        self.goto(head);
        self.current = head;
        let is_same = known == item;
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
        let is_code = self.init_end.is_none();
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
        self.leave(span, Exit::Jump, Stays::default(), None);
        self.returned = None;
        match self.init_end {
            Some(end) => self.goto(end),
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

    /// The function that creates an object, from the values of its parameters.
    pub(super) fn constructor(&mut self, ty: &Ty) -> usize {
        let world = self.world();
        let params = world.constructor_params(ty).into_iter();
        let params: Vec<_> = params
            .map(|(name, ty)| self.local(name, Type::Value(ty)))
            .collect();
        let count = params.len();
        let all = world.all_fields(ty).into_iter().map(|(name, _)| name);
        self.set(Place::local(LocalId(0)), Value::Empty(all.collect()));
        self.fields(ty, ty, params);
        self.end(End::Return);
        count
    }

    /// Gives a value to the fields of a class, whose object is a `whole`.
    fn fields(&mut self, whole: &Ty, class: &Ty, params: Vec<LocalId>) {
        let world = self.world();
        let Some((decl, origin)) = world.declared(class) else {
            return;
        };
        let DeclKind::Class(item) = &decl.kind else {
            return;
        };
        let mut this = Spot::local(LocalId(0), Type::Value(whole.clone()));
        this.origin = Some((Owned::This, Vec::new()));
        self.this = Some(this);
        self.types = world.types_of(class);
        self.class = Some(class.clone());

        let place = |name: &str| {
            Place::local(LocalId(0)).step(Step::Field(world.label(whole, class, name)))
        };
        let fields = world.own_fields(class);
        for supertype in item.supertypes.iter().filter(|ty| ty.args.is_some()) {
            self.find_exits(supertype.ty.span);
        }
        // The arguments of the base class name the parameters.
        let given = item.given_params();
        for (param, local) in item.constructor.iter().flatten().zip(&params) {
            let name = &param.name;
            let ty = world.read(&param.ty, origin, &self.types);
            if given.contains(&&name.text[..]) {
                self.variable(name.span, *local, Type::Value(ty));
                continue;
            }
            let value = self.taken(Spot::local(*local, Type::Value(ty.clone())));
            self.set(place(&name.text), Value::Use(value.operand));
            let mut spot = Spot::local(LocalId(0), Type::Value(ty));
            spot.place = place(&name.text);
            self.variables.insert(name.span, spot);
        }
        for supertype in &item.supertypes {
            let Some(args) = &supertype.args else {
                continue;
            };
            let base = world.read(&supertype.ty, origin, &self.types);
            let locals = world.constructor_params(&base).into_iter();
            let locals: Vec<_> = locals
                .map(|(name, ty)| self.local(name, Type::Value(ty)))
                .collect();
            let passing = world.checked.calls.get(&supertype.ty.span);
            self.whole(|body| {
                for (index, arg) in args.iter().enumerate() {
                    let to = passing.and_then(|passing| passing.params.get(index));
                    body.into(&arg.value, locals[to.copied().unwrap_or(index)]);
                }
            });
            let given = passing.map_or(&[][..], |passing| &passing.params);
            for (index, local) in locals.iter().enumerate() {
                if passing.is_some() && !given.contains(&index) {
                    self.default_field(&base, index, *local, supertype.ty.span);
                }
            }
            self.leave_block(supertype.ty.span, Exit::Around);
            let (types, this) = (self.types.clone(), self.this.clone());
            self.fields(whole, &base, locals);
            (self.types, self.this, self.class) = (types, this, Some(class.clone()));
        }

        // Each `init` tests its own fields.
        self.gone.retain(|(owner, _), _| *owner != Owned::This);
        for member in members(decl) {
            if let DeclKind::Init(code) = &member.kind {
                self.find_exits(code.span);
            }
        }
        for field in fields.iter().skip(item.field_params().count()) {
            match field.value {
                Some(value) => {
                    self.find_exits(value.span);
                    let ty = Type::Value(field.ty.clone());
                    let value = self.whole(|body| {
                        let value = body.value_as(value, &ty);
                        body.convert(value, &ty)
                    });
                    self.set(place(field.name), Value::Use(value.operand));
                }
                None => self.absent(Owned::This, &[field.name.to_owned()]),
            }
        }
        for member in members(decl) {
            if let DeclKind::Init(code) = &member.kind {
                let end = self.new_block();
                self.init_end = Some(end);
                self.whole(|body| body.block(code, None));
                self.leave_block(code.span, Exit::Around);
                self.goto(end);
                self.current = end;
                self.init_end = None;
            }
        }
    }

    /// A parameter of a base class that receives its default value.
    fn default_field(&mut self, class: &Ty, index: usize, local: LocalId, span: Span) {
        let world = self.world();
        let class = world.declared(class).map(|(decl, _)| &decl.kind);
        let default = match class {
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
