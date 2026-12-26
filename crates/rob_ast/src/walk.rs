//! Reading every expression and statement of some code.

use crate::{Block, Expr, ExprKind, StmtKind, StrPart};

#[derive(Debug, Clone, Copy)]
pub enum Node<'a> {
    Expr(&'a Expr),
    Statement(&'a StmtKind),
}

/// Calls `visit` on each node before those that it contains. If it returns `false`, these are
/// skipped.
pub fn walk_block<'a>(block: &'a Block, visit: &mut dyn FnMut(Node<'a>) -> bool) {
    for statement in &block.statements {
        walk_statement(&statement.kind, visit);
    }
    walk_all(block.value.as_deref(), visit);
}

fn walk_all<'a>(
    exprs: impl IntoIterator<Item = &'a Expr>,
    visit: &mut dyn FnMut(Node<'a>) -> bool,
) {
    for expr in exprs {
        walk_expr(expr, visit);
    }
}

/// Like `walk_block`, from a statement.
pub fn walk_statement<'a>(statement: &'a StmtKind, visit: &mut dyn FnMut(Node<'a>) -> bool) {
    if !visit(Node::Statement(statement)) {
        return;
    }
    match statement {
        StmtKind::Let { value, .. } => walk_all(value, visit),
        StmtKind::Expr(expr) => walk_expr(expr, visit),
        StmtKind::While { condition, body } => {
            walk_expr(condition, visit);
            walk_block(body, visit);
        }
        StmtKind::For { iterable, body, .. } => {
            walk_expr(iterable, visit);
            walk_block(body, visit);
        }
        StmtKind::Try {
            body,
            catches,
            finally,
        } => {
            walk_block(body, visit);
            for block in catches.iter().map(|catch| &catch.body).chain(finally) {
                walk_block(block, visit);
            }
        }
    }
}

/// Like `walk_block`, from an expression.
pub fn walk_expr<'a>(expr: &'a Expr, visit: &mut dyn FnMut(Node<'a>) -> bool) {
    if !visit(Node::Expr(expr)) {
        return;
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
                    walk_expr(value, visit);
                }
            }
        }
        ExprKind::Unary { operand: value, .. }
        | ExprKind::Is { value, .. }
        | ExprKind::Cast { value, .. }
        | ExprKind::Member { object: value, .. }
        | ExprKind::TupleIndex { tuple: value, .. }
        | ExprKind::NonNull(value)
        | ExprKind::Weak(value)
        | ExprKind::Lambda { body: value, .. }
        | ExprKind::Throw(value) => walk_expr(value, visit),
        ExprKind::Binary { left, right, .. } => walk_all([&**left, &**right], visit),
        ExprKind::Assign { target, value, .. } => walk_all([&**target, &**value], visit),
        ExprKind::Index { object, index } => walk_all([&**object, &**index], visit),
        ExprKind::Call { callee, args, .. } => {
            walk_expr(callee, visit);
            walk_all(args.iter().map(|arg| &arg.value), visit);
        }
        ExprKind::Tuple(items) => walk_all(items, visit),
        ExprKind::If {
            condition,
            then,
            otherwise,
        } => {
            walk_expr(condition, visit);
            walk_block(then, visit);
            walk_all(otherwise.as_deref(), visit);
        }
        ExprKind::Match { subject, arms } => {
            walk_expr(subject, visit);
            for arm in arms {
                walk_all(arm.guard.as_ref(), visit);
                walk_expr(&arm.body, visit);
            }
        }
        ExprKind::Block(block) => walk_block(block, visit),
        ExprKind::Return(value) => walk_all(value.as_deref(), visit),
        ExprKind::Yield { value, .. } => walk_expr(value, visit),
    }
}
