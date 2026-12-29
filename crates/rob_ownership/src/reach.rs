//! The cells and the locks that a piece of code can use, directly or through the functions that it
//! calls, and the values of the program that it reads.

use std::collections::{HashMap, HashSet};

use rob_ast::{
    Arg, BinOp, Block, Class, Decl, DeclKind, Expr, ExprKind, File, Function, Mode, Name, StmtKind,
    StrPart, Type, TypeKind, UnaryOp,
};
use rob_resolve::{Resolved, Target};
use rob_span::Span;
use rob_types::{read_type, Checked, Dispatch, Ty};

/// The methods that the standard library, or an operator, can call on a value.
const IMPLICIT: [&str; 5] = ["clone", "equals", "hash", "compareTo", "toString"];

/// A `Cell` or a `Mutex`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Content {
    pub ty: Ty,
    pub is_lock: bool,
}

impl Content {
    /// Whether `other` cannot be used while this one is lent. A thread has one lock at a time: it
    /// never waits for itself, nor for a thread that waits for it.
    pub(crate) fn excludes(&self, other: &Self) -> bool {
        self.is_lock == other.is_lock && (self.is_lock || overlap(&self.ty, &other.ty))
    }
}

/// The use of a cell or of a lock by some code.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellUse {
    pub content: Content,
    /// The function that uses it, if it is another one.
    pub by: Option<String>,
}

/// What some code can do.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Reach {
    pub cells: Vec<CellUse>,
    /// The constants and the static fields, by the position of their name, and the function that
    /// uses them if it is another one.
    pub globals: Vec<(Span, Option<String>)>,
    /// It calls a lambda that it receives as an argument.
    pub calls_param: bool,
    /// It runs code that cannot be followed.
    pub is_unknown: bool,
}

/// The lambda given to a call, if it can be one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Given {
    /// Without a lambda, or with one written in the call.
    Known,
    /// A parameter of the function that calls.
    Param,
    Unknown,
}

struct Call {
    /// The position of the name of each function that can run.
    targets: Vec<Span>,
    given: Given,
}

/// What some code does itself, and what it calls.
#[derive(Default)]
struct Direct {
    reach: Reach,
    calls: Vec<Call>,
    /// The code is in a lambda that owns what it uses from outside.
    is_in_move: bool,
}

pub(crate) enum CellMethod {
    Get,
    Set,
    /// With or without a condition.
    GetMut,
    WaitFor,
}

/// Whether two cells can have the same content. The type of `T` is not known.
fn overlap(a: &Ty, b: &Ty) -> bool {
    let all =
        |a: &[Ty], b: &[Ty]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| overlap(a, b));
    match (a, b) {
        (Ty::Param { .. } | Ty::Unknown, _) | (_, Ty::Param { .. } | Ty::Unknown) => true,
        (Ty::Function { .. }, Ty::Function { .. }) => true,
        (
            Ty::Named {
                decl: d1, args: a1, ..
            },
            Ty::Named {
                decl: d2, args: a2, ..
            },
        ) => d1 == d2 && all(a1, a2),
        (Ty::Tuple(a), Ty::Tuple(b)) => all(a, b),
        (Ty::Option(a), Ty::Option(b))
        | (Ty::Shared(a), Ty::Shared(b))
        | (Ty::Weak(a), Ty::Weak(b)) => overlap(a, b),
        _ => a == b,
    }
}

/// Whether the methods of `ty` can be written in the program.
fn has_own_code(ty: &Ty) -> bool {
    match ty {
        Ty::Prim(_) | Ty::Size(_) => false,
        Ty::Named { decl, args, .. } => {
            !matches!(decl, Target::Std { .. }) || args.iter().any(has_own_code)
        }
        Ty::Tuple(items) => items.iter().any(has_own_code),
        Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => has_own_code(inner),
        Ty::Param { .. } | Ty::Function { .. } | Ty::Unknown => true,
    }
}

/// Whether the methods of `ty` are all written in the standard library.
fn is_std_class(ty: &Ty) -> bool {
    match ty {
        Ty::Prim(_) => true,
        Ty::Named {
            decl: Target::Std { file, span },
            ..
        } => {
            let mut declarations = rob_std::files()[*file].file.declarations.iter();
            !declarations.any(
                |decl| matches!(&decl.kind, DeclKind::Interface(item) if item.name.span == *span),
            )
        }
        _ => false,
    }
}

pub(crate) fn has_lambda(ty: &Ty) -> bool {
    match ty {
        Ty::Function { .. } | Ty::Unknown => true,
        Ty::Option(inner) => has_lambda(inner),
        Ty::Tuple(items) => items.iter().any(has_lambda),
        _ => false,
    }
}

/// The value behind its handles.
fn opened(ty: &Ty) -> &Ty {
    match ty {
        Ty::Shared(inner) | Ty::Option(inner) => opened(inner),
        _ => ty,
    }
}

fn is_task(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, decl: Target::Std { .. }, .. } if name == "Task")
}

/// Whether a method of the standard library keeps what it receives, and destroys nothing.
fn is_keeping(object: &Ty, method: &str) -> bool {
    let is_list = matches!(object, Ty::Named { name, .. } if matches!(&name[..], "List" | "Queue"));
    is_list && method != "clear"
}

fn is_type(decl: &Target) -> bool {
    matches!(decl, Target::Type(_))
}

fn is_weak(ty: &Ty) -> bool {
    match ty {
        Ty::Option(inner) => is_weak(inner),
        _ => matches!(ty, Ty::Weak(_)),
    }
}

/// The types that some values contain.
#[derive(Default)]
struct Inside {
    /// Those of the program, whose fields are read.
    seen: HashSet<Span>,
    /// With those that can have their methods.
    all: HashSet<Span>,
    /// Whether one of them is not known: it can be any type.
    is_unknown: bool,
    /// Whether one of the values is a task. A value whose type is not known does not count: any lambda
    /// would.
    has_task: bool,
}

pub(crate) struct Program<'a> {
    pub resolved: &'a Resolved,
    pub checked: &'a Checked,
    /// By the position of their name. A class without a constructor is the one that it gets.
    code: HashMap<Span, Reach>,
    by_name: HashMap<&'a str, Vec<&'a Function>>,
    with_body: HashSet<Span>,
    /// The type that declares each method, and the name of the method.
    owners: HashMap<Span, (Span, &'a str)>,
    /// The classes and the interfaces of the program that each type extends.
    supertypes: HashMap<Span, Vec<Span>>,
    /// The types whose code can run when a method of this one is called: those that extend it, and
    /// those that they extend, because a class can receive the method from another one.
    families: HashMap<Span, HashSet<Span>>,
    /// The types of the fields of each type, and of the values of its variants.
    contents: HashMap<Span, Vec<Ty>>,
    /// The functions that run when an object is destroyed.
    ends: Vec<Span>,
    /// Whether the program has tasks: the end of a task waits for its thread.
    has_tasks: bool,
    /// The parameters of every function.
    params: HashSet<Span>,
    /// The fields of each type, by its position and their name.
    fields: HashMap<(Span, &'a str), Span>,
}

impl<'a> Program<'a> {
    pub(crate) fn new(file: &'a File, resolved: &'a Resolved, checked: &'a Checked) -> Self {
        let mut program = Self {
            resolved,
            checked,
            code: HashMap::new(),
            by_name: HashMap::new(),
            with_body: HashSet::new(),
            owners: HashMap::new(),
            supertypes: HashMap::new(),
            families: HashMap::new(),
            contents: HashMap::new(),
            ends: Vec::new(),
            has_tasks: checked.types.values().any(is_task),
            params: HashSet::new(),
            fields: HashMap::new(),
        };
        let mut functions = Vec::new();
        let mut classes = Vec::new();
        for decl in &file.declarations {
            program.add_type(decl);
            match &decl.kind {
                DeclKind::Function(function) => functions.push(function),
                DeclKind::Class(class) => {
                    classes.push(class);
                    functions.extend(methods(&class.members));
                    let own = class
                        .constructors()
                        .flat_map(|(_, function)| &function.params);
                    program.params.extend(own.map(|param| param.name.span));
                }
                DeclKind::Interface(item) => functions.extend(methods(&item.members)),
                DeclKind::Enum(item) => functions.extend(methods(&item.members)),
                _ => {}
            }
        }
        for ty in program.supertypes.keys() {
            let all = program.with_supertypes(*ty);
            for other in &all {
                program.families.entry(*other).or_default().extend(&all);
            }
        }
        for function in &functions {
            let named = program.by_name.entry(&function.name.text).or_default();
            named.push(function);
            if function.body.is_some() {
                program.with_body.insert(function.name.span);
            }
            let params = function.params.iter().map(|param| param.name.span);
            program.params.extend(params);
        }

        if !checked.droppable.is_empty() {
            let named = program.by_name.get("drop").into_iter().flatten();
            let ends = named.filter(|f| f.params.is_empty() && f.receiver == Mode::Mut);
            program.ends = ends.map(|f| f.name.span).collect();
        }

        let mut direct: Vec<(&Name, Direct)> = Vec::new();
        for function in functions {
            let mut found = Direct::default();
            for param in &function.params {
                program.all(param.default.as_ref(), &mut found);
            }
            if let Some(body) = &function.body {
                program.block(body, &mut found);
            }
            // Without a body and outside of a type, it is `native`: C calls the lambdas that it receives.
            let is_method = program.owners.contains_key(&function.name.span);
            found.reach.calls_param |= function.body.is_none() && !is_method;
            // Others can run while it waits.
            direct.push((&function.name, found));
        }
        for class in classes {
            for (_, function) in class.constructors() {
                direct.push((&function.name, program.constructor(class, Some(function))));
            }
            if class.constructors().next().is_none() {
                direct.push((&class.name, program.constructor(class, None)));
            }
        }
        program.follow(&direct);
        program
    }

    fn add_type(&mut self, decl: &'a Decl) {
        let (owner, members, supertypes) = match &decl.kind {
            DeclKind::Class(item) => {
                let types = item.supertypes.iter();
                (&item.name, &item.members, types.collect())
            }
            DeclKind::Interface(item) => {
                (&item.name, &item.members, item.supertypes.iter().collect())
            }
            DeclKind::Enum(item) => (&item.name, &item.members, item.supertypes.iter().collect()),
            _ => return,
        };
        let supertypes: Vec<&Type> = supertypes;
        let supertypes = supertypes.into_iter().filter_map(|ty| self.declared(ty));
        self.supertypes.insert(owner.span, supertypes.collect());
        for function in methods(members) {
            self.owners
                .insert(function.name.span, (owner.span, &function.name.text));
        }
        let types = &self.checked.types;
        let mut contents: Vec<Ty> = Vec::new();
        match &decl.kind {
            DeclKind::Class(item) => {
                let params = item.constructor.iter().flatten();
                contents.extend(params.filter_map(|param| types.get(&param.name.span).cloned()));
            }
            DeclKind::Enum(item) => {
                let fields = item.variants.iter().flat_map(|variant| &variant.fields);
                contents.extend(fields.map(|(_, ty)| read_type(ty, self.resolved, None)));
            }
            _ => {}
        }
        for member in members {
            if let DeclKind::Field(field) = &member.kind {
                contents.extend(types.get(&field.name.span).cloned());
                let name = &field.name;
                self.fields.insert((owner.span, &name.text), name.span);
            }
        }
        self.contents.insert(owner.span, contents);
    }

    /// What runs when a value of this type is destroyed.
    fn end(&self, ty: &Ty, found: &mut Direct) {
        if !self.has_ends() {
            return;
        }
        let mut inside = Inside::default();
        self.add_inside(ty, true, false, &mut inside);
        if inside.has_task {
            self.wait(found);
        }
        // In the order of the source, because the first one that uses a cell is the one reported.
        let ends = self.ends.iter().copied();
        let targets: Vec<Span> = ends.filter(|name| self.is_in(name, &inside)).collect();
        if !targets.is_empty() {
            let given = Given::Known;
            found.calls.push(Call { targets, given });
        }
    }

    /// Whether this method belongs to one of the types.
    fn is_in(&self, method: &Span, inside: &Inside) -> bool {
        let owner = self.owners.get(method);
        owner.is_some_and(|(owner, _)| inside.is_unknown || inside.all.contains(owner))
    }

    /// `is_end`: only what is destroyed with the value. `is_part`: a parameter `T` is an argument of the
    /// type around, which is already read.
    fn add_inside(&self, ty: &Ty, is_end: bool, is_part: bool, found: &mut Inside) {
        match ty {
            Ty::Prim(_) | Ty::Size(_) => {}
            Ty::Weak(_) if is_end => {}
            Ty::Param { .. } if is_part => {}
            Ty::Tuple(items) => {
                for item in items {
                    self.add_inside(item, is_end, is_part, found);
                }
            }
            Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => {
                self.add_inside(inner, is_end, is_part, found);
            }
            // The standard library reads what it gives to a lambda, and what it receives from it.
            Ty::Function { params, result, .. } if !is_end => {
                for ty in params.iter().chain([&**result]) {
                    self.add_inside(ty, is_end, is_part, found);
                }
            }
            Ty::Named { decl, args, .. } if is_std_class(ty) || is_type(decl) => {
                found.has_task |= is_task(ty);
                for arg in args {
                    self.add_inside(arg, is_end, is_part, found);
                }
                if let Target::Type(name) = decl {
                    self.add_class(*name, is_end, found);
                }
            }
            // Its class is not known.
            _ => found.is_unknown = true,
        }
    }

    fn add_class(&self, class: Span, is_end: bool, found: &mut Inside) {
        if !found.seen.insert(class) {
            return;
        }
        // It can be an object of a subclass, whose `T` is not known here.
        for other in self.families.get(&class).into_iter().flatten() {
            found.all.insert(*other);
            let is_part = self.with_supertypes(class).contains(other);
            for ty in self.contents.get(other).into_iter().flatten() {
                self.add_inside(ty, is_end, is_part, found);
            }
        }
    }

    /// Whether something can run when a value is destroyed.
    fn has_ends(&self) -> bool {
        self.has_tasks || !self.ends.is_empty()
    }

    /// The type of a new value, which its statement destroys if nobody keeps it.
    pub(crate) fn made(&self, expr: &Expr) -> Option<&Ty> {
        if !self.has_ends() {
            return None;
        }
        let is_made = match &expr.kind {
            ExprKind::Call { callee, .. } => {
                let name = match &callee.kind {
                    ExprKind::Member { name, .. } => name.span,
                    _ => callee.span,
                };
                let passing = self.checked.calls.get(&name);
                !passing.is_some_and(|passing| passing.lends)
            }
            ExprKind::Tuple(_)
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::Block(_)
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. } => true,
            // The others own nothing.
            ExprKind::Lambda {
                captures_by_move, ..
            } => *captures_by_move,
            _ => false,
        };
        is_made.then(|| self.ty(expr))
    }

    /// What runs when values of these types are destroyed.
    pub(crate) fn of_end(&self, ty: &Ty) -> Reach {
        let mut found = Direct::default();
        self.end(ty, &mut found);
        self.close(&found)
    }

    /// The type of the program that is written here.
    fn declared(&self, ty: &Type) -> Option<Span> {
        let TypeKind::Named { path, .. } = &ty.kind else {
            return None;
        };
        match self.resolved.targets.get(&path.last()?.span) {
            Some(Target::Type(name)) => Some(*name),
            _ => None,
        }
    }

    /// The type, and all those that it extends.
    fn with_supertypes(&self, ty: Span) -> HashSet<Span> {
        let mut all = HashSet::new();
        let mut next = vec![ty];
        while let Some(ty) = next.pop() {
            if all.insert(ty) {
                next.extend(self.supertypes.get(&ty).into_iter().flatten());
            }
        }
        all
    }

    /// Adds what the functions that are called can do, until nothing changes.
    fn follow(&mut self, direct: &[(&Name, Direct)]) {
        for (name, found) in direct {
            let mut reach = found.reach.clone();
            for cell in &mut reach.cells {
                cell.by = Some(name.text.clone());
            }
            for (_, by) in &mut reach.globals {
                *by = Some(name.text.clone());
            }
            self.code.insert(name.span, reach);
        }
        let mut has_changed = true;
        while has_changed {
            has_changed = false;
            for (name, found) in direct {
                let mut reach = self.code[&name.span].clone();
                self.add_calls(found, &mut reach);
                if reach != self.code[&name.span] {
                    self.code.insert(name.span, reach);
                    has_changed = true;
                }
            }
        }
    }

    fn add_calls(&self, found: &Direct, reach: &mut Reach) {
        for call in &found.calls {
            for other in call.targets.iter().filter_map(|span| self.code.get(span)) {
                for cell in &other.cells {
                    if !reach
                        .cells
                        .iter()
                        .any(|known| known.content == cell.content)
                    {
                        reach.cells.push(cell.clone());
                    }
                }
                for global in &other.globals {
                    if !reach.globals.iter().any(|(known, _)| *known == global.0) {
                        reach.globals.push(global.clone());
                    }
                }
                reach.is_unknown |= other.is_unknown;
                if other.calls_param {
                    reach.calls_param |= call.given == Given::Param;
                    reach.is_unknown |= call.given == Given::Unknown;
                }
            }
        }
    }

    fn constructor(&self, class: &Class, written: Option<&Function>) -> Direct {
        let mut found = Direct::default();
        for param in class.header() {
            self.all(param.default.as_ref(), &mut found);
        }
        let first = written.and_then(Function::first_call);
        if let Some(function) = written {
            for param in &function.params {
                self.all(param.default.as_ref(), &mut found);
            }
            if let Some(body) = &function.body {
                self.block(body, &mut found);
            }
        }
        if first.is_none() {
            // The constructor of the base class, without arguments.
            for supertype in &class.supertypes {
                let passing = self.checked.calls.get(&supertype.span);
                let target = passing.and_then(|passing| passing.function?.declaration());
                found.calls.push(Call {
                    targets: target.into_iter().collect(),
                    given: Given::Known,
                });
            }
        }
        if first.is_some_and(|first| first.is_this()) {
            return found;
        }
        for member in &class.members {
            if let DeclKind::Field(field) = &member.kind {
                self.all(field.value.as_ref(), &mut found);
            }
        }
        found
    }

    // What runs at one point

    /// What the call `expr` runs, after its arguments. Not for the methods of `Cell`.
    pub(crate) fn of_call(&self, callee: &Expr, args: &[Arg]) -> Reach {
        let mut found = Direct::default();
        self.call(callee, args, &mut found);
        // The callee can run the lambdas that are written here. Another one is not known.
        for arg in args {
            if let ExprKind::Lambda { body, .. } = &arg.value.kind {
                self.expr(body, &mut found);
            }
        }
        let mut reach = self.close(&found);
        reach.is_unknown |= reach.calls_param;
        reach
    }

    /// What the code of a lambda runs.
    pub(crate) fn of_code(&self, code: &Expr) -> Reach {
        let mut found = Direct::default();
        match &code.kind {
            ExprKind::Lambda { .. } => self.expr(code, &mut found),
            _ => found.reach.is_unknown = true,
        }
        let mut reach = self.close(&found);
        reach.is_unknown |= reach.calls_param;
        reach
    }

    /// What the body of a parallel loop runs.
    pub(crate) fn of_block(&self, block: &Block) -> Reach {
        let mut found = Direct::default();
        self.block(block, &mut found);
        self.close(&found)
    }

    /// What a loop runs to find each element, if it does not call a function that yields.
    pub(crate) fn of_loop(&self, iterable: &Expr) -> Reach {
        let mut found = Direct::default();
        self.each(iterable, &mut found);
        self.close(&found)
    }

    /// What an operator, or the standard library, runs on values of these types.
    pub(crate) fn of_types(&self, types: &[&Ty]) -> Reach {
        let mut found = Direct::default();
        self.implicit(types, &mut found);
        self.close(&found)
    }

    fn close(&self, found: &Direct) -> Reach {
        let mut reach = found.reach.clone();
        self.add_calls(found, &mut reach);
        reach
    }

    pub(crate) fn ty(&self, expr: &Expr) -> &Ty {
        self.checked.types.get(&expr.span).unwrap_or(&Ty::Unknown)
    }

    /// The methods of `Cell` and of `Mutex`, with their content.
    pub(crate) fn cell_method(&self, callee: &Expr) -> Option<(CellMethod, Content)> {
        let ExprKind::Member { object, name, .. } = &callee.kind else {
            return None;
        };
        let Ty::Named {
            name: class,
            decl: Target::Std { .. },
            args,
        } = opened(self.ty(object))
        else {
            return None;
        };
        let method = match &name.text[..] {
            "get" => CellMethod::Get,
            "set" => CellMethod::Set,
            "getMut" | "getMutWhen" => CellMethod::GetMut,
            "waitFor" => CellMethod::WaitFor,
            _ => return None,
        };
        let is_lock = match &class[..] {
            "Cell" => false,
            "Mutex" => true,
            _ => return None,
        };
        let ty = args.first()?.clone();
        Some((method, Content { ty, is_lock }))
    }

    // Reading the code

    fn implicit(&self, types: &[&Ty], found: &mut Direct) {
        if !types.iter().any(|ty| has_own_code(ty)) {
            return;
        }
        let mut inside = Inside::default();
        for ty in types {
            self.add_inside(ty, false, false, &mut inside);
        }
        let functions = IMPLICIT.iter().filter_map(|name| self.by_name.get(name));
        let names = functions.flatten().map(|function| function.name.span);
        found.calls.push(Call {
            targets: names.filter(|name| self.is_in(name, &inside)).collect(),
            given: Given::Known,
        });
    }

    /// A loop on an object of the program calls its method `each`.
    fn each(&self, iterable: &Expr, found: &mut Direct) {
        if is_std_class(opened(self.ty(iterable))) {
            return;
        }
        let functions = self.by_name.get("each").into_iter().flatten();
        found.calls.push(Call {
            targets: functions.map(|f| f.name.span).collect(),
            given: Given::Known,
        });
    }

    /// What the callee can do with the lambdas that it receives.
    fn given(&self, args: &[Arg]) -> Given {
        let mut given = Given::Known;
        for arg in args {
            let is_written = matches!(arg.value.kind, ExprKind::Lambda { .. });
            if is_written || !has_lambda(self.ty(&arg.value)) {
                continue;
            }
            match self.is_param(&arg.value) {
                true if given == Given::Known => given = Given::Param,
                true => {}
                false => given = Given::Unknown,
            }
        }
        given
    }

    fn is_param(&self, expr: &Expr) -> bool {
        let target = self.resolved.targets.get(&expr.span);
        matches!((&expr.kind, target), (ExprKind::Ident(_), Some(Target::Local(name)))
            if self.params.contains(name))
    }

    fn call(&self, callee: &Expr, args: &[Arg], found: &mut Direct) {
        let span = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        self.end_args(callee, span, args, found);
        let Some(passing) = self.checked.calls.get(&span) else {
            // A variant, or a type of the standard library.
            if matches!(self.ty(callee), Ty::Function { .. }) {
                found.reach.is_unknown = true;
            }
            return;
        };
        let given = self.given(args);
        let object = match &callee.kind {
            ExprKind::Member { object, .. } => Some(self.ty(object)),
            _ => None,
        };
        let by_name = |found: &mut Direct| {
            let name = match &callee.kind {
                ExprKind::Member { name, .. } => &name.text,
                ExprKind::Ident(name) => name,
                _ => return,
            };
            let functions = self.by_name.get(&name[..]).into_iter().flatten();
            found.calls.push(Call {
                targets: functions.map(|f| f.name.span).collect(),
                given,
            });
        };
        match passing.function {
            // The value of a variable or of a field.
            None => match self.is_param(callee) {
                true => found.reach.calls_param = true,
                false => found.reach.is_unknown = true,
            },
            // `get` only counts one more owner.
            Some(Target::Std { .. }) if object.is_some_and(is_weak) => {}
            Some(Target::Std { .. }) => {
                if self.is_thread(callee) {
                    self.wait(found);
                }
                // An interface can be implemented here.
                if object.is_some_and(|ty| !is_std_class(opened(ty))) {
                    by_name(found);
                }
                // It calls the lambdas that it receives.
                found.reach.calls_param |= given == Given::Param;
                found.reach.is_unknown |= given == Given::Unknown;
                let args = args.iter().map(|arg| self.ty(&arg.value));
                let types: Vec<&Ty> = args.chain(object).collect();
                self.implicit(&types, found);
            }
            Some(Target::External) => found.reach.is_unknown = true,
            Some(Target::Type(name)) => found.calls.push(Call {
                targets: vec![name],
                given,
            }),
            Some(Target::Method(name) | Target::Function(name)) => {
                let is_virtual = self.checked.dispatch.get(&span) == Some(&Dispatch::Virtual);
                if is_virtual || !self.with_body.contains(&name) {
                    self.overrides(name, given, found);
                }
                found.calls.push(Call {
                    targets: vec![name],
                    given,
                });
            }
            Some(_) => {}
        }
    }

    /// The function destroys what it receives with `move`. A method of the standard library can
    /// also destroy a part of the object that it changes.
    fn end_args(&self, callee: &Expr, name: Span, args: &[Arg], found: &mut Direct) {
        let Some(passing) = self.checked.calls.get(&name) else {
            return;
        };
        let is_std = matches!(passing.function, Some(Target::Std { .. }));
        let is_keeping = match &callee.kind {
            ExprKind::Member { object, name, .. } => {
                is_std && is_keeping(opened(self.ty(object)), &name.text)
            }
            _ => false,
        };
        // A new object keeps what it receives, such as `Some(x)` or `List.of(x)`.
        let is_new = match passing.function {
            Some(Target::Type(_) | Target::Variant(_)) => true,
            _ => is_std && passing.receiver.is_none(),
        };
        let is_kept = is_new || is_keeping;
        for (arg, mode) in args.iter().zip(&passing.args) {
            if *mode == Mode::Move && !is_kept {
                self.end(self.ty(&arg.value), found);
            }
        }
        if let ExprKind::Member { object, .. } = &callee.kind {
            match passing.receiver {
                Some(Mode::Move) => self.end(self.ty(object), found),
                Some(Mode::Mut) if is_std && !is_keeping => self.end(self.ty(object), found),
                _ => {}
            }
        }
    }

    /// The methods that can run in place of this one.
    fn overrides(&self, method: Span, given: Given, found: &mut Direct) {
        let Some((owner, name)) = self.owners.get(&method) else {
            return;
        };
        let can_run = |name: &Span| {
            let family = self.families.get(owner);
            let other = self.owners.get(name);
            family.is_some_and(|family| other.is_some_and(|(ty, _)| family.contains(ty)))
        };
        let functions = self.by_name.get(name).into_iter().flatten();
        let targets = functions.map(|f| f.name.span).filter(can_run);
        found.calls.push(Call {
            targets: targets.collect(),
            given,
        });
    }

    /// Another thread can need the lock: `join` waits for it, and so do `await` and the end of a
    /// task.
    fn wait(&self, found: &mut Direct) {
        let ty = Ty::Unknown;
        let content = Content { ty, is_lock: true };
        found.reach.cells.push(CellUse { content, by: None });
    }

    /// What `await` runs, if it is in front of a task.
    pub(crate) fn of_wait(&self) -> Reach {
        let mut found = Direct::default();
        self.wait(&mut found);
        self.close(&found)
    }

    /// Whether this is the call of an `async` function.
    pub(crate) fn is_async_call(&self, expr: &Expr) -> bool {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return false;
        };
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        let passing = self.checked.calls.get(&name);
        passing.is_some_and(|passing| passing.is_async)
    }

    /// Whether `spawn` or `join` is called.
    fn is_thread(&self, callee: &Expr) -> bool {
        match &callee.kind {
            ExprKind::Member { object, name, .. } => {
                is_task(self.ty(object)) && name.text == "join"
            }
            _ => self.is_spawn(callee),
        }
    }

    pub(crate) fn is_spawn(&self, callee: &Expr) -> bool {
        let target = self.resolved.targets.get(&callee.span);
        let is_std = matches!(target, Some(Target::Std { .. }));
        is_std && matches!(&callee.kind, ExprKind::Ident(name) if name == "spawn")
    }

    /// The constant or the field that an expression reads.
    fn global(&self, expr: &Expr) -> Option<Span> {
        let target = |expr: &Expr| self.resolved.targets.get(&expr.span);
        match &expr.kind {
            ExprKind::Ident(_) => match target(expr) {
                Some(Target::Constant(name) | Target::Field(name)) => Some(*name),
                _ => None,
            },
            ExprKind::Member { object, name, .. } => match target(object) {
                Some(Target::Type(owner)) => self.fields.get(&(*owner, &name.text[..])).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    fn all<'e>(&self, exprs: impl IntoIterator<Item = &'e Expr>, found: &mut Direct) {
        exprs.into_iter().for_each(|expr| self.expr(expr, found));
    }

    fn block(&self, block: &Block, found: &mut Direct) {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let { name, value, .. } => {
                    self.all(value.as_ref(), found);
                    let is_lambda = |value: &Expr| matches!(value.kind, ExprKind::Lambda { .. });
                    if !value.as_ref().is_some_and(is_lambda) {
                        self.end_name(name.span, found);
                    }
                }
                StmtKind::Expr(expr) => self.expr(expr, found),
                StmtKind::While { condition, body } => {
                    self.expr(condition, found);
                    self.block(body, found);
                }
                StmtKind::For {
                    mode,
                    iterable,
                    body,
                    ..
                } => {
                    self.expr(iterable, found);
                    if *mode == Mode::Move {
                        self.end(self.ty(iterable), found);
                    }
                    self.each(iterable, found);
                    self.block(body, found);
                }
                StmtKind::Try {
                    body,
                    catches,
                    finally,
                } => {
                    self.block(body, found);
                    for catch in catches {
                        self.end_name(catch.name.span, found);
                        self.block(&catch.body, found);
                    }
                    finally.iter().for_each(|block| self.block(block, found));
                }
            }
        }
        self.all(block.value.as_deref(), found);
    }

    /// The variable is destroyed at the end of its block.
    fn end_name(&self, name: Span, found: &mut Direct) {
        if let Some(ty) = self.checked.types.get(&name) {
            self.end(ty, found);
        }
    }

    /// The body of a lambda counts too: it can run at any time.
    fn expr(&self, expr: &Expr, found: &mut Direct) {
        let is_lambda = matches!(expr.kind, ExprKind::Lambda { .. });
        // What a lambda owns is read with its code.
        if let Some(ty) = self.made(expr).filter(|_| !is_lambda) {
            self.end(ty, found);
        }
        if found.is_in_move && matches!(expr.kind, ExprKind::Ident(_) | ExprKind::This) {
            self.end(self.ty(expr), found);
        }
        if let Some(name) = self.global(expr) {
            if self.checked.of_one_thread.contains_key(&name) {
                found.reach.globals.push((name, None));
            }
        }
        match &expr.kind {
            ExprKind::Literal(_)
            | ExprKind::Ident(_)
            | ExprKind::This
            | ExprKind::Super
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Error => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        self.expr(value, found);
                        self.implicit(&[self.ty(value)], found);
                    }
                }
            }
            ExprKind::Unary { op, operand } => {
                self.expr(operand, found);
                if *op == UnaryOp::Await && !self.is_async_call(operand) {
                    self.wait(found);
                }
            }
            ExprKind::Binary { op, left, right } => {
                self.all([&**left, &**right], found);
                if !matches!(op, BinOp::Elvis | BinOp::And | BinOp::Or) {
                    self.implicit(&[self.ty(left), self.ty(right)], found);
                }
            }
            ExprKind::Assign { target, value, .. } => {
                self.all([&**target, &**value], found);
                self.end(self.ty(target), found);
            }
            ExprKind::Lambda {
                captures_by_move,
                body,
                ..
            } => {
                let before = found.is_in_move;
                found.is_in_move |= captures_by_move;
                self.expr(body, found);
                found.is_in_move = before;
            }
            ExprKind::Is { value, .. }
            | ExprKind::Cast { value, .. }
            | ExprKind::Weak(value)
            | ExprKind::Throw(value)
            | ExprKind::Yield { value, .. }
            | ExprKind::TupleIndex { tuple: value, .. }
            | ExprKind::Member { object: value, .. } => self.expr(value, found),
            ExprKind::Return(value) => self.all(value.as_deref(), found),
            ExprKind::Tuple(items) => self.all(items, found),
            ExprKind::Call { callee, args, .. } => {
                self.expr(callee, found);
                self.all(args.iter().map(|arg| &arg.value), found);
                if let Some((method, content)) = self.cell_method(callee) {
                    if let CellMethod::Get = method {
                        self.implicit(&[&content.ty], found);
                    }
                    if let CellMethod::Set = method {
                        self.end(&content.ty, found);
                    }
                    let given = self.given(args);
                    found.reach.calls_param |= given == Given::Param;
                    found.reach.is_unknown |= given == Given::Unknown;
                    found.reach.cells.push(CellUse { content, by: None });
                    return;
                }
                self.call(callee, args, found);
            }
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => {
                self.expr(condition, found);
                self.block(then, found);
                self.all(otherwise.as_deref(), found);
            }
            ExprKind::Match { subject, arms, .. } => {
                self.expr(subject, found);
                for arm in arms {
                    self.all(arm.guard.as_ref(), found);
                    self.expr(&arm.body, found);
                }
            }
            ExprKind::Block(block) => self.block(block, found),
        }
    }
}

fn methods(members: &[Decl]) -> impl Iterator<Item = &Function> {
    members.iter().filter_map(|member| match &member.kind {
        DeclKind::Function(function) => Some(function),
        _ => None,
    })
}
