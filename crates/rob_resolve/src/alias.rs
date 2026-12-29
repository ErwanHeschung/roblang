//! `type Users = Map<String, User>;`: a short name for a type.
//!
//! After name resolution, the tree has the type itself everywhere, so that nothing else has to
//! know these names.

use std::collections::{BTreeMap, HashMap};

use rob_ast::{types_of, Alias, Decl, DeclKind, File, Name, Type, TypeKind};
use rob_diagnostics::Code;
use rob_span::Span;

use crate::overload::signature;
use crate::{Resolver, Target};

type Targets = BTreeMap<Span, Target>;

impl<'a> Resolver<'a> {
    pub(crate) fn alias(&mut self, alias: &'a Alias) {
        self.type_params(&alias.type_params);
        if let Some(bound) = alias.type_params.iter().flat_map(|p| &p.bounds).next() {
            let message = "the type parameters of a short name have no bounds".to_owned();
            self.error(Code::UnknownType, bound.span, message).help =
                Some("they are checked where the name is used".to_owned());
        }
        self.ty(&alias.ty);
    }

    /// The declaration of a short name.
    fn alias_at(&self, name: Span) -> Option<&'a Alias> {
        match self.declarations.get(&name)? {
            DeclKind::Alias(alias) => Some(alias),
            _ => None,
        }
    }

    pub(crate) fn alias_args(&mut self, name: &Name, args: &[Type]) {
        let Some(Target::Alias(span)) = self.targets.get(&name.span) else {
            return;
        };
        let expected = self.alias_at(*span).map_or(0, |it| it.type_params.len());
        if expected != args.len() {
            let plural = if expected == 1 { "" } else { "s" };
            let (name, found, at) = (&name.text, args.len(), name.span);
            let message = format!("'{name}' has {expected} type parameter{plural}, found {found}");
            self.error(Code::WrongArguments, at, message);
        }
    }

    /// Refuses a short name where only the name of a class, an interface or an enum is possible.
    pub(crate) fn not_an_alias(&mut self, span: Span) {
        let Some(Target::Alias(name)) = self.targets.get(&span) else {
            return;
        };
        let Some(alias) = self.alias_at(*name) else {
            return;
        };
        let text = &self.source[name.start..name.end];
        let ty = &self.source[alias.ty.span.start..alias.ty.span.end];
        let message = format!("'{text}' is a short name, which can only be used as a type");
        self.error(Code::UnknownType, span, message).help =
            Some(format!("it stands for '{ty}': write the name of the type"));
    }

    /// Refuses the short names that lead to themselves.
    pub(crate) fn alias_loops(&mut self) {
        let mut uses: HashMap<Span, Vec<Span>> = HashMap::new();
        let mut names = Vec::new();
        for decl in self.files.iter().flat_map(|file| &file.declarations) {
            if let DeclKind::Alias(alias) = &decl.kind {
                let mut found = Vec::new();
                used_aliases(&mut alias.ty.clone(), &self.targets, &mut found);
                uses.insert(alias.name.span, found);
                names.push(&alias.name);
            }
        }
        for name in names {
            let mut seen = Vec::new();
            let mut next = uses[&name.span].clone();
            while let Some(span) = next.pop() {
                if !seen.contains(&span) {
                    seen.push(span);
                    next.extend(&uses[&span]);
                }
            }
            if seen.contains(&name.span) {
                let message = format!("'{}' is a short name for itself", name.text);
                self.error(Code::UnknownType, name.span, message).help =
                    Some("a type that contains itself is a class or an enum".to_owned());
            }
        }
    }
}

fn used_aliases(ty: &mut Type, targets: &Targets, found: &mut Vec<Span>) {
    found.extend(alias_of(ty, targets));
    ty.inner_types(&mut |inner| used_aliases(inner, targets, found));
}

fn alias_of(ty: &Type, targets: &Targets) -> Option<Span> {
    let TypeKind::Named { path, .. } = &ty.kind else {
        return None;
    };
    match targets.get(&path.last()?.span) {
        Some(Target::Alias(span)) => Some(*span),
        _ => None,
    }
}

/// Writes the types instead of their short names. There are no errors, so no loops.
pub(crate) fn expand(file: &mut File, targets: &Targets) {
    let decls = file.declarations.iter();
    let aliases: HashMap<Span, Alias> = decls
        .filter_map(|decl| match &decl.kind {
            DeclKind::Alias(alias) => Some((alias.name.span, alias.clone())),
            _ => None,
        })
        .collect();
    if aliases.is_empty() {
        return;
    }
    for decl in &mut file.declarations {
        types_of(decl, &mut |ty| expand_type(ty, &aliases, targets));
    }
}

fn expand_type(ty: &mut Type, aliases: &HashMap<Span, Alias>, targets: &Targets) {
    ty.inner_types(&mut |inner| expand_type(inner, aliases, targets));
    let Some(alias) = alias_of(ty, targets).and_then(|span| aliases.get(&span)) else {
        return;
    };
    let TypeKind::Named { args, .. } = &ty.kind else {
        return;
    };
    let mut whole = alias.ty.clone();
    expand_type(&mut whole, aliases, targets);
    let params = alias.type_params.iter().map(|param| param.name.span);
    let args: HashMap<Span, &Type> = params.zip(args).collect();
    fill(&mut whole, ty.span, &args, targets);
    *ty = whole;
}

/// Gives the type parameters their types. An error is reported at `span`, where the short name
/// is used.
fn fill(ty: &mut Type, span: Span, args: &HashMap<Span, &Type>, targets: &Targets) {
    if let TypeKind::Named { path, .. } = &ty.kind {
        let target = path.last().and_then(|name| targets.get(&name.span));
        if let Some(Target::TypeParam(param)) = target {
            if let Some(arg) = args.get(param) {
                *ty = (*arg).clone();
                return;
            }
        }
    }
    ty.span = span;
    ty.inner_types(&mut |inner| fill(inner, span, args, targets));
}

/// The functions that had different parameters only because of a short name, each with the first
/// one that has the same.
pub(crate) fn same_functions(file: &File) -> Vec<(&Name, Span)> {
    let mut found = Vec::new();
    same_in(&file.declarations, &mut found);
    for decl in &file.declarations {
        match &decl.kind {
            DeclKind::Class(item) => same_in(&item.members, &mut found),
            DeclKind::Interface(item) => same_in(&item.members, &mut found),
            DeclKind::Enum(item) => same_in(&item.members, &mut found),
            _ => {}
        }
    }
    found.sort_by_key(|(name, _)| name.span.start);
    found
}

fn same_in<'a>(decls: &'a [Decl], found: &mut Vec<(&'a Name, Span)>) {
    let mut seen: HashMap<(bool, &str), Vec<_>> = HashMap::new();
    for decl in decls {
        let (is_constructor, function) = match &decl.kind {
            DeclKind::Function(function) => (false, function),
            DeclKind::Constructor(function) => (true, function),
            _ => continue,
        };
        let signature = signature(&decl.kind);
        let others = seen
            .entry((is_constructor, &function.name.text))
            .or_default();
        if let Some((first, _)) = others.iter().find(|(_, other)| *other == signature) {
            found.push((&function.name, *first));
        }
        others.push((function.name.span, signature));
    }
}
