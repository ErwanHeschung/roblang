//! What each file can use: its own declarations, its imports and the files of its package.

use std::collections::{BTreeMap, HashMap, HashSet};

use rob_ast::{DeclKind, File, Import, ModifierKind, Name};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::hole::HOLE;
use crate::prelude::{StdDecl, FOREIGN_TYPES, PRELUDE};
use crate::suggest::replacement;
use crate::{decl_name, Resolver, Target};

/// A declaration outside any type.
#[derive(Clone, Copy)]
pub(crate) struct Item<'a> {
    pub name: &'a Name,
    pub target: Target,
    pub kind: &'a DeclKind,
    /// The number of its file.
    pub file: usize,
    pub is_private: bool,
}

/// The declarations of the files that say `package app;`, by name. With overloads, there are
/// several.
pub(crate) type Package<'a> = BTreeMap<&'a str, Vec<Item<'a>>>;

/// The packages by name. The one of the files that have none is `""`.
pub(crate) type Packages<'a> = BTreeMap<String, Package<'a>>;

/// Where a declaration is written, to know what its own names mean.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Home {
    /// The number of a file of the program.
    File(usize),
    /// The number of a file of the standard library.
    Std(usize),
}

/// What a name means in a file.
#[derive(Clone, Copy)]
pub(crate) struct Entry<'a> {
    pub target: Target,
    /// Nothing for the name of a wrong import.
    pub decl: Option<(&'a DeclKind, Home)>,
}

/// The names of a file, without those of its package.
#[derive(Default)]
pub(crate) struct Scope<'a> {
    pub package: String,
    pub names: HashMap<&'a str, Entry<'a>>,
    /// Those of `import app.*;`.
    wildcards: Vec<String>,
    /// There is an `import a.b.*` that leads to nothing, so other names could exist.
    is_partial: bool,
}

pub(crate) enum Found<'a> {
    One(Entry<'a>),
    /// It is in each of these packages, which are imported whole.
    Several(Vec<&'a str>),
    Nothing,
}

impl<'a> Found<'a> {
    pub fn one(self) -> Option<Entry<'a>> {
        match self {
            Self::One(entry) => Some(entry),
            _ => None,
        }
    }
}

impl<'a> Entry<'a> {
    pub fn is_type(&self) -> bool {
        let decl = self.decl.as_ref();
        decl.is_none_or(|(kind, _)| !matches!(kind, DeclKind::Function(_) | DeclKind::Field(_)))
    }
}

impl<'a> From<Item<'a>> for Entry<'a> {
    fn from(item: Item<'a>) -> Self {
        Self {
            target: item.target,
            decl: Some((item.kind, Home::File(item.file))),
        }
    }
}

impl<'a> From<StdDecl> for Entry<'a> {
    fn from(decl: StdDecl) -> Self {
        Self {
            target: decl.target(),
            decl: Some((decl.kind, Home::Std(decl.file))),
        }
    }
}

fn path_text(path: &[Name]) -> String {
    let path: Vec<&str> = path.iter().map(|name| &name.text[..]).collect();
    path.join(".")
}

/// The part of the source from the first name to the last.
pub(crate) fn path_span(path: &[Name]) -> Span {
    let end = |name: Option<&Name>| name.map_or(Span::new(0, 0), |name| name.span);
    Span::new(end(path.first()).start, end(path.last()).end)
}

pub(crate) fn package_name(file: &File) -> String {
    path_text(file.package.as_deref().unwrap_or_default())
}

pub(crate) fn packages(files: &[File]) -> Packages<'_> {
    let mut packages = Packages::new();
    for (index, file) in files.iter().enumerate() {
        let package = packages.entry(package_name(file)).or_default();
        for decl in &file.declarations {
            let Some((name, target)) = decl_name(&decl.kind) else {
                continue;
            };
            let mut modifiers = decl.modifiers.iter();
            package.entry(&name.text).or_default().push(Item {
                name,
                target,
                kind: &decl.kind,
                file: index,
                is_private: modifiers.any(|modifier| modifier.kind == ModifierKind::Private),
            });
        }
    }
    packages
}

/// The declaration of a package that a file can use.
fn visible<'a>(package: &Package<'a>, name: &str, file: usize) -> Option<Item<'a>> {
    let items = package.get(name)?;
    let mut items = items.iter();
    items
        .find(|item| !item.is_private || item.file == file)
        .copied()
}

impl<'a> Resolver<'a> {
    /// Finds what the names of each file mean. Reports the imports that lead to nothing.
    pub(crate) fn scopes(&mut self) {
        for (index, file) in self.files.iter().enumerate() {
            let mut scope = Scope {
                package: package_name(file),
                ..Scope::default()
            };
            let own = self.packages[&scope.package].iter();
            let own = own.flat_map(|(text, items)| items.iter().rev().map(|item| (*text, *item)));
            let own: Vec<_> = own.filter(|(_, item)| item.file == index).collect();
            for import in &file.imports {
                self.import(import, index, &mut scope);
            }
            for (text, item) in own {
                scope.names.insert(text, item.into());
            }
            self.scopes.push(scope);
        }
    }

    fn import(&mut self, import: &'a Import, file: usize, scope: &mut Scope<'a>) {
        if import.wildcard {
            let package = path_text(&import.path);
            if self.package(&package, file).is_some() {
                scope.wildcards.push(package);
            } else if package != "std" {
                scope.is_partial = true;
                self.unknown_package(import, &import.path, file);
            }
            return;
        }
        let (Some((last, path)), Some(name)) =
            (import.path.split_last(), crate::imported_name(import))
        else {
            return;
        };
        if last.text == HOLE {
            self.imports_here(import, file);
        }
        let entry = match self.find_in(path, &last.text, file) {
            Some(entry) => {
                self.targets.insert(last.span, entry.target);
                entry
            }
            None => {
                self.wrong_import(import, path, last, file);
                Entry {
                    target: Target::External,
                    decl: None,
                }
            }
        };
        scope.names.insert(&name.text, entry);
    }

    /// A package that a file can use.
    pub(crate) fn package(&self, name: &str, file: usize) -> Option<&Package<'a>> {
        let package = self.packages.get(name);
        package.filter(|_| self.projects.can_use(file, name))
    }

    /// The names of the packages that a file can use. A file without a package has the name `""`.
    pub(crate) fn packages_for(&self, file: usize) -> impl Iterator<Item = &str> {
        let names = self.packages.keys().map(|name| &name[..]);
        names.filter(move |name| self.projects.can_use(file, name))
    }

    /// The declaration that has this full name.
    pub(crate) fn find_in(&self, path: &[Name], name: &str, file: usize) -> Option<Entry<'a>> {
        if path.is_empty() {
            return None;
        }
        let package = path_text(path);
        if let Some(item) = self
            .package(&package, file)
            .and_then(|package| visible(package, name, file))
        {
            return Some(item.into());
        }
        let in_std = PRELUDE.names.get(name).filter(|_| package == "std");
        in_std.map(|decl| (*decl).into())
    }

    /// What a name means in a file, without the names that need no import.
    pub(crate) fn find(&self, name: &str, file: usize) -> Found<'a> {
        let scope = &self.scopes[file];
        if let Some(entry) = scope.names.get(name) {
            return Found::One(*entry);
        }
        if let Some(item) = visible(&self.packages[&scope.package], name, file) {
            return Found::One(item.into());
        }
        let mut found: Vec<(&str, Item)> = Vec::new();
        for package in &scope.wildcards {
            let (package, items) = self.packages.get_key_value(package).expect("it exists");
            let item = visible(items, name, file);
            if let Some(item) = item.filter(|_| found.iter().all(|(other, _)| other != package)) {
                found.push((package, item));
            }
        }
        match &found[..] {
            [] => Found::Nothing,
            [(_, item)] => Found::One((*item).into()),
            // The packages do not live as long as the files.
            _ => Found::Several(
                found
                    .iter()
                    .map(|(_, item)| self.package_of(item))
                    .collect(),
            ),
        }
    }

    /// The package of a declaration, as it is written.
    fn package_of(&self, item: &Item<'a>) -> &'a str {
        let package = self.files[item.file].package.as_deref();
        let span = path_span(package.unwrap_or_default());
        &self.source[span.start..span.end]
    }

    /// Like `find`, with the names that need no import.
    pub(crate) fn find_any(&self, name: &str, file: usize) -> Option<Entry<'a>> {
        match self.find(name, file) {
            Found::One(entry) => Some(entry),
            Found::Several(_) => None,
            Found::Nothing => PRELUDE.names.get(name).map(|decl| (*decl).into()),
        }
    }

    /// Whether names that nobody knows can exist, because of a wrong import.
    pub(crate) fn is_partial(&self) -> bool {
        self.scopes[self.file].is_partial
    }

    /// Everything that `find` can give in the current file.
    pub(crate) fn known(&self) -> Vec<(&'a str, Entry<'a>)> {
        let scope = &self.scopes[self.file];
        let packages = std::iter::once(&scope.package).chain(&scope.wildcards);
        let names = packages.flat_map(|package| self.packages[package].keys());
        let names: HashSet<&'a str> = names.chain(scope.names.keys()).copied().collect();
        let entries = names
            .into_iter()
            .filter_map(|name| Some((name, self.find(name, self.file).one()?)));
        entries.collect()
    }

    // Errors

    fn unknown_package(&mut self, import: &Import, path: &[Name], file: usize) {
        let package = path_text(path);
        let packages = self.packages_for(file).filter(|name| !name.is_empty());
        let known: Vec<&str> = packages.collect();
        let help = match known.is_empty() {
            true => "'rob check' without a file reads all the files of the project".to_owned(),
            false => format!("the packages are: {}", known.join(", ")),
        };
        let span = path_span(path);
        let mut fix = replacement(&package, span, known);
        let mut help = Some(help);
        if path.first().is_some_and(|name| name.text == "std") {
            help = Some("the standard library needs no import".to_owned());
            fix = Some(self.without_import(import));
        }
        if let Some(advice) = self.projects.advice(file, &package) {
            help = Some(advice);
            fix = None;
        }
        let error = self.error(
            Code::WrongImport,
            span,
            format!("unknown package '{package}'"),
        );
        error.help = help;
        error.fixes = fix.into_iter().collect();
    }

    fn without_import(&self, import: &Import) -> Fix {
        let end = import.span.end;
        let has_line = self.source[end..].starts_with('\n');
        let span = Span::new(import.span.start, end + usize::from(has_line));
        Fix::safe("remove this import", vec![Edit::delete(span)])
    }

    fn wrong_import(&mut self, import: &Import, path: &[Name], name: &Name, file: usize) {
        let package = path_text(path);
        let text = &name.text;
        let full = path_text(&import.path);
        if self.package(&full, file).is_some() {
            let message = format!("'{full}' is a package");
            let error = self.error(Code::WrongImport, path_span(&import.path), message);
            error.help = Some(format!("import one of its names, such as '{full}.Name'"));
            if import.alias.is_none() {
                let edits = vec![Edit::insert(name.span.end, ".*")];
                let title = format!("import everything: 'import {full}.*;'");
                error.fixes = vec![Fix::suggestion(title, edits)];
            }
            return;
        }
        let items = self.package(&package, file);
        if let Some(items) = items.filter(|_| !path.is_empty()) {
            if let Some(item) = items.get(&text[..]).and_then(|items| items.first()) {
                let place = self.names.name(item.file).to_owned();
                let is_own = self.projects.is_same(file, item.file);
                let message = format!("'{full}' is private to its file");
                let error = self.error(Code::WrongImport, name.span, message);
                error.help = is_own.then(|| format!("remove its 'private', in '{place}'"));
                return;
            }
            let public = items
                .iter()
                .filter(|(_, items)| items.iter().any(|item| !item.is_private));
            let fix = replacement(text, name.span, public.map(|(name, _)| *name).collect());
            let message = format!("the package '{package}' has no '{text}'");
            let error = self.error(Code::WrongImport, name.span, message);
            error.fixes = fix.into_iter().collect();
            return;
        }
        // `java.util.ArrayList`, or `std.collections.List`.
        let mut foreign = FOREIGN_TYPES.iter();
        let foreign = foreign.find(|(foreign, _)| foreign == text);
        let known = foreign.map(|(_, name)| *name);
        let known = known.or(PRELUDE
            .names
            .get_key_value(&text[..])
            .map(|(name, _)| *name));
        if let Some(known) = known {
            let fix = self.without_import(import);
            let message = format!("unknown package '{package}'");
            let error = self.error(Code::WrongImport, path_span(path), message);
            error.help = Some(format!("'{known}' is standard, and needs no import"));
            error.fixes = vec![fix];
        } else if path.is_empty() {
            let message = "an import needs the package of the name".to_owned();
            let error = self.error(Code::WrongImport, name.span, message);
            error.help = Some(format!("write it as in 'import app.{text};'"));
        } else if package == "std" {
            let message = format!("the standard library has no '{text}'");
            let names = PRELUDE.names.keys().copied().collect();
            let fix = replacement(text, name.span, names);
            let error = self.error(Code::WrongImport, name.span, message);
            error.fixes = fix.into_iter().collect();
        } else {
            self.unknown_package(import, path, file);
        }
    }

    /// Explains an unknown name that is declared somewhere else. Gives nothing if no file has it.
    pub(crate) fn elsewhere(&self, name: &str, only_types: bool) -> Option<(String, Vec<Fix>)> {
        let is_useful = |item: &&Item| !only_types || Entry::from(**item).is_type();
        let mut found: Vec<&str> = Vec::new();
        let mut hidden = None;
        for package in self.packages_for(self.file) {
            let items = &self.packages[package];
            let items = items.get(name).into_iter().flatten().filter(is_useful);
            for item in items {
                // Nobody should change the code of a dependency.
                if item.is_private && !self.projects.is_same(self.file, item.file) {
                    continue;
                }
                let file = self.names.name(item.file);
                if item.is_private {
                    let help = format!("it is private to '{file}': remove its 'private'");
                    hidden.get_or_insert(help);
                } else if package.is_empty() {
                    let help = format!(
                        "it is in '{file}', which has no package: other packages cannot use it"
                    );
                    hidden.get_or_insert(help);
                } else if !found.contains(&package) {
                    found.push(package);
                }
            }
        }
        if let (Some(help), true) = (hidden, found.is_empty()) {
            return Some((help, Vec::new()));
        }
        let help = match &found[..] {
            [] => return None,
            [package] => format!("it is in the package '{package}'"),
            _ => format!("it is in several packages: {}", found.join(", ")),
        };
        Some((help, self.import_fixes(name, &found)))
    }

    pub(crate) fn import_fixes(&self, name: &str, packages: &[&str]) -> Vec<Fix> {
        let file = &self.files[self.file];
        let start = self.names.span(self.source, self.file).start;
        let package = file.package.as_ref().and_then(|package| {
            let end = package.last()?.span.end;
            Some(end + self.source[end..].find(';')? + 1)
        });
        let after_import = file.imports.last().map(|import| import.span.end);
        let fixes = packages.iter().map(|other| {
            let line = format!("import {other}.{name};");
            let edit = match (after_import, package) {
                (Some(end), _) => Edit::insert(end, format!("\n{line}")),
                (None, Some(end)) => Edit::insert(end, format!("\n\n{line}")),
                (None, None) => Edit::insert(start, format!("{line}\n\n")),
            };
            let title = format!("add '{line}'");
            match packages.len() {
                1 => Fix::safe(title, vec![edit]),
                _ => Fix::suggestion(title, vec![edit]),
            }
        });
        fixes.collect()
    }
}
