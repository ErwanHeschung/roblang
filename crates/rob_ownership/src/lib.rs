//! Ownership checking.
//!
//! `docs/memory-model.md` § 2 and ADR 0002 describe the rules. This stage follows the values that
//! are moved, who can change a value, and the values that one call uses at the same time, and how long
//! each `view` lasts inside a function. Then it finds where each value is destroyed.
//!
//! Each function becomes a [`graph::Graph`], and the moves are followed on each of its paths.

mod cells;
mod drops;
mod fixes;
mod graph;
mod lower;
mod reach;
mod report;
mod views;

use std::collections::{HashMap, HashSet};

use rob_ast::{
    Class, Decl, DeclKind, Expr, File, Function, Mode, ModifierKind, Supertype, Type, TypeKind,
};
use rob_diagnostics::Diagnostic;
use rob_resolve::Resolved;
use rob_span::Span;
use rob_types::{Checked, Ty};

pub use drops::{Drop, Drops, Exit, Missing, Owned, Step};
use fixes::Syntax;
use graph::{Place, Root};
use lower::{Lowering, Result};
use report::{Owner, Refusal};

/// What this stage knows about a file.
#[derive(Debug, Default)]
pub struct Ownership {
    /// Empty if there are errors.
    pub drops: Drops,
    pub errors: Vec<Diagnostic>,
}

/// Checks a file whose types are valid, and finds where its values end.
pub fn check(source: &str, file: &File, resolved: &Resolved, checked: &Checked) -> Ownership {
    let mut checker = Checker {
        source,
        resolved,
        checked,
        statics: static_fields(file),
        owners: HashMap::new(),
        refusals: HashMap::new(),
        lambda_params: HashSet::new(),
        is_in_init: false,
        can_give: Vec::new(),
        forbidden: Vec::new(),
        class: None,
        function: None,
        is_inherited: false,
        syntax: Syntax::new(file),
        drops: Drops::new(),
        errors: Vec::new(),
    };
    for (span, place) in &resolved.stored_views {
        checker.stored_view(*place, *span);
    }
    for decl in &file.declarations {
        checker.declaration(decl);
    }
    cells::check(&mut checker, file);
    let mut errors = checker.errors;
    // The code of a `finally` is read twice.
    errors.sort_by_key(|error| (error.span, error.code.as_str()));
    errors.dedup_by_key(|error| (error.span, error.code));
    let drops = match errors.is_empty() {
        true => checker.drops,
        false => Drops::new(),
    };
    Ownership { drops, errors }
}

struct Checker<'a> {
    source: &'a str,
    resolved: &'a Resolved,
    checked: &'a Checked,
    /// The names of the static fields.
    statics: HashSet<Span>,
    /// Who owns the value of each variable.
    owners: HashMap<Root, Owner>,
    /// Why the value of a variable cannot change in place. Nothing for those that can.
    refusals: HashMap<Root, Refusal>,
    /// The type of a lambda is known before it, so its parameters cannot become `mut` or `move`.
    lambda_params: HashSet<Span>,
    is_in_init: bool,
    /// The parameters of a constructor that `move` can give to the base class.
    can_give: Vec<Span>,
    /// What the signature of the function does not allow it to lend.
    forbidden: Vec<Root>,
    /// The class whose members are read.
    class: Option<Span>,
    /// The function that is read.
    function: Option<&'a Function>,
    /// Another method has the same signature, so its markers must stay the same.
    is_inherited: bool,
    syntax: Syntax,
    drops: Drops,
    errors: Vec<Diagnostic>,
}

fn has_modifier(decl: &Decl, kind: ModifierKind) -> bool {
    decl.modifiers.iter().any(|modifier| modifier.kind == kind)
}

fn members(decl: &Decl) -> &[Decl] {
    match &decl.kind {
        DeclKind::Class(item) => &item.members,
        DeclKind::Interface(item) => &item.members,
        DeclKind::Enum(item) => &item.members,
        _ => &[],
    }
}

fn static_fields(file: &File) -> HashSet<Span> {
    let members = file.declarations.iter().flat_map(members);
    let statics = members.filter(|member| has_modifier(member, ModifierKind::Static));
    let names = statics.filter_map(|member| match &member.kind {
        DeclKind::Field(field) => Some(field.name.span),
        _ => None,
    });
    names.collect()
}

impl<'a> Checker<'a> {
    /// Whether the value at this position is copied, without any handle.
    fn is_plain(&self, span: Span) -> bool {
        let has_handle = self.checked.types.get(&span).is_some_and(Ty::has_handle);
        self.checked.copied.contains(&span) && !has_handle
    }

    fn declaration(&mut self, decl: &'a Decl) {
        if let DeclKind::Class(class) = &decl.kind {
            for param in class.constructor.iter().flatten() {
                self.value(param.default.as_ref(), &param.ty);
            }
            class
                .supertypes
                .iter()
                .for_each(|ty| self.supertype(class, ty));
        }
        match &decl.kind {
            DeclKind::Function(_) | DeclKind::Field(_) => self.member(decl, false),
            _ => {
                self.class = match &decl.kind {
                    DeclKind::Class(class) => Some(class.name.span),
                    _ => None,
                };
                let is_interface = matches!(decl.kind, DeclKind::Interface(_));
                for member in members(decl) {
                    self.member(member, is_interface);
                }
                self.init_blocks(members(decl));
            }
        }
    }

    fn member(&mut self, decl: &'a Decl, is_interface: bool) {
        let kinds = [ModifierKind::Open, ModifierKind::Override];
        self.is_inherited = is_interface || kinds.iter().any(|kind| has_modifier(decl, *kind));
        match &decl.kind {
            DeclKind::Function(function) => self.function(function),
            DeclKind::Field(field) => self.value(field.value.as_ref(), &field.ty),
            _ => {}
        }
    }

    fn init_blocks(&mut self, members: &'a [Decl]) {
        let fields = members.iter().filter_map(|member| match &member.kind {
            DeclKind::Field(field) if field.value.is_none() => Some(&field.name.text),
            _ => None,
        });
        let fields: Vec<&String> = fields.collect();
        let blocks = members.iter().filter_map(|member| match &member.kind {
            DeclKind::Init(block) => Some(block),
            _ => None,
        });
        for (index, block) in blocks.enumerate() {
            // A field can be taken, if it receives another value.
            self.owners.insert(Root::This, Owner::Caller);
            self.refusals.remove(&Root::This);
            self.is_in_init = true;
            self.function = None;
            let mut lowering = Lowering::new(self, Result::Ignored, false);
            lowering.owe(Root::This);
            for field in &fields {
                lowering.unset(Place::new(Root::This).field(*field), index == 0);
            }
            lowering.body(block);
            lowering.finish(Some(block.span));
            self.is_in_init = false;
        }
    }

    fn function(&mut self, function: &'a Function) {
        self.function = Some(function);
        self.view_sources(function);
        let Some(body) = &function.body else {
            return;
        };
        let this = match function.receiver {
            Mode::Read => Owner::Object,
            Mode::Mut => Owner::Caller,
            Mode::Move => Owner::Function,
        };
        self.owners.insert(Root::This, this);
        match function.receiver {
            Mode::Read => self.refusals.insert(Root::This, Refusal::Method),
            Mode::Mut | Mode::Move => self.refusals.remove(&Root::This),
        };
        let result = match &function.result {
            None => Result::Ignored,
            Some(ty) if ty.is_view() => match ty.view_parts() {
                Some((true, _)) => Result::LentToChange,
                _ => Result::Lent,
            },
            Some(ty) if is_unit(&ty.kind) => Result::Ignored,
            Some(_) => Result::Given,
        };
        let mut lowering =
            Lowering::new(self, result, function.throws.is_some() || function.is_test);
        if function.receiver == Mode::Mut {
            lowering.owe(Root::This);
        }
        for param in &function.params {
            if let Some(default) = &param.default {
                match param.mode {
                    Mode::Move => lowering.keep(default),
                    _ => lowering.read(default),
                }
            }
            lowering.param(param.name.span, param.mode);
        }
        match function.yields {
            true => lowering.generator(body),
            false => lowering.body(body),
        }
        lowering.finish(Some(body.span));
    }

    /// Checks the sources of the view in a signature.
    fn view_sources(&mut self, function: &'a Function) {
        self.forbidden.clear();
        let view = function.result.as_ref().and_then(Type::view_parts);
        let lenders = self.checked.lenders.get(&function.name.span);
        let (Some((_, names)), Some(lenders)) = (view, lenders) else {
            return;
        };
        for name in names {
            let mut params = function.params.iter();
            let param = params.find(|param| param.name.text == name.text);
            let mode = param.map_or(function.receiver, |param| param.mode);
            if mode == Mode::Move {
                self.moved_source(name.span);
            }
        }
        if names.is_empty() && lenders.params.len() > 1 {
            let names = lenders.params.iter();
            let names = names.map(|i| &function.params[*i].name.text[..]).collect();
            return self.missing_source(names, function.result.as_ref());
        }
        if !lenders.this && function.receiver != Mode::Move {
            self.forbidden.push(Root::This);
        }
        for (i, param) in function.params.iter().enumerate() {
            if param.mode != Mode::Move && !lenders.params.contains(&i) {
                self.forbidden.push(Root::Local(param.name.span));
            }
        }
    }

    /// The first value of a field, of a constant or of a parameter.
    fn value(&mut self, value: Option<&'a Expr>, ty: &Type) {
        if let Some(value) = value {
            self.owners.insert(Root::This, Owner::Object);
            self.refusals.insert(Root::This, Refusal::Method);
            self.function = None;
            let mut lowering = Lowering::new(self, Result::Ignored, false);
            match ty.is_view() {
                true => lowering.read(value),
                false => lowering.keep(value),
            }
            lowering.finish(None);
        }
    }

    /// `: Base(args)`
    fn supertype(&mut self, class: &'a Class, supertype: &'a Supertype) {
        if let Some(args) = &supertype.args {
            let params = class.constructor.iter().flatten();
            let params = params.filter(|param| class.can_give(param));
            self.can_give = params.map(|param| param.name.span).collect();
            self.owners.insert(Root::This, Owner::Object);
            self.refusals.insert(Root::This, Refusal::Method);
            self.function = None;
            let mut lowering = Lowering::new(self, Result::Ignored, false);
            let given = class.given_params();
            for param in class.constructor.iter().flatten() {
                if given.contains(&&param.name.text[..]) {
                    lowering.param(param.name.span, Mode::Move);
                }
            }
            // The parameter that is given is not a field.
            lowering.moves_are_chosen(args);
            lowering.args(supertype.ty.span, args);
            lowering.finish(Some(supertype.ty.span));
        }
    }
}

fn is_unit(ty: &TypeKind) -> bool {
    matches!(ty, TypeKind::Named { path, .. } if path.last().is_some_and(|name| name.text == "Unit"))
}
