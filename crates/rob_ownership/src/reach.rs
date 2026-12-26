//! The cells that a piece of code can use, directly or through the functions that it calls.

use std::collections::{HashMap, HashSet};

use rob_ast::{
    Arg, BinOp, Block, Class, Decl, DeclKind, Expr, ExprKind, File, Function, Name, StmtKind,
    StrPart, TypeKind, UnaryOp,
};
use rob_resolve::{Resolved, Target};
use rob_span::Span;
use rob_types::{Checked, Dispatch, Ty};

/// The methods that the standard library, or an operator, can call on a value.
const IMPLICIT: [&str; 5] = ["clone", "equals", "hash", "compareTo", "toString"];

/// The use of a cell by some code.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellUse {
    pub content: Ty,
    /// The function that uses it, if it is another one.
    pub by: Option<String>,
}

/// What some code can do.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Reach {
    pub cells: Vec<CellUse>,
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
}

pub(crate) enum CellMethod {
    Get,
    Set,
    GetMut,
}

/// Whether two cells can have the same content. The type of `T` is not known.
pub(crate) fn overlap(a: &Ty, b: &Ty) -> bool {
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

fn is_weak(ty: &Ty) -> bool {
    match ty {
        Ty::Option(inner) => is_weak(inner),
        _ => matches!(ty, Ty::Weak(_)),
    }
}

pub(crate) struct Program<'a> {
    pub resolved: &'a Resolved,
    pub checked: &'a Checked,
    /// By the position of their name. A class is its constructor.
    code: HashMap<Span, Reach>,
    by_name: HashMap<&'a str, Vec<&'a Function>>,
    with_body: HashSet<Span>,
    /// The parameters of every function.
    params: HashSet<Span>,
}

impl<'a> Program<'a> {
    pub(crate) fn new(file: &'a File, resolved: &'a Resolved, checked: &'a Checked) -> Self {
        let mut program = Self {
            resolved,
            checked,
            code: HashMap::new(),
            by_name: HashMap::new(),
            with_body: HashSet::new(),
            params: HashSet::new(),
        };
        let mut functions = Vec::new();
        let mut classes = Vec::new();
        for decl in &file.declarations {
            match &decl.kind {
                DeclKind::Function(function) => functions.push(function),
                DeclKind::Class(class) => {
                    classes.push(class);
                    functions.extend(methods(&class.members));
                }
                DeclKind::Interface(item) => functions.extend(methods(&item.members)),
                DeclKind::Enum(item) => functions.extend(methods(&item.members)),
                _ => {}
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

        let mut direct: Vec<(&Name, Direct)> = Vec::new();
        for function in functions {
            let mut found = Direct::default();
            for param in &function.params {
                program.all(param.default.as_ref(), &mut found);
            }
            if let Some(body) = &function.body {
                program.block(body, &mut found);
            }
            // Others can run while it waits.
            found.reach.is_unknown |= function.is_async;
            direct.push((&function.name, found));
        }
        for class in classes {
            direct.push((&class.name, program.constructor(class)));
        }
        program.follow(&direct);
        program
    }

    /// Adds what the functions that are called can do, until nothing changes.
    fn follow(&mut self, direct: &[(&Name, Direct)]) {
        for (name, found) in direct {
            let mut reach = found.reach.clone();
            for cell in &mut reach.cells {
                cell.by = Some(name.text.clone());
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
                reach.is_unknown |= other.is_unknown;
                if other.calls_param {
                    reach.calls_param |= call.given == Given::Param;
                    reach.is_unknown |= call.given == Given::Unknown;
                }
            }
        }
    }

    fn constructor(&self, class: &Class) -> Direct {
        let mut found = Direct::default();
        for param in class.constructor.iter().flatten() {
            self.all(param.default.as_ref(), &mut found);
        }
        for supertype in &class.supertypes {
            if let Some(args) = &supertype.args {
                self.all(args.iter().map(|arg| &arg.value), &mut found);
                let target = match &supertype.ty.kind {
                    TypeKind::Named { path, .. } => path.last(),
                    _ => None,
                };
                let target = target.and_then(|name| self.resolved.targets.get(&name.span));
                let targets = match target {
                    Some(Target::Type(name)) => vec![*name],
                    _ => Vec::new(),
                };
                found.calls.push(Call {
                    targets,
                    given: self.given(args),
                });
            }
        }
        for member in &class.members {
            match &member.kind {
                DeclKind::Field(field) => self.all(field.value.as_ref(), &mut found),
                DeclKind::Init(block) => self.block(block, &mut found),
                _ => {}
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

    /// `cell.get()`, `cell.set(value)` and `cell.getMut()`, with the type of the content.
    pub(crate) fn cell_method(&self, callee: &Expr) -> Option<(CellMethod, &Ty)> {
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
            "getMut" => CellMethod::GetMut,
            _ => return None,
        };
        (class == "Cell").then_some((method, args.first()?))
    }

    // Reading the code

    fn implicit(&self, types: &[&Ty], found: &mut Direct) {
        if !types.iter().any(|ty| has_own_code(ty)) {
            return;
        }
        let functions = IMPLICIT.iter().filter_map(|name| self.by_name.get(name));
        found.calls.push(Call {
            targets: functions.flatten().map(|f| f.name.span).collect(),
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
        match passing.target {
            // The value of a variable or of a field.
            None => match self.is_param(callee) {
                true => found.reach.calls_param = true,
                false => found.reach.is_unknown = true,
            },
            // `get` only counts one more owner.
            Some(Target::Std { .. }) if object.is_some_and(is_weak) => {}
            Some(Target::Std { .. }) => {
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
                    by_name(found);
                }
                found.calls.push(Call {
                    targets: vec![name],
                    given,
                });
            }
            Some(_) => {}
        }
    }

    fn all<'e>(&self, exprs: impl IntoIterator<Item = &'e Expr>, found: &mut Direct) {
        exprs.into_iter().for_each(|expr| self.expr(expr, found));
    }

    fn block(&self, block: &Block, found: &mut Direct) {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let { value, .. } => self.all(value.as_ref(), found),
                StmtKind::Expr(expr) => self.expr(expr, found),
                StmtKind::While { condition, body } => {
                    self.expr(condition, found);
                    self.block(body, found);
                }
                StmtKind::For { iterable, body, .. } => {
                    self.expr(iterable, found);
                    self.each(iterable, found);
                    self.block(body, found);
                }
                StmtKind::Try {
                    body,
                    catches,
                    finally,
                } => {
                    self.block(body, found);
                    catches.iter().for_each(|c| self.block(&c.body, found));
                    finally.iter().for_each(|block| self.block(block, found));
                }
            }
        }
        self.all(block.value.as_deref(), found);
    }

    /// The body of a lambda counts too: it can run at any time.
    fn expr(&self, expr: &Expr, found: &mut Direct) {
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
                found.reach.is_unknown |= *op == UnaryOp::Await;
            }
            ExprKind::Binary { op, left, right } => {
                self.all([&**left, &**right], found);
                if !matches!(op, BinOp::Elvis | BinOp::And | BinOp::Or) {
                    self.implicit(&[self.ty(left), self.ty(right)], found);
                }
            }
            ExprKind::Assign { target, value, .. } => self.all([&**target, &**value], found),
            ExprKind::Index { object, index } => self.all([&**object, &**index], found),
            ExprKind::Is { value, .. }
            | ExprKind::Cast { value, .. }
            | ExprKind::NonNull(value)
            | ExprKind::Weak(value)
            | ExprKind::Throw(value)
            | ExprKind::Yield { value, .. }
            | ExprKind::TupleIndex { tuple: value, .. }
            | ExprKind::Member { object: value, .. }
            | ExprKind::Lambda { body: value, .. } => self.expr(value, found),
            ExprKind::Return(value) => self.all(value.as_deref(), found),
            ExprKind::Tuple(items) => self.all(items, found),
            ExprKind::Call { callee, args, .. } => {
                self.expr(callee, found);
                self.all(args.iter().map(|arg| &arg.value), found);
                if let Some((method, content)) = self.cell_method(callee) {
                    found.reach.cells.push(CellUse {
                        content: content.clone(),
                        by: None,
                    });
                    if let CellMethod::Get = method {
                        self.implicit(&[content], found);
                    }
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
            ExprKind::Match { subject, arms } => {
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
