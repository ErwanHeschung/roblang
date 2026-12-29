//! Type checking.
//!
//! `docs/type-system.md` describes the rules. This stage covers primitives, operators,
//! control flow, calls, members and generics. What it does not know yet, such as the result of
//! `await`, has the type [`Ty::Unknown`] and is not reported.

mod call;
mod change;
mod exhaustive;
mod expr;
mod flow;
mod foreign;
mod generic;
mod hole;
mod inherit;
mod instance;
mod member;
mod native;
mod operator;
mod pattern;
mod relation;
mod spelling;
mod statement;
mod thread;
mod throws;
mod ty;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rob_ast::{
    Arg, Class, Decl, DeclKind, Expr, ExprKind, File, Function, Mode, ModifierKind, Type, TypeKind,
    TypeParam,
};
use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_resolve::{Resolved, Target};
use rob_span::Span;

use flow::{join, Facts};
use generic::Bound;

pub use hole::{Hole, Member, MemberKind, Shape};
pub use instance::Instance;
pub use ty::{Prim, Ty};

/// The result of type checking.
#[derive(Debug)]
pub struct Checked {
    /// The type of each expression and of each declared name, by its position.
    pub types: BTreeMap<Span, Ty>,
    /// What the names refer to that need a type to be found: a member, the overload of a call, a
    /// named argument. By the position of the name.
    pub members: BTreeMap<Span, Target>,
    /// What can be written where the name is `HOLE`.
    pub hole: Hole,
    /// How each method is called, by the position of its name in the call.
    pub dispatch: BTreeMap<Span, Dispatch>,
    /// The type arguments of each generic call, by the position of its name.
    pub generic_calls: BTreeMap<Span, GenericCall>,
    /// How each call takes its arguments, by the position of the name that is called, or of the
    /// whole expression if it has no name.
    pub calls: BTreeMap<Span, Passing>,
    /// The expressions and the names whose value is copied when it is given to someone else:
    /// those of a `Copy` type, and the handles of `shared` objects.
    pub copied: BTreeSet<Span>,
    /// The expressions and the names whose value has a `clone` method, and is not copied.
    pub clonable: BTreeSet<Span>,
    /// The expressions and patterns that read the object behind a `shared` handle, not the
    /// handle. Without those whose object is copied.
    pub opened: BTreeSet<Span>,
    /// The patterns that open a `data class`, and the field that each of their parts reads.
    pub class_patterns: BTreeMap<Span, Vec<String>>,
    /// The names of the classes that are `Droppable`.
    pub droppable: BTreeSet<Span>,
    /// The expressions that read a field declared without `mut`, with the position of its name if
    /// it is in this file.
    pub fixed_fields: BTreeMap<Span, Option<Span>>,
    /// The names of the variables and of the fields of an object that are declared without `mut`.
    /// Adding it there changes nothing else.
    pub without_mut: BTreeSet<Span>,
    /// What the functions that return a view can lend, by the position of their name.
    pub lenders: BTreeMap<Span, Lenders>,
    /// The constants and the static fields that only one thread can use, by the position of their
    /// name: why, and what to do.
    pub of_one_thread: BTreeMap<Span, (String, String)>,
    /// The errors that tasks can throw, by the position of the lambda given to `spawn`. The body
    /// of this lambda is the call that throws.
    pub task_errors: BTreeMap<Span, Ty>,
    /// The versions to generate. Empty if there are errors.
    pub instances: Vec<Instance>,
    /// In source order.
    pub errors: Vec<Diagnostic>,
}

/// What a function can lend with the view that it returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lenders {
    pub this: bool,
    /// The indexes of the parameters.
    pub params: Vec<usize>,
}

/// How a call takes its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passing {
    /// The function, the method, the type or the variant. `None` for the value of a variable or of
    /// a field.
    pub target: Option<Target>,
    /// Like `target`, with the method itself if it is static.
    pub function: Option<Target>,
    /// The index of the parameter that each argument gives.
    pub params: Vec<usize>,
    /// What the parameter of each argument declares, in the order of the arguments.
    pub args: Vec<Mode>,
    /// What a method does with its object. `None` without an object.
    pub receiver: Option<Mode>,
    /// The result is a `view`.
    pub lends: bool,
    /// The result is a `mut view`.
    pub lends_changes: bool,
    /// What the `view` can come from.
    pub sources: Vec<Source>,
    /// The function gives its values one by one, to the loop that calls it.
    pub yields: bool,
    /// The function is `async`: `await` waits for the call itself, not for a task that it gives.
    pub is_async: bool,
}

impl Passing {
    /// Which arguments of `Log` give the level, if there is one, and the message. The level is read
    /// first, and the message only if it is written. `None` for the other functions.
    pub fn log(&self) -> Option<(Option<usize>, usize)> {
        let Some(Target::Std { file, .. }) = self.function else {
            return None;
        };
        let is_log =
            rob_std::files()[file].name == "log.rob" && self.args.len() == self.params.len();
        let is_log = is_log && self.function != self.target && self.receiver.is_none();
        let last = self.params.iter().max().filter(|_| is_log)?;
        let place = |param: usize| self.params.iter().position(|index| *index == param);
        Some((place(0).filter(|_| *last > 0), place(*last)?))
    }
}

/// What a `view` can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The object of the method.
    Receiver,
    /// An argument, by its position in the call.
    Arg(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericCall {
    /// The function, the method or the type that is called.
    pub function: Target,
    /// The arguments of the class, then those of the method.
    pub args: Vec<Ty>,
    /// The object, if its type is a type parameter: each version calls its own method.
    pub receiver: Option<Ty>,
}

/// How the code of a method is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// The method is known when compiling.
    Static,
    /// The method depends on the object, when running.
    Virtual,
}

/// Checks a file whose syntax and names are valid.
pub fn check(source: &str, file: &File, resolved: &Resolved) -> Checked {
    let mut checker = Checker::new(source, file, resolved);
    checker.file();
    if checker.errors.is_empty() {
        checker.check_throws();
    }
    let mut errors = checker.errors;
    let mut instances = Vec::new();
    if errors.is_empty() {
        let written = checker.written.iter().map(|(span, ty)| (*span, ty));
        let types = checker.types.iter().map(|(span, ty)| (*span, ty));
        let calls = checker.generic_calls.iter();
        let calls = calls.map(|(span, call)| (*span, call));
        match instance::instances(source, file, written.chain(types), calls) {
            Ok(found) => instances = found,
            Err(error) => errors.push(*error),
        }
    }
    errors.sort_by_key(|error| error.span);
    // The type of `yields T` is read again by each `yield each`.
    errors.dedup();
    Checked {
        types: checker.types,
        members: checker.members,
        hole: checker.hole,
        dispatch: checker.dispatch,
        generic_calls: checker.generic_calls,
        calls: checker.calls,
        copied: checker.copied,
        clonable: checker.clonable,
        opened: checker.opened,
        class_patterns: checker.class_patterns,
        droppable: checker.droppable,
        fixed_fields: checker.fixed_fields,
        without_mut: checker.without_mut,
        of_one_thread: checker.of_one_thread,
        task_errors: checker.task_errors,
        lenders: checker.lenders,
        instances,
        errors,
    }
}

/// A variable, a parameter, a field or a constant.
struct Value {
    ty: Ty,
    mutability: Mutability,
}

#[derive(Clone, Copy, PartialEq)]
enum Mutability {
    Mutable,
    /// Declared without a value, so it can receive one later.
    Uninitialized,
    Immutable,
    /// A field without `mut`, which only a constructor can set.
    Field,
    /// The object can change, but not be replaced: see `change.rs`.
    Kept,
}

/// What the code around an expression does with its value.
#[derive(Clone, Copy)]
enum Want<'t> {
    /// Uses it, whatever its type.
    Any,
    /// Ignores it.
    Discard,
    /// Needs this type.
    Type(&'t Ty),
}

/// The object that a constructor makes.
struct Building {
    /// The fields to which the constructor gives a value.
    fields: Vec<Span>,
    /// A derived class can have other fields, without a value yet.
    is_open: bool,
}

struct Checker<'a> {
    source: &'a str,
    file: &'a File,
    resolved: &'a Resolved,
    /// By the position of the name in its declaration.
    values: HashMap<Span, Value>,
    /// What is known about the values here.
    facts: Facts,
    /// The variables declared without a value.
    without_value: HashSet<Span>,
    /// The variables declared `view`.
    views: HashSet<Span>,
    /// What is true at each `break` of the current loop.
    breaks: Vec<Facts>,
    /// What is true at each `continue` of the current loop.
    continues: Vec<Facts>,
    /// Where each variable received its last value.
    last_assignment: HashMap<Span, Span>,
    /// What is true at each `return` of the current constructor.
    constructor_ends: Vec<Facts>,
    /// The type or function being checked.
    decl: Span,
    /// The result type of the current function.
    result: Ty,
    /// What `yield` gives in the current function.
    element: Ty,
    /// The current function `yields view T`.
    yields_views: bool,
    /// The call that a loop reads, if it can be one of a function that yields.
    generator: Option<Span>,
    in_constructor: bool,
    /// The object of the constructor that is read.
    building: Option<Building>,
    /// The `this` that is read next is only for one of its fields.
    reads_part: bool,
    /// The `super` or the `this` that begins the constructor that is read.
    first_call: Option<Span>,
    /// A `super(...)` or a `this(...)` is not where it can be.
    has_late_call: bool,
    /// The type of `this`, inside a type.
    this: Option<Ty>,
    /// Whether the current function is static, so without `this`.
    is_static: bool,
    /// Whether the current function is a `mut fun`.
    changes_this: bool,
    /// The positions of the calls to a `mut fun`.
    changing_calls: HashSet<Span>,
    /// The calls that need two objects of the same class.
    same_class_calls: HashSet<Span>,
    /// The bounds of the type parameters that can be used here.
    bounds: Vec<Bound>,
    /// The values that `return` gives, for the result of a lambda.
    returned: Vec<(&'a Expr, Ty)>,
    /// The generic types in the declarations.
    written: Vec<(Span, Ty)>,
    types: BTreeMap<Span, Ty>,
    members: BTreeMap<Span, Target>,
    hole: Hole,
    lenders: BTreeMap<Span, Lenders>,
    dispatch: BTreeMap<Span, Dispatch>,
    generic_calls: BTreeMap<Span, GenericCall>,
    calls: BTreeMap<Span, Passing>,
    /// The calls that can throw, and their error.
    throwing: BTreeMap<Span, Ty>,
    clonable: BTreeSet<Span>,
    copied: BTreeSet<Span>,
    opened: BTreeSet<Span>,
    droppable: BTreeSet<Span>,
    class_patterns: BTreeMap<Span, Vec<String>>,
    /// The variables that a pattern declares.
    pattern_names: BTreeSet<Span>,
    /// The interfaces of a `data class` that are being verified, against endless loops.
    implied: RefCell<Vec<(Ty, String)>>,
    fixed_fields: BTreeMap<Span, Option<Span>>,
    without_mut: BTreeSet<Span>,
    of_one_thread: BTreeMap<Span, (String, String)>,
    task_errors: BTreeMap<Span, Ty>,
    /// The bodies of the lambdas given to `spawn`.
    task_codes: HashSet<Span>,
    errors: Vec<Diagnostic>,
}

/// Where a declaration is: in the file being checked, or in a file of the standard library.
type Origin = Option<usize>;

/// Makes a target of a file of the standard library valid everywhere.
fn globalize(target: Target, origin: Origin) -> Target {
    match (origin, target.declaration()) {
        (Some(file), Some(span)) => Target::Std { file, span },
        _ => target,
    }
}

/// Reads a type written in the file `origin`, whose names are in `resolved`. `None` is the file
/// being checked, and `Some` a file of the standard library.
pub fn read_type(ty: &Type, resolved: &Resolved, origin: Option<usize>) -> Ty {
    let lower = |ty: &Type| read_type(ty, resolved, origin);
    let one = |ty: &Type| Box::new(lower(ty));
    match &ty.kind {
        TypeKind::Named { path, args } => {
            let Some(name) = path.last() else {
                return Ty::Unknown;
            };
            let Some(target) = resolved.targets.get(&name.span) else {
                return Ty::Unknown;
            };
            let decl = globalize(*target, origin);
            let mut args: Vec<Ty> = args.iter().map(lower).collect();
            // The type can have an alias here, or its package in front.
            let name = resolved.name(*target).unwrap_or(&name.text).to_owned();
            match target {
                Target::TypeParam(_) | Target::SelfType => return Ty::Param { name, decl },
                Target::External | Target::Alias(_) => return Ty::Unknown,
                _ => {}
            }
            if matches!(decl, Target::Std { .. }) {
                if let Some(prim) = Prim::ALL.iter().find(|prim| prim.name() == name) {
                    return Ty::Prim(*prim);
                }
                if name == "Option" && args.len() == 1 {
                    return Ty::Option(Box::new(args.remove(0)));
                }
                if name == "Weak" && args.len() == 1 {
                    return Ty::Weak(Box::new(args.remove(0)));
                }
                if name == "Task" && args.len() == 1 {
                    // It throws nothing.
                    args.push(Ty::NOTHING);
                }
            }
            Ty::Named { name, decl, args }
        }
        TypeKind::Function {
            params,
            result,
            throws,
        } => Ty::Function {
            modes: params.iter().map(|(mode, _)| *mode).collect(),
            params: params.iter().map(|(_, ty)| lower(ty)).collect(),
            result: one(result),
            lends: result.is_view(),
            throws: Box::new(throws.as_ref().map_or(Ty::NOTHING, |ty| lower(ty))),
        },
        TypeKind::Tuple(items) => Ty::Tuple(items.iter().map(lower).collect()),
        TypeKind::Size(size) => Ty::Size(*size),
        TypeKind::Inferred => Ty::Unknown,
        TypeKind::Optional(inner) => Ty::Option(one(inner)),
        TypeKind::Shared(inner) => match lower(inner) {
            // `shared T?` is an optional handle.
            Ty::Option(inner) => Ty::Option(Box::new(Ty::Shared(inner))),
            inner => Ty::Shared(Box::new(inner)),
        },
        TypeKind::Weak(inner) => match lower(inner) {
            Ty::Option(inner) => Ty::Option(Box::new(Ty::Weak(inner))),
            inner => Ty::Weak(Box::new(inner)),
        },
        TypeKind::View { inner, .. } => lower(inner),
    }
}

fn name_span(kind: &DeclKind) -> Option<Span> {
    Some(match kind {
        DeclKind::Class(item) => item.name.span,
        DeclKind::Interface(item) => item.name.span,
        DeclKind::Enum(item) => item.name.span,
        DeclKind::Function(item) => item.name.span,
        DeclKind::Field(item) => item.name.span,
        DeclKind::Alias(item) => item.name.span,
        DeclKind::Constructor(item) => item.name.span,
    })
}

impl<'a> Checker<'a> {
    fn new(source: &'a str, file: &'a File, resolved: &'a Resolved) -> Self {
        Self {
            source,
            file,
            resolved,
            values: HashMap::new(),
            facts: Facts::default(),
            without_value: HashSet::new(),
            views: HashSet::new(),
            breaks: Vec::new(),
            continues: Vec::new(),
            last_assignment: HashMap::new(),
            constructor_ends: Vec::new(),
            decl: Span::new(0, 0),
            result: Ty::UNIT,
            element: Ty::Unknown,
            yields_views: false,
            generator: None,
            in_constructor: false,
            building: None,
            reads_part: false,
            first_call: None,
            has_late_call: false,
            this: None,
            is_static: false,
            changes_this: false,
            changing_calls: HashSet::new(),
            same_class_calls: HashSet::new(),
            bounds: Vec::new(),
            returned: Vec::new(),
            written: Vec::new(),
            types: BTreeMap::new(),
            members: BTreeMap::new(),
            hole: Hole::default(),
            dispatch: BTreeMap::new(),
            lenders: BTreeMap::new(),
            generic_calls: BTreeMap::new(),
            throwing: BTreeMap::new(),
            calls: BTreeMap::new(),
            copied: BTreeSet::new(),
            clonable: BTreeSet::new(),
            opened: BTreeSet::new(),
            class_patterns: BTreeMap::new(),
            droppable: BTreeSet::new(),
            pattern_names: BTreeSet::new(),
            implied: RefCell::default(),
            fixed_fields: BTreeMap::new(),
            without_mut: BTreeSet::new(),
            of_one_thread: BTreeMap::new(),
            task_errors: BTreeMap::new(),
            task_codes: HashSet::new(),
            errors: Vec::new(),
        }
    }

    // Errors

    fn error(&mut self, code: Code, span: Span, message: impl Into<String>) -> &mut Diagnostic {
        self.errors.push(Diagnostic {
            code,
            message: message.into(),
            span,
            help: None,
            fixes: Vec::new(),
        });
        self.errors.last_mut().expect("just added")
    }

    /// Records the type of an expression.
    fn record(&mut self, span: Span, ty: &Ty) {
        if self.is_copied(ty) {
            self.copied.insert(span);
        } else {
            self.copied.remove(&span);
        }
        if !self.is_copied(ty) && *ty != Ty::Unknown && self.has_interface(ty, "Clonable") {
            self.clonable.insert(span);
        } else {
            self.clonable.remove(&span);
        }
        self.types.insert(span, ty.clone());
    }

    /// Whether a parameter of this type has nothing to lend, because it is copied. The author of
    /// generic code does not know it.
    fn is_plain(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Shared(_) | Ty::Weak(_) | Ty::Unknown | Ty::Param { .. } => false,
            Ty::Option(inner) => self.is_plain(inner),
            Ty::Tuple(items) => items.iter().all(|item| self.is_plain(item)),
            _ => self.has_interface(ty, "Copy"),
        }
    }

    /// Whether giving a value of this type to someone else leaves it usable.
    fn is_copied(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Shared(_) | Ty::Weak(_) | Ty::Unknown => true,
            Ty::Option(inner) => self.is_copied(inner),
            Ty::Tuple(items) => items.iter().all(|item| self.is_copied(item)),
            _ => self.has_interface(ty, "Copy"),
        }
    }

    /// Whether a value of type `found` is read through its handle where `expected` is needed.
    fn is_opened(&self, found: &Ty, expected: &Ty) -> bool {
        match (found, expected) {
            (_, Ty::Unknown) | (Ty::Shared(_), Ty::Shared(_)) => false,
            (Ty::Option(found), Ty::Option(expected)) => self.is_opened(found, expected),
            (_, Ty::Option(expected)) => self.is_opened(found, expected),
            (Ty::Tuple(found), Ty::Tuple(expected)) => {
                let mut items = found.iter().zip(expected);
                items.any(|(found, expected)| self.is_opened(found, expected))
            }
            (Ty::Shared(inner), _) => !self.is_copied(inner),
            _ => false,
        }
    }

    /// Checks the type of `expr`, already read.
    fn expect_type(&mut self, expr: &Expr, found: &Ty, expected: &Ty) {
        if self.is_opened(found, expected) {
            self.opened.insert(expr.span);
        }
        if self.is_assignable(found, expected) {
            return;
        }
        let end = expr.span.end;
        let wrapped = |before: &str, after: &str| {
            vec![
                Edit::insert(expr.span.start, before),
                Edit::insert(end, after),
            ]
        };
        let mut message = format!("expected '{expected}', found '{found}'");
        let mut help = None;
        let mut fix = None;
        match (found, expected) {
            (Ty::Prim(from), Ty::Prim(to)) if from.is_numeric() && to.is_numeric() => {
                let method = format!(".to{}()", to.name());
                if from.widens_to(*to) {
                    let edits = match is_postfix(expr) {
                        true => vec![Edit::insert(end, &*method)],
                        false => wrapped("(", &format!("){method}")),
                    };
                    fix = Some(Fix::suggestion(format!("add '{method}'"), edits));
                } else {
                    help = Some(format!("'{method}' converts it, but can lose information"));
                }
            }
            (Ty::Prim(_), Ty::Prim(Prim::String)) => {
                let edits = wrapped("\"${", "}\"");
                fix = Some(Fix::suggestion("write \"${...}\"", edits));
            }
            (Ty::Option(inner), _) if **inner == Ty::NOTHING => {
                message = format!("'{expected}' cannot be absent");
                help = Some(format!(
                    "a value that can be absent has the type '{expected}?'"
                ));
            }
            (Ty::Option(inner), _) if self.is_assignable(inner, expected) => {
                help = Some("it can be absent: use '?:', 'match' or a '!= None' test".to_owned());
            }
            (_, Ty::Shared(inner)) if self.is_assignable(found, inner) => {
                help = Some("write 'shared' before a new object to share it".to_owned());
            }
            (
                Ty::Function { params, throws, .. },
                Ty::Function {
                    params: to,
                    throws: error,
                    ..
                },
            ) if params.len() == to.len()
                && self.is_assignable(throws, error)
                && throws != error =>
            {
                help = Some("write a lambda that calls it".to_owned());
            }
            _ => {}
        }
        let error = self.error(Code::TypeMismatch, expr.span, message);
        error.help = help;
        error.fixes = fix.into_iter().collect();
    }

    // Types

    /// Reads a type written in the file `origin`.
    fn lower(&self, ty: &Type, origin: Origin) -> Ty {
        let ty = self.lower_signature(ty, origin);
        // `This` depends on the object, except in a class that no other one extends.
        let this = self.this.as_ref().filter(|this| match this {
            Ty::Named { decl, .. } if origin.is_none() => {
                self.declared_at(*decl).is_some_and(|(decl, _)| {
                    !matches!(decl.kind, DeclKind::Interface(_)) && !inherit::is_extensible(decl)
                })
            }
            _ => false,
        });
        ty.replace(&|decl| (decl == Target::SelfType).then(|| this.cloned().unwrap_or(Ty::Unknown)))
    }

    /// Like `lower`, but keeps `This` as a type parameter.
    fn lower_signature(&self, ty: &Type, origin: Origin) -> Ty {
        let resolved = match origin {
            Some(file) => &rob_resolve::std_resolved()[file],
            None => self.resolved,
        };
        read_type(ty, resolved, origin)
    }

    /// The declaration of a type, and where it is.
    fn declaration(&self, target: Target) -> Option<(&'a DeclKind, Origin)> {
        let (decl, origin) = self.declared_at(target)?;
        Some((&decl.kind, origin))
    }

    /// Like `declaration`, with the modifiers.
    fn declared_at(&self, target: Target) -> Option<(&'a Decl, Origin)> {
        let (declarations, origin): (&'a [Decl], _) = match target {
            Target::Std { file, .. } => (&rob_std::files()[file].file.declarations, Some(file)),
            Target::Type(_) => (&self.file.declarations, None),
            _ => return None,
        };
        let span = match target {
            Target::Std { span, .. } => Some(span),
            _ => target.declaration(),
        };
        let mut declarations = declarations.iter();
        let decl = declarations.find(|decl| name_span(&decl.kind) == span)?;
        Some((decl, origin))
    }

    // Declarations

    fn declare(&mut self, name: Span, ty: Ty, mutability: Mutability) {
        self.record(name, &ty);
        self.values.insert(name, Value { ty, mutability });
    }

    fn file(&mut self) {
        let file = self.file;
        // The fields and constants first, because their order does not matter.
        for decl in &file.declarations {
            let members = match &decl.kind {
                DeclKind::Class(class) => {
                    for param in class.constructor.iter().flatten() {
                        let mutability = match param.mutable {
                            true => Mutability::Mutable,
                            false => Mutability::Field,
                        };
                        self.declare(param.name.span, self.lower(&param.ty, None), mutability);
                        if !param.mutable {
                            self.without_mut.insert(param.name.span);
                        }
                    }
                    &class.members[..]
                }
                DeclKind::Interface(interface) => &interface.members,
                DeclKind::Enum(item) => &item.members,
                DeclKind::Field(_) => std::slice::from_ref(decl),
                DeclKind::Function(_) | DeclKind::Constructor(_) | DeclKind::Alias(_) => &[],
            };
            for member in members {
                if let DeclKind::Field(field) = &member.kind {
                    let mutability = match field.mutable {
                        true => Mutability::Mutable,
                        false => Mutability::Field,
                    };
                    self.declare(field.name.span, self.lower(&field.ty, None), mutability);
                    // The type of a `static mut` field must be `Copy`, and any code can change it.
                    let mut modifiers = member.modifiers.iter();
                    let is_static = modifiers.any(|modifier| modifier.kind == ModifierKind::Static);
                    let is_class = matches!(decl.kind, DeclKind::Class(_));
                    if is_class && !field.mutable && !is_static {
                        self.without_mut.insert(field.name.span);
                    }
                }
            }
        }
        for decl in &file.declarations {
            self.decl = decl.span;
            // Not what is true at the end of the previous declaration.
            self.facts = Facts::default();
            self.changes_this = false;
            self.is_static = false;
            self.this = self.own_type(&decl.kind);
            let item = member::type_decl(&decl.kind);
            let type_params = item.map_or(&[][..], |item| item.type_params);
            self.bounds = self.bounds(type_params, None, true);
            self.check_bounds_types(type_params);
            for ty in member::type_decl(&decl.kind).map_or(Vec::new(), |item| item.supertypes) {
                self.check_type(ty);
            }
            self.inheritance(decl);
            self.contained_types(decl);
            self.check_native(decl);
            match &decl.kind {
                DeclKind::Class(class) => {
                    for param in class.constructor.iter().flatten() {
                        self.check_type(&param.ty);
                        self.default(&param.ty, &param.default);
                    }
                    if class.constructors().next().is_none() {
                        self.base_without_arguments(class);
                        self.fields_have_values(class);
                    }
                    for member in &class.members {
                        self.member(member);
                        if let DeclKind::Constructor(function) = &member.kind {
                            self.constructor_code(class, inherit::is_extensible(decl), function);
                        }
                    }
                    self.constructors_end(class);
                }
                DeclKind::Interface(item) => item.members.iter().for_each(|m| self.member(m)),
                DeclKind::Enum(item) => {
                    let fields = item.variants.iter().flat_map(|variant| &variant.fields);
                    fields.for_each(|(_, ty)| self.check_type(ty));
                    item.members.iter().for_each(|m| self.member(m));
                }
                _ => self.member(decl),
            }
        }
    }

    /// Refuses a type whose objects always contain another object of the same type. If one of them
    /// can be without it, the compiler gives another memory to the field.
    fn contained_types(&mut self, decl: &'a Decl) {
        let (Some(own), Some(this)) = (name_span(&decl.kind).map(Target::Type), self.this.clone())
        else {
            return;
        };
        let is_copy = self.declares(&this, "Copy");
        // An enum can always end if one of its variants can.
        let can_end = match &decl.kind {
            DeclKind::Enum(item) => item.variants.iter().any(|variant| {
                let mut types = variant.fields.iter().map(|(_, ty)| self.lower(ty, None));
                !types.any(|ty| self.contains(&ty, &Inside::Always(own), &mut Vec::new()))
            }),
            _ => false,
        };
        for ty in fields(&decl.kind) {
            let found = self.lower(ty, None);
            let has = |what| self.contains(&found, &what, &mut Vec::new());
            let (message, help) = if !can_end && has(Inside::Always(own)) {
                let help = match &found {
                    found @ Ty::Named { decl, .. } if *decl == own => format!("'{found}?'"),
                    _ => "an optional type, or a 'List'".to_owned(),
                };
                let message = format!("a '{this}' would contain another '{this}', without end");
                (
                    message,
                    format!("an object without it must be possible: use {help}"),
                )
            } else if has(Inside::Larger(own)) {
                (
                    format!("a '{this}' would need a larger type, and so on without end"),
                    "use the same type arguments".to_owned(),
                )
            } else if is_copy && has(Inside::Sometimes(own)) {
                (
                    format!("a 'Copy' type cannot contain another '{this}'"),
                    "use 'Clonable' instead of 'Copy': the copy needs memory".to_owned(),
                )
            } else {
                continue;
            };
            self.error(Code::EndlessType, ty.span, message).help = Some(help);
        }
    }

    /// Whether a value of type `ty` has inside it an object of the program that `wanted` describes.
    fn contains(&self, ty: &Ty, wanted: &Inside, seen: &mut Vec<Ty>) -> bool {
        match ty {
            Ty::Option(inner) => {
                !matches!(wanted, Inside::Always(_)) && self.contains(inner, wanted, seen)
            }
            Ty::Tuple(items) => items.iter().any(|ty| self.contains(ty, wanted, seen)),
            Ty::Named { decl, args, .. } if *decl == wanted.target() => match wanted {
                Inside::Larger(_) => args
                    .iter()
                    .any(|arg| !matches!(arg, Ty::Param { .. }) && instance::has_param(arg)),
                _ => true,
            },
            // The other types of the standard library keep their content elsewhere.
            Ty::Named {
                name,
                decl: Target::Std { .. },
                args,
            } => {
                ["Cell", "Mutex", "Array"].contains(&&name[..])
                    && args.iter().any(|ty| self.contains(ty, wanted, seen))
            }
            Ty::Named { decl, args, .. } => {
                // Another type that has no end is reported at its declaration.
                if seen.contains(ty) || seen.len() > 100 {
                    return false;
                }
                seen.push(ty.clone());
                let Some((kind, origin)) = self.declaration(*decl) else {
                    return false;
                };
                let params = member::type_decl(kind).map_or(&[][..], |item| item.type_params);
                let params: Vec<Target> = params
                    .iter()
                    .map(|param| Target::TypeParam(param.name.span))
                    .collect();
                let mut has = |part: &Type| {
                    let part = self.lower(part, origin).replace(&|param| {
                        let index = params.iter().position(|known| *known == param)?;
                        args.get(index).cloned()
                    });
                    self.contains(&part, wanted, seen)
                };
                let is_inside = match (kind, wanted) {
                    // One variant without it is enough.
                    (DeclKind::Enum(item), Inside::Always(_)) => {
                        let mut variants = item.variants.iter();
                        let is_in = |variant: &rob_ast::Variant| {
                            let mut types = variant.fields.iter().map(|(_, ty)| ty);
                            types.any(&mut has)
                        };
                        !item.variants.is_empty() && variants.all(is_in)
                    }
                    _ => {
                        let bases = match kind {
                            DeclKind::Class(class) => &class.supertypes[..],
                            _ => &[],
                        };
                        let bases = bases.iter();
                        fields(kind).into_iter().chain(bases).any(has)
                    }
                };
                if is_inside {
                    seen.retain(|known| known != ty); // another variant can have it too
                }
                is_inside
            }
            _ => false,
        }
    }

    /// Reports the fields that have no value once the object is created.
    /// Without a constructor, each field needs a value.
    fn fields_have_values(&mut self, class: &Class) {
        for member in &class.members {
            let DeclKind::Field(field) = &member.kind else {
                continue;
            };
            if field.value.is_none() {
                let name = &field.name;
                let message = format!("the field '{}' has no value", name.text);
                let error = self.error(Code::MissingValue, name.span, message);
                error.help = Some(match class.is_data {
                    true => "give it one here, or write it between the parentheses".to_owned(),
                    false => format!(
                        "give it one here, or in a constructor: '{}(...) {{ ... }}'",
                        class.name.text
                    ),
                });
            }
        }
    }

    /// `User(name: String) { ... }`
    fn constructor_code(&mut self, class: &'a Class, is_open: bool, function: &'a Function) {
        self.facts = Facts::default();
        for param in &function.params {
            self.check_type(&param.ty);
            self.default(&param.ty, &param.default);
            let ty = self.lower(&param.ty, None);
            self.declare(param.name.span, ty, Mutability::Immutable);
        }
        if class.is_data {
            let message = "a 'data class' already has its constructor: the parentheses".to_owned();
            let error = self.error(Code::InvalidBody, function.name.span, message);
            error.help = Some("write a 'class', with its fields and its constructors".to_owned());
        }
        let Some(body) = &function.body else {
            return self.no_body(function);
        };
        let first = function.first_call();
        // The other constructor gives all the values.
        let is_done = first.is_some_and(|first| first.is_this());
        self.has_late_call = false;
        self.first_call = first.map(|first| first.callee.span);
        let fields = class
            .members
            .iter()
            .filter_map(|member| match &member.kind {
                DeclKind::Field(field) if field.value.is_none() => Some(field.name.span),
                _ => None,
            });
        let fields: Vec<Span> = fields.filter(|_| !is_done).collect();
        self.without_value.extend(&fields);
        self.building = Some(Building {
            fields: fields.clone(),
            is_open,
        });
        self.result = Ty::UNIT;
        self.element = Ty::Unknown;
        self.in_constructor = !is_done;
        self.changes_this = true;
        let end = self.block(body, Want::Discard);
        self.in_constructor = false;
        self.building = None;
        // Its error is enough.
        if std::mem::take(&mut self.has_late_call) {
            self.constructor_ends.clear();
            return;
        }
        if first.is_none() {
            self.base_without_arguments(class);
        }
        self.without_value.retain(|name| !fields.contains(name));
        let mut ends = std::mem::take(&mut self.constructor_ends);
        if end != Ty::NOTHING {
            ends.push(self.facts.clone());
        }
        let Some(end) = ends.into_iter().reduce(|a, b| join(&a, &b)) else {
            return;
        };
        let missing = class
            .members
            .iter()
            .filter_map(|member| match &member.kind {
                DeclKind::Field(field) if field.value.is_none() && !end.is_set(field.name.span) => {
                    Some(format!("'{}'", field.name.text))
                }
                _ => None,
            });
        let missing: Vec<String> = missing.collect();
        if !is_done && !missing.is_empty() {
            let message = format!("this constructor gives no value to {}", missing.join(", "));
            let error = self.error(Code::MissingValue, function.name.span, message);
            error.help = Some("each field needs one, on every path".to_owned());
        }
    }

    /// Refuses the constructors that call themselves, with `this(...)`.
    fn constructors_end(&mut self, class: &'a Class) {
        let next = |checker: &Self, function: &Function| {
            let first = function.first_call().filter(|first| first.is_this())?;
            checker.calls.get(&first.callee.span)?.function
        };
        for (_, function) in class.constructors() {
            let mut seen = vec![Target::Method(function.name.span)];
            let mut at = function;
            while let Some(target) = next(self, at) {
                if seen.contains(&target) {
                    if target == seen[0] {
                        let message = "this constructor calls itself".to_owned();
                        let error = self.error(Code::NotCallable, function.name.span, message);
                        error.help = Some("one of them must give the values".to_owned());
                    }
                    break;
                }
                seen.push(target);
                let mut all = class.constructors();
                let found = all.find(|(_, f)| Target::Method(f.name.span) == target);
                let Some((_, found)) = found else {
                    break;
                };
                at = found;
            }
        }
    }

    fn check_bounds_types(&mut self, params: &[TypeParam]) {
        let bounds = params.iter().flat_map(|param| &param.bounds);
        for bound in bounds {
            self.check_type(bound);
            let ty = self.lower(bound, None);
            if !matches!(
                ty,
                Ty::Named { .. } | Ty::Prim(_) | Ty::Size(_) | Ty::Unknown
            ) {
                let message = format!("'{ty}' cannot be a bound");
                self.error(Code::UnsatisfiedBound, bound.span, message).help =
                    Some("a bound is an interface or a class".to_owned());
            }
        }
    }

    /// The type declared by `kind`, with its own parameters as arguments.
    fn own_type(&self, kind: &DeclKind) -> Option<Ty> {
        let decl = member::type_decl(kind)?;
        let name = name_span(kind)?;
        let text = self.resolved.name(Target::Type(name))?;
        Some(Ty::Named {
            name: text.to_owned(),
            decl: Target::Type(name),
            args: self.params(decl.type_params, None),
        })
    }

    /// The type of `super`: the base class, or the only interface.
    fn super_type(&self) -> Option<Ty> {
        let Some(Ty::Named { decl, .. }) = &self.this else {
            return None;
        };
        let (kind, _) = self.declaration(*decl)?;
        let supertypes = member::type_decl(kind)?.supertypes;
        let types: Vec<Ty> = supertypes.iter().map(|ty| self.lower(ty, None)).collect();
        let is_class = |ty: &&Ty| {
            let decl = self
                .nominal(ty)
                .and_then(|(decl, _)| self.declaration(decl));
            matches!(decl, Some((DeclKind::Class(_), _)))
        };
        match &types[..] {
            [ty] => Some(ty.clone()),
            _ => types.iter().find(is_class).cloned(),
        }
    }

    /// `super(...)` or `this(...)`, which must begin a constructor.
    pub(crate) fn call_constructor(&mut self, callee: &'a Expr, args: &'a [Arg]) -> Ty {
        let is_this = matches!(callee.kind, ExprKind::This);
        let word = if is_this { "this" } else { "super" };
        if self.first_call != Some(callee.span) {
            let message = format!("'{word}(...)' can only begin a constructor");
            self.error(Code::NotCallable, callee.span, message);
            self.has_late_call = true;
            return self.unknown_call(args);
        }
        let ty = match is_this {
            true => self.this.clone(),
            false => self.base_class(),
        };
        match &ty {
            Some(Ty::Named {
                name,
                decl,
                args: class_args,
            }) => self.check_constructor(name, *decl, class_args, args, callee.span),
            _ => {
                self.unknown_call(args);
                if !is_this {
                    let message = "this class has no base class".to_owned();
                    let error = self.error(Code::NotCallable, callee.span, message);
                    error.help = Some("remove 'super(...)'".to_owned());
                }
            }
        }
        Ty::UNIT
    }

    fn base_class(&self) -> Option<Ty> {
        let Some(Ty::Named { decl, .. }) = &self.this else {
            return None;
        };
        let (kind, _) = self.declaration(*decl)?;
        let supertypes = member::type_decl(kind)?.supertypes;
        let mut types = supertypes.iter().map(|ty| self.lower(ty, None));
        types.find(|ty| {
            let decl = self
                .nominal(ty)
                .and_then(|(decl, _)| self.declaration(decl));
            matches!(decl, Some((DeclKind::Class(_), _)))
        })
    }

    /// The constructor of the base class, when no `super(...)` calls it.
    fn base_without_arguments(&mut self, class: &'a Class) {
        for supertype in &class.supertypes {
            let ty = self.lower(supertype, None);
            let Ty::Named { name, decl, args } = &ty else {
                continue;
            };
            if matches!(self.declaration(*decl), Some((DeclKind::Class(_), _))) {
                self.check_base(name, *decl, args, supertype.span);
            }
        }
    }

    fn default(&mut self, ty: &Type, value: &'a Option<Expr>) {
        if let Some(value) = value {
            let ty = self.lower(ty, None);
            self.expr(value, Want::Type(&ty));
        }
    }

    fn member(&mut self, decl: &'a Decl) {
        self.facts = Facts::default();
        self.changes_this = false;
        let mut modifiers = decl.modifiers.iter();
        self.is_static = modifiers.any(|m| m.kind == ModifierKind::Static);
        match &decl.kind {
            DeclKind::Function(function) => {
                let is_native = member::has_modifier(&decl.modifiers, ModifierKind::Native);
                if self.this.is_none() && function.body.is_none() && !is_native {
                    self.no_body(function);
                }
                self.function(function);
            }
            DeclKind::Field(field) => {
                self.check_type(&field.ty);
                self.default(&field.ty, &field.value);
                let ty = self.lower(&field.ty, None);
                if self.is_static || self.this.is_none() {
                    self.global(field.name.span, &ty, field.mutable);
                }
                if self.is_static && field.mutable && ty != Ty::Unknown && !self.is_plain(&ty) {
                    let name = &field.name.text;
                    let message =
                        format!("'{name}' is 'static mut', so its type must be 'Copy', not '{ty}'");
                    let error = self.error(Code::MutableStatic, field.name.span, message);
                    error.help = Some(format!(
                        "any function can change it: write 'static {name}: Cell<{ty}>'"
                    ));
                }
            }
            // With type parameters, it is checked where it is used.
            DeclKind::Alias(alias) if alias.type_params.is_empty() => self.check_type(&alias.ty),
            DeclKind::Class(_)
            | DeclKind::Interface(_)
            | DeclKind::Enum(_)
            | DeclKind::Constructor(_)
            | DeclKind::Alias(_) => {}
        }
    }

    fn function(&mut self, function: &'a Function) {
        let outer = self.bounds.len();
        let bounds = self.function_bounds(function, None);
        self.bounds.extend(bounds);
        self.changes_this = function.receiver == Mode::Mut;
        self.check_bounds_types(&function.type_params);
        self.check_bounds_types(&function.bounds);
        let types = function.result.iter().chain(&function.throws);
        types.for_each(|ty| self.check_type(ty));
        if let Some(throws) = &function.throws {
            let ty = self.lower(throws, None);
            self.check_error(&ty, "throws", throws.span);
        }
        let signature = self.signature(function, None);
        if function.yields && (function.is_async || function.throws.is_some()) {
            let word = if function.is_async {
                "be 'async'"
            } else {
                "throw"
            };
            let message = format!("a function that yields cannot {word} yet");
            self.error(Code::WrongYield, function.name.span, message);
        }
        if function.is_async && signature.lends {
            let message = "an 'async' function cannot return a view yet".to_owned();
            let error = self.error(Code::WrongAwait, function.name.span, message);
            error.help = Some("return a value, such as a '.clone()'".to_owned());
        }
        if signature.lends {
            let has_this = self.this.is_some() && !self.is_static;
            let lenders = signature.lenders(has_this);
            if lenders.this && !has_this {
                let message = "a static function has no 'this' to lend".to_owned();
                self.error(Code::UnknownViewSource, function.name.span, message);
            }
            self.lenders.insert(function.name.span, lenders);
        }
        self.yields_views = signature.lends;
        self.function_body(function);
        self.bounds.truncate(outer);
    }

    fn function_body(&mut self, function: &'a Function) {
        for param in &function.params {
            self.check_type(&param.ty);
            self.default(&param.ty, &param.default);
            let mutability = match param.mode {
                Mode::Mut if self.can_vary(&self.lower(&param.ty, None)) => Mutability::Kept,
                Mode::Mut => Mutability::Mutable,
                _ => Mutability::Immutable,
            };
            self.declare(param.name.span, self.lower(&param.ty, None), mutability);
        }
        let result = function.result.as_ref();
        self.result = result.map_or(Ty::UNIT, |ty| self.lower(ty, None));
        self.element = match function.yields {
            true => std::mem::replace(&mut self.result, Ty::UNIT),
            false => Ty::Unknown,
        };
        let Some(body) = &function.body else {
            return;
        };
        let result = self.result.clone();
        if result == Ty::UNIT {
            self.block(body, Want::Discard);
            self.body_value(body, &result);
            return;
        }
        let has_value = body.value.as_ref().is_some_and(|value| {
            let has_no_else = matches!(
                value.kind,
                ExprKind::If {
                    otherwise: None,
                    ..
                }
            );
            !has_no_else
        });
        if has_value {
            self.block(body, Want::Type(&result));
            self.body_value(body, &result);
            return;
        }
        let found = self.block(body, Want::Any);
        if !self.is_assignable(&found, &result) {
            let message = format!("'{}' can end without returning a value", function.name.text);
            let error = self.error(Code::MissingReturn, function.name.span, message);
            error.help = Some(format!("every path must return '{result}' or throw"));
        }
    }
}

/// Whether a method can be called on `expr` without parentheses.
fn is_postfix(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Ident(_)
            | ExprKind::Member { .. }
            | ExprKind::Call { .. }
            | ExprKind::TupleIndex { .. }
    )
}

/// What a value can contain: an object that this declares.
enum Inside {
    /// In every value.
    Always(Target),
    Sometimes(Target),
    /// With type arguments that are larger than those of the type itself, as in
    /// `data class A<T>(next: A<List<T>>?)`.
    Larger(Target),
}

impl Inside {
    fn target(&self) -> Target {
        match self {
            Inside::Always(target) | Inside::Sometimes(target) | Inside::Larger(target) => *target,
        }
    }
}

/// The types of the fields of an object, without those of the base class.
fn fields(kind: &DeclKind) -> Vec<&Type> {
    match kind {
        DeclKind::Class(class) => {
            let params = class.header().map(|param| &param.ty);
            let members = class
                .members
                .iter()
                .filter_map(|member| match &member.kind {
                    DeclKind::Field(field) => {
                        let mut modifiers = member.modifiers.iter();
                        let is_static = modifiers.any(|m| m.kind == ModifierKind::Static);
                        (!is_static).then_some(&field.ty)
                    }
                    _ => None,
                });
            params.chain(members).collect()
        }
        DeclKind::Enum(item) => {
            let fields = item.variants.iter().flat_map(|variant| &variant.fields);
            fields.map(|(_, ty)| ty).collect()
        }
        _ => Vec::new(),
    }
}
