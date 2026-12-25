//! Patterns.

use rob_ast::{Literal, Name, Pattern, PatternKind};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::member::{substitute, type_decl};
use crate::{Checker, Mutability, Ty};

impl<'a> Checker<'a> {
    /// Checks a pattern against the type of the value, and declares its names.
    pub(crate) fn pattern(&mut self, pattern: &'a Pattern, ty: &Ty) {
        let span = pattern.span;
        match &pattern.kind {
            PatternKind::Wildcard => {}
            PatternKind::Literal(Literal::Null) => {
                if !matches!(ty, Ty::Option(_) | Ty::Unknown) {
                    let message = format!("'{ty}' is never null");
                    self.error(Code::TypeMismatch, span, message);
                }
            }
            PatternKind::Literal(literal) => {
                // An optional number is matched with `Some(1)`.
                let hint = Some(ty).filter(|ty| matches!(ty, Ty::Prim(_)));
                let found = self.literal(literal, span, hint);
                self.expect_pattern(&found, ty, span);
            }
            PatternKind::Str(_) => self.expect_pattern(&Ty::STRING, ty, span),
            PatternKind::Name(name) => {
                if self.find_variant(name.span).is_some() {
                    self.variant_pattern(name, &[], ty, span);
                } else {
                    self.declare(name.span, ty.clone(), Mutability::Immutable);
                }
            }
            PatternKind::Variant { path, fields } => {
                if let Some(name) = path.last() {
                    self.variant_pattern(name, fields, ty, span);
                }
            }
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
        let Some((decl, origin, variant)) = self.find_variant(name.span) else {
            return unknown(self);
        };
        // A pattern reads through a shared handle.
        let ty = match ty {
            Ty::Shared(inner) => inner,
            _ => ty,
        };
        let is_valid = match ty {
            Ty::Unknown | Ty::Param { .. } => true,
            Ty::Option(_) => origin.is_some(),
            Ty::Named { decl: found, .. } => *found == decl,
            _ => false,
        };
        if !is_valid {
            let message = format!("'{}' is not a variant of '{ty}'", name.text);
            self.error(Code::TypeMismatch, span, message);
            return unknown(self);
        }
        let types: Vec<Ty> = match ty {
            Ty::Option(inner) => variant.fields.iter().map(|_| (**inner).clone()).collect(),
            _ => {
                let args = match ty {
                    Ty::Named { args, .. } => &args[..],
                    _ => &[],
                };
                let kind = self.declaration(decl).and_then(|(kind, _)| type_decl(kind));
                let params = kind.map_or(&[][..], |decl| decl.type_params);
                let types = variant.fields.iter().map(|(_, ty)| self.lower(ty, origin));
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
        for (i, (field_name, field)) in fields.iter().enumerate() {
            let index = match field_name {
                None => Some(i),
                Some(wanted) => {
                    let mut names = variant.fields.iter().map(|(name, _)| name);
                    names.position(|name| name.text == wanted.text)
                }
            };
            let ty = index.map_or(Ty::Unknown, |index| types[index].clone());
            if let (None, Some(wanted)) = (index, field_name) {
                let message = format!("'{}' has no value '{}'", name.text, wanted.text);
                self.error(Code::WrongArguments, wanted.span, message);
            }
            self.pattern(field, &ty);
        }
    }
}
