//! Name resolution: links each name to its declaration.
//!
//! `docs/names.md` describes the rules. Names after a dot need the type of the object, so
//! the type checker resolves them, except the variants of an enum.

mod alias;
mod expr;
mod hole;
mod overload;
mod prelude;
mod projects;
mod scope;
mod suggest;

use std::collections::{BTreeMap, HashMap, HashSet};

use rob_ast::{
    Class, Decl, DeclKind, Enum, Field, File, Function, Import, Interface, Modifier, ModifierKind,
    Name, Type, TypeKind, TypeParam,
};
use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_span::{Files, Span};

pub use hole::{HoleNames, HOLE};
use overload::{signature, Signature};
use prelude::PRELUDE;
pub use prelude::{std_resolved, std_type};
pub use projects::{Project, Projects};
use scope::{path_span, Entry, Found, Home, Packages, Scope};
pub use suggest::closest;

/// What a name refers to. The span is the one of the name in its declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// A variable, a parameter or a pattern binding.
    Local(Span),
    /// A field, or a part of the header of a `data class`.
    Field(Span),
    /// With overloads, the first one. The type checker chooses.
    Method(Span),
    Variant(Span),
    /// With overloads, the first one. The type checker chooses.
    Function(Span),
    Constant(Span),
    Type(Span),
    /// The short name of a type. The tree of `resolve_files` has the type instead.
    Alias(Span),
    TypeParam(Span),
    /// `This`
    SelfType,
    /// Part of the standard library. `file` is an index in `rob_std::files()`.
    Std {
        file: usize,
        span: Span,
    },
    /// Comes from an import that leads to nothing, which is already an error.
    External,
}

/// The result of name resolution.
#[derive(Debug)]
pub struct Resolved {
    /// What each name refers to, by the position of the name.
    pub targets: BTreeMap<Span, Target>,
    /// In `A(x) | B(x)`, each `x` after the first one, with the first one. They are one variable.
    pub again: BTreeMap<Span, Span>,
    /// The views written where they are not allowed, by the position of their type.
    pub stored_views: BTreeMap<Span, StoredView>,
    /// The names outside the types, by the position of their declaration. A name that several
    /// packages have starts with its package, so that two declarations never have the same one.
    pub names: HashMap<Span, String>,
    /// Where each file is in the source.
    pub files: Files,
    /// What can be written instead of `HOLE`.
    pub hole: HoleNames,
    /// In source order.
    pub errors: Vec<Diagnostic>,
}

impl Resolved {
    /// The name of a type, a function or a constant, whatever its alias is.
    pub fn name(&self, target: Target) -> Option<&str> {
        match target {
            Target::Std { file, span } => {
                Some(&rob_std::files()[file].source[span.start..span.end])
            }
            _ => self.names.get(&target.declaration()?).map(|name| &name[..]),
        }
    }
}

/// Where a view is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredView {
    /// It is already borrowed.
    Parameter,
    /// A field, a collection, a tuple...
    Value,
}

/// What a type is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeUse {
    /// The result of a function, which can name the sources of a view.
    Result,
    Variable,
    Parameter,
    Value,
}

/// Resolves the names of a file. The file should have no syntax errors, because what could
/// not be parsed is missing from the tree.
pub fn resolve(source: &str, file: &File) -> Resolved {
    let file = std::slice::from_ref(file);
    resolve_all(source, Files::one(""), file, &Projects::default())
}

/// Like `resolve`, for all the files of a program. `source` contains them all, as `files` says.
/// Also gives a single tree with all the declarations. Those of two packages can have the same
/// name: the tree has the names of `Resolved::names`.
pub fn resolve_files(
    source: &str,
    files: Files,
    parsed: Vec<File>,
    projects: &Projects,
) -> (File, Resolved) {
    let mut resolved = resolve_all(source, files, &parsed, projects);
    let mut whole = File {
        package: None,
        imports: Vec::new(),
        declarations: Vec::new(),
    };
    for file in parsed {
        whole.imports.extend(file.imports);
        whole.declarations.extend(file.declarations);
    }
    for decl in &mut whole.declarations {
        let name = match &mut decl.kind {
            DeclKind::Class(item) => &mut item.name,
            DeclKind::Interface(item) => &mut item.name,
            DeclKind::Enum(item) => &mut item.name,
            DeclKind::Function(item) => &mut item.name,
            DeclKind::Field(item) => &mut item.name,
            DeclKind::Alias(item) => &mut item.name,
            DeclKind::Constructor(_) => continue,
        };
        if let Some(full) = resolved.names.get(&name.span) {
            name.text.clone_from(full);
        }
    }
    if resolved.errors.is_empty() {
        alias::expand(&mut whole, &resolved.targets);
        for (name, first) in alias::same_functions(&whole) {
            let error = same_parameters(source, &resolved.files, name, first);
            resolved.errors.push(error);
        }
    }
    (whole, resolved)
}

/// Two functions have the same name and the same parameter types.
fn same_parameters(source: &str, files: &Files, name: &Name, first: Span) -> Diagnostic {
    let line = files.line(source, first.start, name.span.start);
    Diagnostic {
        code: Code::DuplicateName,
        message: format!("'{}' is already declared", name.text),
        span: name.span,
        help: Some(format!(
            "{line} has the same parameter types; an overload needs others"
        )),
        fixes: Vec::new(),
    }
}

fn resolve_all(source: &str, names: Files, files: &[File], projects: &Projects) -> Resolved {
    let mut resolver = Resolver::new(source, &names, files, projects);
    resolver.scopes();
    resolver.check_packages();
    for file in 0..files.len() {
        resolver.file(file);
    }
    resolver.alias_loops();
    let mut errors = resolver.errors;
    errors.sort_by_key(|error| error.span);
    // The type of `yields T` is read again by each `yield each`.
    errors.dedup();
    Resolved {
        targets: resolver.targets,
        again: resolver.again,
        stored_views: resolver.stored_views,
        names: full_names(&resolver.packages, files.len()),
        errors,
        hole: resolver.hole,
        files: names,
    }
}

/// See `Resolved::names`.
fn full_names(packages: &Packages, files: usize) -> HashMap<Span, String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for name in packages.values().flat_map(|package| package.keys()) {
        *count.entry(name).or_default() += 1;
    }
    let mut names = HashMap::new();
    for (package, items) in packages {
        for (name, items) in items {
            // The program starts with the `main` that has no package.
            let is_special = *name == "main" || PRELUDE.names.contains_key(name);
            let is_shared = count[name] > 1 || files > 1 && is_special;
            for item in items {
                let full = match &item.kind {
                    _ if package.is_empty() || !is_shared => (*name).to_owned(),
                    DeclKind::Function(function) if function.is_test => {
                        format!("{name} of '{package}'")
                    }
                    _ => format!("{package}.{name}"),
                };
                names.insert(item.name.span, full);
            }
        }
    }
    names
}

/// The names that can be used in a type without `this`.
#[derive(Default)]
struct Members<'a> {
    fields: HashMap<&'a str, Target>,
    methods: HashMap<&'a str, Target>,
    /// Those of the enum around the code, and its name. They need it, as everywhere else.
    variants: HashMap<&'a str, (Target, &'a str)>,
    /// The private members of the supertypes. They are only found if nothing else has the name, to
    /// say that they are private.
    hidden: HashMap<&'a str, Target>,
    /// A supertype is declared in another file, so other names can exist.
    is_partial: bool,
}

struct Resolver<'a> {
    source: &'a str,
    /// Where each file is in the source.
    names: &'a Files,
    files: &'a [File],
    projects: &'a Projects,
    packages: Packages<'a>,
    /// The declarations outside the types, by the position of their name.
    declarations: HashMap<Span, &'a DeclKind>,
    /// One for each file.
    scopes: Vec<Scope<'a>>,
    /// The number of the file being read.
    file: usize,
    /// The type being read, if any.
    owner: Option<Members<'a>>,
    /// The class whose members are read.
    class: Option<Target>,
    /// The `super` or the `this` that begins a constructor.
    first: Option<Span>,
    /// Before the object of a constructor exists.
    is_early: bool,
    type_params: Vec<&'a Name>,
    /// The locals in scope. They all belong to the same function.
    locals: Vec<&'a Name>,
    /// Where the locals of the innermost scope start.
    scope_start: usize,
    /// Why `break` and `continue` have no loop to leave here, if so.
    no_loop: Option<&'static str>,
    again: BTreeMap<Span, Span>,
    stored_views: BTreeMap<Span, StoredView>,
    targets: BTreeMap<Span, Target>,
    hole: HoleNames,
    errors: Vec<Diagnostic>,
}

fn decl_name(kind: &DeclKind) -> Option<(&Name, Target)> {
    Some(match kind {
        DeclKind::Class(Class { name, .. })
        | DeclKind::Interface(Interface { name, .. })
        | DeclKind::Enum(Enum { name, .. }) => (name, Target::Type(name.span)),
        DeclKind::Function(function) => (&function.name, Target::Function(function.name.span)),
        DeclKind::Field(field) => (&field.name, Target::Constant(field.name.span)),
        DeclKind::Alias(alias) => (&alias.name, Target::Alias(alias.name.span)),
        DeclKind::Constructor(_) => return None,
    })
}

fn imported_name(import: &Import) -> Option<&Name> {
    if import.wildcard {
        return None;
    }
    import.alias.as_ref().or(import.path.last())
}

fn starts_uppercase(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

impl<'a> Resolver<'a> {
    fn new(source: &'a str, names: &'a Files, files: &'a [File], projects: &'a Projects) -> Self {
        let kinds = files.iter().flat_map(|file| &file.declarations);
        let declarations = kinds
            .filter_map(|decl| Some((decl_name(&decl.kind)?.0.span, &decl.kind)))
            .collect();
        Self {
            source,
            names,
            files,
            projects,
            packages: scope::packages(files),
            declarations,
            scopes: Vec::new(),
            file: 0,
            owner: None,
            class: None,
            first: None,
            is_early: false,
            type_params: Vec::new(),
            locals: Vec::new(),
            scope_start: 0,
            no_loop: Some(expr::OUTSIDE),
            again: BTreeMap::new(),
            targets: BTreeMap::new(),
            hole: HoleNames::new(),
            stored_views: BTreeMap::new(),
            errors: Vec::new(),
        }
    }

    // Errors

    fn error(&mut self, code: Code, span: Span, message: String) -> &mut Diagnostic {
        self.errors.push(Diagnostic {
            code,
            message,
            span,
            help: None,
            fixes: Vec::new(),
        });
        self.errors.last_mut().expect("just added")
    }

    fn already_declared(&mut self, name: &Name, first: Span, is_overload: bool) {
        let line = self.names.line(self.source, first.start, name.span.start);
        let message = format!("'{}' is already declared", name.text);
        let help = match is_overload {
            // No code can have this space, so it is a test.
            _ if name.text.contains(' ') => {
                format!("{line} has the same name; give another one to this test")
            }
            true => format!("{line} has the same parameter types; an overload needs others"),
            false => format!("first declared on {line}"),
        };
        self.error(Code::DuplicateName, name.span, message).help = Some(help);
    }

    /// Reports the names that appear twice.
    fn check_unique(&mut self, names: impl IntoIterator<Item = &'a Name>) {
        self.check_overloads(names.into_iter().map(|name| (name, None)));
    }

    /// Reports the names that appear twice, except functions with different parameters.
    fn check_overloads(&mut self, names: impl IntoIterator<Item = (&'a Name, Option<Signature>)>) {
        let mut seen: HashMap<&str, Vec<(Span, Option<Signature>)>> = HashMap::new();
        for (name, signature) in names {
            let same_name = seen.entry(&name.text).or_default();
            let conflict = same_name
                .iter()
                .find(|(_, other)| signature.is_none() || other.is_none() || signature == *other);
            if let Some((first, other)) = conflict {
                let is_overload = signature.is_some() && other.is_some();
                self.already_declared(name, *first, is_overload);
            }
            same_name.push((name.span, signature));
        }
    }

    // Declarations

    /// Reports the names that a file or a package has twice.
    fn check_packages(&mut self) {
        let items = self.packages.values().flat_map(|package| package.values());
        let items: Vec<Vec<_>> = items.cloned().collect();
        for items in items {
            let items = items.iter();
            self.check_overloads(items.map(|item| (item.name, signature(item.kind))));
        }
        for file in self.files {
            let imports = file.imports.iter().filter_map(imported_name);
            let mut seen: HashMap<&str, Span> = HashMap::new();
            for name in imports {
                if let Some(first) = seen.insert(&name.text, name.span) {
                    self.already_declared(name, first, false);
                }
            }
            let mut reported = HashSet::new();
            for decl in &file.declarations {
                let Some((name, _)) = decl_name(&decl.kind) else {
                    continue;
                };
                if let Some(first) = seen.get(&name.text[..]) {
                    if reported.insert(&name.text) {
                        self.already_declared(name, *first, false);
                    }
                }
            }
        }
    }

    fn file(&mut self, index: usize) {
        self.file = index;
        let files = self.files;
        for decl in &files[index].declarations {
            self.top_level_decl(decl);
        }
    }

    fn top_level_decl(&mut self, decl: &'a Decl) {
        if !matches!(
            decl.kind,
            DeclKind::Function(_) | DeclKind::Field(_) | DeclKind::Alias(_)
        ) {
            // `This` can be used before the members, which are added later.
            self.owner = Some(Members::default());
        }
        match &decl.kind {
            DeclKind::Class(class) => {
                self.type_params(&class.type_params);
                let params = class.constructor.iter().flatten();
                self.check_unique(params.clone().map(|param| &param.name));
                // A default value cannot use the object.
                for param in params {
                    self.ty(&param.ty);
                    if let Some(default) = &param.default {
                        self.expr(default);
                    }
                }
                class.supertypes.iter().for_each(|ty| self.supertype(ty));
                self.useless_any(&class.supertypes.iter().collect::<Vec<_>>());
                self.class = Some(Target::Type(class.name.span));
                self.members(&decl.kind, &class.members);
                self.class = None;
            }
            DeclKind::Interface(interface) => {
                self.type_params(&interface.type_params);
                interface
                    .supertypes
                    .iter()
                    .for_each(|ty| self.supertype(ty));
                self.useless_any(&interface.supertypes.iter().collect::<Vec<_>>());
                self.members(&decl.kind, &interface.members);
            }
            DeclKind::Enum(item) => {
                self.type_params(&item.type_params);
                item.supertypes.iter().for_each(|ty| self.supertype(ty));
                self.useless_any(&item.supertypes.iter().collect::<Vec<_>>());
                for variant in &item.variants {
                    self.check_unique(variant.fields.iter().map(|(name, _)| name));
                    variant.fields.iter().for_each(|(_, ty)| self.ty(ty));
                }
                self.check_unique(item.variants.iter().map(|variant| &variant.name));
                self.members(&decl.kind, &item.members);
            }
            DeclKind::Function(function) => self.function(function),
            DeclKind::Field(field) => {
                self.ty(&field.ty);
                if let Some(value) = &field.value {
                    self.expr(value);
                }
            }
            DeclKind::Alias(alias) => self.alias(alias),
            DeclKind::Constructor(_) => {}
        }
        self.type_params.clear();
        self.owner = None;
    }

    fn members(&mut self, owner: &'a DeclKind, members: &'a [Decl]) {
        let mut names = Members::default();
        let home = Home::File(self.file);
        self.collect_members(owner, home, &mut names, &mut HashSet::new());
        if let Some(any) = PRELUDE.names.get("Any") {
            let home = Home::Std(any.file);
            self.collect_members(any.kind, home, &mut names, &mut HashSet::new());
        }
        self.owner = Some(names);
        // Like in Java, a field and a method can have the same name.
        self.check_unique(members.iter().filter_map(|decl| match &decl.kind {
            DeclKind::Field(field) => Some(&field.name),
            _ => None,
        }));
        self.check_overloads(members.iter().filter_map(|decl| match &decl.kind {
            DeclKind::Function(function) => Some((&function.name, signature(&decl.kind))),
            _ => None,
        }));
        self.check_overloads(members.iter().filter_map(|decl| match &decl.kind {
            DeclKind::Constructor(function) => Some((&function.name, signature(&decl.kind))),
            _ => None,
        }));
        for decl in members {
            match &decl.kind {
                DeclKind::Function(function) => self.function(function),
                DeclKind::Field(field) => {
                    self.ty(&field.ty);
                    if let Some(value) = &field.value {
                        self.expr(value);
                    }
                }
                DeclKind::Constructor(function) => self.constructor(function),
                DeclKind::Class(_)
                | DeclKind::Interface(_)
                | DeclKind::Enum(_)
                | DeclKind::Alias(_) => {}
            }
        }
    }

    /// Adds the names declared by a type, then those of its supertypes. `home` is the file of the
    /// type.
    fn collect_members(
        &self,
        kind: &'a DeclKind,
        home: Home,
        names: &mut Members<'a>,
        seen: &mut HashSet<Span>,
    ) {
        let origin = |target: Target| match (home, target.declaration()) {
            (Home::Std(file), Some(span)) => Target::Std { file, span },
            _ => target,
        };
        let (name, members, supertypes): (_, _, Vec<&Type>) = match kind {
            DeclKind::Class(c) => (&c.name, &c.members, c.supertypes.iter().collect()),
            DeclKind::Interface(i) => (&i.name, &i.members, i.supertypes.iter().collect()),
            DeclKind::Enum(e) => (&e.name, &e.members, e.supertypes.iter().collect()),
            _ => return,
        };
        if matches!(home, Home::File(_)) && !seen.insert(name.span) {
            return; // a type that inherits from itself: reported by the type checker
        }
        let is_inherited = seen.len() > 1 || matches!(home, Home::Std(_));
        let is_hidden = |modifiers: &[Modifier]| {
            let mut modifiers = modifiers.iter();
            is_inherited && modifiers.any(|modifier| modifier.kind == ModifierKind::Private)
        };
        for decl in members {
            match &decl.kind {
                DeclKind::Field(Field { name, .. }) if is_hidden(&decl.modifiers) => {
                    let target = origin(Target::Field(name.span));
                    names.hidden.entry(&name.text).or_insert(target);
                }
                DeclKind::Function(Function { name, .. }) if is_hidden(&decl.modifiers) => {
                    let target = origin(Target::Method(name.span));
                    names.hidden.entry(&name.text).or_insert(target);
                }
                DeclKind::Field(field) => {
                    let target = origin(Target::Field(field.name.span));
                    names.fields.entry(&field.name.text).or_insert(target);
                }
                DeclKind::Function(function) => {
                    let target = origin(Target::Method(function.name.span));
                    names.methods.entry(&function.name.text).or_insert(target);
                }
                _ => {}
            }
        }
        match kind {
            DeclKind::Class(class) => {
                for param in class.header() {
                    let target = origin(Target::Field(param.name.span));
                    let fields = match is_hidden(&param.modifiers) {
                        true => &mut names.hidden,
                        false => &mut names.fields,
                    };
                    fields.entry(&param.name.text).or_insert(target);
                }
            }
            DeclKind::Enum(item) => {
                for variant in &item.variants {
                    let target = origin(Target::Variant(variant.name.span));
                    let known = names.variants.entry(&variant.name.text);
                    known.or_insert((target, &item.name.text));
                }
            }
            _ => {}
        }
        for ty in supertypes {
            let TypeKind::Named { path, .. } = &ty.kind else {
                continue;
            };
            let Some((name, package)) = path.split_last() else {
                continue;
            };
            let entry = match home {
                Home::File(file) if package.is_empty() => self.find_any(&name.text, file),
                Home::File(file) => self.find_in(package, &name.text, file),
                // The standard library does not see the types of the program.
                Home::Std(_) => PRELUDE.names.get(&name.text[..]).map(|decl| (*decl).into()),
            };
            match entry.and_then(|entry| entry.decl) {
                Some((kind, home)) => self.collect_members(kind, home, names, seen),
                None => names.is_partial = true,
            }
        }
    }

    /// Reads what comes before the object that a constructor makes.
    fn without_object(&mut self, read: impl FnOnce(&mut Self)) {
        let owner = self.owner.replace(Members::default());
        self.is_early = true;
        read(self);
        self.is_early = false;
        self.owner = owner;
    }

    fn function(&mut self, function: &'a Function) {
        self.function_with(function, false);
    }

    fn function_with(&mut self, function: &'a Function, is_constructor: bool) {
        let outer = self.type_params.len();
        self.type_params(&function.type_params);
        for param in &function.params {
            self.ty_for(TypeUse::Parameter, &param.ty);
            if let Some(default) = &param.default {
                match is_constructor {
                    true => self.without_object(|r| r.expr(default)),
                    false => self.expr(default),
                }
            }
            self.declare(&param.name);
        }
        if let Some(result) = &function.result {
            self.ty_for(TypeUse::Result, result);
        }
        if let Some(error) = &function.throws {
            self.ty(error);
            self.useless_throws(error);
        }
        for bound in &function.bounds {
            self.type_path(std::slice::from_ref(&bound.name));
            let target = self.targets.get(&bound.name.span);
            if !matches!(target, None | Some(Target::TypeParam(_))) {
                let message = format!("'{}' is not a type parameter", bound.name.text);
                self.error(Code::UnknownType, bound.name.span, message);
            }
            bound.bounds.iter().for_each(|ty| self.ty(ty));
        }
        if let Some(body) = &function.body {
            self.block(body);
        }
        self.locals.clear();
        self.type_params.truncate(outer);
    }

    fn constructor(&mut self, function: &'a Function) {
        if let Some(Target::Type(class)) = self.class {
            self.targets.insert(function.name.span, Target::Type(class));
        }
        self.first = function.first_call().map(|first| first.callee.span);
        self.function_with(function, true);
        self.first = None;
    }

    fn type_params(&mut self, params: &'a [TypeParam]) {
        for param in params {
            let name = &param.name;
            if let Some(first) = self.type_params.iter().find(|p| p.text == name.text) {
                let first = first.span;
                self.already_declared(name, first, false);
            }
            self.type_params.push(name);
        }
        // A bound can use any parameter: `<A: Convert<B>, B>`.
        for bound in params.iter().flat_map(|param| &param.bounds) {
            self.ty(bound);
        }
        for param in params {
            self.useless_any(&param.bounds.iter().collect::<Vec<_>>());
        }
    }

    /// Adds a local to the current scope. It can hide a local of an outer scope.
    fn declare(&mut self, name: &'a Name) {
        let scope = &self.locals[self.scope_start..];
        let first = scope.iter().find(|local| local.text == name.text);
        if let Some(first) = first.filter(|_| name.text != rob_ast::TUPLE_NAME) {
            let first = first.span;
            self.already_declared(name, first, false);
        }
        self.locals.push(name);
    }

    // Types

    fn supertype(&mut self, ty: &'a Type) {
        self.ty(ty);
        if let TypeKind::Named { path, .. } = &ty.kind {
            path.iter().for_each(|name| self.not_an_alias(name.span));
        }
    }

    /// A type where a value is stored.
    fn ty(&mut self, ty: &'a Type) {
        self.ty_for(TypeUse::Value, ty);
    }

    fn ty_for(&mut self, usage: TypeUse, ty: &'a Type) {
        match &ty.kind {
            TypeKind::Named { path, args } => {
                self.type_path(path);
                args.iter().for_each(|arg| self.ty(arg));
                self.long_type(ty, path, args);
                if let Some(name) = path.last() {
                    self.alias_args(name, args);
                }
            }
            TypeKind::Function {
                params,
                result,
                throws,
            } => {
                let params = params.iter();
                params.for_each(|(_, param)| self.ty_for(TypeUse::Parameter, param));
                self.ty_for(TypeUse::Variable, result);
                if let Some(error) = throws {
                    self.ty(error);
                    self.useless_throws(error);
                }
            }
            TypeKind::Tuple(items) => items.iter().for_each(|item| self.ty(item)),
            TypeKind::Size(_) | TypeKind::Inferred => {}
            TypeKind::Optional(inner) => self.ty_for(usage, inner),
            TypeKind::Shared(inner) | TypeKind::Weak(inner) => self.ty(inner),
            TypeKind::View { sources, inner, .. } => {
                let place = match usage {
                    TypeUse::Result | TypeUse::Variable => None,
                    TypeUse::Parameter => Some(StoredView::Parameter),
                    TypeUse::Value => Some(StoredView::Value),
                };
                if let Some(place) = place {
                    self.stored_views.insert(ty.span, place);
                }
                match (usage, &sources[..]) {
                    (TypeUse::Variable, [source, ..]) => {
                        let message = "only the result of a function names its sources".to_owned();
                        self.error(Code::UnknownViewSource, source.span, message);
                    }
                    _ => sources.iter().for_each(|source| self.view_source(source)),
                }
                self.ty(inner);
            }
        }
    }

    fn view_source(&mut self, name: &Name) {
        if name.text == "this" && self.owner.is_some() {
            return;
        }
        if let Some(local) = self.locals.iter().rfind(|local| local.text == name.text) {
            self.targets.insert(name.span, Target::Local(local.span));
            return;
        }
        let message = format!("'{}' is not a parameter of this function", name.text);
        self.error(Code::UnknownViewSource, name.span, message);
    }

    fn spelling(&mut self, span: Span, message: String, title: String, edits: Vec<Edit>) {
        let error = self.error(Code::OtherSpelling, span, message);
        error.fixes = vec![Fix::safe(title, edits)];
    }

    fn is_std(&self, ty: &Type, name: &str) -> bool {
        let TypeKind::Named { path, .. } = &ty.kind else {
            return false;
        };
        let target = path
            .last()
            .and_then(|name| self.targets.get(&name.span).copied());
        target.is_some() && target == std_type(name)
    }

    /// Where the text before `at` ends, without `word`.
    fn before(&self, at: usize, word: &str) -> usize {
        let text = self.source[..at].trim_end();
        text.strip_suffix(word).unwrap_or(text).trim_end().len()
    }

    /// `class A : Any` and `<T: Any>`. The types follow each other.
    fn useless_any(&mut self, types: &[&Type]) {
        for (index, ty) in types.iter().enumerate() {
            if !self.is_std(ty, "Any") {
                continue;
            }
            let span = match (index.checked_sub(1), types.get(index + 1)) {
                (Some(last), _) => Span::new(types[last].span.end, ty.span.end),
                (None, Some(next)) => Span::new(ty.span.start, next.span.start),
                (None, None) => Span::new(self.before(ty.span.start, ":"), ty.span.end),
            };
            let message = "every type is already an 'Any'".to_owned();
            let edits = vec![Edit::delete(span)];
            self.spelling(ty.span, message, "remove 'Any'".to_owned(), edits);
        }
    }

    /// `throws Nothing`
    fn useless_throws(&mut self, error: &Type) {
        if self.is_std(error, "Nothing") {
            let span = Span::new(self.before(error.span.start, "throws"), error.span.end);
            let message = "a function without 'throws' throws nothing".to_owned();
            let edits = vec![Edit::delete(span)];
            self.spelling(
                error.span,
                message,
                "remove 'throws Nothing'".to_owned(),
                edits,
            );
        }
    }

    /// `Task<Int, Nothing>`
    fn useless_task_error(&mut self, name: &Name, result: &Type, error: &Type) {
        let target = self.targets.get(&name.span).copied();
        if target.is_some() && target == std_type("Task") && self.is_std(error, "Nothing") {
            let edits = vec![Edit::delete(Span::new(result.span.end, error.span.end))];
            let message = "a 'Task' without an error throws nothing".to_owned();
            self.spelling(error.span, message, "remove 'Nothing'".to_owned(), edits);
        }
    }

    /// `Option<Int>` and `Weak<Node>`, which have a short form.
    fn long_type(&mut self, ty: &Type, path: &[Name], args: &[Type]) {
        let Some(name) = path.last() else {
            return;
        };
        if let [result, error] = args {
            return self.useless_task_error(name, result, error);
        }
        let [arg] = args else {
            return;
        };
        let target = self.targets.get(&name.span).copied();
        let is = |text| target.is_some() && target == std_type(text);
        let inner = &self.source[arg.span.start..arg.span.end];
        let is_simple = matches!(arg.kind, TypeKind::Named { .. } | TypeKind::Tuple(_));
        let short = match (is("Option"), is("Weak")) {
            (true, _) if matches!(arg.kind, TypeKind::Function { .. }) => format!("({inner})?"),
            (true, _) => format!("{inner}?"),
            (_, true) if is_simple => format!("weak {inner}"),
            (_, true) => format!("weak ({inner})"),
            _ => return,
        };
        let message = format!("this type is written '{short}'");
        let title = format!("write '{short}'");
        // The type inside can have its own fix.
        // Its text can also be in the word `weak`, so the last one is used.
        let (before, after) = short.rsplit_once(inner).unwrap_or_default();
        let edits = vec![
            Edit::replace(Span::new(ty.span.start, arg.span.start), before),
            Edit::replace(Span::new(arg.span.end, ty.span.end), after),
        ];
        self.spelling(path_span(path), message, title, edits);
    }

    /// `Option.Some(1)`: these two variants need no type before them.
    fn long_option(&mut self, start: usize, object: Span, name: &Name) {
        let target = self.targets.get(&object).copied();
        let is_option = target.is_some() && target == std_type("Option");
        if is_option && matches!(&name.text[..], "Some" | "None") {
            let text = &name.text;
            let edits = vec![Edit::delete(Span::new(start, name.span.start))];
            let message = format!("'{text}' is written alone");
            let title = format!("write '{text}'");
            self.spelling(Span::new(start, name.span.end), message, title, edits);
        }
    }

    /// `Circle` in the enum `Shape`. Returns whether it is one of its variants.
    fn short_variant(&mut self, name: &str, span: Span) -> bool {
        let owner = self.owner.as_ref();
        let Some((target, item)) = owner.and_then(|o| o.variants.get(name)).copied() else {
            return false;
        };
        self.targets.insert(span, target);
        let title = format!("write '{item}.{name}'");
        let message = "a variant has the name of its enum before it".to_owned();
        let edits = vec![Edit::insert(span.start, format!("{item}."))];
        self.spelling(span, message, title, edits);
        true
    }

    fn type_path(&mut self, path: &[Name]) {
        let Some((name, package)) = path.split_last() else {
            return;
        };
        if !package.is_empty() {
            if name.text == HOLE {
                self.types_of_package(package);
            }
            // A full name, such as `app.User`.
            let entry = self.find_in(package, &name.text, self.file);
            match entry.filter(Entry::is_type) {
                Some(entry) => {
                    self.targets.insert(name.span, entry.target);
                }
                None => self.unknown_full_type(path),
            }
            return;
        }
        if name.text == HOLE {
            self.names_here(true);
        }
        if name.text == "This" {
            if self.owner.is_none() {
                let message = "'This' can only be used inside a type".to_owned();
                self.error(Code::OutsideType, name.span, message);
            }
            self.targets.insert(name.span, Target::SelfType);
            return;
        }
        match self.find_type(&name.text) {
            Some(target) => {
                self.targets.insert(name.span, target);
            }
            None => self.unknown_type(name),
        }
    }

    fn find_type(&self, text: &str) -> Option<Target> {
        if let Some(param) = self.type_params.iter().rfind(|param| param.text == text) {
            return Some(Target::TypeParam(param.span));
        }
        match self.find(text, self.file) {
            // Otherwise a function or a constant.
            Found::One(entry) => return entry.is_type().then_some(entry.target),
            Found::Several(_) => return None,
            Found::Nothing => {}
        }
        if let Some(decl) = PRELUDE.names.get(text).filter(|decl| decl.is_type()) {
            return Some(decl.target());
        }
        self.is_partial().then_some(Target::External)
    }
}
