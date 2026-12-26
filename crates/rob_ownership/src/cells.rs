//! The content that `Cell.getMut` lends.
//!
//! Several objects can share a cell, so the other checks do not see every use of its content. This
//! one follows each statement in the order of its evaluation, with the contents that are lent at
//! that point. Nothing that runs meanwhile can use a cell of the same type.
//!
//! In `cell.getMut().f(args)`, the arguments are computed before the content is lent.

use std::collections::{HashMap, HashSet};

use rob_ast::{
    Arg, BinOp, Block, Decl, DeclKind, Expr, ExprKind, File, Function, Mode, Name, Pattern,
    PatternKind, StmtKind, StrPart, UnaryOp,
};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::{Source, Ty};

use crate::reach::{has_lambda, overlap, CellMethod, Program, Reach};
use crate::Checker;

/// The types of the contents that a value reads.
type Lent = Vec<Ty>;

pub(crate) enum CellProblem {
    /// The content is kept after its statement.
    Kept,
    /// `text` can use a cell of this type, in the function `by` if it is another one.
    Used { content: Ty, by: Option<String> },
    /// The code that runs cannot be followed.
    Unknown,
}

struct Reader<'p, 'a> {
    program: &'p Program<'a>,
    /// Lent by the values that are still used.
    active: Lent,
    /// What each name reads, for the loops and the patterns.
    names: HashMap<Span, Lent>,
    /// What the names that were read contain.
    read: Lent,
    /// The variables that can keep a content: those declared `view`, and the lambdas.
    keepers: HashSet<Span>,
    /// Whether the function gives a view.
    lends: bool,
    problems: Vec<(CellProblem, Span)>,
}

pub(crate) fn check(checker: &mut Checker, file: &File) {
    let program = Program::new(file, checker.resolved, checker.checked);
    let mut reader = Reader {
        program: &program,
        active: Vec::new(),
        names: HashMap::new(),
        read: Vec::new(),
        keepers: HashSet::new(),
        lends: false,
        problems: Vec::new(),
    };
    file.declarations.iter().for_each(|decl| reader.decl(decl));
    for (problem, span) in reader.problems {
        checker.cell_problem(problem, span);
    }
}

impl Reader<'_, '_> {
    fn decl(&mut self, decl: &Decl) {
        match &decl.kind {
            DeclKind::Class(class) => {
                let params = class.constructor.iter().flatten();
                params.for_each(|param| self.all(param.default.as_ref()));
                let args = class.supertypes.iter().filter_map(|ty| ty.args.as_ref());
                args.for_each(|args| self.all(args.iter().map(|arg| &arg.value)));
                class.members.iter().for_each(|member| self.decl(member));
            }
            DeclKind::Interface(item) => item.members.iter().for_each(|member| self.decl(member)),
            DeclKind::Enum(item) => item.members.iter().for_each(|member| self.decl(member)),
            DeclKind::Function(function) => self.function(function),
            DeclKind::Field(field) => self.all(field.value.as_ref()),
            DeclKind::Init(block) => {
                self.block(block);
            }
        }
    }

    fn function(&mut self, function: &Function) {
        for param in &function.params {
            self.all(param.default.as_ref());
        }
        self.lends = function.result.as_ref().is_some_and(|ty| ty.is_view());
        if let Some(body) = &function.body {
            let lent = self.block(body);
            if let (true, Some(value)) = (self.lends, &body.value) {
                self.keep(&lent, value.span);
            }
        }
        self.lends = false;
    }

    fn all<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) {
        for expr in exprs {
            self.expr(expr);
        }
    }

    // Problems

    fn problem(&mut self, problem: CellProblem, span: Span) {
        if !self.problems.iter().any(|(_, known)| *known == span) {
            self.problems.push((problem, span));
        }
    }

    fn keep(&mut self, lent: &Lent, span: Span) {
        if !lent.is_empty() {
            self.problem(CellProblem::Kept, span);
        }
    }

    /// Something uses a cell.
    fn uses(&mut self, content: &Ty, by: Option<String>, span: Span) {
        if self.active.iter().any(|active| overlap(active, content)) {
            let content = content.clone();
            self.problem(CellProblem::Used { content, by }, span);
        }
    }

    /// Something runs.
    fn runs(&mut self, reach: Reach, span: Span) {
        if self.active.is_empty() {
            return;
        }
        for cell in reach.cells {
            self.uses(&cell.content, cell.by, span);
        }
        if reach.is_unknown {
            self.problem(CellProblem::Unknown, span);
        }
    }

    /// Runs `read` while a value is still used.
    fn during<T>(&mut self, lent: &Lent, read: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.active.len();
        self.active.extend(lent.iter().cloned());
        let result = read(self);
        self.active.truncate(before);
        result
    }

    // Reading the code

    /// Returns what the value of the block reads.
    fn block(&mut self, block: &Block) -> Lent {
        for statement in &block.statements {
            self.statement(&statement.kind);
        }
        match &block.value {
            Some(value) => self.expr(value),
            None => Vec::new(),
        }
    }

    fn statement(&mut self, statement: &StmtKind) {
        match statement {
            StmtKind::Let {
                name, ty, value, ..
            } => {
                let Some(value) = value else {
                    return;
                };
                let lent = self.expr(value);
                let types = &self.program.checked.types;
                if ty.is_view() || types.get(&name.span).is_some_and(has_lambda) {
                    self.keepers.insert(name.span);
                    self.keep(&lent, value.span);
                }
            }
            StmtKind::Expr(expr) => {
                self.expr(expr);
            }
            StmtKind::While { condition, body } => {
                self.expr(condition);
                self.block(body);
            }
            StmtKind::For {
                mode,
                name,
                iterable,
                body,
                ..
            } => {
                let lent = self.expr(iterable);
                if *mode != Mode::Move {
                    self.names.insert(name.span, lent.clone());
                }
                self.during(&lent, |reader| {
                    // Between two turns.
                    reader.runs(reader.program.of_loop(iterable), iterable.span);
                    reader.block(body);
                });
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                self.block(body);
                for block in catches.iter().map(|catch| &catch.body).chain(finally) {
                    self.block(block);
                }
            }
        }
    }

    /// Whether the value is copied, without any handle.
    fn is_plain(&self, expr: &Expr) -> bool {
        let checked = self.program.checked;
        let has_handle = checked.types.get(&expr.span).is_some_and(Ty::has_handle);
        checked.copied.contains(&expr.span) && !has_handle
    }

    fn expr(&mut self, expr: &Expr) -> Lent {
        let lent = self.value(expr);
        match self.is_plain(expr) {
            true => Vec::new(),
            false => lent,
        }
    }

    fn value(&mut self, expr: &Expr) -> Lent {
        match &expr.kind {
            ExprKind::Literal(_)
            | ExprKind::This
            | ExprKind::Super
            | ExprKind::Break
            | ExprKind::Continue
            | ExprKind::Error => Vec::new(),
            ExprKind::Ident(_) => match self.local(expr) {
                Some(name) => {
                    let lent = self.names.get(&name).cloned().unwrap_or_default();
                    self.read.extend(lent.iter().cloned());
                    lent
                }
                None => Vec::new(),
            },
            ExprKind::Member { object: value, .. }
            | ExprKind::TupleIndex { tuple: value, .. }
            | ExprKind::NonNull(value)
            | ExprKind::Weak(value)
            | ExprKind::Cast { value, .. } => self.expr(value),
            ExprKind::Is { value, .. } | ExprKind::Throw(value) => {
                self.expr(value);
                Vec::new()
            }
            ExprKind::Str(parts) => {
                let mut lent = Vec::new();
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        lent.extend(self.during(&lent, |reader| reader.expr(value)));
                        self.operator(&[value], &lent, value.span);
                    }
                }
                Vec::new()
            }
            ExprKind::Unary { op, operand } => {
                let lent = self.expr(operand);
                match op {
                    UnaryOp::Try => lent,
                    UnaryOp::Await => {
                        let reach = Reach {
                            is_unknown: true,
                            ..Reach::default()
                        };
                        self.during(&lent, |reader| reader.runs(reach, expr.span));
                        Vec::new()
                    }
                    _ => Vec::new(),
                }
            }
            ExprKind::Binary { op, left, right } => {
                let mut lent = self.expr(left);
                if *op == BinOp::Elvis {
                    // The right side is only read if there is nothing on the left.
                    lent.extend(self.expr(right));
                    return lent;
                }
                lent.extend(self.during(&lent, |reader| reader.expr(right)));
                if !matches!(op, BinOp::And | BinOp::Or) {
                    self.operator(&[left, right], &lent, expr.span);
                }
                Vec::new()
            }
            ExprKind::Assign { target, value, .. } => {
                let lent = self.expr(value);
                self.during(&lent, |reader| reader.expr(target));
                if self
                    .local(target)
                    .is_some_and(|name| self.keepers.contains(&name))
                {
                    self.keep(&lent, value.span);
                }
                Vec::new()
            }
            ExprKind::Index { object, index } => {
                let lent = self.expr(object);
                self.during(&lent, |reader| reader.expr(index));
                lent
            }
            ExprKind::Yield {
                value,
                is_each: true,
            } => {
                self.expr(value);
                Vec::new()
            }
            ExprKind::Yield { value, .. } => {
                let lent = self.expr(value);
                if self.lends {
                    self.keep(&lent, value.span);
                }
                // The body of the loop runs here.
                let reach = Reach {
                    is_unknown: true,
                    ..Reach::default()
                };
                self.runs(reach, expr.span);
                Vec::new()
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    let lent = self.expr(value);
                    if self.lends {
                        self.keep(&lent, value.span);
                    }
                }
                Vec::new()
            }
            ExprKind::Lambda { body, .. } => {
                let outside = std::mem::take(&mut self.read);
                self.lambda(expr, body);
                // It contains what it takes from outside.
                let captured = std::mem::replace(&mut self.read, outside);
                self.read.extend(captured.iter().cloned());
                captured
            }
            ExprKind::Tuple(items) => {
                let mut lent = Vec::new();
                for item in items {
                    lent.extend(self.during(&lent, |reader| reader.expr(item)));
                }
                lent
            }
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => {
                self.expr(condition);
                let mut lent = self.block(then);
                if let Some(otherwise) = otherwise {
                    lent.extend(self.expr(otherwise));
                }
                lent
            }
            ExprKind::Match { subject, arms } => {
                let lent = self.expr(subject);
                self.during(&lent, |reader| {
                    let mut result = Vec::new();
                    for arm in arms {
                        reader.pattern(&arm.pattern, &lent);
                        reader.all(arm.guard.as_ref());
                        result.extend(reader.expr(&arm.body));
                    }
                    result
                })
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Call { callee, args, .. } => self.call(callee, args),
        }
    }

    fn local(&self, expr: &Expr) -> Option<Span> {
        match (&expr.kind, self.program.resolved.targets.get(&expr.span)) {
            (ExprKind::Ident(_), Some(Target::Local(name))) => Some(*name),
            _ => None,
        }
    }

    fn pattern(&mut self, pattern: &Pattern, lent: &Lent) {
        match &pattern.kind {
            PatternKind::Wildcard | PatternKind::Literal(_) | PatternKind::Str(_) => {}
            PatternKind::Name(Name { span, .. }) => {
                self.names.insert(*span, lent.clone());
            }
            PatternKind::Variant { fields, .. } => {
                fields
                    .iter()
                    .for_each(|(_, field)| self.pattern(field, lent));
            }
            PatternKind::Tuple(items) => items.iter().for_each(|item| self.pattern(item, lent)),
        }
    }

    /// The code runs later. What it can use is checked where it is given.
    fn lambda(&mut self, expr: &Expr, body: &Expr) {
        let active = std::mem::take(&mut self.active);
        let lends = matches!(self.program.ty(expr), Ty::Function { lends: true, .. });
        let outside = std::mem::replace(&mut self.lends, lends);
        let lent = self.expr(body);
        if lends {
            self.keep(&lent, body.span);
        }
        self.lends = outside;
        self.active = active;
    }

    /// An operator can call a method such as `equals`.
    fn operator(&mut self, values: &[&Expr], lent: &Lent, span: Span) {
        let types: Vec<&Ty> = values.iter().map(|value| self.program.ty(value)).collect();
        let reach = self.program.of_types(&types);
        self.during(lent, |reader| reader.runs(reach, span));
    }

    fn call(&mut self, callee: &Expr, args: &[Arg]) -> Lent {
        let program = self.program;
        let (object, name, is_safe) = match &callee.kind {
            ExprKind::Member { object, name, safe } => (Some(&**object), name.span, *safe),
            _ => (None, callee.span, false),
        };
        // `cell.getMut().f(args)`: the content is lent after the arguments.
        let lending = object.and_then(|object| match &object.kind {
            ExprKind::Call { callee, .. } if !is_safe => match program.cell_method(callee) {
                Some((CellMethod::GetMut, content)) => Some((callee, content)),
                _ => None,
            },
            _ => None,
        });
        let mut receiver = match (lending, object) {
            (Some((getter, _)), _) => self.expr(getter),
            (None, Some(object)) => self.expr(object),
            (None, None) => self.expr(callee),
        };
        let before = self.active.len();
        self.active.extend(receiver.iter().cloned());
        let mut lent_args = Vec::new();
        for arg in args {
            let lent = self.expr(&arg.value);
            self.active.extend(lent.iter().cloned());
            lent_args.push(lent);
        }
        if let (Some((_, content)), Some(object)) = (lending, object) {
            self.uses(content, None, object.span);
            self.active.push(content.clone());
            receiver.push(content.clone());
        }

        let mut result = Vec::new();
        if let Some((method, content)) = program.cell_method(callee) {
            self.uses(content, None, name);
            match method {
                CellMethod::Set => {}
                CellMethod::Get => {
                    // `clone` reads the content.
                    let reach = program.of_types(&[content]);
                    let content = vec![content.clone()];
                    self.during(&content, |reader| reader.runs(reach, name));
                }
                CellMethod::GetMut => {
                    result = receiver;
                    result.push(content.clone());
                }
            }
        } else {
            if !self.active.is_empty() {
                self.runs(program.of_call(callee, args), name);
            }
            match program.checked.calls.get(&name) {
                // A function that yields keeps what it receives until the end of the loop.
                Some(passing) if passing.yields => {
                    result = receiver;
                    result.extend(lent_args.concat());
                }
                Some(passing) if passing.lends => {
                    for source in &passing.sources {
                        match source {
                            Source::Receiver => result.extend(receiver.iter().cloned()),
                            Source::Arg(index) => {
                                result.extend(lent_args.get(*index).into_iter().flatten().cloned());
                            }
                        }
                    }
                }
                // `Some(x)` contains the view.
                Some(_) if matches!(&callee.kind, ExprKind::Ident(name) if name == "Some") => {
                    result = lent_args.concat();
                }
                _ => {}
            }
        }
        self.active.truncate(before);
        result
    }
}
