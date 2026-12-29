//! Turns a checked program into MIR.
//!
//! It starts from the code that is not generic, and follows what it uses.

mod call;
mod control;
mod drops;
mod each;
mod expr;
mod finish;
mod lambda;
mod objects;
mod pattern;
mod place;
mod types;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use rob_ast::{Block as Code, DeclKind, Expr, File, Function, ModifierKind, Type as Written};
use rob_ownership::{Drops, Owned};
use rob_resolve::{Resolved, Target};
use rob_span::Span;
use rob_types::{Checked, Prim, Ty};

use self::objects::Results;
use crate::world::{has_modifier, is_unknown, members, replace, type_params, Method, Types, World};
use crate::{
    BlockId, End, Global, Local, LocalId, Operand, Place, Program, Statement, StatementKind, Step,
    Type, Unsupported, Value,
};
use call::can_throw;
use drops::{Pending, Stays};
use lambda::Capture;
use place::Spot;
use types::value_function;

/// Translates a file without errors.
pub fn lower(
    source: &str,
    file: &File,
    resolved: &Resolved,
    checked: &Checked,
    drops: &Drops,
) -> Result<Program, Vec<Unsupported>> {
    let world = World {
        source,
        file,
        resolved,
        checked,
        drops,
    };
    let mut builder = Builder {
        world: &world,
        program: Program::default(),
        queue: VecDeque::new(),
        seen: HashSet::new(),
        current: String::new(),
        uses: HashMap::new(),
        global_spans: HashMap::new(),
        wanted: Vec::new(),
        unsupported: Vec::new(),
    };
    builder.start();
    while let Some(job) = builder.queue.pop_front() {
        builder.current.clone_from(&job.name);
        builder.run(job);
        if builder.queue.is_empty() {
            // The types can need more functions.
            builder.current.clear();
            builder.add_types();
            builder.add_methods();
        }
    }
    builder.sort_globals();
    match builder.unsupported.is_empty() {
        true => {
            crate::counts::remove(&mut builder.program);
            Ok(builder.program)
        }
        false => {
            let mut unsupported = builder.unsupported;
            unsupported.sort_by_key(|item| item.span);
            unsupported.dedup();
            Err(unsupported)
        }
    }
}

/// A function to translate.
struct Job<'a> {
    name: String,
    /// The object of a method, or the type that a constructor creates.
    this: Option<Ty>,
    types: Types,
    kind: JobKind<'a>,
}

enum JobKind<'a> {
    Function(Method<'a>),
    /// The one that is written, if any.
    Constructor(Option<&'a Function>),
    /// Gives the value of a field.
    Accessor(Method<'a>, Ty),
    Bridge(objects::Bridge<'a>),
    /// The value of a constant.
    Global(&'a Expr, &'a Written),
}

struct Builder<'a> {
    world: &'a World<'a>,
    program: Program,
    queue: VecDeque<Job<'a>>,
    seen: HashSet<String>,
    /// The function that is being written, and the functions that each one uses.
    current: String,
    uses: HashMap<String, Vec<String>>,
    global_spans: HashMap<String, Span>,
    /// The type, the method and the type arguments of each of `Program::virtuals`.
    wanted: Vec<(Ty, Method<'a>, Vec<Ty>)>,
    unsupported: Vec<Unsupported>,
}

/// What the code around an expression does with its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Own,
    Read,
    /// Borrows it to change it.
    Change,
}

/// A value that is ready.
#[derive(Debug, Clone)]
struct Typed {
    operand: Operand,
    ty: Type,
}

/// A loop that reads what a function yields.
#[derive(Clone, Copy)]
struct Reading {
    /// The `Type::Generator`.
    from: LocalId,
    /// The name of the variable, the code that is read, and the block.
    name: Span,
    iterable: Span,
    body: Span,
}

/// What receives the values of a function that yields.
#[derive(Clone, Copy)]
enum Receiver {
    /// The loop that is being written.
    Loop,
    /// The loop that reads the current function.
    Around(LocalId),
}

struct Loop {
    /// Where `continue` goes.
    next: BlockId,
    end: BlockId,
    /// How many `try` and temporary values were open before it.
    handlers: usize,
    pending: usize,
    reading: Option<Reading>,
}

#[derive(Clone)]
struct Handler<'a> {
    /// The block of the `try`.
    body: Span,
    catches: Vec<Catcher>,
    finally: Option<&'a Code>,
    /// How many temporary values were open before it.
    pending: usize,
}

#[derive(Clone)]
struct Catcher {
    ty: Ty,
    error: LocalId,
    block: BlockId,
}

/// The function that is being written.
struct Body<'b, 'a> {
    builder: &'b mut Builder<'a>,
    name: String,
    types: Types,
    locals: Vec<Local>,
    blocks: Vec<(Vec<Statement>, Option<End>)>,
    /// Where each block ends in the source.
    ends_at: Vec<usize>,
    /// The code that is being translated.
    at: usize,
    /// Where the function is: see `Function::at`.
    start: Option<usize>,
    scopes: Vec<Span>,
    current: BlockId,
    throws: Option<Ty>,
    /// What the first block does before anything else.
    entry: Vec<Statement>,
    this: Option<Spot>,
    variables: HashMap<Span, Spot>,
    /// The variables that contain a view.
    views: HashSet<Span>,
    /// The object of a target such as `f().x += 1`, which was already read.
    ready: Option<(Span, Spot)>,
    /// What a lambda takes from the function around.
    captures: Vec<Capture>,
    /// The new values that last until the end of their block.
    temporaries: HashMap<Span, Option<Spot>>,
    /// Those of the loops that empty a list.
    iterators: HashMap<Span, LocalId>,
    /// The locals that say whether a value is gone.
    gone: BTreeMap<(Owned, Vec<String>), LocalId>,
    /// Where the parts of a variant are.
    parts: BTreeMap<(Owned, Vec<String>), Vec<Vec<Step>>>,
    /// The new values to destroy at the end of the statement.
    pending: Vec<Pending>,
    /// How many branches are open here, and at the start of the statement.
    depth: usize,
    statement_depth: usize,
    /// The `try` around a call.
    tried: Option<Span>,
    /// For the next call, if its function yields.
    receiver: Option<(Receiver, Type)>,
    /// The code of the loop that reads this function, if it yields.
    yields: Option<LocalId>,
    loops: Vec<Loop>,
    handlers: Vec<Handler<'a>>,
    lambdas: usize,
    /// The locals of `gone`.
    flags: HashSet<LocalId>,
    /// The last block that ends with a call, and the next one.
    last_call: Option<(BlockId, BlockId)>,
    /// The result, while a `return` leaves the function.
    returned: Option<LocalId>,
    /// Where a `return` goes in a constructor, and what it does not leave.
    constructor_end: Option<(BlockId, Stays)>,
    /// The object that a constructor makes.
    built: Option<Ty>,
    /// The class whose fields receive a value.
    class: Option<Ty>,
}

impl<'a> Builder<'a> {
    fn start(&mut self) {
        let world = self.world;
        for decl in &world.file.declarations {
            if !type_params(decl).is_empty() {
                // The versions of the type share its static fields.
                self.static_fields(decl);
                continue;
            }
            match &decl.kind {
                DeclKind::Function(function) => {
                    if let Some(method) = world.method(Target::Function(function.name.span)) {
                        self.function(method, None, &[]);
                    }
                }
                DeclKind::Field(field) => self.global(None, field.name.span),
                DeclKind::Alias(_) | DeclKind::Constructor(_) => {}
                DeclKind::Interface(_) | DeclKind::Class(_) | DeclKind::Enum(_) => {
                    let name = crate::world::name_span(&decl.kind).expect("a type has a name");
                    let ty = Ty::Named {
                        name: world.type_text(decl),
                        decl: Target::Type(name),
                        args: Vec::new(),
                    };
                    self.type_code(decl, &ty);
                }
            }
        }
    }

    fn static_fields(&mut self, decl: &'a rob_ast::Decl) {
        for member in members(decl) {
            if let DeclKind::Field(field) = &member.kind {
                if has_modifier(&member.modifiers, ModifierKind::Static) {
                    self.global(Some(decl), field.name.span);
                }
            }
        }
    }

    /// The functions of a type, with their fields.
    fn type_code(&mut self, decl: &'a rob_ast::Decl, ty: &Ty) {
        for member in members(decl) {
            match &member.kind {
                DeclKind::Function(function) if function.type_params.is_empty() => {
                    let method = self.world.method(Target::Method(function.name.span));
                    let is_static = has_modifier(&member.modifiers, ModifierKind::Static);
                    if let (Some(method), true) = (method, is_static) {
                        self.function(method, Some(ty), &[]);
                    }
                }
                _ => {}
            }
        }
        self.static_fields(decl);
        let is_abstract = has_modifier(&decl.modifiers, ModifierKind::Abstract);
        match &decl.kind {
            DeclKind::Class(class) if !is_abstract => {
                for (_, function) in class.constructors() {
                    self.constructor(ty, Some(function));
                }
                if class.constructors().next().is_none() {
                    self.constructor(ty, None);
                }
            }
            DeclKind::Class(_) | DeclKind::Enum(_) => self.methods(ty),
            _ => {}
        }
    }

    /// Everything that an object of this type can run without its class being known.
    fn methods(&mut self, ty: &Ty) {
        if !self.seen.insert(format!("methods of {ty}")) {
            return;
        }
        if self
            .world
            .declared(ty)
            .is_none_or(|(_, origin)| origin.is_some())
        {
            return;
        }
        for (_, decl, origin) in self.world.line(ty) {
            for member in members(decl) {
                let DeclKind::Function(function) = &member.kind else {
                    continue;
                };
                let is_static = has_modifier(&member.modifiers, ModifierKind::Static);
                if is_static || !function.type_params.is_empty() {
                    continue;
                }
                let span = function.name.span;
                let wanted = self.world.method(match origin {
                    Some(file) => Target::Std { file, span },
                    None => Target::Method(span),
                });
                let found = wanted.and_then(|wanted| self.world.implementation(ty, &wanted));
                match (found, wanted) {
                    (Some((method, this)), _) => {
                        self.function(method, Some(&this), &[]);
                    }
                    (None, Some(wanted)) => {
                        self.accessor(ty, &wanted);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Asks for a function, and returns its name. `args` are those of its own type parameters.
    fn function(&mut self, method: Method<'a>, this: Option<&Ty>, args: &[Ty]) -> String {
        let name = self.name_of(&method, this, args);
        self.note_use(&name);
        if method.function.body.is_some() && self.seen.insert(name.clone()) {
            self.queue.push_back(Job {
                name: name.clone(),
                this: this.cloned(),
                types: self.types_for(&method, this, args),
                kind: JobKind::Function(method),
            });
        }
        name
    }

    fn name_of(&self, method: &Method<'a>, this: Option<&Ty>, args: &[Ty]) -> String {
        let world = self.world;
        let function = method.function;
        let mut name = match this {
            Some(this) => format!("{this}.{}", function.name.text),
            None => function.name.text.clone(),
        };
        if !args.is_empty() {
            let args: Vec<String> = args.iter().map(Ty::to_string).collect();
            name += &format!("<{}>", args.join(", "));
        }
        let siblings = match this {
            Some(_) => members(method.owner),
            None => match method.origin {
                Some(file) => &rob_std::files()[file].file.declarations,
                None => &world.file.declarations,
            },
        };
        let same = siblings.iter().filter(
            |decl| matches!(&decl.kind, DeclKind::Function(f) if f.name.text == function.name.text),
        );
        if same.count() > 1 {
            let types = self.types_for(method, this, args);
            let params = world.param_types(method, &types);
            let params: Vec<String> = params.iter().map(Ty::to_string).collect();
            name += &format!("({})", params.join(", "));
        }
        name
    }

    /// The function that reads a field for a method of an interface. `None` without such a field.
    fn accessor(&mut self, ty: &Ty, method: &Method<'a>) -> Option<String> {
        let function = method.function;
        let field = self.accessor_field(ty, method)?;
        let name = format!("{ty}.{}", function.name.text);
        self.note_use(&name);
        if self.seen.insert(name.clone()) {
            self.queue.push_back(Job {
                name: name.clone(),
                this: Some(ty.clone()),
                types: Types::new(),
                kind: JobKind::Accessor(*method, field),
            });
        }
        Some(name)
    }

    fn accessor_type(&self, method: &Method<'a>, field: &Ty) -> Type {
        let view = method.function.result.as_ref();
        match view.and_then(Written::view_parts) {
            Some((mutable, _)) => self.world.lent(field, mutable),
            None => Type::Value(field.clone()),
        }
    }

    /// What the function that reads a field gives. `None` without such a field.
    fn accessor_result(&self, ty: &Ty, method: &Method<'a>) -> Option<Type> {
        let field = self.accessor_field(ty, method)?;
        Some(self.accessor_type(method, &field))
    }

    fn accessor_field(&self, ty: &Ty, method: &Method<'a>) -> Option<Ty> {
        let function = method.function;
        let is_interface = matches!(method.owner.kind, DeclKind::Interface(_));
        let is_field = !function.yields && function.params.is_empty();
        if !is_interface || function.body.is_some() || !is_field {
            return None;
        }
        self.world.field(ty, &function.name.text)
    }

    fn constructor(&mut self, ty: &Ty, written: Option<&'a Function>) -> String {
        let mut name = format!("{ty}.new");
        let count = match self.world.declared(ty).map(|(decl, _)| &decl.kind) {
            Some(DeclKind::Class(class)) => class.constructors().count(),
            _ => 0,
        };
        if count > 1 {
            let params = self.world.constructor_params(ty, written).into_iter();
            let params: Vec<String> = params.map(|(_, ty)| ty.to_string()).collect();
            name += &format!("({})", params.join(", "));
        }
        let is_std = |(_, origin): (_, Option<usize>)| origin.is_some();
        if self.world.declared(ty).is_some_and(is_std) {
            return name;
        }
        self.note_use(&name);
        if self.world.can_vary(ty) {
            self.object(ty);
        }
        if self.seen.insert(name.clone()) {
            self.queue.push_back(Job {
                name: name.clone(),
                this: Some(ty.clone()),
                types: self.world.types_of(ty),
                kind: JobKind::Constructor(written),
            });
            self.methods(ty);
        }
        name
    }

    fn global(&mut self, owner: Option<&'a rob_ast::Decl>, name: Span) {
        let world = self.world;
        let all = world.file.declarations.iter();
        let mut all = all.flat_map(|decl| std::slice::from_ref(decl).iter().chain(members(decl)));
        let field = all.find_map(|decl| match &decl.kind {
            DeclKind::Field(field) if field.name.span == name => Some(field),
            _ => None,
        });
        let Some(field) = field else {
            return;
        };
        let name = match owner {
            Some(owner) => format!("{}.{}", world.type_text(owner), field.name.text),
            None => field.name.text.clone(),
        };
        let function = value_function(&name);
        self.note_use(&function);
        if let (Some(value), true) = (&field.value, self.seen.insert(function.clone())) {
            let types = Types::new();
            let ty = world.read(&field.ty, None, &types);
            self.global_spans.insert(name.clone(), field.name.span);
            self.program.globals.push(Global { name, ty });
            self.queue.push_back(Job {
                name: function,
                this: None,
                types,
                kind: JobKind::Global(value, &field.ty),
            });
        }
    }

    fn run(&mut self, job: Job<'a>) {
        match job.kind {
            JobKind::Function(method) => self.write_function(job.name, job.this, job.types, method),
            JobKind::Constructor(written) => {
                let this = job.this.expect("a constructor has a type");
                let mut body = Body::new(self, job.name, job.types, Type::Value(this.clone()));
                let class = body.world().declared(&this);
                let class = class.filter(|(_, origin)| origin.is_none());
                body.starts(class.and_then(|(class, _)| crate::world::name_span(&class.kind)));
                let params = body.constructor(&this, written);
                body.finish(params);
            }
            JobKind::Accessor(method, field) => {
                let this = job.this.expect("a method has a type");
                self.write_accessor(job.name, &this, &method, &field);
            }
            JobKind::Bridge(bridge) => {
                let this = job.this.expect("a method has a type");
                self.write_bridge(job.name, &this, job.types, &bridge);
            }
            JobKind::Global(value, ty) => {
                let ty = self.world.read(ty, None, &job.types);
                let mut body = Body::new(self, job.name, job.types, Type::Value(ty));
                body.starts(Some(value.span));
                body.find_exits(value.span);
                body.result(value);
                body.end(End::Return);
                body.finish(0);
            }
        }
    }

    fn write_accessor(&mut self, name: String, this: &Ty, method: &Method<'a>, field: &Ty) {
        let world = self.world;
        let view = method.function.result.as_ref();
        let view = view.and_then(Written::view_parts);
        let result = self.accessor_type(method, field);
        let mut body = Body::new(self, name, Types::new(), result);
        let passed = world.passed(method.function.receiver, this);
        let local = body.local("this", passed.clone());
        let spot = Spot::local(local, passed).object();
        let name = method.function.name.text.clone();
        let spot = spot.step(Step::Field(name), Type::Value(field.clone()));
        let value = match view {
            Some((mutable, _)) => body.lend(spot, mutable),
            None => body.cloned(spot, field),
        };
        body.store(LocalId(0), value);
        body.end(End::Return);
        body.finish(1);
    }

    fn write_function(&mut self, name: String, this: Option<Ty>, types: Types, method: Method<'a>) {
        let world = self.world;
        let function = method.function;
        let Some(code) = &function.body else {
            return;
        };
        let Results {
            result,
            body: loop_body,
            ..
        } = self.results(&method, &types);
        let throws = function.throws.as_ref();
        let throws = throws.map(|ty| world.read(ty, None, &types));
        let throws = throws.filter(can_throw);
        let params = world.param_types(&method, &types);
        let is_static = has_modifier(&method.member.modifiers, ModifierKind::Static);
        let mut body = Body::new(self, name, types, result);
        body.throws = throws;
        body.starts(method.origin.is_none().then_some(function.name.span));
        // The parameters are the first locals.
        let object = this.filter(|_| !is_static).map(|this| {
            let passed = world.passed(function.receiver, &this);
            Spot::local(body.local("this", passed.clone()), passed)
        });
        let params = function.params.iter().zip(params).map(|(param, ty)| {
            let passed = world.passed(param.mode, &ty);
            (param, body.local(&param.name.text, passed.clone()), passed)
        });
        let params: Vec<_> = params.collect();
        body.yields = loop_body.map(|ty| body.local("body", ty));
        let count = body.locals.len() - 1;
        body.find_exits(code.span);
        if let Some(mut spot) = object {
            spot.origin = Some((Owned::This, Vec::new()));
            body.locals[1].at = body.start;
            body.arrive(Owned::This);
            body.this = Some(spot);
        }
        for (param, local, passed) in params {
            body.variable(param.name.span, local, passed);
        }
        body.code(code);
        body.finish(count);
    }
}

impl<'b, 'a> Body<'b, 'a> {
    fn new(builder: &'b mut Builder<'a>, name: String, types: Types, result: Type) -> Self {
        let mut body = Self {
            builder,
            name,
            types,
            locals: Vec::new(),
            blocks: vec![(Vec::new(), None)],
            ends_at: vec![0],
            at: 0,
            start: None,
            scopes: Vec::new(),
            current: BlockId(0),
            throws: None,
            entry: Vec::new(),
            this: None,
            variables: HashMap::new(),
            views: HashSet::new(),
            captures: Vec::new(),
            temporaries: HashMap::new(),
            iterators: HashMap::new(),
            gone: BTreeMap::new(),
            parts: BTreeMap::new(),
            pending: Vec::new(),
            depth: 0,
            statement_depth: 0,
            ready: None,
            tried: None,
            receiver: None,
            yields: None,
            loops: Vec::new(),
            handlers: Vec::new(),
            lambdas: 0,
            flags: HashSet::new(),
            last_call: None,
            returned: None,
            constructor_end: None,
            built: None,
            class: None,
        };
        body.local("result", result);
        body
    }

    /// Says where the function is in the source.
    fn starts(&mut self, name: Option<Span>) {
        self.start = name.map(|name| name.start);
        self.at = self.start.unwrap_or(0);
    }

    /// Translates a part of the code that starts at `at`.
    fn at<T>(&mut self, at: usize, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.at, at);
        let result = run(self);
        self.at = before;
        result
    }

    fn world(&self) -> &'a World<'a> {
        self.builder.world
    }

    /// Reports what cannot be translated yet.
    fn unsupported(&mut self, what: &str, span: Span) {
        let what = what.to_owned();
        self.builder.unsupported.push(Unsupported { what, span });
    }

    // Types

    fn known(&mut self, ty: &Ty, span: Span) -> Ty {
        let ty = replace(ty, &self.types);
        if is_unknown(&ty) {
            self.unsupported("a type that is not known", span);
            return Ty::Prim(Prim::Unit);
        }
        ty
    }

    /// The type of a variable. The type checker has completed it if its value gives a part of it.
    fn written(&mut self, ty: &rob_ast::Type) -> Ty {
        match self.world().checked.types.get(&ty.span) {
            Some(found) if ty.is_inferred() => self.known(found, ty.span),
            _ => self.world().read(ty, None, &self.types),
        }
    }

    /// The type that the checker gave to an expression.
    fn ty(&mut self, expr: &Expr) -> Ty {
        let checked = self.world().checked;
        match checked.types.get(&expr.span) {
            Some(ty) => self.known(ty, expr.span),
            None => {
                self.unsupported("a value without a type", expr.span);
                Ty::Prim(Prim::Unit)
            }
        }
    }

    // Blocks

    fn local(&mut self, name: &str, ty: Type) -> LocalId {
        let is_owned = self.world().is_owned(&ty);
        self.locals.push(Local {
            name: name.to_owned(),
            ty,
            is_owned,
            at: None,
        });
        LocalId(self.locals.len() - 1)
    }

    fn statement(&mut self, kind: StatementKind) {
        let at = self.at;
        self.blocks[self.current.0].0.push(Statement { kind, at });
    }

    fn set(&mut self, place: Place, value: Value) {
        self.statement(StatementKind::Set(place, value));
    }

    /// Puts a value in a new local.
    fn temporary(&mut self, ty: Type, value: Value) -> LocalId {
        let local = self.local("", ty);
        self.set(Place::local(local), value);
        local
    }

    fn set_flag(&mut self, flag: LocalId, value: bool) {
        let value = Value::Use(Operand::Literal(rob_ast::Literal::Bool(value)));
        self.set(Place::local(flag), value);
    }

    /// A local that is true or false, with its value at the start of the function.
    fn flag(&mut self, value: bool) -> LocalId {
        let local = self.local("gone", Type::Value(Ty::Prim(Prim::Bool)));
        let value = Value::Use(Operand::Literal(rob_ast::Literal::Bool(value)));
        let kind = StatementKind::Set(Place::local(local), value);
        let at = self.start.unwrap_or(0);
        self.entry.push(Statement { kind, at });
        self.flags.insert(local);
        local
    }

    /// A copy of a value, with everything that it owns.
    fn cloned(&mut self, spot: Spot, ty: &Ty) -> Typed {
        if self.world().is_copied(ty) {
            return self.take(spot);
        }
        let method = self.world().std_method("Clonable", "clone");
        let method = method.expect("the standard library has it");
        let (callee, this) = self.builder.callee(ty, &method, &[], false);
        let value = self.lend(spot, false);
        let value = self.convert(value, &self.world().lent(&this, false));
        self.end_call(callee, vec![value.operand], Type::Value(ty.clone()), None)
    }

    fn new_block(&mut self) -> BlockId {
        self.blocks.push((Vec::new(), None));
        self.ends_at.push(0);
        BlockId(self.blocks.len() - 1)
    }

    /// Ends the current block. What follows never runs, until another block starts.
    fn end(&mut self, end: End) {
        self.blocks[self.current.0].1 = Some(end);
        self.ends_at[self.current.0] = self.at;
        self.current = self.new_block();
    }

    fn goto(&mut self, block: BlockId) {
        self.end(End::Goto(block));
    }

    /// Goes to a new block, which becomes the current one.
    fn branch(&mut self, condition: Operand) -> (BlockId, BlockId) {
        let (then, otherwise) = (self.new_block(), self.new_block());
        self.end(End::If(condition, then, otherwise));
        (then, otherwise)
    }
}
