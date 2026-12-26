//! The errors that calls can throw: each one needs a `try`, and must be caught or declared.
//!
//! This runs once the types are right. See `docs/adr/0001-error-handling.md`.

use rob_ast::{
    walk_block, walk_expr, walk_statement, Block, Catch, Decl, DeclKind, Expr, ExprKind, Function,
    Node, StmtKind, UnaryOp,
};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::{Checker, Ty};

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
    Lambda,
    Init,
    /// The value of a field or of a parameter.
    Value,
}

struct Reader<'c, 'a> {
    checker: &'c mut Checker<'a>,
    around: Around<'a>,
    /// The closest `try` block is the last one.
    handlers: Vec<Vec<Caught>>,
    /// The call that the `try` just before is for.
    tried: Option<Span>,
}

/// Where the calls are in `Checker::throwing`.
pub(crate) fn call_span(callee: &Expr) -> Span {
    match &callee.kind {
        ExprKind::Member { name, .. } => name.span,
        _ => callee.span,
    }
}

/// The call that `try` is for: the last one of `a().b()`.
fn call_of(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::Call { .. } => Some(expr),
        ExprKind::NonNull(inner)
        | ExprKind::Member { object: inner, .. }
        | ExprKind::Index { object: inner, .. }
        | ExprKind::TupleIndex { tuple: inner, .. }
        | ExprKind::Cast { value: inner, .. } => call_of(inner),
        _ => None,
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn check_throws(&mut self) {
        let mut reader = Reader {
            checker: self,
            around: Around::Value,
            handlers: Vec::new(),
            tried: None,
        };
        let declarations = &reader.checker.file.declarations;
        for decl in declarations {
            if let DeclKind::Function(function) = &decl.kind {
                if let ("main", Some(throws)) = (&function.name.text[..], &function.throws) {
                    let message = "'main' cannot throw: nothing would catch the error";
                    reader
                        .checker
                        .error(Code::UncaughtError, throws.span, message.to_owned());
                }
            }
        }
        declarations.iter().for_each(|decl| reader.decl(decl));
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
                for supertype in &class.supertypes {
                    let args = supertype.args.iter().flatten();
                    args.for_each(|arg| self.expr(&arg.value));
                }
                class.members.iter().for_each(|member| self.decl(member));
            }
            DeclKind::Interface(item) => item.members.iter().for_each(|m| self.decl(m)),
            DeclKind::Enum(item) => item.members.iter().for_each(|m| self.decl(m)),
            DeclKind::Field(field) => self.defaults([&field.value]),
            DeclKind::Function(function) => {
                self.defaults(function.params.iter().map(|param| &param.default));
                let throws = function.throws.as_ref();
                let throws = throws.map(|ty| self.checker.lower(ty, None));
                self.around = Around::Function(function, throws);
                if let Some(body) = &function.body {
                    self.block(body);
                }
            }
            DeclKind::Init(body) => {
                self.around = Around::Init;
                self.block(body);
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
            ExprKind::Lambda { body, .. } => {
                // It can run later, when the code around has ended.
                let around = std::mem::replace(&mut self.around, Around::Lambda);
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
                self.parts(expr);
                let Some(ty) = self.checker.throwing.get(&call_span(callee)).cloned() else {
                    return;
                };
                if is_tried {
                    self.raise(&ty, expr.span);
                } else {
                    self.missing_try(expr, callee, &ty);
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
        if let ExprKind::Unary {
            op: UnaryOp::Await, ..
        } = &operand.kind
        {
            // The type of the error is not known yet (#51), so it could be any of them.
            for caught in self.handlers.iter_mut().flatten() {
                caught.is_used = true;
            }
            return self.expr(operand);
        }
        let call = call_of(operand);
        let can_throw = call.is_some_and(|call| match &call.kind {
            ExprKind::Call { callee, .. } => self.checker.throwing.contains_key(&call_span(callee)),
            _ => false,
        });
        if can_throw {
            self.tried = call.map(|call| call.span);
        } else if self.checker.types.get(&operand.span) != Some(&Ty::Unknown) {
            let message = "'try' is useless: this cannot throw".to_owned();
            let word = Span::new(expr.span.start, expr.span.start + "try".len());
            let rest = &self.checker.source[word.end..];
            let spaces = rest.len() - rest.trim_start().len();
            let all = Span::new(word.start, word.end + spaces);
            let error = self.checker.error(Code::WrongTry, word, message);
            error.fixes = vec![Fix::safe("remove 'try'", vec![Edit::delete(all)])];
        }
        self.expr(operand);
    }

    fn missing_try(&mut self, expr: &Expr, callee: &Expr, ty: &Ty) {
        let span = call_span(callee);
        let name = &self.checker.source[span.start..span.end];
        let message = format!("'{name}' can throw '{ty}', so this call needs 'try'");
        // `try a().b()` is for `b`.
        let rest = self.checker.source[expr.span.end..].trim_start();
        let is_inside = [".", "?.", "!!", "["]
            .iter()
            .any(|next| rest.starts_with(next));
        let (start, end) = (expr.span.start, expr.span.end);
        let fix = match is_inside {
            true => Fix::safe(
                "write '(try ...)'",
                vec![Edit::insert(start, "(try "), Edit::insert(end, ")")],
            ),
            false => Fix::safe("add 'try'", vec![Edit::insert(start, "try ")]),
        };
        let error = self.checker.error(Code::WrongTry, span, message);
        error.fixes = vec![fix];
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
                            let edits = vec![Edit::insert(result.span.end, text)];
                            fix = Some(Fix::suggestion(format!("add 'throws {ty}'"), edits));
                        }
                        format!("this can throw '{ty}', but '{name}' does not say it")
                    }
                }
            }
            Around::Lambda => format!("this can throw '{ty}', but a lambda cannot throw"),
            Around::Init => format!("this can throw '{ty}', but 'init' cannot throw"),
            Around::Value => format!("this can throw '{ty}', and nothing here can catch it"),
        };
        let has_block = !matches!(self.around, Around::Value);
        let error = self.checker.error(Code::UncaughtError, span, message);
        error.help =
            has_block.then(|| format!("catch it: 'try {{ ... }} catch (e: {ty}) {{ ... }}'"));
        error.fixes = fix.into_iter().collect();
    }
}
