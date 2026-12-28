//! `match`.

use rob_ast::{BinOp, Expr, Literal, MatchArm, Mode, Pattern, PatternKind, UnaryOp};
use rob_ownership::{Exit, Owned};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::{Prim, Ty};

use super::expr::{is_optional, is_simple, BOOL};
use super::place::Spot;
use super::{Body, Want};
use crate::{BlockId, End, LocalId, Operand, Place, Root, Step, Type, Value};

impl<'a> Body<'_, 'a> {
    pub(super) fn match_expr(
        &mut self,
        mode: Mode,
        subject: &'a Expr,
        arms: &'a [MatchArm],
        to: Option<LocalId>,
    ) {
        let Some((spot, is_new)) = self.subject(mode, subject, arms) else {
            return;
        };
        let end = self.new_block();
        self.depth += 1;
        let before = self.at;
        for (index, arm) in arms.iter().enumerate() {
            let next = self.new_block();
            let start = arm.pattern.span.start;
            self.scopes.push(Span::new(start, arm.body.span.end));
            self.at = start;
            // The compiler verified that the last one accepts everything that remains.
            if index + 1 < arms.len() || arm.guard.is_some() {
                self.test(&arm.pattern, spot.clone(), next);
            }
            if let Some(guard) = &arm.guard {
                // If the guard is false, the next arm needs the value.
                self.bind(&arm.pattern, spot.clone(), false);
                let guard = self.value(guard, Want::Read);
                let guard = self.behind(guard);
                self.unless(guard.operand, next);
            }
            if arm.guard.is_none() || is_new && !self.world().is_plain_type(&spot.ty) {
                self.bind(&arm.pattern, spot.clone(), is_new);
            }
            match to {
                Some(to) => self.into(&arm.body, to),
                None => self.ignore(&arm.body),
            }
            self.leave_block(arm.body.span, Exit::Around);
            self.goto(end);
            self.current = next;
        }
        self.at = before;
        self.depth -= 1;
        self.end(End::Unreachable);
        self.current = end;
        if arms.is_empty() {
            self.end(End::Unreachable);
        }
    }

    /// The value that the patterns read, and whether they can take its parts.
    fn subject(
        &mut self,
        mode: Mode,
        subject: &'a Expr,
        arms: &'a [MatchArm],
    ) -> Option<(Spot, bool)> {
        if mode != Mode::Move && self.is_lent(subject) {
            let spot = match self.spot(subject) {
                Some(spot) => spot,
                None => {
                    let value = self.value(subject, Want::Read);
                    self.typed_spot(value)
                }
            };
            return Some((spot, false));
        }
        let mut guards = arms.iter().filter_map(|arm| arm.guard.as_ref());
        let is_stable = guards.all(is_simple);
        if is_stable && is_simple(subject) {
            let spot = self.spot(subject).map(Spot::follow);
            // What it lends stays there: no need for another owner.
            let lends = |spot: &Spot| matches!(spot.ty, Type::Option(_) | Type::Tuple(_));
            if let Some(spot) = spot.filter(lends) {
                return Some((spot, true));
            }
        }
        let value = self.value(subject, Want::Own);
        if value.ty == Type::Value(Ty::Prim(Prim::Nothing)) {
            return None;
        }
        if !self.world().is_owned(&value.ty) && is_stable {
            return Some((self.typed_spot(value), true));
        }
        let ty = value.ty.clone();
        let local = self.local("", ty.clone());
        self.store(local, value);
        Some((self.keep(local, ty, subject.span), true))
    }

    /// Goes to `next` if the condition is false.
    fn unless(&mut self, condition: Operand, next: BlockId) {
        let then = self.new_block();
        self.end(End::If(condition, then, next));
        self.current = then;
    }

    fn check(&mut self, test: Value, next: BlockId) {
        let test = self.temporary(BOOL, test);
        self.unless(Operand::Copy(Place::local(test)), next);
    }

    /// The fields that a pattern of a `data class` reads.
    fn class_parts(&self, pattern: &Pattern) -> Option<&'_ Vec<String>> {
        self.world().checked.class_patterns.get(&pattern.span)
    }

    /// The parts of a value that a pattern reads, with their patterns.
    fn parts(&self, pattern: &'a Pattern, spot: &Spot) -> Vec<(&'a Pattern, Spot)> {
        // The ownership checker names the parts by their position in the pattern.
        let named = |mut part: Spot, position: usize| {
            part.origin = spot.origin.clone().map(|(owner, mut path)| {
                path.push(position.to_string());
                (owner, path)
            });
            part
        };
        match &pattern.kind {
            PatternKind::Variant { fields, .. } if self.class_parts(pattern).is_some() => {
                let names = self.class_parts(pattern).into_iter().flatten();
                let parts = fields.iter().zip(names).filter_map(|((_, pattern), name)| {
                    let Type::Value(ty) = &spot.ty else {
                        return None;
                    };
                    let ty = Type::Value(self.world().field(ty, name)?);
                    Some((pattern, spot.clone().step(Step::Field(name.clone()), ty)))
                });
                parts.collect()
            }
            PatternKind::Variant { path, fields } => {
                let variant = path.last().map_or("", |name| &name.text);
                let known = match &spot.ty {
                    Type::Value(ty) if !is_optional(&spot.ty) => self.world().variant(ty, variant),
                    _ => Vec::new(),
                };
                let fields = fields.iter().enumerate();
                fields
                    .map(|(position, (name, pattern))| {
                        let part = if is_optional(&spot.ty) {
                            spot.clone().some()
                        } else {
                            let index = name.as_ref().and_then(|wanted| {
                                known.iter().position(|(name, _)| *name == wanted.text)
                            });
                            let index = index.unwrap_or(position);
                            let ty = Type::Value(known[index].1.clone());
                            let step = Step::Variant(variant.to_owned(), index);
                            spot.clone().step(step, ty)
                        };
                        (pattern, named(part, position))
                    })
                    .collect()
            }
            PatternKind::Tuple(items) => {
                let items = items.iter().enumerate();
                items
                    .map(|(index, item)| {
                        let ty = match &spot.ty {
                            Type::Value(Ty::Tuple(types)) => Type::Value(types[index].clone()),
                            Type::Tuple(types) => types[index].clone(),
                            ty => ty.clone(),
                        };
                        (item, spot.clone().step(Step::Item(index), ty))
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The value that the pattern reads, behind the references. A pattern reads through a handle.
    fn matched(&self, pattern: &Pattern, spot: Spot) -> Spot {
        match self.world().checked.opened.contains(&pattern.span) {
            true => spot.object(),
            false => match &pattern.kind {
                PatternKind::Wildcard | PatternKind::Name(_) => spot,
                _ => spot.object(),
            },
        }
    }

    /// Goes to `next` if the value does not have the shape of the pattern.
    fn test(&mut self, pattern: &'a Pattern, spot: Spot, next: BlockId) {
        let targets = &self.world().resolved.targets;
        let variant = match &pattern.kind {
            PatternKind::Wildcard => return,
            PatternKind::Or(items) => return self.test_one_of(items, &spot, next),
            PatternKind::Name(name) => match targets.contains_key(&name.span) {
                true => Some(&name.text),
                false => return,
            },
            // An object of a class always has its fields.
            PatternKind::Variant { .. } if self.class_parts(pattern).is_some() => None,
            PatternKind::Variant { path, .. } => path.last().map(|name| &name.text),
            _ => None,
        };
        let spot = self.matched_value(pattern, spot);
        match &pattern.kind {
            PatternKind::Literal(_) | PatternKind::Negative(_) => {
                self.compare(&spot, BinOp::Eq, pattern, next);
            }
            PatternKind::Range(first, last) => {
                self.compare(&spot, BinOp::GreaterEq, first, next);
                self.compare(&spot, BinOp::LessEq, last, next);
            }
            PatternKind::Str(text) => {
                let value = self.lend(spot.clone(), false);
                let text = Operand::Text(text.clone());
                self.check(Value::Binary(BinOp::Eq, value.operand, text), next);
            }
            _ => {}
        }
        if let Some(variant) = variant {
            if is_optional(&spot.ty) {
                let spot = spot.clone().follow();
                let test = Value::IsSome(spot.place.clone());
                if variant == "Some" {
                    self.check(test, next);
                } else {
                    let some = self.temporary(BOOL, test);
                    let some = Operand::Copy(Place::local(some));
                    self.check(Value::Unary(UnaryOp::Not, some), next);
                }
            } else {
                let test = Value::IsVariant(spot.place.clone(), variant.clone());
                self.check(test, next);
            }
        }
        for (pattern, part) in self.parts(pattern, &spot) {
            self.test(pattern, part, next);
        }
    }

    /// Goes to `next` if the value does not compare to the literal of the pattern in this way.
    fn compare(&mut self, spot: &Spot, op: BinOp, pattern: &Pattern, next: BlockId) {
        let (literal, is_negative) = match &pattern.kind {
            PatternKind::Literal(literal) => (literal, false),
            PatternKind::Negative(literal) => (literal, true),
            _ => return,
        };
        let is_float = matches!(spot.ty, Type::Value(Ty::Prim(Prim::Float | Prim::Double)));
        let mut literal = Operand::Literal(match literal {
            Literal::Int(value) if is_float => Literal::Float(*value as f64),
            literal => literal.clone(),
        });
        if is_negative {
            let value = Value::Unary(UnaryOp::Neg, literal);
            literal = Operand::Copy(Place::local(self.temporary(spot.ty.clone(), value)));
        }
        let value = Operand::Copy(spot.place.clone());
        self.check(Value::Binary(op, value, literal), next);
    }

    /// Goes to `next` if the value has none of these shapes.
    fn test_one_of(&mut self, patterns: &'a [Pattern], spot: &Spot, next: BlockId) {
        let found = self.new_block();
        for (index, pattern) in patterns.iter().enumerate() {
            let is_last = index + 1 == patterns.len();
            let other = if is_last { next } else { self.new_block() };
            self.test(pattern, spot.clone(), other);
            self.goto(found);
            self.current = if is_last { found } else { other };
        }
    }

    fn matched_value(&self, pattern: &Pattern, spot: Spot) -> Spot {
        self.matched(pattern, spot).follow()
    }

    /// Gives their values to the names of the pattern.
    fn bind(&mut self, pattern: &'a Pattern, spot: Spot, is_new: bool) {
        if let PatternKind::Or(items) = &pattern.kind {
            if self.has_names(pattern) {
                // As in the ownership checker: all the patterns take the values, or none.
                let is_new = is_new && !self.only_reads(pattern, &spot);
                self.bind_one_of(items, &spot, is_new);
            }
            return;
        }
        if let PatternKind::Name(name) = &pattern.kind {
            if self.world().resolved.targets.contains_key(&name.span) {
                return; // a variant
            }
            let value = match is_new {
                true => self.take_named(spot, name.span),
                false => self.lend(spot, false),
            };
            if let Some(first) = self.world().resolved.again.get(&name.span) {
                let known = self.variables.get(first).cloned();
                let Some((Root::Local(local), ty)) = known.map(|spot| (spot.place.root, spot.ty))
                else {
                    unreachable!("the first pattern declares the name");
                };
                let value = self.convert(value, &ty);
                self.store(local, value);
                self.arrive(Owned::Variable(*first));
                return;
            }
            let local = self.local(&name.text, value.ty.clone());
            let ty = value.ty.clone();
            self.store(local, value);
            self.variable(name.span, local, ty);
            return;
        }
        let is_opened = self.world().checked.opened.contains(&pattern.span);
        let spot = self.matched_value(pattern, spot);
        let is_droppable = self.is_droppable(&spot);
        for (pattern, part) in self.parts(pattern, &spot) {
            self.bind(pattern, part, is_new && !is_opened && !is_droppable);
        }
    }

    /// Gives their values to the names of the first of these patterns that has the right shape.
    fn bind_one_of(&mut self, patterns: &'a [Pattern], spot: &Spot, is_new: bool) {
        let end = self.new_block();
        for (index, pattern) in patterns.iter().enumerate() {
            let is_last = index + 1 == patterns.len();
            let other = if is_last { end } else { self.new_block() };
            if !is_last {
                self.test(pattern, spot.clone(), other);
            }
            self.bind(pattern, spot.clone(), is_new);
            self.goto(end);
            self.current = other;
        }
    }

    fn has_names(&self, pattern: &Pattern) -> bool {
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Negative(_)
            | PatternKind::Range(..)
            | PatternKind::Str(_) => false,
            PatternKind::Name(name) => !self.world().resolved.targets.contains_key(&name.span),
            PatternKind::Variant { fields, .. } => fields.iter().any(|(_, p)| self.has_names(p)),
            PatternKind::Tuple(items) | PatternKind::Or(items) => {
                items.iter().any(|item| self.has_names(item))
            }
        }
    }

    /// `drop` needs the whole object.
    fn is_droppable(&self, spot: &Spot) -> bool {
        matches!(&spot.ty, Type::Value(ty) | Type::Ref { ty, .. }
            if self.world().implements(ty, "Droppable"))
    }

    /// Whether a part of the pattern opens an object without taking its parts.
    fn only_reads(&self, pattern: &'a Pattern, spot: &Spot) -> bool {
        if let PatternKind::Or(items) = &pattern.kind {
            return items.iter().any(|item| self.only_reads(item, spot));
        }
        if self.world().checked.opened.contains(&pattern.span) {
            return true;
        }
        let spot = self.matched_value(pattern, spot.clone());
        let is_open = matches!(pattern.kind, PatternKind::Variant { .. });
        is_open && self.is_droppable(&spot)
            || self
                .parts(pattern, &spot)
                .iter()
                .any(|(pattern, part)| self.only_reads(pattern, part))
    }

    /// Whether the value of an expression belongs to someone else when it is only read. This is
    /// the rule of the ownership checker.
    pub(super) fn is_lent(&self, expr: &'a Expr) -> bool {
        use rob_ast::{Block, ExprKind};
        let world = self.world();
        if world.checked.copied.contains(&expr.span) {
            return false;
        }
        if self.chain(expr).is_some() {
            return true;
        }
        let in_block = |block: &'a Block| {
            block
                .value
                .as_ref()
                .is_some_and(|value| self.is_lent(value))
        };
        match &expr.kind {
            ExprKind::Call { callee, args, .. } => {
                let name = match &callee.kind {
                    ExprKind::Member { name, .. } => name.span,
                    _ => callee.span,
                };
                let target = world.resolved.targets.get(&name);
                let is_some = matches!(&callee.kind, ExprKind::Ident(name) if name == "Some")
                    && matches!(target, Some(Target::Std { .. }));
                match is_some {
                    true => args.iter().any(|arg| self.is_lent(&arg.value)),
                    false => world.checked.calls.get(&name).is_some_and(|p| p.lends),
                }
            }
            ExprKind::Tuple(items) => items.iter().any(|item| self.is_lent(item)),
            ExprKind::Member { object, name, .. } => {
                if world.resolved.targets.contains_key(&name.span) {
                    return false; // a variant
                }
                self.type_name(object).is_some() || self.reads_part(object)
            }
            ExprKind::TupleIndex { tuple: object, .. } => self.reads_part(object),
            ExprKind::Cast { value, .. }
            | ExprKind::Unary {
                op: UnaryOp::Try,
                operand: value,
            } => self.is_lent(value),
            ExprKind::Binary {
                op: BinOp::Elvis,
                left,
                right,
            } => self.is_lent(left) || self.is_lent(right),
            ExprKind::If {
                then, otherwise, ..
            } => in_block(then) || otherwise.as_ref().is_some_and(|e| self.is_lent(e)),
            ExprKind::Match { arms, .. } => arms.iter().any(|arm| self.is_lent(&arm.body)),
            ExprKind::Block(block) => in_block(block),
            ExprKind::Ident(_) => {
                matches!(
                    world.resolved.targets.get(&expr.span),
                    Some(Target::Constant(_) | Target::Field(_))
                )
            }
            _ => false,
        }
    }

    /// Whether a part of this value belongs to someone else.
    fn reads_part(&self, object: &'a Expr) -> bool {
        let mut ty = self.world().checked.types.get(&object.span);
        while let Some(Ty::Option(inner)) = ty {
            ty = Some(inner);
        }
        matches!(ty, Some(Ty::Shared(_))) || self.is_lent(object)
    }
}
