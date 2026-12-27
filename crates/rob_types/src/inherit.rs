//! Interfaces, base classes and redefined methods.

use rob_ast::{Decl, DeclKind, Function, Mode, Modifier, ModifierKind, Type};
use rob_diagnostics::{Code, Edit, Fix};
use rob_resolve::Target;
use rob_span::Span;

use crate::call::Signature;
use crate::generic::std_interface;
use crate::member::{has_modifier, substitute, type_decl};
use crate::relation::{same, Upcast};
use crate::ty::mode_text;
use crate::{name_span, Checker, Origin, Ty};

/// Methods that the compiler writes, from the fields, when a type does not.
const GENERATED: [&str; 4] = ["clone", "equals", "hash", "toString"];

/// The interfaces that need something from every field, and the method that the program can write
/// instead. The ones that include another come first, for a better message.
const FROM_FIELDS: [(&str, Option<&str>); 4] = [
    ("Copy", None),
    ("Hashable", Some("hash")),
    ("Clonable", Some("clone")),
    ("Equatable", Some("equals")),
];

/// A method, as seen from the type that inherits or declares it.
struct Method<'d> {
    function: &'d Function,
    signature: Signature,
    throws: Option<Ty>,
    owner: Target,
    owner_name: &'d str,
    is_from_class: bool,
    /// A class that extends its owner can redefine it.
    is_open: bool,
    has_body: bool,
}

fn type_name(kind: &DeclKind) -> &str {
    match kind {
        DeclKind::Class(item) => &item.name.text,
        DeclKind::Interface(item) => &item.name.text,
        DeclKind::Enum(item) => &item.name.text,
        _ => "",
    }
}

impl<'a> Checker<'a> {
    /// Checks what a type inherits, and what it redefines.
    pub(crate) fn inheritance(&mut self, decl: &'a Decl) {
        let (Some(item), Some(this)) = (type_decl(&decl.kind), self.this.clone()) else {
            return;
        };
        let Some(name) = name_span(&decl.kind) else {
            return;
        };
        let errors = self.errors.len();
        self.supertypes(decl, &item.supertypes, &this);
        let is_valid = self.errors.len() == errors;

        let mut inherited = Vec::new();
        let mut is_partial = false;
        let mut declared = 0;
        if let Some((target, args)) = self.nominal(&this) {
            let mut seen = vec![target];
            for ty in &item.supertypes {
                let ty = substitute(&self.lower(ty, None), item.type_params, None, &args);
                self.inherited(&ty, &this, &mut inherited, &mut seen, &mut is_partial);
            }
            // Every type has the methods of `Any`, without writing it.
            declared = inherited.len();
            let any = std_interface("Any").filter(|_| type_name(&decl.kind) != "Any");
            if let Some(any) = any {
                self.inherited(&any, &this, &mut inherited, &mut seen, &mut is_partial);
            }
        }

        let mut own = Vec::new();
        for member in item.members {
            let DeclKind::Function(function) = &member.kind else {
                continue;
            };
            self.body_matches_modifiers(decl, member, function);
            if has_modifier(&member.modifiers, ModifierKind::Static) {
                continue;
            }
            let method = self.method(member, function, decl, None, &this, &|ty| ty);
            self.redefinition(member, &method, &inherited, is_partial);
            own.push(method);
        }
        inherited.truncate(declared);

        let is_abstract = has_modifier(&decl.modifiers, ModifierKind::Abstract);
        let is_interface = matches!(decl.kind, DeclKind::Interface(_));
        if is_valid && !is_abstract && !is_interface && !is_partial {
            self.missing_methods(name, &this, &own, &inherited);
        }
        if is_valid && !is_interface && self.declares(&this, "Droppable") {
            self.droppable.insert(name);
            self.check_droppable(decl, &item.supertypes, &this);
        }
        if is_valid && !is_interface {
            // An overload with other parameters does not replace the generated method.
            let is_generated = |method: &&Method| {
                method.function.body.is_none()
                    && GENERATED.contains(&&method.function.name.text[..])
            };
            let generated: Vec<_> = inherited.iter().filter(is_generated).collect();
            let replaces = |method: &&Method| {
                let is_it = |other: &&Method| {
                    other.function.name.text == method.function.name.text
                        && other.signature.has_same_params(&method.signature)
                };
                method.function.body.is_some() && generated.iter().any(is_it)
            };
            let written = own.iter().chain(&inherited).filter(replaces);
            let written = written.map(|method| method.function.name.text.as_str());
            let written: Vec<_> = written.collect();
            let errors = self.errors.len();
            self.fields_allow(decl, &this, &written);
            // The `hash` of the compiler reads every field, but this `equals` can ignore some.
            let has = |name| written.contains(&name);
            let is_partial = has("equals") && !has("hash");
            if is_partial && self.errors.len() == errors && self.declares(&this, "Hashable") {
                let message = format!("'{this}' writes 'equals' but not 'hash'");
                let error = self.error(Code::MissingHash, name, message);
                let help = "two equal objects need the same hash: add 'fun hash(): Long'";
                error.help = Some(help.to_owned());
            }
        }
    }

    /// `drop` runs once for each object, and needs all of its fields.
    fn check_droppable(&mut self, decl: &'a Decl, supertypes: &[&'a Type], this: &Ty) {
        let item = type_decl(&decl.kind);
        let members = item.map_or(&[][..], |item| item.members);
        let functions = members.iter().filter_map(|member| match &member.kind {
            DeclKind::Function(function) => Some((member, function)),
            _ => None,
        });
        let own = |name| {
            let mut functions = functions.clone();
            functions.find(|(_, f)| f.name.text == name && f.params.is_empty())
        };
        let name = name_span(&decl.kind).unwrap_or(decl.span);
        if let Some((member, function)) = own("drop") {
            if has_modifier(&member.modifiers, ModifierKind::Open) {
                let message = "'drop' cannot be 'open': an object has only one";
                let error = self.error(Code::WrongDrop, function.name.span, message);
                error.help = Some("put what a subclass must close in one of its fields".to_owned());
            }
        }
        if !matches!(decl.kind, DeclKind::Class(_)) {
            let message = format!("'{this}' cannot be 'Droppable': only a class can");
            let error = self.error(Code::WrongDrop, name, message);
            error.help = Some("put a 'Droppable' class in its variants".to_owned());
            return;
        }
        if self.declares(this, "Copy") {
            let message = format!("'{this}' cannot be 'Copy' and 'Droppable'");
            let error = self.error(Code::WrongDrop, name, message);
            error.help = Some("each copy would run 'drop' again: remove 'Copy'".to_owned());
            return;
        }
        if self.declares(this, "Clonable") && own("clone").is_none() {
            let message = format!("'{this}' is 'Droppable', so it must write 'clone' itself");
            let error = self.error(Code::WrongDrop, name, message);
            let help = "a copy of the fields would close the same thing twice: add 'clone', or \
                        remove 'Clonable'";
            error.help = Some(help.to_owned());
        }
        for ty in supertypes {
            let base = self.lower(ty, None);
            let found = self.nominal(&base);
            let found = found.and_then(|(target, _)| self.declared_at(target));
            let is_class = found.is_some_and(|(d, _)| matches!(d.kind, DeclKind::Class(_)));
            if is_class && !self.declares(&base, "Droppable") {
                // The fields of a `Base` can be given away one by one.
                let message = format!("'{this}' cannot be 'Droppable': its base '{base}' is not");
                let error = self.error(Code::WrongDrop, ty.span, message);
                let help = "put what it must close in a field, whose class is 'Droppable'";
                error.help = Some(help.to_owned());
            }
        }
    }

    fn supertypes(&mut self, decl: &'a Decl, supertypes: &[&'a Type], this: &Ty) {
        let is_class = matches!(decl.kind, DeclKind::Class(_));
        let mut base: Option<String> = None;
        for ty in supertypes {
            let supertype = self.lower(ty, None);
            let Some((target, _)) = self.nominal(&supertype) else {
                if supertype != Ty::Unknown {
                    let message = format!("a type cannot inherit from '{supertype}'");
                    self.error(Code::InvalidSupertype, ty.span, message);
                }
                continue;
            };
            let is_this = self.nominal(this).is_some_and(|(this, _)| this == target);
            if is_this || self.ancestors(target).contains(&target) {
                let message = format!("'{supertype}' inherits from itself");
                self.error(Code::InvalidSupertype, ty.span, message);
                continue;
            }
            let Some((found, origin)) = self.declared_at(target) else {
                continue;
            };
            match &found.kind {
                DeclKind::Interface(_) if supertype.is_std(&["Sendable", "Primitive"]) => {
                    let message = format!("the compiler finds which types are '{supertype}'");
                    let error = self.error(Code::InvalidSupertype, ty.span, message);
                    error.help = Some("there is nothing to declare: remove it".to_owned());
                }
                DeclKind::Interface(_) => {
                    let copy = std_interface("Copy");
                    let is_copy = copy.is_some_and(|copy| self.is_assignable(&supertype, &copy));
                    if is_copy && is_class && is_extensible(decl) {
                        let message = "an object that can have several classes cannot be 'Copy'";
                        self.error(Code::InvalidSupertype, ty.span, message);
                    }
                }
                DeclKind::Class(_) if is_class => {
                    let is_open = is_extensible(found);
                    if let Some(base) = &base {
                        let message = format!("a class has one base class, here '{base}'");
                        self.error(Code::InvalidSupertype, ty.span, message);
                    } else if !is_open {
                        let message = format!("'{supertype}' is not an open class");
                        let error = self.error(Code::InvalidSupertype, ty.span, message);
                        if origin.is_none() {
                            let name = type_name(&found.kind);
                            error.help = Some(format!("declare it 'open class {name}'"));
                        }
                    } else if self.has_base_class(found, origin) {
                        let message = format!("'{supertype}' already has a base class");
                        let error = self.error(Code::InvalidSupertype, ty.span, message);
                        let help = "inheritance is limited to one level; use an interface";
                        error.help = Some(help.to_owned());
                    }
                    base = Some(supertype.to_string());
                }
                _ => {
                    let message = format!("'{supertype}' is not an interface");
                    self.error(Code::InvalidSupertype, ty.span, message);
                }
            }
        }
    }

    fn has_base_class(&self, decl: &Decl, origin: Origin) -> bool {
        let supertypes = type_decl(&decl.kind).map_or(Vec::new(), |decl| decl.supertypes);
        supertypes.into_iter().any(|ty| {
            let nominal = self.nominal(&self.lower(ty, origin));
            let decl = nominal.and_then(|(target, _)| self.declared_at(target));
            matches!(decl, Some((decl, _)) if matches!(decl.kind, DeclKind::Class(_)))
        })
    }

    /// The types that `start` inherits from, directly or not. `start` is there too if it inherits
    /// from itself.
    pub(crate) fn ancestors(&self, start: Target) -> Vec<Target> {
        let mut todo = vec![start];
        let mut seen = Vec::new();
        while let Some(target) = todo.pop() {
            let Some((decl, origin)) = self.declared_at(target) else {
                continue;
            };
            let supertypes = type_decl(&decl.kind).map_or(Vec::new(), |decl| decl.supertypes);
            for ty in supertypes {
                if let Some((next, _)) = self.nominal(&self.lower(ty, origin)) {
                    if !seen.contains(&next) {
                        seen.push(next);
                        todo.push(next);
                    }
                }
            }
        }
        seen
    }

    /// Adds the instance methods of `ty` and of its supertypes.
    fn inherited(
        &self,
        ty: &Ty,
        this: &Ty,
        methods: &mut Vec<Method<'a>>,
        seen: &mut Vec<Target>,
        is_partial: &mut bool,
    ) {
        let Some((target, args)) = self.nominal(ty) else {
            *is_partial = true;
            return;
        };
        if seen.contains(&target) {
            return;
        }
        seen.push(target);
        let found = self.declared_at(target);
        let Some((decl, item, origin)) = found.and_then(|(d, o)| Some((d, type_decl(&d.kind)?, o)))
        else {
            *is_partial = true;
            return;
        };
        let concrete = |ty: Ty| substitute(&ty, item.type_params, origin, &args);
        for member in item.members {
            if let DeclKind::Function(function) = &member.kind {
                let is_hidden = has_modifier(&member.modifiers, ModifierKind::Private)
                    || has_modifier(&member.modifiers, ModifierKind::Static);
                if !is_hidden {
                    methods.push(self.method(member, function, decl, origin, this, &concrete));
                }
            }
        }
        for supertype in item.supertypes {
            let supertype = concrete(self.lower(supertype, origin));
            self.inherited(&supertype, this, methods, seen, is_partial);
        }
    }

    fn method<'d>(
        &self,
        member: &Decl,
        function: &'d Function,
        owner: &'d Decl,
        origin: Origin,
        this: &Ty,
        concrete: &impl Fn(Ty) -> Ty,
    ) -> Method<'d> {
        let concrete =
            |ty: Ty| concrete(ty).replace(&|decl| (decl == Target::SelfType).then(|| this.clone()));
        let mut signature = self.signature(function, origin);
        signature.map(&concrete);
        signature.erase_generics();
        let owner_name = type_name(&owner.kind);
        let is_from_class = matches!(owner.kind, DeclKind::Class(_));
        let is_generated = origin.is_some() && GENERATED.contains(&&function.name.text[..]);
        // Its missing body is reported on the class itself.
        let is_concrete = is_from_class && !has_modifier(&member.modifiers, ModifierKind::Abstract);
        let span = name_span(&owner.kind).unwrap_or(owner.span);
        let throws = function.throws.as_ref();
        Method {
            function,
            signature,
            throws: throws.map(|ty| concrete(self.lower_signature(ty, origin))),
            owner: match origin {
                Some(file) => Target::Std { file, span },
                None => Target::Type(span),
            },
            owner_name,
            is_from_class,
            is_open: !is_from_class || is_overridable(member),
            has_body: function.body.is_some() || is_generated || is_concrete,
        }
    }

    // Redefinitions

    /// A method has a body, unless it is abstract.
    fn body_matches_modifiers(&mut self, owner: &Decl, member: &Decl, function: &Function) {
        let is_abstract = has_modifier(&member.modifiers, ModifierKind::Abstract);
        let is_interface = matches!(owner.kind, DeclKind::Interface(_));
        let name = &function.name;
        if is_abstract && function.body.is_some() {
            let message = format!("'{}' is abstract, so it cannot have a body", name.text);
            self.error(Code::InvalidBody, name.span, message);
        } else if is_abstract && !is_interface {
            if !has_modifier(&owner.modifiers, ModifierKind::Abstract) {
                let message = format!("'{}' is abstract, but its class is not", name.text);
                let error = self.error(Code::InvalidBody, name.span, message);
                error.help = Some(format!(
                    "declare 'abstract class {}'",
                    type_name(&owner.kind)
                ));
            }
        } else if function.body.is_none()
            && !is_interface
            && !has_modifier(&member.modifiers, ModifierKind::Native)
        {
            self.no_body(function);
        }
    }

    pub(crate) fn no_body(&mut self, function: &Function) {
        let message = format!("'{}' has no body", function.name.text);
        self.error(Code::InvalidBody, function.name.span, message);
    }

    /// Checks a method against those it redefines.
    fn redefinition(
        &mut self,
        member: &Decl,
        method: &Method,
        inherited: &[Method],
        is_partial: bool,
    ) {
        let name = &method.function.name;
        let same_name = inherited
            .iter()
            .filter(|other| other.function.name.text == name.text);
        let redefined: Vec<_> = same_name
            .clone()
            .filter(|other| other.signature.has_same_params(&method.signature))
            .collect();
        let mut modifiers = member.modifiers.iter();
        let marker = modifiers.find(|modifier| modifier.kind == ModifierKind::Override);
        if let (Some(marker), true, false) = (marker, redefined.is_empty(), is_partial) {
            let message = format!("'{}' redefines nothing", name.text);
            let expected: Vec<String> = same_name.map(show).collect();
            let error = self.error(Code::InvalidOverride, marker.span, message);
            if !expected.is_empty() {
                error.help = Some(format!("it is declared '{}'", expected.join("' or '")));
            }
        }
        for other in redefined {
            if other.is_from_class && !other.is_open {
                let message = format!("'{}' is not open in '{}'", name.text, other.owner_name);
                let error = self.error(Code::InvalidOverride, name.span, message);
                error.help = Some(format!("declare it 'open fun {}' there", name.text));
            } else if marker.is_none() {
                let message = format!(
                    "'{}' redefines a method of '{}'",
                    name.text, other.owner_name
                );
                // As in `private static override open`.
                let is_before =
                    |m: &&Modifier| matches!(m.kind, ModifierKind::Private | ModifierKind::Static);
                let edit = match member.modifiers.iter().rfind(is_before) {
                    Some(last) => Edit::insert(last.span.end, " override"),
                    None => Edit::insert(member.span.start, "override "),
                };
                let fix = Fix::safe("add 'override'", vec![edit]);
                self.error(Code::InvalidOverride, name.span, message).fixes = vec![fix];
            } else if let Some(reason) = self.incompatibility(member, method, other) {
                let message = format!(
                    "'{}' does not match the one of '{}': {reason}",
                    name.text, other.owner_name
                );
                let error = self.error(Code::InvalidOverride, name.span, message);
                error.help = Some(format!("it is declared '{}'", show(other)));
            } else {
                continue;
            }
            return; // one error is enough
        }
    }

    /// Why `method` cannot be used where `other` is expected.
    fn incompatibility(&self, member: &Decl, method: &Method, other: &Method) -> Option<String> {
        let (own, base) = (method.function, other.function);
        if has_modifier(&member.modifiers, ModifierKind::Private) {
            return Some("it cannot be private".to_owned());
        }
        if own.is_async != base.is_async {
            return Some("only one is 'async'".to_owned());
        }
        if own.yields != base.yields {
            let which = if own.yields {
                "this one"
            } else {
                "the other one"
            };
            return Some(format!("only {which} yields its values"));
        }
        if own.receiver != base.receiver {
            return Some("they do not have the same effect on 'this'".to_owned());
        }
        let modes = |f: &Function| f.params.iter().map(|p| p.mode).collect::<Vec<_>>();
        if modes(own) != modes(base) {
            return Some("the 'mut' and 'move' parameters are different".to_owned());
        }
        let (found, expected) = (&method.signature.result, &other.signature.result);
        if !self.is_assignable(found, expected) {
            let verb = if own.yields { "yields" } else { "returns" };
            return Some(format!("it {verb} '{found}' instead of '{expected}'"));
        }
        if own.yields && !same(found, expected) {
            return Some(format!("it yields '{found}' instead of '{expected}'"));
        }
        // There is no difference for a value that is copied.
        if own.yields && self.is_plain(found) && !method.signature.lends_changes {
            return None;
        }
        if method.signature.lends != other.signature.lends {
            let verb = if own.yields { "yields" } else { "returns" };
            return Some(format!("only one {verb} a 'view'"));
        }
        if other.signature.lends_changes && !method.signature.lends_changes {
            return Some("it does not return a 'mut view'".to_owned());
        }
        let (own_lenders, lenders) = (
            method.signature.lenders(true),
            other.signature.lenders(true),
        );
        if own_lenders.this && !lenders.this {
            return Some("it can lend 'this'".to_owned());
        }
        let mut params = own_lenders.params.iter();
        if let Some(index) = params.find(|index| !lenders.params.contains(index)) {
            let name = &method.signature.params[*index].name;
            return Some(format!("it can lend '{name}'"));
        }
        match (&method.throws, &other.throws) {
            (Some(found), None) => Some(format!("it cannot throw '{found}'")),
            (Some(found), Some(expected)) if !self.is_assignable(found, expected) => {
                Some(format!("it throws '{found}' instead of '{expected}'"))
            }
            _ => None,
        }
    }

    /// Reports the methods that a type must still write.
    fn missing_methods(&mut self, name: Span, this: &Ty, own: &[Method], inherited: &[Method]) {
        let mut done: Vec<&Method> = Vec::new();
        for method in inherited {
            let text = &method.function.name.text;
            let is_same = |other: &&Method| {
                other.function.name.text == *text
                    && other.signature.has_same_params(&method.signature)
            };
            if own.iter().any(|other| is_same(&other)) || done.iter().any(is_same) {
                continue;
            }
            done.push(method);
            let bodies: Vec<_> = inherited
                .iter()
                .filter(is_same)
                .filter(|m| m.has_body)
                .collect();
            if bodies.is_empty() {
                if self.has_field_for(this, method) {
                    continue;
                }
                let owner = method.owner_name;
                let message = format!("'{this}' does not implement '{text}' of '{owner}'");
                let error = self.error(Code::MissingMethod, name, message);
                error.help = Some(format!("add '{}'", show(method)));
                continue;
            }
            // A base class wins over an interface, and an interface over the ones it extends.
            let is_generated = GENERATED.contains(&&text[..]);
            if is_generated || bodies.iter().any(|body| body.is_from_class) {
                continue;
            }
            let is_hidden = |body: &&&Method| {
                bodies
                    .iter()
                    .any(|other| other.owner != body.owner && self.extends(other.owner, body.owner))
            };
            let owners: Vec<_> = bodies.iter().filter(|body| !is_hidden(body)).collect();
            if let [first, second, ..] = owners[..] {
                let (first, second) = (first.owner_name, second.owner_name);
                let message = format!("'{this}' gets '{text}' from both '{first}' and '{second}'");
                let error = self.error(Code::MissingMethod, name, message);
                error.help = Some(format!("choose by adding '{}'", show(method)));
            }
        }
    }

    /// Checks that the fields of a type have what the interfaces written from them need.
    /// `written` has the names of the methods that the program writes itself.
    fn fields_allow(&mut self, decl: &'a Decl, this: &Ty, written: &[&str]) {
        let needed = FROM_FIELDS.iter().filter(|(name, method)| {
            let is_written = method.is_some_and(|method| written.contains(&method));
            !is_written && self.declares(this, name)
        });
        let needed: Vec<&str> = needed.map(|(name, _)| *name).collect();
        if needed.is_empty() {
            return;
        }
        let type_name = type_name(&decl.kind);
        for (ty, span) in self.all_instance_fields(decl, this) {
            // `Copy` needs `Clonable`: one error for a field is enough.
            let missing = needed.iter().find(|name| !self.has_interface(&ty, name));
            if let Some(interface) = missing {
                self.check_std_bound(&ty, interface, type_name, span);
            }
        }
    }

    /// The types of the fields of an object, and where the program writes them.
    pub(crate) fn all_instance_fields(&self, decl: &Decl, this: &Ty) -> Vec<(Ty, Span)> {
        let Some(item) = type_decl(&decl.kind) else {
            return Vec::new();
        };
        let args = self.nominal(this).map_or(Vec::new(), |(_, args)| args);
        let own = |ty| substitute(&self.lower(ty, None), item.type_params, None, &args);
        let mut fields: Vec<(Ty, Span)> = Vec::new();
        for (ty, span) in instance_fields(&decl.kind) {
            fields.push((own(ty), span));
        }
        // The fields of the base class are part of the object too.
        for supertype in item.supertypes {
            let Some((target, args)) = self.nominal(&own(supertype)) else {
                continue;
            };
            let Some((kind, origin)) = self.declaration(target) else {
                continue;
            };
            let params = type_decl(kind).map_or(&[][..], |item| item.type_params);
            for (ty, _) in instance_fields(kind) {
                let ty = substitute(&self.lower(ty, origin), params, origin, &args);
                fields.push((ty, supertype.span));
            }
        }
        fields
    }

    /// Whether a type says that it implements this interface of the standard library.
    pub(crate) fn declares(&self, ty: &Ty, interface: &str) -> bool {
        let interface = rob_resolve::std_type(interface);
        interface.is_some_and(|to| matches!(self.upcast(ty, to), Upcast::Yes(_)))
    }

    fn extends(&self, from: Target, to: Target) -> bool {
        let ty = Ty::Named {
            name: String::new(),
            decl: from,
            args: Vec::new(),
        };
        matches!(self.upcast(&ty, to), Upcast::Yes(_))
    }

    /// A field implements a method without parameters that has its name and type, if its value can
    /// be lent or copied.
    fn has_field_for(&self, this: &Ty, method: &Method) -> bool {
        let function = method.function;
        let is_getter = function.params.is_empty() && function.receiver == Mode::Read;
        let ty = self.field_type(this, &function.name.text);
        // The field stays in the object, so an owned result is a copy.
        let can_give = |ty: &Ty| {
            method.signature.lends || self.is_copied(ty) || self.has_interface(ty, "Clonable")
        };
        is_getter
            && !function.is_async
            && !function.yields
            && ty.is_some_and(|ty| same(&ty, &method.signature.result) && can_give(&ty))
    }
}

/// The types of what an object contains, and where they are written.
fn instance_fields(kind: &DeclKind) -> Vec<(&Type, Span)> {
    let mut types: Vec<&Type> = Vec::new();
    match kind {
        DeclKind::Class(class) => {
            types.extend(class.field_params().map(|param| &param.ty));
            types.extend(
                class
                    .members
                    .iter()
                    .filter_map(|member| match &member.kind {
                        DeclKind::Field(field)
                            if !has_modifier(&member.modifiers, ModifierKind::Static) =>
                        {
                            Some(&field.ty)
                        }
                        _ => None,
                    }),
            );
        }
        DeclKind::Enum(item) => {
            let fields = item.variants.iter().flat_map(|variant| &variant.fields);
            types.extend(fields.map(|(_, ty)| ty));
        }
        _ => {}
    }
    types.into_iter().map(|ty| (ty, ty.span)).collect()
}

/// Whether a class writes this method of the standard interfaces.
pub(crate) fn writes(class: &rob_ast::Class, name: &str) -> bool {
    class.members.iter().any(|member| match &member.kind {
        DeclKind::Function(function) => function.name.text == name && function.body.is_some(),
        _ => false,
    })
}

/// Whether a class can be a base class.
pub(crate) fn is_extensible(decl: &Decl) -> bool {
    has_modifier(&decl.modifiers, ModifierKind::Open)
        || has_modifier(&decl.modifiers, ModifierKind::Abstract)
}

/// Whether a method of a class can be redefined.
pub(crate) fn is_overridable(member: &Decl) -> bool {
    has_modifier(&member.modifiers, ModifierKind::Open)
        || has_modifier(&member.modifiers, ModifierKind::Abstract)
}

/// The declaration of a method, without its body.
fn show(method: &Method) -> String {
    let function = method.function;
    let params = function.params.iter().zip(&method.signature.params);
    let params: Vec<_> = params
        .map(|(param, typed)| format!("{}{}: {}", mode_text(param.mode), typed.name, typed.ty))
        .collect();
    let throws = method.throws.as_ref();
    let view = match function.result.as_ref().and_then(Type::view_parts) {
        None => String::new(),
        Some((mutable, sources)) => {
            let names: Vec<_> = sources.iter().map(|name| &name.text[..]).collect();
            let names = match names.is_empty() {
                true => String::new(),
                false => format!("({})", names.join(", ")),
            };
            format!("{}view{names} ", if mutable { "mut " } else { "" })
        }
    };
    format!(
        "{}{}fun {}({}): {}{view}{}{}",
        mode_text(function.receiver),
        if function.is_async { "async " } else { "" },
        function.name.text,
        params.join(", "),
        if function.yields { "yields " } else { "" },
        method.signature.result,
        throws.map_or(String::new(), |ty| format!(" throws {ty}")),
    )
}
