//! Expressions.

use rob_ast::{
    BinOp, Block, Decl, DeclKind, Expr, ExprKind, Function, LambdaParam, MatchArm, Mode, StmtKind,
    StrPart, Type,
};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::call::contains_unknown;
use crate::flow::{each_expr, join, Facts};
use crate::operator::{is_literal_number, literal_fits};
use crate::{Checker, Mutability, Prim, Ty, Want};

impl<'a> Checker<'a> {
    /// Reads an expression, and checks that its type is the one wanted.
    pub(crate) fn expr(&mut self, expr: &'a Expr, want: Want) -> Ty {
        // The branches are checked one by one, to report the wrong one.
        let ty = match &expr.kind {
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => self.if_expr(condition, then, otherwise.as_deref(), want),
            ExprKind::Match { subject, arms, .. } => self.match_expr(subject, arms, want),
            ExprKind::Block(block) => self.branch(block, want),
            _ => {
                let hint = match want {
                    Want::Type(ty) => Some(ty),
                    Want::Any | Want::Discard => None,
                };
                let ty = self.infer_simple(expr, hint);
                if let Want::Type(expected) = want {
                    self.expect_type(expr, &ty, expected);
                }
                ty
            }
        };
        self.record(expr.span, &ty);
        ty
    }

    /// Reads an expression. `hint` is the type of the literal numbers, if it can be known.
    pub(crate) fn infer(&mut self, expr: &'a Expr, hint: Option<&Ty>) -> Ty {
        if has_branches(expr) {
            return self.expr(expr, Want::Any);
        }
        let ty = self.infer_simple(expr, hint);
        self.record(expr.span, &ty);
        ty
    }

    /// Reads the right side of a calculation. A number must have the type of the left side, in each
    /// branch too.
    pub(crate) fn same_number(&mut self, expr: &'a Expr, left: &Ty) -> Ty {
        if !has_branches(expr) || !matches!(left, Ty::Prim(prim) if prim.is_numeric()) {
            return self.infer(expr, Some(left));
        }
        let errors = self.errors.len();
        let ty = self.expr(expr, Want::Type(left));
        match self.errors.len() == errors {
            true => ty,
            false => Ty::Unknown,
        }
    }

    fn infer_simple(&mut self, expr: &'a Expr, hint: Option<&Ty>) -> Ty {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Literal(literal) => self.literal(literal, span, hint),
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        self.expr(value, Want::Any);
                    }
                }
                Ty::STRING
            }
            ExprKind::Ident(_) => {
                let ty = self.ident(span, hint);
                self.read_place(expr, ty)
            }
            ExprKind::Unary { op, operand } => self.unary(*op, operand, span, hint),
            ExprKind::Binary { op, left, right } => self.binary(*op, left, right, span, hint),
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value, span);
                Ty::UNIT
            }
            ExprKind::Is { value, ty } => {
                self.check_type(ty);
                self.expr(value, Want::Any);
                Ty::BOOL
            }
            ExprKind::Cast { value, ty } => self.cast(value, ty, span),
            ExprKind::Member { object, name, safe } => match self.variant(name.span, &[], hint) {
                Some(ty) => ty,
                None => {
                    if let (ExprKind::This, Some(field)) = (&object.kind, self.own_field(name)) {
                        self.check_value(field, name.span);
                    }
                    self.reads_part = matches!(object.kind, ExprKind::This);
                    let ty = self.read_member(object, name, *safe, span);
                    self.read_place(expr, ty)
                }
            },
            ExprKind::TupleIndex { tuple, index } => match self.expr(tuple, Want::Any) {
                Ty::Tuple(items) => match items.get(*index as usize) {
                    Some(ty) => ty.clone(),
                    None => {
                        let count = items.len();
                        let message = format!("this tuple has {count} elements, from 0");
                        self.error(Code::NoSuchElement, span, message);
                        Ty::Unknown
                    }
                },
                Ty::Unknown => Ty::Unknown,
                ty => {
                    let message = format!("'{ty}' is not a tuple");
                    self.error(Code::NoSuchElement, span, message);
                    Ty::Unknown
                }
            },
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                let before = self.facts.clone();
                let ty = self.call(callee, type_args, args, hint);
                self.forget_args(args);
                if matches!(callee.kind, ExprKind::Member { safe: true, .. }) {
                    // The arguments are not read if the object is absent.
                    self.facts = join(&before, &self.facts);
                }
                ty
            }
            ExprKind::Weak(value) => match self.expr(value, Want::Any) {
                Ty::Shared(inner) => Ty::Weak(inner),
                Ty::Unknown => Ty::Unknown,
                ty => {
                    let message = format!("'weak' needs a 'shared' value, not '{ty}'");
                    self.error(Code::TypeMismatch, value.span, message);
                    Ty::Unknown
                }
            },
            ExprKind::Lambda { params, body, .. } => self.lambda(params, body, hint),
            ExprKind::Tuple(items) => {
                let hint = match hint {
                    Some(Ty::Option(inner)) => Some(&**inner),
                    _ => hint,
                };
                let hints = match hint {
                    Some(Ty::Tuple(hints)) if hints.len() == items.len() => Some(hints),
                    _ => None,
                };
                let read = |(i, item)| self.infer(item, hints.map(|hints| &hints[i]));
                Ty::Tuple(items.iter().enumerate().map(read).collect())
            }
            ExprKind::Return(value) => {
                if self.in_constructor {
                    self.constructor_ends.push(self.facts.clone());
                }
                let result = self.result.clone();
                match value {
                    Some(value) => {
                        let ty = self.expr(value, Want::Type(&result));
                        self.returned.push((value, ty));
                    }
                    None if self.lacks_value(&Ty::UNIT, &result) => {
                        let message = format!("expected a value of type '{result}'");
                        self.error(Code::TypeMismatch, span, message);
                    }
                    None => {}
                }
                Ty::NOTHING
            }
            ExprKind::Yield { value, is_each } => {
                let element = self.element.clone();
                match value.yielded_values().filter(|_| *is_each) {
                    Some((mode, values)) => {
                        self.expr(value, Want::Discard);
                        self.check_each(mode, values);
                    }
                    None => {
                        self.expr(value, Want::Type(&element));
                    }
                }
                Ty::UNIT
            }
            ExprKind::Throw(value) => {
                let ty = self.expr(value, Want::Any);
                self.check_error(&ty, "throw", value.span);
                Ty::NOTHING
            }
            ExprKind::Break => {
                self.breaks.push(self.facts.clone());
                Ty::NOTHING
            }
            ExprKind::Continue => {
                self.continues.push(self.facts.clone());
                Ty::NOTHING
            }
            ExprKind::This if self.is_static => {
                self.no_object("this", span);
                Ty::Unknown
            }
            ExprKind::This => {
                if !std::mem::take(&mut self.reads_part) {
                    self.check_object(span);
                }
                self.this.clone().unwrap_or(Ty::Unknown)
            }
            ExprKind::Super => self.super_type().unwrap_or(Ty::Unknown),
            ExprKind::Error => Ty::Unknown,
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_) => {
                self.expr(expr, Want::Any)
            }
        }
    }

    fn ident(&mut self, span: Span, hint: Option<&Ty>) -> Ty {
        let Some(target) = self.resolved.targets.get(&span) else {
            return Ty::Unknown;
        };
        if let Some(ty) = self.variant(span, &[], hint) {
            return ty;
        }
        if let Target::Field(name) = target {
            if self.is_static && !self.is_static_field(*name) {
                self.no_object(&self.source[span.start..span.end], span);
            }
            self.check_own_field(*name, span);
        }
        match target {
            Target::Local(name) | Target::Field(name) | Target::Constant(name) => {
                self.check_value(*name, span);
                let value = self.values.get(name);
                if value.is_some_and(|value| value.mutability == Mutability::Field) {
                    self.fixed_fields.insert(span, Some(*name));
                }
                self.declared(*name)
            }
            _ => {
                let text = &self.source[span.start..span.end];
                let is_type = text.starts_with(char::is_uppercase);
                let (what, help) = match is_type {
                    true => ("type", format!("write '{text}(...)' for an object")),
                    false => {
                        let lambda = self.lambda_for(text, *target);
                        let help =
                            format!("write '{text}(...)' to call it, or a lambda: '{lambda}'");
                        ("function", help)
                    }
                };
                let message = format!("'{text}' is a {what}, not a value");
                self.error(Code::TypeMismatch, span, message).help = Some(help);
                Ty::Unknown
            }
        }
    }

    /// The lambda that does the same as a function.
    fn lambda_for(&self, name: &str, target: Target) -> String {
        let std_file = |file: usize| &rob_std::files()[file];
        let (source, declarations, declared) = match target {
            Target::Function(at) | Target::Method(at) => {
                (self.source, &self.file.declarations, Some(at))
            }
            Target::Std { file, span } => {
                let file = std_file(file);
                (file.source, &file.file.declarations, Some(span))
            }
            _ => (self.source, &self.file.declarations, None),
        };
        let is_declared = |function: &&Function| Some(function.name.span) == declared;
        let function = declarations.iter().find_map(|decl| {
            let members = match &decl.kind {
                DeclKind::Class(class) => &class.members[..],
                DeclKind::Interface(item) => &item.members,
                DeclKind::Enum(item) => &item.members,
                _ => &[],
            };
            let mut functions = std::iter::once(decl).chain(members).filter_map(function_of);
            functions.find(is_declared)
        });
        // The types of a generic function depend on the call.
        let function = function.filter(|function| function.type_params.is_empty());
        let Some(function) = function else {
            return format!("(...) -> {name}(...)");
        };
        let mut params = Vec::new();
        let mut args = Vec::new();
        for param in &function.params {
            let marker = match param.mode {
                Mode::Read => "",
                Mode::Mut => "mut ",
                Mode::Move => "move ",
            };
            let ty = &source[param.ty.span.start..param.ty.span.end];
            params.push(format!("{marker}{}: {ty}", param.name.text));
            args.push(format!("{marker}{}", param.name.text));
        }
        format!("({}) -> {name}({})", params.join(", "), args.join(", "))
    }

    /// Reads a variable or a field, whose type can be more precise here than its declaration.
    fn read_place(&mut self, expr: &Expr, declared: Ty) -> Ty {
        let place = self.place(expr);
        let fact = place.and_then(|place| self.facts.get(&place));
        fact.cloned().unwrap_or(declared)
    }

    /// Reports the use of a variable that may not have a value yet.
    fn check_value(&mut self, name: Span, span: Span) {
        if !self.without_value.contains(&name) || self.facts.is_set(name) {
            return;
        }
        let text = &self.source[name.start..name.end];
        let message = match self.facts.is_maybe_set(name) {
            true => format!("'{text}' does not have a value on every path"),
            false => format!("'{text}' has no value yet"),
        };
        let help = format!("give it one before, or in its declaration: '{text}: ... = ...'");
        self.error(Code::MissingValue, span, message).help = Some(help);
        self.facts.set(name); // one error is enough
    }

    /// Reports the use of the whole object, in a constructor that is not at its end.
    pub(crate) fn check_object(&mut self, span: Span) {
        let Some(building) = &self.building else {
            return;
        };
        let (message, help) = if building.is_open {
            (
                "the constructor of an 'open' class cannot use the whole object".to_owned(),
                "the fields of a derived class have no value yet: only use the fields of this one",
            )
        } else {
            let mut fields = building.fields.iter();
            let Some(name) = fields.find(|name| !self.facts.is_set(**name)) else {
                return;
            };
            let field = &self.source[name.start..name.end];
            (
                format!("the object is used here, but its field '{field}' has no value yet"),
                "give a value to every field before",
            )
        };
        self.error(Code::MissingValue, span, message).help = Some(help.to_owned());
        self.building = None; // one error is enough
    }

    /// The type written in a declaration.
    fn declared(&self, name: Span) -> Ty {
        let Some(value) = self.values.get(&name) else {
            return Ty::Unknown;
        };
        let is_own = |span: Span| self.decl.start <= span.start && span.end <= self.decl.end;
        // An inherited field can use the type parameters of its own class.
        if let (false, Some(this)) = (is_own(name), &self.this) {
            if let Some(ty) = self.field_type(this, &self.source[name.start..name.end]) {
                return ty;
            }
        }
        value
            .ty
            .erase(&|param| !param.declaration().is_some_and(is_own))
    }

    fn assign(&mut self, op: Option<BinOp>, target: &'a Expr, value: &'a Expr, span: Span) {
        let ty = match (&target.kind, self.resolved.targets.get(&target.span)) {
            (
                ExprKind::Ident(name),
                Some(Target::Local(decl) | Target::Field(decl) | Target::Constant(decl)),
            ) => {
                self.check_own_field(*decl, target.span);
                self.check_mutable(name, *decl, op.is_some(), target.span);
                if op.is_some() {
                    self.check_value(*decl, target.span);
                }
                self.declared(*decl)
            }
            (ExprKind::Member { object, name, .. }, _) => {
                self.reads_part = matches!(object.kind, ExprKind::This);
                if op.is_some() && self.reads_part {
                    if let Some(field) = self.own_field(name) {
                        self.check_value(field, name.span);
                    }
                }
                match self.assigned_member(object, name) {
                    Some(field) => {
                        let is_this = matches!(object.kind, ExprKind::This);
                        let is_allowed = field.mutability == Mutability::Mutable
                            || self.in_constructor && is_this;
                        if !is_allowed {
                            self.not_mutable(&name.text, field.declaration, name.span);
                        }
                        field.ty
                    }
                    None => Ty::Unknown,
                }
            }
            (ExprKind::Call { .. }, _) => {
                let ty = self.expr(target, Want::Any);
                match self.check_assigned_call(target, &ty) {
                    true => {
                        if op.is_none() {
                            self.assigned_get_mut(target, value);
                        }
                        ty
                    }
                    false => Ty::Unknown,
                }
            }
            _ => self.expr(target, Want::Any),
        };
        // `x += 1` changes the content of `x`, which can be more precise than its declaration.
        let current = match op {
            Some(_) => self.read_place(target, ty.clone()),
            None => ty.clone(),
        };
        let found = match op {
            None => self.expr(value, Want::Type(&ty)),
            Some(op) if op.is_shift() => self.shift(op, &current, value, span),
            Some(op) => {
                let other = self.same_number(value, &current);
                match op.is_bitwise() {
                    true => self.bitwise(op, &current, &other, span),
                    false => self.arithmetic(op, &current, &other, span),
                }
            }
        };
        self.record(target.span, &current);
        self.assigned(target, &ty, &found);
        match self.resolved.targets.get(&target.span) {
            Some(Target::Local(name) | Target::Field(name)) => {
                self.facts.set(*name);
                self.last_assignment.insert(*name, target.span);
            }
            _ => {
                if let ExprKind::Member { object, name, .. } = &target.kind {
                    if let (ExprKind::This, Some(field)) = (&object.kind, self.own_field(name)) {
                        self.facts.set(field);
                    }
                }
            }
        }
    }

    fn check_mutable(&mut self, name: &str, declaration: Span, is_update: bool, span: Span) {
        let is_allowed = match self.values.get(&declaration).map(|value| value.mutability) {
            None | Some(Mutability::Mutable) => true,
            Some(Mutability::Uninitialized) if self.facts.is_maybe_set(declaration) => {
                self.already_set(declaration, span);
                return;
            }
            Some(Mutability::Uninitialized) => !is_update,
            Some(Mutability::Field) => self.in_constructor,
            Some(Mutability::Immutable) => false,
            Some(Mutability::Kept) => {
                let ty = self.declared(declaration);
                let message =
                    format!("'{name}' is a '{ty}' of the caller, so it cannot be replaced");
                return self.replaced(span, message);
            }
        };
        if !is_allowed {
            self.not_mutable(name, Some(declaration), span);
        }
    }

    fn not_mutable(&mut self, name: &str, declaration: Option<Span>, span: Span) {
        // `mut` is not possible in a pattern.
        let in_pattern = declaration.is_some_and(|name| self.pattern_names.contains(&name));
        let fix = declaration.filter(|_| !in_pattern).map(|declaration| {
            let edits = vec![Edit::insert(declaration.start, "mut ")];
            let value = self.values.get(&declaration);
            // `x += 1` also needs a first value.
            let is_set = value.is_none_or(|v| v.mutability != Mutability::Uninitialized);
            // With `mut`, a parameter would change the value of the caller, and a loop its elements.
            let is_safe = is_set && self.without_mut.contains(&declaration);
            Fix::safe_if(is_safe, format!("declare 'mut {name}'"), edits)
        });
        let message = format!("'{name}' cannot change: it is not declared 'mut'");
        let error = self.error(Code::NotMutable, span, message);
        error.fixes = fix.into_iter().collect();
        error.help = in_pattern
            .then(|| "a pattern only names a value: put it in a 'mut' variable first".to_owned());
    }

    fn cast(&mut self, value: &'a Expr, ty: &Type, span: Span) -> Ty {
        let from = self.expr(value, Want::Any);
        self.check_type(ty);
        let to = self.lower(ty, None);
        if let (Ty::Prim(a), Ty::Prim(b)) = (&from, &to) {
            if a != b && *a != Prim::Nothing {
                let message = format!("'as' cannot convert '{from}' to '{to}'");
                let help = match a.is_numeric() && b.is_numeric() {
                    true => Some(format!("use '.to{to}()'")),
                    false => None,
                };
                self.error(Code::InvalidCast, span, message).help = help;
            }
        }
        to
    }

    fn lambda(&mut self, params: &'a [LambdaParam], body: &'a Expr, hint: Option<&Ty>) -> Ty {
        // The lambda can run later, after other changes.
        let facts = self.facts.clone();
        self.keep_constant_facts();
        self.forget_changes(|visit| each_expr(body, visit));
        self.maybe_changes(|visit| each_expr(body, visit));
        let breaks = std::mem::take(&mut self.breaks);
        let continues = std::mem::take(&mut self.continues);
        let mut types = Vec::new();
        for param in params {
            self.check_type(&param.ty);
            let ty = self.lower(&param.ty, None);
            let mutability = match param.mode {
                Mode::Mut => Mutability::Mutable,
                _ => Mutability::Immutable,
            };
            self.declare(param.name.span, ty.clone(), mutability);
            types.push(ty);
        }
        // Whether the result is a view is only known from the type that is expected.
        let (expected, lends, throws) = match hint {
            Some(Ty::Function {
                result,
                lends,
                throws,
                ..
            }) => ((**result).clone(), *lends, (**throws).clone()),
            _ => (Ty::Unknown, false, Ty::Unknown),
        };
        let outer = std::mem::replace(&mut self.result, expected.clone());
        let outer_returned = std::mem::take(&mut self.returned);
        let mut result = match &expected {
            Ty::Prim(Prim::Unit) => {
                self.expr(body, Want::Discard);
                Ty::UNIT
            }
            Ty::Unknown => self.expr(body, Want::Any),
            _ if contains_unknown(&expected) => self.expr(body, Want::Type(&expected)),
            _ => {
                self.expr(body, Want::Type(&expected));
                expected.clone()
            }
        };
        if let ExprKind::Block(block) = &body.kind {
            self.body_value(block, &expected);
        }
        self.result = outer;
        self.facts = facts;
        self.breaks = breaks;
        self.continues = continues;
        self.forget_changes(|visit| each_expr(body, visit));
        self.maybe_changes(|visit| each_expr(body, visit));
        let returned = std::mem::replace(&mut self.returned, outer_returned);
        if contains_unknown(&expected) {
            result = self.returned_type(result, &returned);
        }
        let throws = match contains_unknown(&throws) {
            true => self.escaping(body),
            false => throws,
        };
        Ty::Function {
            modes: params.iter().map(|param| param.mode).collect(),
            params: types,
            result: Box::new(result),
            lends,
            throws: Box::new(throws),
        }
    }

    /// The result of a lambda whose body gives `result`, and that has these `return`.
    fn returned_type(&mut self, mut result: Ty, returned: &[(&'a Expr, Ty)]) -> Ty {
        // The literal numbers last, because they take the type of the others.
        let (literals, others): (Vec<_>, Vec<_>) = returned
            .iter()
            .partition(|(value, _)| is_literal_number(value));
        for (value, ty) in others.into_iter().chain(literals) {
            let mut ty = ty.clone();
            let prim = result.as_numeric().filter(|_| is_literal_number(value));
            if prim.is_some_and(|prim| literal_fits(value, prim)) {
                ty = self.infer(value, Some(&result));
            }
            let Some(common) = self.common(&result, &ty) else {
                let message = format!("this lambda returns a '{result}' and a '{ty}'");
                self.error(Code::TypeMismatch, value.span, message);
                return Ty::Unknown;
            };
            result = common;
        }
        result
    }

    // Branches

    fn if_expr(
        &mut self,
        condition: &'a Expr,
        then: &'a Block,
        otherwise: Option<&'a Expr>,
        want: Want,
    ) -> Ty {
        self.expr(condition, Want::Type(&Ty::BOOL));
        let before = self.facts.clone();
        self.narrow(condition, true);
        let then_span = then.span;
        let Some(otherwise) = otherwise else {
            let then = self.block(then, Want::Discard);
            let after_then = std::mem::replace(&mut self.facts, before);
            self.narrow(condition, false);
            if then != Ty::NOTHING {
                self.facts = join(&after_then, &self.facts);
            }
            if let Want::Type(expected) = want {
                self.no_value(then_span, &Ty::UNIT, expected, None);
            }
            return Ty::UNIT;
        };
        let mut result = self.branch(then, want);
        let after_then = std::mem::replace(&mut self.facts, before);
        self.narrow(condition, false);
        let other = self.expr(otherwise, want);
        // A branch that leaves the function says nothing about what follows.
        match (result == Ty::NOTHING, other == Ty::NOTHING) {
            (true, _) => {}
            (false, true) => self.facts = after_then,
            (false, false) => self.facts = join(&after_then, &self.facts),
        }
        self.join(&mut result, &other, otherwise.span, want);
        result
    }

    /// A block that gives its value.
    fn branch(&mut self, block: &'a Block, want: Want) -> Ty {
        let ty = self.block(block, want);
        if let Want::Type(expected) = want {
            if block.value.is_none() {
                let help = "the value of a block is its last expression, without ';'";
                let help = self.ends_with_value(block).then(|| help.to_owned());
                self.no_value(block.span, &ty, expected, help);
            }
        }
        ty
    }

    /// Whether the last statement is a value with a semicolon, as in `{ 1; }`.
    fn ends_with_value(&self, block: &Block) -> bool {
        let last = block.statements.last().map(|statement| &statement.kind);
        let Some(StmtKind::Expr(value)) = last else {
            return false;
        };
        let ty = self.types.get(&value.span);
        ty.is_some_and(|ty| !matches!(ty, Ty::Unknown) && *ty != Ty::UNIT && *ty != Ty::NOTHING)
    }

    /// Whether code without a last value, of type `found`, is wrong where `expected` is needed.
    /// `Unit` is `Clonable` too, but here it means that there is no value.
    pub(crate) fn lacks_value(&self, found: &Ty, expected: &Ty) -> bool {
        let is_known = *expected != Ty::UNIT && !contains_unknown(expected);
        *found == Ty::UNIT && is_known || !self.is_assignable(found, expected)
    }

    /// Reports a block that ends without the value that is expected.
    fn no_value(&mut self, span: Span, found: &Ty, expected: &Ty, help: Option<String>) {
        if self.lacks_value(found, expected) {
            let message = format!("this block has no value; expected '{expected}'");
            let end = Span::new(span.end - 1, span.end);
            self.error(Code::TypeMismatch, end, message).help = help;
        }
    }

    /// Adds the type of a branch to the type of the previous ones.
    fn join(&mut self, result: &mut Ty, branch: &Ty, span: Span, want: Want) {
        if matches!(want, Want::Discard) {
            if *branch != Ty::NOTHING {
                *result = Ty::UNIT;
            }
            return;
        }
        match want {
            // Only the branches say what is not known yet.
            Want::Type(expected) if !contains_unknown(expected) => {
                if *result != Ty::NOTHING || *branch != Ty::NOTHING {
                    *result = expected.clone();
                }
                return;
            }
            _ => {}
        }
        match self.common(result, branch) {
            Some(ty) => *result = ty,
            None => {
                let message =
                    format!("the branches have different types: '{result}' and '{branch}'");
                self.error(Code::TypeMismatch, span, message);
                *result = Ty::Unknown;
            }
        }
    }

    fn match_expr(&mut self, subject: &'a Expr, arms: &'a [MatchArm], want: Want) -> Ty {
        let subject_span = subject.span;
        let subject = self.expr(subject, Want::Any);
        let mut is_valid = true;
        let before = self.facts.clone();
        let mut after: Option<Facts> = None;
        let mut result = Ty::NOTHING;
        for arm in arms {
            let errors = self.errors.len();
            self.pattern(&arm.pattern, &subject);
            is_valid &= self.errors.len() == errors;
            if let Some(guard) = &arm.guard {
                self.expr(guard, Want::Type(&Ty::BOOL));
                self.narrow(guard, true);
            }
            let ty = self.expr(&arm.body, want);
            let facts = std::mem::replace(&mut self.facts, before.clone());
            if ty != Ty::NOTHING {
                after = Some(match after {
                    Some(after) => join(&after, &facts),
                    None => facts,
                });
            }
            self.join(&mut result, &ty, arm.body.span, want);
        }
        if let Some(after) = after {
            self.facts = after;
        }
        if is_valid {
            let missing = self.missing_cases(arms);
            if let Some(first) = missing.first() {
                let cases = missing.join("', '");
                let message = format!("this 'match' does not cover '{cases}'");
                let help = match &first[..] {
                    "_" => "add '_ -> ...' for the other values".to_owned(),
                    first => format!("add '{first} -> ...', or '_ -> ...' for the other cases"),
                };
                let error = self.error(Code::IncompleteMatch, subject_span, message);
                error.help = Some(help);
            }
        }
        if arms.is_empty() {
            return Ty::UNIT;
        }
        result
    }
}

fn function_of(decl: &Decl) -> Option<&Function> {
    match &decl.kind {
        DeclKind::Function(function) => Some(function),
        _ => None,
    }
}

fn has_branches(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
    )
}
