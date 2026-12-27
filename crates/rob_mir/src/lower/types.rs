//! The types of the values, and the order of the constants.

use std::collections::HashSet;

use rob_ast::DeclKind;
use rob_types::Ty;

use super::Builder;
use crate::{Global, Type, TypeInfo, TypeKind, Unsupported};

/// The function that gives the value of a constant or a static field.
pub(super) fn value_function(global: &str) -> String {
    format!("value of {global}")
}

impl Builder<'_> {
    /// Adds the types of the functions written so far, and asks for the methods that the compiler
    /// calls on them without a call in the source.
    pub(super) fn add_types(&mut self) {
        let mut found = Vec::new();
        for function in &self.program.functions {
            found.extend(function.locals.iter().map(|local| local.ty.clone()));
            found.extend(function.throws.iter().cloned().map(Type::Value));
        }
        let globals = self.program.globals.iter();
        found.extend(globals.map(|global| Type::Value(global.ty.clone())));
        for ty in found {
            self.add_type(&ty.owned());
        }
    }

    /// Whether a class of the standard library is made as those of the program.
    fn has_only_fields(&self, ty: &Ty) -> bool {
        ty.is_std(&["HttpRequest", "HttpResponse", "LogLevel"])
            || self.world.implements(ty, "Error")
    }

    fn add_type(&mut self, ty: &Ty) {
        let args = match ty {
            Ty::Prim(_) | Ty::Size(_) | Ty::Param { .. } | Ty::Unknown => return,
            Ty::Option(inner) | Ty::Shared(inner) | Ty::Weak(inner) => return self.add_type(inner),
            Ty::Tuple(items) => return items.iter().for_each(|ty| self.add_type(ty)),
            Ty::Function {
                params,
                result,
                throws,
                ..
            } => {
                params.iter().for_each(|ty| self.add_type(ty));
                self.add_type(result);
                return self.add_type(throws);
            }
            Ty::Named { args, .. } => args,
        };
        if !self.seen.insert(format!("type {ty}")) {
            return;
        }
        args.iter().for_each(|ty| self.add_type(ty));
        let world = self.world;
        let Some((decl, origin)) = world.declared(ty) else {
            return;
        };
        let kind = match &decl.kind {
            DeclKind::Interface(_) => TypeKind::Interface,
            _ if origin.is_some() && !self.has_only_fields(ty) => return,
            DeclKind::Class(_) => TypeKind::Class(world.all_fields(ty)),
            DeclKind::Enum(item) => {
                let variants = item.variants.iter().map(|variant| {
                    let name = &variant.name.text;
                    let types = world.variant(ty, name).into_iter().map(|(_, ty)| ty);
                    (name.clone(), types.collect())
                });
                TypeKind::Enum(variants.collect())
            }
            _ => return,
        };
        match &kind {
            TypeKind::Interface => {}
            TypeKind::Class(fields) => fields.iter().for_each(|(_, ty)| self.add_type(ty)),
            TypeKind::Enum(variants) => {
                let types = variants.iter().flat_map(|(_, types)| types);
                types.for_each(|ty| self.add_type(ty));
            }
        }
        let mut written = Vec::new();
        for (interface, name) in [
            ("Clonable", "clone"),
            ("Equatable", "equals"),
            ("Hashable", "hash"),
            ("Any", "toString"),
            ("Comparable", "compareTo"),
            ("Droppable", "drop"),
        ] {
            if kind == TypeKind::Interface {
                break;
            }
            let Some(method) = world.std_method(interface, name) else {
                continue;
            };
            if let Some((method, this)) = world.implementation(ty, &method) {
                // The copy of a subclass is not an object of its base class.
                let is_right = name != "clone" || this == *ty;
                if method.origin.is_none() && is_right {
                    self.note_objects(ty, &this);
                    written.push((name, self.function(method, Some(&this), &[])));
                }
            }
        }
        self.program.types.push(TypeInfo {
            ty: ty.clone(),
            kind,
            varies: world.can_vary(ty),
            is_plain: world.is_plain(ty),
            written,
        });
    }

    pub(super) fn note_use(&mut self, name: &str) {
        let uses = self.uses.entry(self.current.clone()).or_default();
        uses.push(name.to_owned());
    }

    /// Puts each constant after those that its value needs.
    pub(super) fn sort_globals(&mut self) {
        let globals = std::mem::take(&mut self.program.globals);
        // The compiler calls them without a call in the source, for `==` for example.
        let written = self.program.types.iter().flat_map(|ty| &ty.written);
        let written: Vec<&str> = written.map(|(_, name)| &name[..]).collect();
        let needs: Vec<Needs> = globals
            .iter()
            .map(|global| {
                let function = value_function(&global.name);
                let sure = self.used_by(&function, &[]);
                let possible = self.used_by(&function, &written);
                Needs { sure, possible }
            })
            .collect();
        for (global, needs) in globals.iter().zip(&needs) {
            if needs.sure.contains(&value_function(&global.name)) {
                self.unsupported.push(Unsupported {
                    what: "a constant whose value needs itself".to_owned(),
                    span: self.global_spans[&global.name],
                });
            }
        }
        let mut order = Vec::new();
        for index in 0..globals.len() {
            place(index, &globals, &needs, &mut HashSet::new(), &mut order);
        }
        self.program.globals = order.iter().map(|index| globals[*index].clone()).collect();
    }

    /// All the functions that can run because of this one, and because of `others`.
    fn used_by(&self, function: &str, others: &[&str]) -> HashSet<String> {
        let mut found = HashSet::new();
        let of = |name: &str| self.uses.get(name).cloned().unwrap_or_default();
        let mut todo = of(function);
        todo.extend(others.iter().map(|name| (*name).to_owned()));
        while let Some(name) = todo.pop() {
            if !found.contains(&name) {
                todo.extend(of(&name));
                found.insert(name);
            }
        }
        found
    }
}

/// The functions that the value of a constant runs.
struct Needs {
    sure: HashSet<String>,
    /// With those that depend on the values.
    possible: HashSet<String>,
}

/// Adds a constant to the order, after those that it needs.
fn place(
    index: usize,
    globals: &[Global],
    needs: &[Needs],
    open: &mut HashSet<usize>,
    order: &mut Vec<usize>,
) {
    if order.contains(&index) || !open.insert(index) {
        return;
    }
    let own = value_function(&globals[index].name);
    for other in 0..globals.len() {
        let function = value_function(&globals[other].name);
        let is_sure = needs[index].sure.contains(&function);
        // If both can need each other, only what is sure counts.
        let is_possible =
            needs[index].possible.contains(&function) && !needs[other].possible.contains(&own);
        if other != index && (is_sure || is_possible) {
            place(other, globals, needs, open, order);
        }
    }
    order.push(index);
}
