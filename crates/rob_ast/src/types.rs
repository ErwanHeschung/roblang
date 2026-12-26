//! Changing the types written in some code.

use crate::{Block, Decl, DeclKind, Expr, ExprKind, StmtKind, StrPart, Type, TypeKind, TypeParam};

type Visit<'v> = &'v mut dyn FnMut(&mut Type);

impl Type {
    /// Calls `visit` on the types directly inside this one.
    pub fn inner_types(&mut self, visit: Visit) {
        match &mut self.kind {
            TypeKind::Named { path: _, args } => args.iter_mut().for_each(visit),
            TypeKind::Function {
                params,
                result,
                throws,
            } => {
                params.iter_mut().for_each(|(_, ty)| visit(ty));
                visit(result);
                throws.iter_mut().for_each(|ty| visit(ty));
            }
            TypeKind::Tuple(items) => items.iter_mut().for_each(visit),
            TypeKind::Size(_) => {}
            TypeKind::Optional(inner)
            | TypeKind::Shared(inner)
            | TypeKind::Weak(inner)
            | TypeKind::View { inner, .. } => visit(inner),
        }
    }
}

/// Calls `visit` on each type of a declaration, but not on those inside them.
pub fn types_of(decl: &mut Decl, visit: Visit) {
    match &mut decl.kind {
        DeclKind::Class(class) => {
            bounds(&mut class.type_params, visit);
            for param in class.constructor.iter_mut().flatten() {
                visit(&mut param.ty);
                exprs(&mut param.default, visit);
            }
            for supertype in &mut class.supertypes {
                visit(&mut supertype.ty);
                let args = supertype.args.iter_mut().flatten();
                exprs(args.map(|arg| &mut arg.value), visit);
            }
            types_of_all(&mut class.members, visit);
        }
        DeclKind::Interface(item) => {
            bounds(&mut item.type_params, visit);
            item.supertypes.iter_mut().for_each(&mut *visit);
            types_of_all(&mut item.members, visit);
        }
        DeclKind::Enum(item) => {
            bounds(&mut item.type_params, visit);
            item.supertypes.iter_mut().for_each(&mut *visit);
            let fields = item.variants.iter_mut().flat_map(|v| &mut v.fields);
            fields.for_each(|(_, ty)| visit(ty));
            types_of_all(&mut item.members, visit);
        }
        DeclKind::Function(function) => {
            bounds(&mut function.type_params, visit);
            for param in &mut function.params {
                visit(&mut param.ty);
                exprs(&mut param.default, visit);
            }
            function.result.iter_mut().for_each(&mut *visit);
            function.throws.iter_mut().for_each(&mut *visit);
            bounds(&mut function.bounds, visit);
            if let Some(body) = &mut function.body {
                block(body, visit);
            }
        }
        DeclKind::Field(field) => {
            visit(&mut field.ty);
            exprs(&mut field.value, visit);
        }
        DeclKind::Alias(alias) => visit(&mut alias.ty),
        DeclKind::Init(body) => block(body, visit),
    }
}

fn types_of_all(members: &mut [Decl], visit: Visit) {
    members.iter_mut().for_each(|decl| types_of(decl, visit));
}

fn bounds(params: &mut [TypeParam], visit: Visit) {
    params
        .iter_mut()
        .flat_map(|p| &mut p.bounds)
        .for_each(visit);
}

fn block(block: &mut Block, visit: Visit) {
    for stmt in &mut block.statements {
        statement(&mut stmt.kind, visit);
    }
    exprs(block.value.as_deref_mut(), visit);
}

fn statement(statement: &mut StmtKind, visit: Visit) {
    match statement {
        StmtKind::Let { ty, value, .. } => {
            visit(ty);
            exprs(value, visit);
        }
        StmtKind::Expr(value) => expr(value, visit),
        StmtKind::While { condition, body } => {
            expr(condition, visit);
            block(body, visit);
        }
        StmtKind::For {
            ty, iterable, body, ..
        } => {
            visit(ty);
            expr(iterable, visit);
            block(body, visit);
        }
        StmtKind::Try {
            body,
            catches,
            finally,
        } => {
            block(body, visit);
            for catch in catches {
                visit(&mut catch.ty);
                block(&mut catch.body, visit);
            }
            if let Some(finally) = finally {
                block(finally, visit);
            }
        }
    }
}

fn exprs<'a>(values: impl IntoIterator<Item = &'a mut Expr>, visit: Visit) {
    for value in values {
        expr(value, visit);
    }
}

fn expr(value: &mut Expr, visit: Visit) {
    match &mut value.kind {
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
                    expr(value, visit);
                }
            }
        }
        ExprKind::Is { value, ty } | ExprKind::Cast { value, ty } => {
            expr(value, visit);
            visit(ty);
        }
        ExprKind::Unary { operand: value, .. }
        | ExprKind::Member { object: value, .. }
        | ExprKind::TupleIndex { tuple: value, .. }
        | ExprKind::NonNull(value)
        | ExprKind::Weak(value)
        | ExprKind::Throw(value)
        | ExprKind::Yield { value, .. } => expr(value, visit),
        ExprKind::Lambda { params, body, .. } => {
            params.iter_mut().for_each(|param| visit(&mut param.ty));
            expr(body, visit);
        }
        ExprKind::Binary { left, right, .. } => exprs([&mut **left, &mut **right], visit),
        ExprKind::Assign { target, value, .. } => exprs([&mut **target, &mut **value], visit),
        ExprKind::Index { object, index } => exprs([&mut **object, &mut **index], visit),
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            expr(callee, visit);
            type_args.iter_mut().for_each(&mut *visit);
            exprs(args.iter_mut().map(|arg| &mut arg.value), visit);
        }
        ExprKind::Tuple(items) => exprs(items, visit),
        ExprKind::If {
            condition,
            then,
            otherwise,
        } => {
            expr(condition, visit);
            block(then, visit);
            exprs(otherwise.as_deref_mut(), visit);
        }
        ExprKind::Match { subject, arms } => {
            expr(subject, visit);
            for arm in arms {
                exprs(&mut arm.guard, visit);
                expr(&mut arm.body, visit);
            }
        }
        ExprKind::Block(body) => block(body, visit),
        ExprKind::Return(value) => exprs(value.as_deref_mut(), visit),
    }
}
