//! Expressions, statements and patterns.

use rob_ast::{
    Arg, Block, DeclKind, Expr, ExprKind, Name, Pattern, PatternKind, StmtKind, StrPart,
};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::hole::HOLE;
use crate::prelude::PRELUDE;
use crate::scope::Found;
use crate::{decl_name, starts_uppercase, Resolver, Target, TypeUse};

pub(crate) const OUTSIDE: &str = "is not in a loop";

impl<'a> Resolver<'a> {
    /// The loop that `break` and `continue` leave in `read`, or why there is none.
    fn jumps(&mut self, no_loop: Option<&'static str>, read: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.no_loop, no_loop);
        read(self);
        self.no_loop = outer;
    }

    /// Forgets the locals declared by `read`.
    fn scope(&mut self, read: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.scope_start, self.locals.len());
        read(self);
        self.locals.truncate(self.scope_start);
        self.scope_start = outer;
    }

    pub(crate) fn block(&mut self, block: &'a Block) {
        self.scope(|r| {
            for statement in &block.statements {
                r.statement(&statement.kind);
            }
            if let Some(value) = &block.value {
                r.expr(value);
            }
        });
    }

    fn statement(&mut self, statement: &'a StmtKind) {
        match statement {
            StmtKind::Let {
                name, ty, value, ..
            } => {
                self.ty_for(TypeUse::Variable, ty);
                // The variable does not exist yet in its own value.
                if let Some(value) = value {
                    self.expr(value);
                }
                self.declare(name);
            }
            StmtKind::Expr(expr) => self.expr(expr),
            StmtKind::While { condition, body } => {
                let reason = "cannot be in the condition of a loop";
                self.jumps(Some(reason), |r| r.expr(condition));
                self.jumps(None, |r| r.block(body));
            }
            StmtKind::For {
                name,
                ty,
                iterable,
                body,
                ..
            } => {
                self.ty_for(TypeUse::Parameter, ty);
                self.expr(iterable);
                self.scope(|r| {
                    if name.text != "_" {
                        r.declare(name);
                    }
                    r.jumps(None, |r| r.block(body));
                });
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                self.block(body);
                for catch in catches {
                    self.ty(&catch.ty);
                    self.scope(|r| {
                        r.declare(&catch.name);
                        r.block(&catch.body);
                    });
                }
                if let Some(finally) = finally {
                    self.block(finally);
                }
            }
        }
    }

    pub(crate) fn arguments(&mut self, args: impl IntoIterator<Item = &'a Arg>) {
        for arg in args {
            self.expr(&arg.value);
        }
    }

    pub(crate) fn expr(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Ident(name) => self.value(name, expr.span, false),
            ExprKind::This | ExprKind::Super => {
                if self.owner.is_none() {
                    let word = match expr.kind {
                        ExprKind::This => "this",
                        _ => "super",
                    };
                    let message = format!("'{word}' can only be used inside a type");
                    self.error(Code::OutsideType, expr.span, message);
                } else if self.is_early {
                    let message = "the object does not exist yet";
                    self.error(Code::OutsideType, expr.span, message.to_owned());
                }
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Interpolation(value) = part {
                        self.expr(value);
                    }
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Assign { op, target, value } => {
                match &target.kind {
                    ExprKind::Ident(name) if op.is_none() => self.assigned(name, target.span),
                    _ => self.expr(target),
                }
                self.expr(value);
            }
            ExprKind::Is { value, ty } | ExprKind::Cast { value, ty } => {
                self.expr(value);
                self.ty(ty);
            }
            ExprKind::Member { object, name, .. } => {
                self.expr(object);
                if let ExprKind::Ident(object_name) = &object.kind {
                    self.variant_of(object_name, object.span, name, false);
                    self.long_option(object.span.start, object.span, name);
                }
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                match &callee.kind {
                    ExprKind::Ident(name) => self.value(name, callee.span, true),
                    _ => self.expr(callee),
                }
                type_args.iter().for_each(|ty| self.ty(ty));
                if self.first != Some(callee.span) {
                    return self.arguments(args);
                }
                self.without_object(|r| r.arguments(args));
            }
            ExprKind::TupleIndex { tuple: value, .. }
            | ExprKind::Weak(value)
            | ExprKind::Throw(value) => self.expr(value),
            ExprKind::Lambda { params, body, .. } => self.scope(|r| {
                for param in params {
                    r.ty_for(TypeUse::Parameter, &param.ty);
                    r.declare(&param.name);
                }
                let reason = "in a lambda cannot leave a loop outside of it";
                let reason = r.no_loop.map_or(reason, |_| OUTSIDE);
                r.jumps(Some(reason), |r| r.expr(body));
            }),
            ExprKind::Tuple(items) => items.iter().for_each(|item| self.expr(item)),
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => {
                self.expr(condition);
                self.block(then);
                if let Some(otherwise) = otherwise {
                    self.expr(otherwise);
                }
            }
            ExprKind::Match { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    self.scope(|r| {
                        r.pattern(&arm.pattern);
                        if let Some(guard) = &arm.guard {
                            r.expr(guard);
                        }
                        r.expr(&arm.body);
                    });
                }
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Yield { value, .. } => self.expr(value),
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {
                if let Some(reason) = self.no_loop {
                    let is_break = matches!(expr.kind, ExprKind::Break);
                    let word = if is_break { "break" } else { "continue" };
                    self.error(Code::OutsideLoop, expr.span, format!("'{word}' {reason}"));
                }
            }
            ExprKind::Literal(_) | ExprKind::Error => {}
        }
    }

    fn value(&mut self, name: &str, span: Span, is_called: bool) {
        if name == HOLE {
            self.names_here(false);
        }
        match self.find_value(name, is_called) {
            Some(target) => {
                self.targets.insert(span, target);
                self.not_an_alias(span);
            }
            None if self.short_variant(name, span) => {}
            None => self.unknown_value(name, span),
        }
    }

    /// `name = value`. An unknown name is probably a declaration without its type.
    fn assigned(&mut self, name: &str, span: Span) {
        let errors = self.errors.len();
        self.value(name, span, false);
        if let Some(error) = self.errors.get_mut(errors) {
            if error.fixes.is_empty() {
                error.help = Some(format!(
                    "to declare a variable, write its type: '{name}: Type = ...'"
                ));
            }
        }
    }

    /// Looks from the closest scope to the farthest.
    fn find_value(&self, name: &str, is_called: bool) -> Option<Target> {
        if let Some(local) = self.locals.iter().rfind(|local| local.text == name) {
            return Some(Target::Local(local.span));
        }
        if let Some(owner) = &self.owner {
            let field = owner.fields.get(name);
            let method = owner.methods.get(name);
            let member = match is_called {
                true => method.or(field),
                false => field.or(method),
            };
            if let Some(target) = member {
                return Some(*target);
            }
        }
        match self.find(name, self.file) {
            Found::One(entry) => return Some(entry.target),
            Found::Several(_) => return None,
            Found::Nothing => {}
        }
        let in_std = PRELUDE.names.get(name).map(|decl| decl.target());
        if let Some(target) = in_std.or(PRELUDE.variants.get(name).copied()) {
            return Some(target);
        }
        let hidden = self.owner.as_ref().and_then(|owner| owner.hidden.get(name));
        let is_partial = self.owner.as_ref().is_some_and(|owner| owner.is_partial);
        if let Some(target) = hidden {
            return Some(*target); // for the type checker, which refuses it
        }
        (self.is_partial() || is_partial).then_some(Target::External)
    }

    /// Checks `Shape.Circle` when `Shape` is an enum. A pattern can only name a variant.
    fn variant_of(&mut self, object: &str, object_span: Span, name: &'a Name, is_pattern: bool) {
        let Some(target) = self.targets.get(&object_span).copied() else {
            return;
        };
        let mut std_file = None;
        let kind = match target {
            Target::Type(span) => self.declarations.get(&span).copied(),
            Target::Std { file, span } => {
                std_file = Some(file);
                let decls = rob_std::files()[file].file.declarations.iter();
                let is_it = |kind| decl_name(kind).is_some_and(|(name, _)| name.span == span);
                decls.map(|decl| &decl.kind).find(|kind| is_it(kind))
            }
            Target::TypeParam(_) | Target::SelfType => None,
            _ => return,
        };
        let Some(DeclKind::Enum(item)) = kind else {
            if is_pattern && name.text != HOLE {
                self.unknown_variant(object, name, Vec::new());
            }
            return;
        };
        if name.text == HOLE {
            self.variants_here(item, std_file);
            return;
        }
        match item.variants.iter().find(|v| v.name.text == name.text) {
            Some(variant) => {
                let span = variant.name.span;
                let target = match std_file {
                    Some(file) => Target::Std { file, span },
                    None => Target::Variant(span),
                };
                self.targets.insert(name.span, target);
            }
            // Otherwise a static member, for the type checker.
            None if is_pattern || starts_uppercase(&name.text) => {
                let is_member = !is_pattern
                    && item.members.iter().any(|decl| match &decl.kind {
                        DeclKind::Field(field) => field.name.text == name.text,
                        _ => false,
                    });
                if !is_member {
                    let known = item.variants.iter().map(|v| &v.name.text[..]).collect();
                    self.unknown_variant(object, name, known);
                }
            }
            None => {}
        }
    }

    // Patterns

    fn pattern(&mut self, pattern: &'a Pattern) {
        match &pattern.kind {
            PatternKind::Name(name) if name.text == HOLE => self.names_here(false),
            PatternKind::Name(name) => match PRELUDE.variants.get(&name.text[..]) {
                Some(target) => {
                    self.targets.insert(name.span, *target);
                }
                None if self.short_variant(&name.text, name.span) => {}
                None if starts_uppercase(&name.text) => self.unqualified_variant(name),
                None => self.declare(name),
            },
            PatternKind::Variant { path, fields } => {
                match &path[..] {
                    [name] if name.text == HOLE => self.names_here(false),
                    [name] => {
                        let class = || self.data_class(&name.text);
                        let option = PRELUDE.variants.get(&name.text[..]).copied();
                        match option.or_else(class) {
                            Some(target) => {
                                self.targets.insert(name.span, target);
                            }
                            None if self.short_variant(&name.text, name.span) => {}
                            None => self.unqualified_variant(name),
                        }
                    }
                    // A full name, such as `app.Shape.Circle`, or only `Shape.Circle`.
                    [item @ .., name] => {
                        self.type_path(item);
                        if let Some(item) = item.last() {
                            self.not_an_alias(item.span);
                            self.variant_of(&item.text, item.span, name, true);
                            self.long_option(path[0].span.start, item.span, name);
                        }
                    }
                    [] => {}
                }
                fields.iter().for_each(|(_, field)| self.pattern(field));
            }
            PatternKind::Tuple(items) => items.iter().for_each(|item| self.pattern(item)),
            PatternKind::Or(items) => self.one_of(items),
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Negative(_)
            | PatternKind::Range(..)
            | PatternKind::Str(_) => {}
        }
    }

    /// `A(x) | B(x)`: each pattern declares the same names.
    fn one_of(&mut self, items: &'a [Pattern]) {
        let start = self.locals.len();
        let mut all: Vec<Vec<&'a Name>> = Vec::new();
        for item in items {
            self.pattern(item);
            all.push(self.locals.split_off(start));
        }
        let mut known: Vec<&'a Name> = Vec::new();
        for name in all.iter().flatten() {
            let first = known.iter().find(|first| first.text == name.text);
            let Some(first) = first.map(|first| first.span) else {
                known.push(name);
                let is_it = |names: &Vec<&Name>| names.iter().any(|other| other.text == name.text);
                if !all.iter().all(is_it) {
                    let message = format!("'{}' would not always have a value", name.text);
                    let help = format!("write '_', or give '{}' in each pattern", name.text);
                    self.error(Code::NameInPatterns, name.span, message).help = Some(help);
                }
                continue;
            };
            // Another `|` inside this pattern can have its own first name.
            let inside = self.again.values_mut().filter(|other| **other == name.span);
            inside.for_each(|other| *other = first);
            self.again.insert(name.span, first);
        }
        self.locals.extend(known);
    }

    /// A class that a pattern can open.
    fn data_class(&self, name: &str) -> Option<Target> {
        let (kind, target) = match self.find(name, self.file) {
            Found::One(entry) => (entry.decl?.0, entry.target),
            Found::Several(_) => return None,
            Found::Nothing => {
                let decl = PRELUDE.names.get(name)?;
                (decl.kind, decl.target())
            }
        };
        match kind {
            DeclKind::Class(class) if class.is_data => Some(target),
            _ => None,
        }
    }
}
