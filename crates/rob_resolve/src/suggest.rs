//! Errors about unknown names, with the closest known name.

use rob_ast::{DeclKind, Name};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::prelude::{FOREIGN_TYPES, PRELUDE};
use crate::{Resolver, Target};

impl Resolver<'_> {
    pub(crate) fn unknown_value(&mut self, name: &str, span: Span) {
        let owner = self.owner.iter();
        let members = owner.flat_map(|o| o.fields.keys().chain(o.methods.keys()));
        let mut known: Vec<&str> = self.locals.iter().map(|local| &local.text[..]).collect();
        known.extend(members);
        known.extend(self.top_level.keys());
        known.extend(PRELUDE.names.keys());
        let fix = replacement(name, span, known);
        let message = format!("unknown name '{name}'");
        self.error(Code::UnknownName, span, message).fixes = fix.into_iter().collect();
    }

    pub(crate) fn unknown_type(&mut self, name: &Name) {
        let foreign = FOREIGN_TYPES
            .iter()
            .find(|(foreign, _)| *foreign == name.text);
        let fix = if let Some((_, rob)) = foreign {
            let edits = vec![Edit::replace(name.span, *rob)];
            Some(Fix::safe(format!("write '{rob}'"), edits))
        } else {
            let mut known: Vec<&str> = self.type_params.iter().map(|p| &p.text[..]).collect();
            known.extend(self.types.keys());
            let std_types = PRELUDE.names.iter().filter(|(_, decl)| decl.is_type());
            known.extend(std_types.map(|(name, _)| name));
            replacement(&name.text, name.span, known)
        };
        let is_value = self.top_level.contains_key(&name.text[..]);
        let message = match is_value {
            true => format!("'{}' is not a type", name.text),
            false => format!("unknown type '{}'", name.text),
        };
        self.error(Code::UnknownType, name.span, message).fixes = fix.into_iter().collect();
    }

    pub(crate) fn unknown_variant(&mut self, item: &str, name: &Name, known: Vec<&str>) {
        let help = format!("its variants are: {}", known.join(", "));
        let fix = replacement(&name.text, name.span, known);
        let message = format!("'{item}' has no variant '{}'", name.text);
        let error = self.error(Code::UnknownVariant, name.span, message);
        error.help = Some(help);
        error.fixes = fix.into_iter().collect();
    }

    /// `Circle` in a pattern, outside the enum that declares it.
    pub(crate) fn unqualified_variant(&mut self, name: &Name) {
        let mut enums: Vec<&str> = Vec::new();
        for decl in &self.file.declarations {
            if let DeclKind::Enum(item) = &decl.kind {
                if item.variants.iter().any(|v| v.name.text == name.text) {
                    enums.push(&item.name.text);
                }
            }
        }
        if let Some(DeclKind::Class(_)) = self.types.get(&name.text[..]) {
            let message = format!(
                "'{}' is not a 'data class', so a pattern cannot open it",
                name.text
            );
            self.error(Code::UnknownVariant, name.span, message).help =
                Some("read its fields, or declare it 'data class'".to_owned());
            return;
        }
        let own = self.owner.iter().flat_map(|owner| owner.variants.keys());
        let known = own.chain(PRELUDE.variants.keys()).copied().collect();
        let (help, fix) = if let [item] = enums[..] {
            let title = format!("write '{item}.{}'", name.text);
            let edits = vec![Edit::insert(name.span.start, format!("{item}."))];
            (None, Some(Fix::safe(title, edits)))
        } else {
            let help = "outside its enum, a variant is written 'Enum.Variant'".to_owned();
            (Some(help), replacement(&name.text, name.span, known))
        };
        let message = format!("unknown variant '{}'", name.text);
        let error = self.error(Code::UnknownVariant, name.span, message);
        error.help = help;
        error.fixes = fix.into_iter().collect();
    }
}

/// Suggests the known name that is the closest to `name`.
fn replacement(name: &str, span: Span, known: Vec<&str>) -> Option<Fix> {
    let closest = closest(name, known)?;
    let edits = vec![Edit::replace(span, &*closest)];
    Some(Fix::suggestion(format!("write '{closest}'"), edits))
}

/// The known name that is the closest to `name`, if one is close enough to be meant.
pub fn closest(name: &str, known: Vec<&str>) -> Option<String> {
    let limit = (name.chars().count() / 3).min(2);
    let distances = known
        .into_iter()
        .map(|other| (distance(name, other), other));
    let closest = distances.filter(|(distance, _)| *distance <= limit).min()?;
    Some(closest.1.to_owned())
}

/// The number of letters to add, remove, replace or swap to go from `a` to `b`. A change of
/// case is free.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            rows[i][j] = if i == 0 || j == 0 {
                i + j
            } else {
                let replaced = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
                let mut best = replaced.min(rows[i - 1][j] + 1).min(rows[i][j - 1] + 1);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    best = best.min(rows[i - 2][j - 2] + 1);
                }
                best
            };
        }
    }
    rows[a.len()][b.len()]
}

impl Target {
    /// The declaration in the same file, if there is one.
    pub fn declaration(self) -> Option<Span> {
        match self {
            Self::Local(span)
            | Self::Field(span)
            | Self::Method(span)
            | Self::Variant(span)
            | Self::Function(span)
            | Self::Constant(span)
            | Self::Type(span)
            | Self::TypeParam(span)
            | Self::Import(span) => Some(span),
            Self::SelfType | Self::Std { .. } | Self::External => None,
        }
    }
}
