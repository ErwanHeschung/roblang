//! Name resolution: links each name to its declaration.
//!
//! `docs/names.md` describes the rules. Names after a dot need the type of the object, so
//! the type checker resolves them, except the variants of an enum.

mod expr;
mod overload;
mod prelude;
mod suggest;

use std::collections::{BTreeMap, HashMap, HashSet};

use rob_ast::{
    Class, Decl, DeclKind, Enum, File, Function, Import, Interface, Name, Type, TypeKind, TypeParam,
};
use rob_diagnostics::{Code, Diagnostic};
use rob_span::{LineColumn, Span};

use overload::{signature, Signature};
use prelude::PRELUDE;
pub use prelude::{std_resolved, std_type};
pub use suggest::closest;

/// What a name refers to. The span is the one of the name in its declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// A variable, a parameter or a pattern binding.
    Local(Span),
    /// A field, or a parameter of the primary constructor.
    Field(Span),
    /// With overloads, the first one. The type checker chooses.
    Method(Span),
    Variant(Span),
    /// With overloads, the first one. The type checker chooses.
    Function(Span),
    Constant(Span),
    Type(Span),
    TypeParam(Span),
    Import(Span),
    /// `This`
    SelfType,
    /// Part of the standard library. `file` is an index in `rob_std::files()`.
    Std {
        file: usize,
        span: Span,
    },
    /// Comes from another file, which is not read yet.
    External,
}

/// The result of name resolution.
#[derive(Debug)]
pub struct Resolved {
    /// What each name refers to, by the position of the name.
    pub targets: BTreeMap<Span, Target>,
    /// The views written where they are not allowed, by the position of their type.
    pub stored_views: BTreeMap<Span, StoredView>,
    /// In source order.
    pub errors: Vec<Diagnostic>,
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
    let mut resolver = Resolver::new(source, file);
    resolver.file();
    let mut errors = resolver.errors;
    errors.sort_by_key(|error| error.span);
    let targets = resolver.targets;
    Resolved {
        targets,
        stored_views: resolver.stored_views,
        errors,
    }
}

/// The names that can be used in a type without `this`.
#[derive(Default)]
struct Members<'a> {
    fields: HashMap<&'a str, Target>,
    methods: HashMap<&'a str, Target>,
    variants: HashMap<&'a str, Target>,
    /// A supertype is declared in another file, so other names can exist.
    is_partial: bool,
}

struct Resolver<'a> {
    source: &'a str,
    file: &'a File,
    top_level: HashMap<&'a str, Target>,
    types: HashMap<&'a str, &'a DeclKind>,
    /// There is an `import a.b.*`, so other names can exist.
    has_wildcard: bool,
    /// The type being read, if any.
    owner: Option<Members<'a>>,
    /// The parameters of the primary constructor, inside the initializers of a class.
    constructor: HashMap<&'a str, Target>,
    type_params: Vec<&'a Name>,
    /// The locals in scope. They all belong to the same function.
    locals: Vec<&'a Name>,
    /// Where the locals of the innermost scope start.
    scope_start: usize,
    stored_views: BTreeMap<Span, StoredView>,
    targets: BTreeMap<Span, Target>,
    errors: Vec<Diagnostic>,
}

fn decl_name(kind: &DeclKind) -> Option<(&Name, Target)> {
    Some(match kind {
        DeclKind::Class(Class { name, .. })
        | DeclKind::Interface(Interface { name, .. })
        | DeclKind::Enum(Enum { name, .. }) => (name, Target::Type(name.span)),
        DeclKind::Function(function) => (&function.name, Target::Function(function.name.span)),
        DeclKind::Field(field) => (&field.name, Target::Constant(field.name.span)),
        DeclKind::Init(_) => return None,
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
    fn new(source: &'a str, file: &'a File) -> Self {
        Self {
            source,
            file,
            top_level: HashMap::new(),
            types: HashMap::new(),
            has_wildcard: file.imports.iter().any(|import| import.wildcard),
            owner: None,
            constructor: HashMap::new(),
            type_params: Vec::new(),
            locals: Vec::new(),
            scope_start: 0,
            targets: BTreeMap::new(),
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
        let line = LineColumn::new(self.source, first.start).line;
        let message = format!("'{}' is already declared", name.text);
        let help = match is_overload {
            // No code can have this space, so it is a test.
            _ if name.text.contains(' ') => {
                format!("line {line} has the same name; give another one to this test")
            }
            true => format!("line {line} has the same parameter types; an overload needs others"),
            false => format!("first declared on line {line}"),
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

    fn file(&mut self) {
        let file = self.file;
        let imports = file.imports.iter().filter_map(imported_name);
        let declarations = file.declarations.iter().filter_map(|decl| {
            let (name, _) = decl_name(&decl.kind)?;
            Some((name, signature(&decl.kind)))
        });
        for name in imports.clone() {
            self.top_level.insert(&name.text, Target::Import(name.span));
        }
        for decl in file.declarations.iter().rev() {
            if let Some((name, target)) = decl_name(&decl.kind) {
                self.top_level.insert(&name.text, target);
                if matches!(target, Target::Type(_)) {
                    self.types.insert(&name.text, &decl.kind);
                }
            }
        }
        let imports = imports.map(|name| (name, None));
        self.check_overloads(imports.chain(declarations));
        for decl in &file.declarations {
            self.top_level_decl(decl);
        }
    }

    fn top_level_decl(&mut self, decl: &'a Decl) {
        if !matches!(decl.kind, DeclKind::Function(_) | DeclKind::Field(_)) {
            // `This` can be used before the members, which are added later.
            self.owner = Some(Members::default());
        }
        match &decl.kind {
            DeclKind::Class(class) => {
                self.type_params(&class.type_params);
                let params = class.constructor.iter().flatten();
                self.check_unique(params.clone().map(|param| &param.name));
                let constructor: HashMap<_, _> = params
                    .clone()
                    .map(|p| (&p.name.text[..], Target::Field(p.name.span)))
                    .collect();
                // The parameters are read before the object exists.
                for param in params {
                    self.ty(&param.ty);
                    if let Some(default) = &param.default {
                        self.expr(default);
                    }
                    self.locals.push(&param.name);
                }
                for supertype in &class.supertypes {
                    self.ty(&supertype.ty);
                    self.arguments(supertype.args.iter().flatten());
                }
                self.locals.clear();
                self.constructor = constructor;
                self.members(&decl.kind, &class.members);
                self.constructor.clear();
            }
            DeclKind::Interface(interface) => {
                self.type_params(&interface.type_params);
                interface.supertypes.iter().for_each(|ty| self.ty(ty));
                self.members(&decl.kind, &interface.members);
            }
            DeclKind::Enum(item) => {
                self.type_params(&item.type_params);
                item.supertypes.iter().for_each(|ty| self.ty(ty));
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
            DeclKind::Init(_) => {}
        }
        self.type_params.clear();
        self.owner = None;
    }

    fn members(&mut self, owner: &'a DeclKind, members: &'a [Decl]) {
        let mut names = Members::default();
        self.collect_members(owner, None, &mut names, &mut HashSet::new());
        if let Some(any) = PRELUDE.names.get("Any") {
            self.collect_members(any.kind, Some(any.file), &mut names, &mut HashSet::new());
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
        for decl in members {
            match &decl.kind {
                DeclKind::Function(function) => {
                    let constructor = std::mem::take(&mut self.constructor);
                    self.function(function);
                    self.constructor = constructor;
                }
                DeclKind::Field(field) => {
                    self.ty(&field.ty);
                    if let Some(value) = &field.value {
                        self.expr(value);
                    }
                }
                DeclKind::Init(block) => self.block(block),
                DeclKind::Class(_) | DeclKind::Interface(_) | DeclKind::Enum(_) => {}
            }
        }
    }

    /// Adds the names declared by a type, then those of its supertypes. `std_file` is the
    /// file of the type, if it is in the standard library.
    fn collect_members(
        &self,
        kind: &'a DeclKind,
        std_file: Option<usize>,
        names: &mut Members<'a>,
        seen: &mut HashSet<Span>,
    ) {
        let origin = |target: Target| match (std_file, target.declaration()) {
            (Some(file), Some(span)) => Target::Std { file, span },
            _ => target,
        };
        let (name, members, supertypes): (_, _, Vec<&Type>) = match kind {
            DeclKind::Class(c) => (
                &c.name,
                &c.members,
                c.supertypes.iter().map(|s| &s.ty).collect(),
            ),
            DeclKind::Interface(i) => (&i.name, &i.members, i.supertypes.iter().collect()),
            DeclKind::Enum(e) => (&e.name, &e.members, e.supertypes.iter().collect()),
            _ => return,
        };
        if std_file.is_none() && !seen.insert(name.span) {
            return; // a type that inherits from itself: reported by the type checker
        }
        for decl in members {
            match &decl.kind {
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
                for param in class.constructor.iter().flatten() {
                    let target = origin(Target::Field(param.name.span));
                    names.fields.entry(&param.name.text).or_insert(target);
                }
            }
            DeclKind::Enum(item) => {
                for variant in &item.variants {
                    let target = origin(Target::Variant(variant.name.span));
                    names.variants.entry(&variant.name.text).or_insert(target);
                }
            }
            _ => {}
        }
        for ty in supertypes {
            let TypeKind::Named { path, .. } = &ty.kind else {
                continue;
            };
            let [name] = &path[..] else {
                names.is_partial = true;
                continue;
            };
            // The standard library does not see the types of the program.
            let own = self.types.get(&name.text[..]);
            let in_std = PRELUDE.names.get(&name.text[..]);
            if let Some(kind) = own.filter(|_| std_file.is_none()) {
                self.collect_members(kind, None, names, seen);
            } else if self.top_level.contains_key(&name.text[..]) && std_file.is_none() {
                names.is_partial = true;
            } else if let Some(decl) = in_std {
                self.collect_members(decl.kind, Some(decl.file), names, seen);
            } else {
                names.is_partial = true;
            }
        }
    }

    fn function(&mut self, function: &'a Function) {
        let outer = self.type_params.len();
        self.type_params(&function.type_params);
        for param in &function.params {
            self.ty_for(TypeUse::Parameter, &param.ty);
            if let Some(default) = &param.default {
                self.expr(default);
            }
            self.declare(&param.name);
        }
        if let Some(result) = &function.result {
            self.ty_for(TypeUse::Result, result);
        }
        if let Some(error) = &function.throws {
            self.ty(error);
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
    }

    /// Adds a local to the current scope. It can hide a local of an outer scope.
    fn declare(&mut self, name: &'a Name) {
        let scope = &self.locals[self.scope_start..];
        if let Some(first) = scope.iter().find(|local| local.text == name.text) {
            let first = first.span;
            self.already_declared(name, first, false);
        }
        self.locals.push(name);
    }

    // Types

    /// A type where a value is stored.
    fn ty(&mut self, ty: &'a Type) {
        self.ty_for(TypeUse::Value, ty);
    }

    fn ty_for(&mut self, usage: TypeUse, ty: &'a Type) {
        match &ty.kind {
            TypeKind::Named { path, args } => {
                self.type_path(path);
                args.iter().for_each(|arg| self.ty(arg));
            }
            TypeKind::Function { params, result } => {
                let params = params.iter();
                params.for_each(|(_, param)| self.ty_for(TypeUse::Parameter, param));
                self.ty_for(TypeUse::Variable, result);
            }
            TypeKind::Tuple(items) => items.iter().for_each(|item| self.ty(item)),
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

    fn type_path(&mut self, path: &[Name]) {
        let [name] = path else {
            // A full name, such as `std.io.Console`.
            if let Some(name) = path.last() {
                self.targets.insert(name.span, Target::External);
            }
            return;
        };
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
        match self.top_level.get(text) {
            Some(target @ (Target::Type(_) | Target::Import(_))) => return Some(*target),
            Some(_) => return None, // a function or a constant
            None => {}
        }
        if let Some(decl) = PRELUDE.names.get(text).filter(|decl| decl.is_type()) {
            return Some(decl.target());
        }
        self.has_wildcard.then_some(Target::External)
    }
}
