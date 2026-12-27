//! Patterns.

use rob_ast::{Literal, ModifierKind, Name, Pattern, PatternKind, Type};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;

use crate::member::{has_modifier, substitute, type_decl};
use crate::{globalize, Checker, DeclKind, Mutability, Origin, Ty};

/// What a pattern such as `Circle(r)` opens: a variant, or a `data class`.
pub(crate) struct Shape<'a> {
    pub decl: Target,
    pub origin: Origin,
    pub fields: Vec<(&'a Name, &'a Type)>,
    is_class: bool,
}

impl<'a> Checker<'a> {
    /// `None` if `name` is not a pattern that opens something.
    pub(crate) fn shape(&self, name: Span) -> Option<Shape<'a>> {
        if let Some((decl, origin, variant)) = self.find_variant(name) {
            let fields = variant.fields.iter().map(|(name, ty)| (name, ty));
            return Some(Shape {
                decl,
                origin,
                fields: fields.collect(),
                is_class: false,
            });
        }
        let decl = *self.resolved.targets.get(&name)?;
        let (DeclKind::Class(class), origin) = self.declaration(decl)? else {
            return None;
        };
        let params = class.constructor.iter().flatten();
        Some(Shape {
            decl,
            origin,
            fields: params.map(|param| (&param.name, &param.ty)).collect(),
            is_class: true,
        })
    }

    /// Refuses a pattern that reads a private field from outside.
    fn check_opened(&mut self, decl: Target, field: usize, pattern: &Pattern) {
        let Some((DeclKind::Class(class), _)) = self.declaration(decl) else {
            return;
        };
        let is_inside =
            self.decl.start <= class.name.span.start && class.name.span.end <= self.decl.end;
        let param = class.constructor.iter().flatten().nth(field);
        let Some(param) = param.filter(|_| !is_inside) else {
            return;
        };
        let is_read = !matches!(pattern.kind, PatternKind::Wildcard);
        if is_read && has_modifier(&param.modifiers, ModifierKind::Private) {
            let message = format!("'{}' of '{}' is private", param.name.text, class.name.text);
            let error = self.error(Code::PrivateMember, pattern.span, message);
            error.help = Some("write '_' to skip it".to_owned());
        }
    }

    /// Checks a pattern against the type of the value, and declares its names.
    pub(crate) fn pattern(&mut self, pattern: &'a Pattern, ty: &Ty) {
        let span = pattern.span;
        match &pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Literal(literal) => {
                // An optional number is matched with `Some(1)`.
                let hint = Some(ty).filter(|ty| matches!(ty, Ty::Prim(_)));
                let found = self.literal(literal, span, hint);
                self.expect_pattern(&found, ty, span);
            }
            PatternKind::Negative(literal) => {
                let hint = Some(ty).filter(|ty| matches!(ty, Ty::Prim(_)));
                let found = match literal {
                    Literal::Int(value) => self.integer(*value, true, span, hint),
                    literal => self.literal(literal, span, hint),
                };
                self.expect_pattern(&found, ty, span);
            }
            PatternKind::Range(first, last) => {
                self.pattern(first, ty);
                self.pattern(last, ty);
            }
            PatternKind::Str(_) => self.expect_pattern(&Ty::STRING, ty, span),
            PatternKind::Name(name) => {
                if self.find_variant(name.span).is_some() {
                    self.variant_pattern(name, &[], ty, span);
                } else if let Some(first) = self.resolved.again.get(&name.span) {
                    self.record(name.span, ty);
                    let first = self.values.get(first).map(|value| value.ty.clone());
                    let first = first.filter(|first| !crate::relation::same(first, ty));
                    if let Some(first) = first {
                        let name = &name.text;
                        let message =
                            format!("'{name}' is '{first}' in the first pattern, and '{ty}' here");
                        self.error(Code::TypeMismatch, span, message);
                    }
                } else {
                    self.declare(name.span, ty.clone(), Mutability::Immutable);
                    self.pattern_names.insert(name.span);
                }
            }
            PatternKind::Variant { path, fields } => {
                if let Some(name) = path.last() {
                    self.variant_pattern(name, fields, ty, span);
                }
            }
            PatternKind::Or(items) => items.iter().for_each(|item| self.pattern(item, ty)),
            PatternKind::Tuple(items) => {
                let types = match ty {
                    Ty::Tuple(types) if types.len() == items.len() => types.clone(),
                    Ty::Unknown => vec![Ty::Unknown; items.len()],
                    _ => {
                        let count = items.len();
                        let message = format!("expected '{ty}', found a tuple of {count} values");
                        self.error(Code::TypeMismatch, span, message);
                        vec![Ty::Unknown; items.len()]
                    }
                };
                for (item, ty) in items.iter().zip(&types) {
                    self.pattern(item, ty);
                }
            }
        }
    }

    fn expect_pattern(&mut self, found: &Ty, expected: &Ty, span: Span) {
        let is_param = matches!(expected, Ty::Param { .. });
        if !crate::relation::same(found, expected) && !is_param {
            let message = format!("expected '{expected}', found '{found}'");
            let error = self.error(Code::TypeMismatch, span, message);
            if matches!(expected, Ty::Option(_)) {
                error.help = Some("write 'Some(...)' to match a value that exists".to_owned());
            }
        }
    }

    fn variant_pattern(
        &mut self,
        name: &'a Name,
        fields: &'a [(Option<Name>, Pattern)],
        ty: &Ty,
        span: Span,
    ) {
        let unknown = |checker: &mut Self| {
            fields
                .iter()
                .for_each(|(_, field)| checker.pattern(field, &Ty::Unknown));
        };
        let Some(shape) = self.shape(name.span) else {
            return unknown(self);
        };
        let (decl, origin) = (shape.decl, shape.origin);
        // A pattern reads through a shared handle.
        let ty = match ty {
            Ty::Shared(inner) => {
                self.opened.insert(span);
                inner
            }
            _ => ty,
        };
        let is_valid = match ty {
            Ty::Unknown | Ty::Param { .. } => true,
            Ty::Option(_) => origin.is_some(),
            Ty::Named { decl: found, .. } => *found == decl,
            _ => false,
        };
        if !is_valid {
            let message = match shape.is_class {
                true => format!("expected '{ty}', found '{}'", name.text),
                false => format!("'{}' is not a variant of '{ty}'", name.text),
            };
            self.error(Code::TypeMismatch, span, message);
            return unknown(self);
        }
        let types: Vec<Ty> = match ty {
            Ty::Option(inner) => shape.fields.iter().map(|_| (**inner).clone()).collect(),
            _ => {
                let args = match ty {
                    Ty::Named { args, .. } => &args[..],
                    _ => &[],
                };
                let kind = self.declaration(decl).and_then(|(kind, _)| type_decl(kind));
                let params = kind.map_or(&[][..], |decl| decl.type_params);
                let types = shape.fields.iter().map(|(_, ty)| self.lower(ty, origin));
                types
                    .map(|ty| substitute(&ty, params, origin, args))
                    .collect()
            }
        };
        if fields.len() != types.len() {
            let (expected, found) = (types.len(), fields.len());
            let message = format!("'{}' has {expected} values, found {found}", name.text);
            self.error(Code::WrongArguments, span, message);
            return unknown(self);
        }
        let mut read = Vec::new();
        for (i, (field_name, field)) in fields.iter().enumerate() {
            let index = match field_name {
                None => Some(i),
                Some(wanted) => {
                    let mut names = shape.fields.iter().map(|(name, _)| name);
                    names.position(|name| name.text == wanted.text)
                }
            };
            let ty = index.map_or(Ty::Unknown, |index| types[index].clone());
            if let (None, Some(wanted)) = (index, field_name) {
                let message = format!("'{}' has no value '{}'", name.text, wanted.text);
                self.error(Code::WrongArguments, wanted.span, message);
            }
            if let (Some(name), Some(index)) = (field_name, index) {
                let target = Target::Field(shape.fields[index].0.span);
                self.members.insert(name.span, globalize(target, origin));
            }
            if let (true, Some(index)) = (shape.is_class, index) {
                self.check_opened(decl, index, field);
                read.push(shape.fields[index].0.text.clone());
            }
            self.pattern(field, &ty);
        }
        if shape.is_class {
            self.class_patterns.insert(span, read);
        }
    }
}
