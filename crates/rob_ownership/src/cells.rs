//! The content that `Cell.getMut` and `Mutex.getMut` lend.
//!
//! Several objects can share a cell, so the other checks do not see every use of its content. This
//! one follows each statement in the order of its evaluation, with the contents that are lent at
//! that point. Nothing that runs meanwhile can use a cell of the same type.
//!
//! In `cell.getMut().f(args)`, the arguments are computed before the content is lent.
//!
//! A `Mutex` stays locked until the end of the statement, even if its content is not used anymore.
//! No other one can be locked meanwhile, whatever its type.
//!
//! This also checks the constants and the static fields that the code of a thread uses.

use std::collections::{HashMap, HashSet};

use rob_ast::{
    Arg, BinOp, Block, Decl, DeclKind, Expr, ExprKind, File, Function, Mode, Name, Pattern,
    PatternKind, StmtKind, StrPart, UnaryOp,
};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::{Source, Ty};

use crate::reach::{has_lambda, CellMethod, Content, Program, Reach};
use crate::Checker;

/// The contents that a value reads.
type Lent = Vec<Content>;

pub(crate) enum CellProblem {
    /// The content is kept after its statement.
    Kept { is_lock: bool },
    /// `text` can use this cell, in the function `by` if it is another one.
    Used {
        content: Content,
        by: Option<String>,
    },
    /// The code that runs cannot be followed.
    Unknown { is_lock: bool },
    /// A thread uses this constant or this field.
    Global { name: Span, by: Option<String> },
}

struct Reader<'p, 'a> {
    program: &'p Program<'a>,
    /// Lent by the values that are still used.
    active: Lent,
    /// The `Mutex` locked by the statement, if its content is not in `active`.
    locked: Lent,
    /// The number of values in `locked` before the statement.
    locked_before: usize,
    /// The new values of the statement, which can be destroyed at its end.
    made: Vec<(Ty, Span)>,
    /// What each name reads, for the loops and the patterns.
    names: HashMap<Span, Lent>,
    /// The names that were read, with what they contain.
    read: Vec<(Span, Lent)>,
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
        locked: Vec::new(),
        made: Vec::new(),
        locked_before: 0,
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
                class.members.iter().for_each(|member| self.decl(member));
            }
            DeclKind::Interface(item) => item.members.iter().for_each(|member| self.decl(member)),
            DeclKind::Enum(item) => item.members.iter().for_each(|member| self.decl(member)),
            DeclKind::Function(function) | DeclKind::Constructor(function) => {
                self.function(function);
            }
            DeclKind::Field(field) => self.all(field.value.as_ref()),
            DeclKind::Alias(_) => {}
        }
    }

    fn function(&mut self, function: &Function) {
        for param in &function.params {
            self.all(param.default.as_ref());
        }
        self.lends = function.result.as_ref().is_some_and(|ty| ty.is_view());
        if let Some(body) = &function.body {
            let lent = self.whole(|reader| reader.block(body));
            if let (true, Some(value)) = (self.lends, &body.value) {
                self.keep(&lent, value.span);
            }
        }
        self.lends = false;
    }

    fn all<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) {
        for expr in exprs {
            self.whole(|reader| reader.expr(expr));
        }
    }

    /// Reads a statement, which unlocks at its end what it locked.
    fn whole<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.locked.len();
        let outside = std::mem::replace(&mut self.locked_before, before);
        let made = std::mem::take(&mut self.made);
        let result = read(self);
        for (ty, span) in std::mem::replace(&mut self.made, made) {
            self.ends(&ty, span);
        }
        self.locked.truncate(before);
        self.locked_before = outside;
        result
    }

    /// Reads code that only runs in some cases. Returns also what it locks.
    fn branch<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> (T, Lent) {
        let before = self.locked.len();
        let result = read(self);
        (result, self.locked.split_off(before))
    }

    // Problems

    fn problem(&mut self, problem: CellProblem, span: Span) {
        if !self.problems.iter().any(|(_, known)| *known == span) {
            self.problems.push((problem, span));
        }
    }

    fn keep(&mut self, lent: &Lent, span: Span) {
        if let Some(Content { is_lock, .. }) = lent.first() {
            self.problem(CellProblem::Kept { is_lock: *is_lock }, span);
        }
    }

    /// Something uses a cell.
    fn uses(&mut self, content: &Content, by: Option<String>, span: Span) {
        let mut lent = self.active.iter().chain(&self.locked);
        if lent.any(|lent| lent.excludes(content)) {
            let content = content.clone();
            self.problem(CellProblem::Used { content, by }, span);
        }
    }

    /// Something runs.
    fn runs(&mut self, reach: Reach, span: Span) {
        let Some(lent) = self.active.first().or(self.locked.first()) else {
            return;
        };
        let is_lock = lent.is_lock;
        for cell in reach.cells {
            self.uses(&cell.content, cell.by, span);
        }
        if reach.is_unknown {
            self.problem(CellProblem::Unknown { is_lock }, span);
        }
    }

    /// A value is destroyed.
    fn ends(&mut self, ty: &Ty, span: Span) {
        // One error is enough for a value and its parts.
        let contains = |a: Span, b: Span| a.start <= b.start && b.end <= a.end;
        let is_known =
            |(_, known): &(CellProblem, Span)| contains(*known, span) || contains(span, *known);
        let is_lent = !self.active.is_empty() || !self.locked.is_empty();
        if is_lent && !self.problems.iter().any(is_known) {
            self.runs(self.program.of_end(ty), span);
        }
    }

    /// The value of `expr` goes to a variable, to a function or to the caller: the statement does not
    /// destroy it.
    fn gives(&mut self, expr: &Expr) {
        if self.made.is_empty() {
            return;
        }
        self.made.retain(|(_, span)| *span != expr.span);
        match &expr.kind {
            ExprKind::If {
                then, otherwise, ..
            } => {
                let values = then.value.iter().chain(otherwise);
                values.for_each(|value| self.gives(value));
            }
            ExprKind::Match { arms, .. } => arms.iter().for_each(|arm| self.gives(&arm.body)),
            ExprKind::Block(block) => block.value.iter().for_each(|value| self.gives(value)),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => {
                self.gives(left);
                self.gives(right);
            }
            ExprKind::Unary {
                op: UnaryOp::Try,
                operand,
            } => self.gives(operand),
            _ => {}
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
            self.whole(|reader| reader.statement(&statement.kind));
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
                // In a loop, the parts of an element are lent as the element is.
                if statement.is_part() && ty.is_view() {
                    self.names.insert(name.span, lent);
                    return;
                }
                self.gives(value);
                let types = &self.program.checked.types;
                if let Some(ty) = types.get(&name.span) {
                    // The variable ends after the statement, which unlocks what it locked.
                    let locked = self.locked.split_off(self.locked_before);
                    self.ends(ty, value.span);
                    self.locked.extend(locked);
                }
                if ty.is_view() || types.get(&name.span).is_some_and(has_lambda) {
                    self.keepers.insert(name.span);
                    self.keep(&lent, value.span);
                }
            }
            StmtKind::Expr(expr) => {
                self.expr(expr);
            }
            StmtKind::While { condition, body } => {
                self.whole(|reader| reader.expr(condition));
                self.block(body);
            }
            StmtKind::For {
                is_parallel,
                mode,
                name,
                iterable,
                body,
                ..
            } => {
                if *is_parallel {
                    self.thread(self.program.of_block(body), name.span);
                }
                let lent = self.expr(iterable);
                if *mode != Mode::Move {
                    self.names.insert(name.span, lent.clone());
                }
                self.during(&lent, |reader| {
                    // Between two turns.
                    reader.runs(reader.program.of_loop(iterable), iterable.span);
                    if *mode == Mode::Move {
                        reader.ends(reader.program.ty(iterable), iterable.span);
                    }
                    reader.block(body);
                });
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                self.block(body);
                for catch in catches {
                    if let Some(ty) = self.program.checked.types.get(&catch.name.span) {
                        self.ends(ty, catch.name.span);
                    }
                }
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
        if let Some(ty) = self.program.made(expr) {
            self.made.push((ty.clone(), expr.span));
        }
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
                    if !lent.is_empty() {
                        self.read.push((name, lent.clone()));
                    }
                    lent
                }
                None => Vec::new(),
            },
            ExprKind::Member { object: value, .. }
            | ExprKind::TupleIndex { tuple: value, .. }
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
                    UnaryOp::Await if !self.program.is_async_call(operand) => {
                        let reach = self.program.of_wait();
                        self.runs(reach, expr.span);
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
                self.gives(value);
                self.during(&lent, |reader| {
                    let place = reader.expr(target);
                    // The old value.
                    let ty = reader.program.ty(target);
                    reader.during(&place, |reader| reader.ends(ty, target.span));
                });
                if self
                    .local(target)
                    .is_some_and(|name| self.keepers.contains(&name))
                {
                    self.keep(&lent, value.span);
                }
                Vec::new()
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
                    self.gives(value);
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
                let mut captured = std::mem::replace(&mut self.read, outside);
                let (start, end) = (expr.span.start, expr.span.end);
                captured.retain(|(name, _)| name.start < start || name.end > end);
                self.read.extend(captured.iter().cloned());
                captured.into_iter().flat_map(|(_, lent)| lent).collect()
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
                self.whole(|reader| reader.expr(condition));
                let (mut lent, locked) = self.branch(|reader| reader.block(then));
                if let Some(otherwise) = otherwise {
                    lent.extend(self.expr(otherwise));
                }
                self.locked.extend(locked);
                lent
            }
            ExprKind::Match { subject, arms, .. } => {
                let lent = self.expr(subject);
                self.during(&lent, |reader| {
                    let (mut result, mut locked) = (Vec::new(), Vec::new());
                    for arm in arms {
                        reader.pattern(&arm.pattern, &lent);
                        if let Some(guard) = &arm.guard {
                            reader.expr(guard);
                        }
                        let (value, more) = reader.branch(|reader| reader.expr(&arm.body));
                        result.extend(value);
                        locked.extend(more);
                    }
                    reader.locked.extend(locked);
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
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Negative(_)
            | PatternKind::Range(..)
            | PatternKind::Str(_) => {}
            // The other patterns have the same names.
            PatternKind::Or(items) => items
                .iter()
                .take(1)
                .for_each(|item| self.pattern(item, lent)),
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
        let locked = std::mem::take(&mut self.locked);
        let lends = matches!(self.program.ty(expr), Ty::Function { lends: true, .. });
        let outside = std::mem::replace(&mut self.lends, lends);
        let made = std::mem::take(&mut self.made);
        let lent = self.expr(body);
        if lends {
            self.keep(&lent, body.span);
        }
        self.gives(body);
        for (ty, span) in std::mem::replace(&mut self.made, made) {
            self.ends(&ty, span);
        }
        self.lends = outside;
        self.active = active;
        self.locked = locked;
    }

    /// An operator can call a method such as `equals`.
    fn operator(&mut self, values: &[&Expr], lent: &Lent, span: Span) {
        let types: Vec<&Ty> = values.iter().map(|value| self.program.ty(value)).collect();
        let reach = self.program.of_types(&types);
        self.during(lent, |reader| reader.runs(reach, span));
    }

    /// `getMut` lends the content, once the conditions are true.
    fn lend(&mut self, content: &Content, conditions: &[Arg], span: Span) {
        self.uses(content, None, span);
        self.conditions(content, conditions);
        if content.is_lock {
            self.locked.push(content.clone());
        }
    }

    /// The lambdas given to a `Mutex` read its content.
    fn conditions(&mut self, content: &Content, args: &[Arg]) {
        let program = self.program;
        for arg in args {
            if has_lambda(program.ty(&arg.value)) {
                let reach = program.of_code(&arg.value);
                let content = vec![content.clone()];
                self.during(&content, |reader| reader.runs(reach, arg.value.span));
            }
        }
    }

    /// The code of a thread cannot use what belongs to the others.
    fn thread(&mut self, reach: Reach, span: Span) {
        for (name, by) in reach.globals {
            self.problem(CellProblem::Global { name, by }, span);
        }
    }

    fn call(&mut self, callee: &Expr, args: &[Arg]) -> Lent {
        let program = self.program;
        let (object, name, is_safe) = match &callee.kind {
            ExprKind::Member { object, name, safe } => (Some(&**object), name.span, *safe),
            _ => (None, callee.span, false),
        };
        // `cell.getMut().f(args)`: the content is lent after the arguments.
        let lending = object.and_then(|object| match &object.kind {
            ExprKind::Call { callee, args, .. } if !is_safe => match program.cell_method(callee) {
                Some((CellMethod::GetMut, content)) => Some((callee, args, content)),
                _ => None,
            },
            _ => None,
        });
        let mut receiver = match (&lending, object) {
            (Some((getter, ..)), _) => self.expr(getter),
            (None, Some(object)) => self.expr(object),
            (None, None) => self.expr(callee),
        };
        let passing = program.checked.calls.get(&name);
        if let (Some(object), Some(Some(Mode::Move))) = (object, passing.map(|p| p.receiver)) {
            self.gives(object);
        }
        let before = self.active.len();
        self.active.extend(receiver.iter().cloned());
        let mut lent_args = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let lent = self.expr(&arg.value);
            if passing.is_some_and(|passing| passing.args.get(i) == Some(&Mode::Move)) {
                self.gives(&arg.value);
            }
            self.active.extend(lent.iter().cloned());
            lent_args.push(lent);
        }
        if let (Some((getter, conditions, content)), Some(object)) = (lending, object) {
            for condition in conditions {
                self.expr(&condition.value);
            }
            let span = match &getter.kind {
                ExprKind::Member { name, .. } if content.is_lock => name.span,
                _ => object.span,
            };
            self.lend(&content, conditions, span);
            self.active.push(content.clone());
            receiver.push(content);
        }

        let mut result = Vec::new();
        if let Some((method, content)) = program.cell_method(callee) {
            match method {
                CellMethod::Set => {
                    self.uses(&content, None, name);
                    self.ends(&content.ty, name);
                }
                CellMethod::Get => {
                    self.uses(&content, None, name);
                    // `clone` reads the content.
                    let reach = program.of_types(&[&content.ty]);
                    self.during(&vec![content], |reader| reader.runs(reach, name));
                }
                CellMethod::WaitFor => {
                    self.uses(&content, None, name);
                    self.conditions(&content, args);
                }
                CellMethod::GetMut => {
                    self.lend(&content, args, name);
                    result = receiver;
                    result.push(content);
                }
            }
        } else {
            if let (true, [code]) = (program.is_spawn(callee), args) {
                self.thread(program.of_code(&code.value), code.value.span);
            }
            if !self.active.is_empty() || !self.locked.is_empty() {
                self.runs(program.of_call(callee, args), name);
            }
            match passing {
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
