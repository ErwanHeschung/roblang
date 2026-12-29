//! The errors that calls can throw: each one needs a `try`, and must be caught or declared.
//!
//! This runs once the types are right. See `docs/adr/0001-error-handling.md`.

use rob_ast::{
    walk_block, walk_expr, walk_statement, Block, Catch, Decl, DeclKind, Expr, ExprKind, Function,
    Node, StmtKind, Type, TypeKind, UnaryOp,
};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::generic::std_interface;
use crate::member::type_decl;
use crate::{Checker, Prim, Ty};

/// A `catch` around the code being read.
struct Caught {
    ty: Ty,
    /// An error can arrive there.
    is_used: bool,
}

/// What the error leaves if no `catch` stops it.
#[derive(Clone)]
enum Around<'a> {
    Function(&'a Function, Option<Ty>),
    /// `is_task` for the code given to `spawn`. `ty` is the type of the lambda.
    Lambda {
        is_task: bool,
        ty: Ty,
    },
    Constructor,
    /// The value of a field or of a parameter.
    Value,
}

struct Reader<'c, 'a> {
    checker: &'c mut Checker<'a>,
    around: Around<'a>,
    /// The closest `try` block is the last one.
    handlers: Vec<Vec<Caught>>,
    /// The call or the `await` that the `try` just before is for.
    tried: Option<Span>,
    /// The call that the `await` just before is for, and where this `await` is.
    awaited: Option<(Span, Span)>,
}

/// Where the calls are in `Checker::throwing`.
pub(crate) fn call_span(callee: &Expr) -> Span {
    match &callee.kind {
        ExprKind::Member { name, .. } => name.span,
        _ => callee.span,
    }
}

/// What `try` is for: an `await`, or the last call of `a().b()`.
fn call_of(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::Call { .. }
        | ExprKind::Unary {
            op: UnaryOp::Await, ..
        } => Some(expr),
        ExprKind::Member { object: inner, .. }
        | ExprKind::TupleIndex { tuple: inner, .. }
        | ExprKind::Cast { value: inner, .. } => call_of(inner),
        _ => None,
    }
}

/// Whether `throws` after this type would be a part of it.
fn ends_with_function(ty: &Type) -> bool {
    match &ty.kind {
        TypeKind::Function { result, throws, .. } => throws.is_none() || ends_with_function(result),
        TypeKind::Shared(inner) | TypeKind::Weak(inner) | TypeKind::View { inner, .. } => {
            ends_with_function(inner)
        }
        _ => false,
    }
}

/// Finds the errors that leave a code whose types are known.
struct Escaping<'c, 'a> {
    checker: &'c Checker<'a>,
    found: Vec<Ty>,
}

impl<'a> Escaping<'_, 'a> {
    fn node(&mut self, node: Node<'a>) -> bool {
        match node {
            // It keeps its own errors.
            Node::Expr(Expr {
                kind: ExprKind::Lambda { .. },
                ..
            }) => return false,
            Node::Expr(expr) => {
                let ty = match &expr.kind {
                    ExprKind::Throw(value) => self.checker.types.get(&value.span).cloned(),
                    // The task keeps the error of its code.
                    _ => self.checker.error_of(expr),
                };
                self.found.extend(ty);
            }
            Node::Statement(StmtKind::Try {
                body,
                catches,
                finally,
            }) => {
                let before = self.found.len();
                walk_block(body, &mut |node| self.node(node));
                let mut inside = self.found.split_off(before);
                for catch in catches {
                    let caught = self.checker.lower(&catch.ty, None);
                    inside.retain(|ty| !self.checker.is_assignable(ty, &caught));
                }
                self.found.extend(inside);
                let blocks = catches.iter().map(|catch| &catch.body);
                for block in blocks.chain(finally) {
                    walk_block(block, &mut |node| self.node(node));
                }
                return false;
            }
            Node::Statement(_) => {}
        }
        true
    }
}

impl<'a> Checker<'a> {
    /// The error that the code of a lambda lets out, or `Nothing`.
    pub(crate) fn escaping(&self, code: &'a Expr) -> Ty {
        let mut reader = Escaping {
            checker: self,
            found: Vec::new(),
        };
        walk_expr(code, &mut |node| reader.node(node));
        let mut found = reader.found.into_iter();
        let Some(first) = found.next() else {
            return Ty::NOTHING;
        };
        let all = found.try_fold(first, |all, ty| self.common(&all, &ty));
        all.or_else(|| std_interface("Error"))
            .unwrap_or(Ty::Unknown)
    }

    /// The error of a call, or of an `await`.
    fn error_of(&self, expr: &Expr) -> Option<Ty> {
        match &expr.kind {
            ExprKind::Call { callee, .. } => self.throwing.get(&call_span(callee)).cloned(),
            ExprKind::Unary {
                op: UnaryOp::Await,
                operand,
            } if self.is_async_call(operand) => self.error_of(operand),
            ExprKind::Unary {
                op: UnaryOp::Await,
                operand,
            } => match self.types.get(&operand.span) {
                Some(ty @ Ty::Named { args, .. }) if ty.is_std(&["Task"]) => {
                    args.get(1).filter(|ty| **ty != Ty::NOTHING).cloned()
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn is_async_call(&self, expr: &Expr) -> bool {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return false;
        };
        let passing = self.calls.get(&call_span(callee));
        passing.is_some_and(|passing| passing.is_async)
    }

    /// Whether `main` can start the program.
    fn check_main(&mut self, function: &Function) {
        let name = self.resolved.name(Target::Function(function.name.span));
        if name != Some("main") {
            return;
        }
        if let Some(param) = function.params.first() {
            let message = "'main' cannot have parameters";
            self.error(Code::WrongArguments, param.name.span, message);
        }
        if let Some(throws) = &function.throws {
            let message = "'main' cannot throw: nothing would catch the error";
            self.error(Code::UncaughtError, throws.span, message);
        }
        if let Some(result) = &function.result {
            let ty = self.lower(result, None);
            let is_right = matches!(ty, Ty::Prim(Prim::Unit | Prim::Int) | Ty::Unknown);
            if !is_right || function.yields {
                let message = "'main' must return 'Unit' or 'Int'";
                self.error(Code::TypeMismatch, result.span, message).help =
                    Some("an 'Int' is the exit code of the program".to_owned());
            }
        }
    }

    pub(crate) fn check_throws(&mut self) {
        let mut reader = Reader {
            checker: self,
            around: Around::Value,
            handlers: Vec::new(),
            tried: None,
            awaited: None,
        };
        let declarations = &reader.checker.file.declarations;
        for decl in declarations {
            if let DeclKind::Function(function) = &decl.kind {
                reader.checker.check_main(function);
            }
        }
        for decl in declarations {
            let checker = &mut *reader.checker;
            checker.this = checker.own_type(&decl.kind);
            let item = type_decl(&decl.kind);
            let type_params = item.map_or(&[][..], |item| item.type_params);
            checker.bounds = checker.bounds(type_params, None, true);
            reader.decl(decl);
        }
    }
}

impl<'a> Reader<'_, 'a> {
    fn decl(&mut self, decl: &'a Decl) {
        self.around = Around::Value;
        match &decl.kind {
            DeclKind::Class(class) => {
                self.defaults(
                    class
                        .constructor
                        .iter()
                        .flatten()
                        .map(|param| &param.default),
                );
                class.members.iter().for_each(|member| self.decl(member));
            }
            DeclKind::Interface(item) => item.members.iter().for_each(|m| self.decl(m)),
            DeclKind::Enum(item) => item.members.iter().for_each(|m| self.decl(m)),
            DeclKind::Field(field) => self.defaults([&field.value]),
            DeclKind::Function(function) => {
                let outer = self.checker.bounds.len();
                let bounds = self.checker.function_bounds(function, None);
                self.checker.bounds.extend(bounds);
                self.defaults(function.params.iter().map(|param| &param.default));
                let throws = function.throws.as_ref();
                let throws = throws.map(|ty| self.checker.lower(ty, None));
                self.around = Around::Function(function, throws);
                if let Some(body) = &function.body {
                    self.block(body);
                }
                self.checker.bounds.truncate(outer);
            }
            DeclKind::Alias(_) => {}
            DeclKind::Constructor(function) => {
                self.defaults(function.params.iter().map(|param| &param.default));
                self.around = Around::Constructor;
                if let Some(body) = &function.body {
                    self.block(body);
                }
            }
        }
    }

    fn defaults(&mut self, values: impl IntoIterator<Item = &'a Option<Expr>>) {
        for value in values.into_iter().flatten() {
            self.expr(value);
        }
    }

    fn node(&mut self, node: Node<'a>) {
        match node {
            Node::Expr(expr) => self.expr(expr),
            Node::Statement(StmtKind::Try {
                body,
                catches,
                finally,
            }) => self.try_block(body, catches, finally.as_ref()),
            Node::Statement(statement) => {
                let mut is_first = true;
                walk_statement(statement, &mut |node| {
                    if !std::mem::take(&mut is_first) {
                        self.node(node);
                        return false;
                    }
                    true
                });
            }
        }
    }

    fn block(&mut self, block: &'a Block) {
        walk_block(block, &mut |node| {
            self.node(node);
            false
        });
    }

    fn try_block(&mut self, body: &'a Block, catches: &'a [Catch], finally: Option<&'a Block>) {
        let types = catches.iter().map(|catch| Caught {
            ty: self.checker.lower(&catch.ty, None),
            is_used: false,
        });
        let types = types.collect();
        self.handlers.push(types);
        self.block(body);
        let found = self.handlers.pop().unwrap_or_default();
        for (index, (caught, catch)) in found.iter().zip(catches).enumerate() {
            if caught.is_used {
                continue;
            }
            let ty = &caught.ty;
            let mut before = found[..index].iter();
            let message = match before.any(|other| self.checker.is_assignable(ty, &other.ty)) {
                true => format!("'{ty}' is already caught before"),
                false => format!("nothing in this 'try' can throw '{ty}'"),
            };
            self.checker
                .error(Code::UselessCatch, catch.ty.span, message);
        }
        catches.iter().for_each(|catch| self.block(&catch.body));
        finally.into_iter().for_each(|block| self.block(block));
    }

    fn expr(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Try,
                operand,
            } => self.try_call(expr, operand),
            ExprKind::Unary {
                op: UnaryOp::Await,
                operand,
            } => self.wait(expr, operand),
            ExprKind::Lambda { body, .. } => {
                // It can run later, when the code around has ended.
                let is_task = self.checker.task_codes.contains(&body.span);
                let ty = self.checker.types.get(&expr.span);
                let ty = ty.cloned().unwrap_or(Ty::Unknown);
                let around = std::mem::replace(&mut self.around, Around::Lambda { is_task, ty });
                let handlers = std::mem::take(&mut self.handlers);
                self.expr(body);
                self.around = around;
                self.handlers = handlers;
            }
            ExprKind::Throw(value) => {
                self.expr(value);
                if let Some(ty) = self.checker.types.get(&value.span).cloned() {
                    self.raise(&ty, expr.span);
                }
            }
            ExprKind::Call { callee, .. } => {
                let is_tried = self.tried.take_if(|span| *span == expr.span).is_some();
                let awaited = self.awaited.take_if(|(call, _)| *call == expr.span);
                self.parts(expr);
                if self.checker.task_codes.contains(&expr.span) {
                    // The task waits for it, and keeps its error.
                    return;
                }
                let passing = self.checker.calls.get(&call_span(callee));
                if awaited.is_none() && passing.is_some_and(|passing| passing.is_async) {
                    return self.missing_await(expr, callee, is_tried);
                }
                let whole = awaited.map_or(expr.span, |(_, whole)| whole);
                let Some(ty) = self.checker.throwing.get(&call_span(callee)).cloned() else {
                    return;
                };
                if is_tried {
                    self.raise(&ty, whole);
                } else {
                    self.missing_try(whole, call_span(callee), &ty);
                    self.catch(&ty);
                }
            }
            _ => self.parts(expr),
        }
    }

    fn parts(&mut self, expr: &'a Expr) {
        let mut is_first = true;
        walk_expr(expr, &mut |node| {
            if !std::mem::take(&mut is_first) {
                self.node(node);
                return false;
            }
            true
        });
    }

    fn try_call(&mut self, expr: &'a Expr, operand: &'a Expr) {
        if self.checker.task_codes.contains(&expr.span) && call_of(operand).is_some() {
            let mut code = operand;
            while let ExprKind::Unary { operand, .. } = &code.kind {
                code = operand;
            }
            let message = "the error goes in the task: the 'try' is for its 'await'".to_owned();
            let before = Span::new(expr.span.start, code.span.start);
            let words = self.checker.source[before.start..before.end].trim_end();
            let title = format!("remove '{words}'");
            let word = Span::new(before.start, before.start + words.len());
            let error = self.checker.error(Code::WrongTry, word, message);
            error.fixes = vec![Fix::safe(title, vec![Edit::delete(before)])];
            return;
        }
        let call = call_of(operand);
        if call.is_some_and(|call| self.checker.error_of(call).is_some()) {
            self.tried = call.map(|call| call.span);
        } else if self.checker.types.get(&operand.span) != Some(&Ty::Unknown) {
            self.useless_try(expr, "'try' is useless: this cannot throw".to_owned());
        }
        self.expr(operand);
    }

    fn useless_try(&mut self, expr: &Expr, message: String) {
        let word = Span::new(expr.span.start, expr.span.start + "try".len());
        let rest = &self.checker.source[word.end..];
        let spaces = rest.len() - rest.trim_start().len();
        let all = Span::new(word.start, word.end + spaces);
        let error = self.checker.error(Code::WrongTry, word, message);
        error.fixes = vec![Fix::safe("remove 'try'", vec![Edit::delete(all)])];
    }

    /// `await` in front of a call or of a task.
    fn wait(&mut self, expr: &'a Expr, operand: &'a Expr) {
        self.check_can_wait(expr.span);
        let is_tried = self.tried.take_if(|span| *span == expr.span).is_some();
        if self.checker.is_async_call(operand) {
            self.awaited = Some((operand.span, expr.span));
            self.tried = is_tried.then_some(operand.span);
            return self.expr(operand);
        }
        self.expr(operand);
        let Some(ty) = self.checker.error_of(expr) else {
            return;
        };
        if is_tried {
            self.raise(&ty, expr.span);
        } else {
            self.missing_try(expr.span, operand.span, &ty);
            self.catch(&ty);
        }
    }

    /// Only the code that says it can wait does it.
    fn check_can_wait(&mut self, span: Span) {
        let word = Span::new(span.start, span.start + "await".len());
        let mut fix = None;
        let (message, help) = match &self.around {
            Around::Function(function, _) if function.is_async || function.is_test => return,
            Around::Lambda { is_task: true, .. } => return,
            Around::Function(function, _) => {
                let name = &function.name;
                let before = &self.checker.source[..name.span.start];
                if let Some(at) = before.rfind("fun") {
                    let edits = vec![Edit::insert(at, "async ")];
                    fix = Some(Fix::suggestion("add 'async'", edits));
                }
                (
                    format!(
                        "'await' needs an 'async' function, and '{}' is not one",
                        name.text
                    ),
                    "or call 'join' on a task: 'spawn(() -> f()).join()'",
                )
            }
            Around::Lambda { .. } => (
                "a lambda cannot wait, except the one given to 'spawn'".to_owned(),
                "wait before, and use the result in the lambda",
            ),
            Around::Constructor => (
                "a constructor cannot wait".to_owned(),
                "wait before, and give the result to the constructor",
            ),
            Around::Value => (
                "this value cannot wait".to_owned(),
                "wait in an 'async' function",
            ),
        };
        let error = self.checker.error(Code::WrongAwait, word, message);
        error.help = Some(help.to_owned());
        error.fixes = fix.into_iter().collect();
    }

    fn missing_await(&mut self, expr: &Expr, callee: &Expr, is_tried: bool) {
        let span = call_span(callee);
        let name = &self.checker.source[span.start..span.end];
        let message = format!("'{name}' is 'async', so this call needs 'await'");
        let error = self.checker.throwing.get(&span).cloned();
        let word = match error.is_some() && !is_tried {
            true => "try await ",
            false => "await ",
        };
        let fix = self.prefix(expr.span, word);
        let reported = self.checker.error(Code::WrongAwait, span, message);
        reported.help = Some(format!(
            "or start it in another thread: 'spawn(() -> {name}(...))'"
        ));
        reported.fixes = vec![fix];
        if let Some(error) = error {
            self.catch(&error);
        }
    }

    /// `whole` is what needs the `try`, and `name` is what can throw.
    fn missing_try(&mut self, whole: Span, name: Span, ty: &Ty) {
        let text = &self.checker.source[name.start..name.end];
        let what = match self.checker.throwing.contains_key(&name) {
            true => "call",
            false => "'await'",
        };
        let message = format!("'{text}' can throw '{ty}', so this {what} needs 'try'");
        let fix = self.prefix(whole, "try ");
        let error = self.checker.error(Code::WrongTry, name, message);
        error.fixes = vec![fix];
    }

    /// Writes a word before an expression. `try a().b()` is for `b`.
    fn prefix(&self, whole: Span, word: &str) -> Fix {
        let rest = self.checker.source[whole.end..].trim_start();
        let is_inside = [".", "?.", "["].iter().any(|next| rest.starts_with(next));
        let word_only = word.trim_end();
        match is_inside {
            true => Fix::safe(
                format!("write '({word}...)'"),
                vec![
                    Edit::insert(whole.start, format!("({word}")),
                    Edit::insert(whole.end, ")"),
                ],
            ),
            false => Fix::safe(
                format!("add '{word_only}'"),
                vec![Edit::insert(whole.start, word)],
            ),
        }
    }

    /// Finds the `catch` for an error. Returns whether one always stops it.
    fn catch(&mut self, ty: &Ty) -> bool {
        for caught in self.handlers.iter_mut().rev().flatten() {
            if self.checker.is_assignable(ty, &caught.ty) {
                caught.is_used = true;
                return true;
            }
            // `throws Error` can be a more precise error.
            caught.is_used |= self.checker.is_assignable(&caught.ty, ty);
        }
        false
    }

    /// An error of this type appears here.
    fn raise(&mut self, ty: &Ty, span: Span) {
        if self.catch(ty) {
            return;
        }
        let mut fix = None;
        let message = match &self.around {
            Around::Function(_, Some(throws)) if self.checker.is_assignable(ty, throws) => return,
            Around::Lambda {
                ty: Ty::Function { throws, .. },
                ..
            } if self.checker.is_assignable(ty, throws) => return,
            // The error makes the test fail.
            Around::Function(function, _) if function.is_test => return,
            Around::Function(function, throws) => {
                let name = &function.name.text;
                let result = function.result.as_ref();
                match throws {
                    Some(throws) => {
                        format!("this can throw '{ty}', but '{name}' only throws '{throws}'")
                    }
                    None => {
                        // Nobody would catch the errors of `main`.
                        if let (Some(result), true) = (result, name != "main") {
                            let text = format!(" throws {ty}");
                            let end = result.span.end;
                            // `() -> Int throws E` is a type.
                            let edits = match ends_with_function(result) {
                                true => vec![
                                    Edit::insert(result.span.start, "("),
                                    Edit::insert(end, format!("){text}")),
                                ],
                                false => vec![Edit::insert(end, text)],
                            };
                            fix = Some(Fix::suggestion(format!("add 'throws {ty}'"), edits));
                        }
                        format!("this can throw '{ty}', but '{name}' does not say it")
                    }
                }
            }
            Around::Lambda {
                ty: Ty::Function { throws, .. },
                ..
            } if **throws != Ty::NOTHING => {
                format!("this can throw '{ty}', but this lambda only throws '{throws}'")
            }
            Around::Lambda {
                ty: lambda @ Ty::Function { .. },
                ..
            } => {
                format!("this can throw '{ty}', but this lambda cannot: it is a '{lambda}'")
            }
            Around::Lambda { .. } => return,
            Around::Constructor => format!("this can throw '{ty}', but a constructor cannot throw"),
            Around::Value => format!("this can throw '{ty}', and nothing here can catch it"),
        };
        let has_block = !matches!(self.around, Around::Value);
        let error = self.checker.error(Code::UncaughtError, span, message);
        error.help =
            has_block.then(|| format!("catch it: 'try {{ ... }} catch (e: {ty}) {{ ... }}'"));
        error.fixes = fix.into_iter().collect();
    }
}
