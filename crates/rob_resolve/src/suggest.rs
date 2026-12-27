//! Errors about unknown names, with the closest known name.

use rob_ast::{DeclKind, Name};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::prelude::{FOREIGN_TYPES, FOREIGN_VALUES, PRELUDE};
use crate::scope::{path_span, Found};
use crate::{Resolver, Target};

impl Resolver<'_> {
    pub(crate) fn unknown_value(&mut self, name: &str, span: Span) {
        let owner = self.owner.iter();
        let members = owner.flat_map(|o| o.fields.keys().chain(o.methods.keys()));
        let mut known: Vec<&str> = self.locals.iter().map(|local| &local.text[..]).collect();
        known.extend(members);
        known.extend(self.known().iter().map(|(name, _)| *name));
        known.extend(PRELUDE.names.keys());
        if self.in_other_files(Code::UnknownName, name, span) {
            return;
        }
        let mut packages = self.packages.keys();
        let is_package = packages.any(|package| package.split('.').next() == Some(name));
        let is_given = self.given.contains(&name);
        let find = |table: &[(&str, &'static str)]| {
            let found = table.iter().find(|(foreign, _)| *foreign == name);
            found.map(|(_, rob)| *rob)
        };
        // The program can have a `Console`, and write `console`.
        let is_own = known.iter().any(|known| known.eq_ignore_ascii_case(name));
        let help = find(&FOREIGN_VALUES).filter(|_| !is_own);
        let fix = match find(&FOREIGN_TYPES) {
            _ if help.is_some() => None,
            Some(rob) => {
                let edits = vec![Edit::replace(span, rob)];
                Some(Fix::suggestion(format!("write '{rob}'"), edits))
            }
            None => replacement(name, span, known),
        };
        let message = format!("unknown name '{name}'");
        let error = self.error(Code::UnknownName, span, message);
        error.help = help.map(str::to_owned);
        error.fixes = fix.into_iter().collect();
        if is_package {
            let help = "it is a package: import the name that you need, and write it alone";
            error.help = Some(help.to_owned());
            error.fixes.clear();
        }
        if is_given {
            let help = format!(
                "it is given to the base class, so it is not a field: give '{name}.clone()' to keep it"
            );
            error.help = Some(help);
            error.fixes.clear();
        }
    }

    /// Reports an unknown name that another file has.
    fn in_other_files(&mut self, code: Code, name: &str, span: Span) -> bool {
        let is_type = code == Code::UnknownType;
        let what = if is_type { "type" } else { "name" };
        let (message, help, fixes) = match self.find(name, self.file) {
            Found::Several(packages) => (
                format!("'{name}' is in several packages"),
                format!("import one of them: {}", packages.join(", ")),
                self.import_fixes(name, &packages),
            ),
            Found::One(_) => return false,
            Found::Nothing => {
                let Some((help, fixes)) = self.elsewhere(name, is_type) else {
                    return false;
                };
                (format!("unknown {what} '{name}'"), help, fixes)
            }
        };
        let error = self.error(code, span, message);
        error.help = Some(help);
        error.fixes = fixes;
        true
    }

    /// `app.Usr`, with its package.
    pub(crate) fn unknown_full_type(&mut self, path: &[Name]) {
        let path_text: Vec<&str> = path.iter().map(|name| &name.text[..]).collect();
        let packages: Vec<&str> = self
            .packages
            .keys()
            .filter(|name| !name.is_empty())
            .map(|name| &name[..])
            .collect();
        let help = match packages.is_empty() {
            true => None,
            false => Some(format!("the packages are: {}", packages.join(", "))),
        };
        let message = format!("unknown type '{}'", path_text.join("."));
        self.error(Code::UnknownType, path_span(path), message).help = help;
    }

    pub(crate) fn unknown_type(&mut self, name: &Name) {
        if self.in_other_files(Code::UnknownType, &name.text, name.span) {
            return;
        }
        let foreign = FOREIGN_TYPES
            .iter()
            .find(|(foreign, _)| *foreign == name.text);
        let fix = if let Some((_, rob)) = foreign {
            let edits = vec![Edit::replace(name.span, *rob)];
            Some(Fix::safe(format!("write '{rob}'"), edits))
        } else {
            let mut known: Vec<&str> = self.type_params.iter().map(|p| &p.text[..]).collect();
            let types = self
                .known()
                .into_iter()
                .filter(|(_, entry)| entry.is_type());
            known.extend(types.map(|(name, _)| name));
            let std_types = PRELUDE.names.iter().filter(|(_, decl)| decl.is_type());
            known.extend(std_types.map(|(name, _)| name));
            replacement(&name.text, name.span, known)
        };
        let is_value = matches!(self.find(&name.text, self.file), Found::One(_));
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
        for (text, entry) in self.known() {
            if let Some((DeclKind::Enum(item), _)) = entry.decl {
                if item.variants.iter().any(|v| v.name.text == name.text) {
                    enums.push(text);
                }
            }
        }
        let same = self.find(&name.text, self.file).one();
        if let Some((DeclKind::Class(_), _)) = same.and_then(|entry| entry.decl) {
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
pub(crate) fn replacement(name: &str, span: Span, known: Vec<&str>) -> Option<Fix> {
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
            | Self::Alias(span)
            | Self::TypeParam(span) => Some(span),
            Self::SelfType | Self::Std { .. } | Self::External => None,
        }
    }
}
