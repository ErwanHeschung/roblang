//! The objects whose class is only known when the program runs.
//!
//! A value of type `Shape` can be a `Circle`. The program needs to know, for each class used that
//! way, which function runs for each method that depends on the object.

use rob_ast::{ModifierKind, Type as Written};
use rob_types::Ty;

use super::call::can_throw;
use super::expr::BOOL;
use super::place::Spot;
use super::{Body, Builder, Job, JobKind, Typed};
use crate::world::{has_modifier, Method, Types};
use crate::{BlockId, Callee, End, LocalId, Object, Operand, Place, Type, Value, Virtual};

/// The methods that the compiler writes. Each type has its own.
const WRITTEN: [&str; 4] = ["clone", "equals", "hash", "toString"];

/// A function with the signature of a method of a base class or an interface, which calls the one
/// of a class.
pub(super) struct Bridge<'a> {
    pub(super) wanted: Method<'a>,
    pub(super) args: Vec<Ty>,
    /// The object is always borrowed, even if it can be copied.
    pub(super) is_borrowed: bool,
}

/// What a method gives.
#[derive(PartialEq)]
pub(super) struct Results {
    pub(super) result: Type,
    pub(super) throws: Option<Ty>,
    /// The last parameter, if it yields. The result says whether it reached its end.
    pub(super) body: Option<Type>,
}

impl<'a> Builder<'a> {
    /// Notes the types that lose their class when a value becomes a `to`.
    pub(super) fn note_objects(&mut self, from: &Ty, to: &Ty) {
        match (from, to) {
            (Ty::Option(from), Ty::Option(to)) => self.note_objects(from, to),
            (_, Ty::Option(to)) => self.note_objects(from, to),
            (Ty::Shared(from), Ty::Shared(to)) | (Ty::Weak(from), Ty::Weak(to)) => {
                self.note_objects(from, to);
            }
            (Ty::Shared(from), _) => self.note_objects(from, to),
            (Ty::Tuple(from), Ty::Tuple(to)) => {
                for (from, to) in from.iter().zip(to) {
                    self.note_objects(from, to);
                }
            }
            _ if self.world.can_vary(to) && !self.world.can_vary(from) => self.object(from),
            _ => {}
        }
    }

    /// A type whose objects can be used without knowing it.
    pub(super) fn object(&mut self, ty: &Ty) {
        if !self.seen.insert(format!("object {ty}")) {
            return;
        }
        let line = self.world.line(ty).into_iter();
        let supertypes = line
            .map(|(ty, _, _)| ty)
            .filter(|ty| self.world.can_vary(ty));
        let mut supertypes: Vec<Ty> = supertypes.collect();
        // Every type has this one, without saying it.
        supertypes.extend(rob_resolve::std_type("Any").map(|decl| Ty::Named {
            name: "Any".to_owned(),
            decl,
            args: Vec::new(),
        }));
        let object = Object {
            ty: ty.clone(),
            supertypes,
            methods: Vec::new(),
        };
        self.program.objects.push(object);
    }

    /// Notes a call that depends on the object, and returns the name of what it calls.
    pub(super) fn virtual_call(&mut self, ty: &Ty, method: &Method<'a>, args: &[Ty]) -> Callee {
        let name = self.name_of(method, Some(ty), args);
        if method.origin.is_some() && WRITTEN.contains(&&method.function.name.text[..]) {
            return Callee::Virtual(name);
        }
        self.note_use(&name);
        if self.seen.insert(format!("virtual {name}")) {
            let types = self.types_for(method, Some(ty), args);
            let results = self.results(method, &types);
            let this = self.borrowed(method, ty);
            let params = self.world.param_types(method, &types).into_iter();
            let modes = method.function.params.iter().map(|param| param.mode);
            let params = params
                .zip(modes)
                .map(|(ty, mode)| self.world.passed(mode, &ty));
            self.program.virtuals.push(Virtual {
                name: name.clone(),
                params: std::iter::once(this)
                    .chain(params)
                    .chain(results.body)
                    .collect(),
                result: results.result,
                throws: results.throws,
            });
            self.wanted.push((ty.clone(), *method, args.to_vec()));
        }
        Callee::Virtual(name)
    }

    /// Finds the function that each object runs for each method.
    pub(super) fn add_methods(&mut self) {
        for index in 0..self.program.objects.len() {
            let ty = self.program.objects[index].ty.clone();
            for wanted in 0..self.wanted.len() {
                let (owner, method, args) = self.wanted[wanted].clone();
                let name = self.program.virtuals[wanted].name.clone();
                if !self.program.objects[index].supertypes.contains(&owner)
                    || !self.seen.insert(format!("{name} of {ty}"))
                {
                    continue;
                }
                // The value of a constant can need any of them.
                self.current.clone_from(&name);
                let function = self.table_function(&ty, &method, &args);
                self.program.objects[index].methods.push((name, function));
            }
        }
        self.current.clear();
    }

    /// How a method receives its object, whose class is not known.
    fn borrowed(&self, method: &Method<'a>, ty: &Ty) -> Type {
        let ty = ty.clone();
        match method.function.receiver {
            rob_ast::Mode::Read => Type::Ref { mutable: false, ty },
            rob_ast::Mode::Mut => Type::Ref { mutable: true, ty },
            rob_ast::Mode::Move => Type::Value(ty),
        }
    }

    /// The function that an object of type `ty` runs, with the signature of `wanted`.
    fn table_function(&mut self, ty: &Ty, wanted: &Method<'a>, args: &[Ty]) -> String {
        let (callee, this) = self.known_callee(ty, wanted, args);
        if let Callee::Function(name) = &callee {
            let is_right = this == *ty
                && self.world.passed(wanted.function.receiver, ty) == self.borrowed(wanted, ty)
                && self.is_same_signature(ty, wanted, args);
            if is_right {
                return name.clone();
            }
        }
        self.bridge(ty, wanted, args, true)
    }

    /// A function with the signature of `wanted`, for an object of type `ty`.
    pub(super) fn bridge(
        &mut self,
        ty: &Ty,
        wanted: &Method<'a>,
        args: &[Ty],
        is_borrowed: bool,
    ) -> String {
        let owner = self.world.type_text(wanted.owner);
        let mark = if is_borrowed { "&" } else { "" };
        let name = format!("{} as {mark}{owner}", self.name_of(wanted, Some(ty), args));
        self.note_use(&name);
        if self.seen.insert(name.clone()) {
            self.queue.push_back(Job {
                name: name.clone(),
                this: Some(ty.clone()),
                types: self.types_for(wanted, Some(ty), args),
                kind: JobKind::Bridge(Bridge {
                    wanted: *wanted,
                    args: args.to_vec(),
                    is_borrowed,
                }),
            });
        }
        name
    }

    /// Whether the method that an object of type `ty` runs gives the same thing as `wanted`.
    pub(super) fn is_same_signature(&self, ty: &Ty, wanted: &Method<'a>, args: &[Ty]) -> bool {
        let expected = self.results(wanted, &self.types_for(wanted, Some(ty), args));
        expected == self.found_results(ty, wanted, args)
    }

    fn found_results(&self, ty: &Ty, wanted: &Method<'a>, args: &[Ty]) -> Results {
        match self.world.implementation(ty, wanted) {
            Some((method, this)) => {
                self.results(&method, &self.types_for(&method, Some(&this), args))
            }
            None => {
                let expected = self.results(wanted, &self.types_for(wanted, Some(ty), args));
                match self.accessor_result(ty, wanted) {
                    Some(result) => Results {
                        result,
                        throws: None,
                        body: None,
                    },
                    None => expected,
                }
            }
        }
    }

    pub(super) fn results(&self, method: &Method<'a>, types: &Types) -> Results {
        let function = method.function;
        let throws = function.throws.as_ref();
        let result = function.result.as_ref();
        let (result, body) = match result.filter(|_| function.yields) {
            Some(ty) => {
                let known = self.world.read(ty, method.origin, types);
                let view = ty.view_parts().map(|(mutable, _)| mutable);
                let item = self.world.yielded(known, view);
                (BOOL, Some(Type::Body(Box::new(item))))
            }
            None => (self.result_type(result, method, types), None),
        };
        Results {
            result,
            body,
            throws: throws
                .map(|ty| self.world.read(ty, method.origin, types))
                .filter(can_throw),
        }
    }

    pub(super) fn result_type(
        &self,
        result: Option<&Written>,
        method: &Method<'a>,
        types: &Types,
    ) -> Type {
        let Some(ty) = result else {
            return Type::Value(Ty::Prim(rob_types::Prim::Unit));
        };
        let known = self.world.read(ty, method.origin, types);
        match ty.view_parts() {
            Some((mutable, _)) => self.world.lent(&known, mutable),
            None => Type::Value(known),
        }
    }

    pub(super) fn write_bridge(&mut self, name: String, this: &Ty, types: Types, job: &Bridge<'a>) {
        let Bridge {
            wanted,
            args,
            is_borrowed,
        } = job;
        let world = self.world;
        let mode = wanted.function.receiver;
        let expected = self.results(wanted, &types);
        let found = self.found_results(this, wanted, args);
        let (callee, inner) = self.known_callee(this, wanted, args);
        let received = match is_borrowed {
            true => self.borrowed(wanted, this),
            false => world.passed(mode, this),
        };
        let params = world.param_types(wanted, &types);
        let mut body = Body::new(self, name, types, expected.result.clone());
        body.throws.clone_from(&expected.throws);
        let local = body.local("this", received.clone());
        let mut values: Vec<Operand> = Vec::new();
        let mut others = Vec::new();
        for (param, ty) in wanted.function.params.iter().zip(params) {
            let ty = world.passed(param.mode, &ty);
            others.push(body.local(&param.name.text, ty));
        }
        let spot = Spot::local(local, received);
        let object = match mode {
            rob_ast::Mode::Move => body.take(spot),
            mode => body.lend(spot.object(), mode == rob_ast::Mode::Mut),
        };
        let object = body.convert(object, &world.passed(mode, &inner));
        values.push(object.operand);
        for param in others {
            values.push(body.read_local(param).operand);
        }
        let around = expected.body.clone().map(|ty| body.local("body", ty));
        let count = values.len() + usize::from(around.is_some());
        if let Some(around) = around {
            let is_same = expected.body == found.body;
            match (callee, found.body) {
                (Callee::Function(name), _) if is_same => {
                    values.push(Operand::Copy(Place::local(around)));
                    let value = body.end_call(Callee::Function(name), values, BOOL, None);
                    body.store(LocalId(0), value);
                    body.end(End::Return);
                }
                (Callee::Function(name), Some(Type::Body(item))) => {
                    let each = Value::Each(Callee::Function(name), values);
                    let from = body.temporary(Type::Generator(item.clone()), each);
                    body.pass_on(from, *item, around);
                }
                _ => {
                    let element = body.world().element(this);
                    let element = element.expect("only a collection has no code");
                    let item = body.world().lent(&element, false);
                    let ty = Type::Iterator {
                        item: Box::new(item.clone()),
                        from: this.clone(),
                        is_owner: false,
                    };
                    let object = values.swap_remove(0);
                    let from = body.temporary(ty, Value::Iterate(object));
                    body.pass_on(from, item, around);
                }
            }
            body.finish(count);
            return;
        }
        let error = found.throws.map(|ty| {
            let error = body.local("", Type::Value(ty.clone()));
            (error, body.bridge_error(error, &ty))
        });
        let value = body.end_call(callee, values, found.result, error);
        body.store(LocalId(0), value);
        body.end(End::Return);
        body.finish(count);
    }

    /// Whether a method of a class says how all its objects do it.
    pub(super) fn is_final(&self, method: &Method<'a>) -> bool {
        let modifiers = &method.member.modifiers;
        matches!(method.owner.kind, rob_ast::DeclKind::Class(_))
            && !has_modifier(modifiers, ModifierKind::Open)
            && !has_modifier(modifiers, ModifierKind::Abstract)
    }
}

impl Body<'_, '_> {
    /// The block that throws an error with the type of the method that is wanted.
    fn bridge_error(&mut self, error: LocalId, ty: &Ty) -> BlockId {
        let block = self.new_block();
        let before = std::mem::replace(&mut self.current, block);
        let mut value = Typed {
            operand: Operand::Move(Place::local(error)),
            ty: Type::Value(ty.clone()),
        };
        if let Some(throws) = self.throws.clone() {
            value = self.convert(value, &Type::Value(throws));
        }
        self.end(End::Throw(value.operand));
        self.current = before;
        block
    }
}
