//! Calls.

use rob_ast::{Arg, DeclKind, Expr, ExprKind, Literal, Mode, StrPart};
use rob_resolve::Target;
use rob_span::Span;
use rob_types::{Passing, Prim, Ty};

use super::expr::{is_simple, optional};
use super::place::{options, Spot};
use super::{Body, Builder, Typed, Want};
use crate::world::{has_modifier, type_params, Method, Types};
use crate::{BlockId, Callee, End, LocalId, Operand, Place, Type, Value};

/// What a call needs to know about what it calls.
struct Signature {
    callee: Callee,
    /// The type that the method gives to its object.
    this: Option<Ty>,
    params: Vec<Ty>,
    result: Type,
    throws: Option<Ty>,
    types: Types,
}

/// The object of a call.
enum Object<'a> {
    None,
    Ready(Spot),
    /// The code that gives it runs after the arguments.
    Later(&'a Expr),
}

impl<'a> Builder<'a> {
    /// How to call a method on an object of type `ty`, and the type that `this` has in it.
    pub(super) fn callee(
        &mut self,
        ty: &Ty,
        method: &Method<'a>,
        args: &[Ty],
        is_super: bool,
    ) -> (Callee, Ty) {
        let world = self.world;
        if !is_super && world.is_virtual(ty, method) {
            let found = world.implementation(ty, method);
            if !found.is_some_and(|(method, _)| self.is_final(&method)) {
                return (self.virtual_call(ty, method, args), ty.clone());
            }
        }
        let (callee, this) = self.known_callee(ty, method, args);
        let is_function = matches!(callee, Callee::Function(_));
        match is_function && !self.is_same_signature(ty, method, args) {
            true => {
                let name = self.bridge(ty, method, args, false);
                (Callee::Function(name), ty.clone())
            }
            false => (callee, this),
        }
    }

    /// The function that an object runs if its type is exactly `ty`.
    pub(super) fn known_callee(
        &mut self,
        ty: &Ty,
        method: &Method<'a>,
        args: &[Ty],
    ) -> (Callee, Ty) {
        match self.world.implementation(ty, method) {
            Some((method, this)) => {
                let name = self.function(method, Some(&this), args);
                (Callee::Function(name), this)
            }
            None => match self.accessor(ty, method) {
                Some(name) => (Callee::Function(name), ty.clone()),
                None => (
                    Callee::Built(self.name_of(method, Some(ty), args)),
                    ty.clone(),
                ),
            },
        }
    }
}

impl<'a> Body<'_, 'a> {
    /// `lent` is what the code around does with a value that belongs to someone else.
    pub(super) fn call(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Arg],
        want: Want,
    ) -> Typed {
        if matches!(callee.kind, ExprKind::This | ExprKind::Super) {
            return self.first_call(callee, args);
        }
        let world = self.world();
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        if let Some(target) = world.resolved.targets.get(&name) {
            if world.is_variant(*target) {
                return self.variant(expr, *target, name, args, want);
            }
        }
        let tried = self.tried.take();
        let receiver = self.receiver.take();
        let Some(passing) = world.checked.calls.get(&name) else {
            return self.failed("this call", expr);
        };
        if let ExprKind::Member {
            object, safe: true, ..
        } = &callee.kind
        {
            return self.safe(expr, object, want, |body, spot| {
                let object = Object::Ready(spot);
                body.call_with(expr, callee, args, passing, object, tried)
            });
        }
        let object = match &callee.kind {
            ExprKind::Member { object, .. } if self.type_name(object).is_none() => {
                let is_moved = passing.receiver == Some(Mode::Move);
                let is_later = is_moved && self.is_named(object) || self.reads_cell(object);
                match is_later {
                    true => Object::Later(object),
                    false if is_moved => Object::Ready(self.moved_spot(object)),
                    false => Object::Ready(self.spot_of(object)),
                }
            }
            ExprKind::Ident(_) if passing.receiver.is_some() => match self.this.clone() {
                Some(this) => Object::Ready(this),
                None => return self.failed("this call", expr),
            },
            _ => Object::None,
        };
        // The object can contain other calls.
        self.receiver = receiver;
        self.call_with(expr, callee, args, passing, object, tried)
    }

    /// `await` in front of a call, which runs here, or of a task.
    pub(super) fn wait(&mut self, operand: &'a Expr, want: Want) -> Typed {
        if let ExprKind::Call { callee, .. } = &operand.kind {
            let name = match &callee.kind {
                ExprKind::Member { name, .. } => name.span,
                _ => callee.span,
            };
            let passing = self.world().checked.calls.get(&name);
            if passing.is_some_and(|passing| passing.is_async) {
                return self.value(operand, want);
            }
        }
        let tried = self.tried.take();
        let ty = self.ty(operand);
        let task = self.value_as(operand, &Type::Value(ty.clone()));
        let Ty::Named { args, .. } = &ty else {
            return self.failed("this 'await'", operand);
        };
        let [result, error] = &args[..] else {
            return self.failed("this 'await'", operand);
        };
        let error = match (can_throw(error), tried) {
            (true, Some(span)) => {
                let place = self.local("", Type::Value(error.clone()));
                Some((place, self.error_exit(span, place, error)))
            }
            (true, None) => {
                return self.failed("an 'await' that can throw, without 'try'", operand)
            }
            (false, _) => None,
        };
        let callee = Callee::Built(format!("{ty}.join"));
        self.end_call(
            callee,
            vec![task.operand],
            Type::Value(result.clone()),
            error,
        )
    }

    /// Whether the content of a `Cell` is used. The arguments could replace it.
    fn reads_cell(&self, object: &Expr) -> bool {
        match &object.kind {
            ExprKind::Call { callee, .. } => {
                let ExprKind::Member { object, name, .. } = &callee.kind else {
                    return false;
                };
                let passing = self.world().checked.calls.get(&name.span);
                let is_mut = passing.is_some_and(|passing| {
                    passing.lends_changes && passing.receiver == Some(Mode::Read)
                });
                is_mut || passing.is_some_and(|p| p.lends) && self.reads_cell(object)
            }
            ExprKind::Member { object: value, .. }
            | ExprKind::TupleIndex { tuple: value, .. }
            | ExprKind::Cast { value, .. } => self.reads_cell(value),
            _ => false,
        }
    }

    /// Whether the expression is a variable, or a part of one.
    fn is_named(&self, expr: &'a Expr) -> bool {
        self.chain(expr).is_some()
    }

    fn call_with(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Arg],
        passing: &Passing,
        object: Object<'a>,
        tried: Option<Span>,
    ) -> Typed {
        let receiver_of_values = self.receiver.take();
        let Some(target) = passing.function else {
            return self.call_value(expr, callee, args, passing, object, tried);
        };
        let name = match &callee.kind {
            ExprKind::Member { name, .. } => name.span,
            _ => callee.span,
        };
        if let (Object::Ready(spot), Ty::Shared(_) | Ty::Weak(_)) = (&object, self.ty(expr)) {
            let clone = self.world().std_method("Clonable", "clone");
            let is_clone = |method: Method| {
                let clone = clone.as_ref();
                clone.is_some_and(|clone| std::ptr::eq(clone.function, method.function))
            };
            if self.world().method(target).is_some_and(is_clone) {
                // Generic code that copies a handle.
                return self.take(spot.clone());
            }
        }
        let Some(mut signature) = self.called(expr, callee, name, target, &object) else {
            return self.failed("this call", expr);
        };

        if let Some((level, message)) = passing.log() {
            return self.log(args, level, message, signature);
        }

        let mut values: Vec<Typed> = Vec::new();
        let receiver = passing.receiver;
        let mut later = None;
        match object {
            Object::Ready(spot) if receiver.is_some() => {
                let value = self.receiver(spot, passing, signature.this.as_ref());
                values.push(self.hold_before(value, args.iter().map(|arg| &arg.value)));
            }
            Object::Later(object) => later = Some(object),
            _ => {}
        }
        let found = self.args(args, passing, &signature.params);
        let count = signature.params.len();
        let mut slots: Vec<Option<Typed>> = vec![None; count];
        for (value, index) in found.into_iter().zip(&passing.params) {
            slots[*index] = Some(value);
        }
        for (index, slot) in slots.iter_mut().enumerate() {
            if slot.is_none() {
                let value = self.default_value(target, index, &signature, expr);
                *slot = Some(self.hold(value));
            }
        }
        if let Some(object) = later {
            let spot = self.spot_of(object);
            let value = self.receiver(spot, passing, signature.this.as_ref());
            values.push(value);
        }
        values.extend(slots.into_iter().flatten());
        self.release(&values);
        let error = match (&signature.throws, tried) {
            (Some(ty), Some(span)) => {
                let error = self.local("", Type::Value(ty.clone()));
                let block = self.error_exit(span, error, ty);
                Some((error, block))
            }
            (Some(_), None) => {
                return self.failed("a call that can throw, without 'try'", expr);
            }
            (None, _) => None,
        };
        let mut values: Vec<Operand> = values.into_iter().map(|value| value.operand).collect();
        if let (Callee::Built(name), [arg]) = (&signature.callee, args) {
            if name.starts_with("assert(") {
                values.push(Operand::Text(self.assertion(&arg.value)));
            }
        }
        if let (Callee::Built(name), Some(Ty::Named { args: types, .. })) =
            (&signature.callee, &signature.this)
        {
            let class = name.strip_prefix("Mutex<").and(name.rfind(".getMut"));
            if let (Some(end), [content]) = (class, &types[..]) {
                // `getMut` only gives the address of the content, once this thread has the lock.
                let class = name[..end].to_owned();
                let mutex = values[0].clone();
                let lock = Callee::Built(format!("{class}.lock"));
                let lock = self.end_call(lock, values, Type::Lock(content.clone()), None);
                self.keep_lock(&lock);
                values = vec![mutex];
                signature.callee = Callee::Built(format!("{class}.getMut"));
            }
        }
        match receiver_of_values {
            Some((receiver, item)) => self.yielding(signature.callee, values, item, receiver),
            None => self.end_call(signature.callee, values, signature.result, error),
        }
    }

    /// A message of `Log`. Its code only runs if somebody wants the message.
    fn log(
        &mut self,
        args: &'a [Arg],
        level: Option<usize>,
        message: usize,
        signature: Signature,
    ) -> Typed {
        let Callee::Built(name) = &signature.callee else {
            unreachable!("the standard library writes the messages");
        };
        let rank = match name.split('(').next() {
            Some("Log.debug") => Some(10),
            Some("Log.info") => Some(20),
            Some("Log.warn") => Some(30),
            Some("Log.error") => Some(40),
            _ => None,
        };
        let last = signature.params.len() - 1;
        let message = &args[message].value;
        let text = self.world().passed(Mode::Read, &signature.params[last]);
        let level = match level {
            Some(level) => {
                let ty = self.world().passed(Mode::Read, &signature.params[0]);
                let level = self.value_as(&args[level].value, &ty);
                Some(self.hold_before(level, [message].into_iter()))
            }
            None => None,
        };
        let wanted = match (rank, &level) {
            (Some(rank), _) => Operand::Literal(Literal::Int(rank)),
            (None, Some(level)) => level.operand.clone(),
            (None, None) => unreachable!("a message has a level"),
        };
        let wants = Callee::Built("Log.wants".to_owned());
        let bool = Type::Value(Ty::Prim(Prim::Bool));
        let is_wanted = self.end_call(wants, vec![wanted], bool, None);
        let (yes, no) = self.branch(is_wanted.operand);
        self.current = yes;
        self.depth += 1;
        let message = self.value_as(message, &text);
        let values: Vec<Typed> = level.into_iter().chain([message]).collect();
        self.release(&values);
        let values = values.into_iter().map(|value| value.operand).collect();
        self.end_call(signature.callee, values, signature.result.clone(), None);
        self.depth -= 1;
        self.goto(no);
        self.current = no;
        Typed {
            operand: Operand::Literal(Literal::Unit),
            ty: signature.result,
        }
    }

    /// What to say when this condition is false.
    fn assertion(&self, condition: &Expr) -> String {
        let world = self.world();
        let text = world.text(condition.span);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let files = &world.resolved.files;
        let start = condition.span.start;
        let line = files.position(world.source, start).line;
        let place = match files.len() {
            1 => format!("line {line}"),
            _ => format!("line {line} of '{}'", files.name(files.index(start))),
        };
        format!("'{text}' is false, on {place}")
    }

    /// Ends the block with a call.
    pub(super) fn end_call(
        &mut self,
        callee: Callee,
        args: Vec<Operand>,
        result: Type,
        error: Option<(LocalId, BlockId)>,
    ) -> Typed {
        let is_endless = result == Type::Value(Ty::Prim(Prim::Nothing));
        let local = self.local("", result.clone());
        let from = self.current;
        let next = self.new_block();
        self.end(End::Call {
            callee,
            args,
            result: local,
            next,
            error,
        });
        self.current = next;
        if is_endless {
            self.end(End::Unreachable);
            return self.never();
        }
        self.last_call = Some((from, next));
        let place = Place::local(local);
        Typed {
            operand: match self.locals[local.0].is_owned {
                true => Operand::Move(place),
                false => Operand::Copy(place),
            },
            ty: result,
        }
    }

    fn receiver(&mut self, spot: Spot, passing: &Passing, this: Option<&Ty>) -> Typed {
        let mode = passing.receiver.unwrap_or(Mode::Read);
        let spot = match mode {
            Mode::Move => spot,
            _ => spot.object(),
        };
        let value = match mode {
            Mode::Read => self.lend(spot, false),
            Mode::Mut => self.lend_whole(spot),
            Mode::Move => self.take(spot),
        };
        match this {
            Some(this) => {
                let ty = self.world().passed(mode, this);
                self.convert(value, &ty)
            }
            None => value,
        }
    }

    fn args(&mut self, args: &'a [Arg], passing: &Passing, params: &[Ty]) -> Vec<Typed> {
        let mut values = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let mode = passing.args.get(index).copied().unwrap_or(arg.mode);
            let param = passing.params.get(index).and_then(|i| params.get(*i));
            let Some(param) = param else {
                values.push(self.failed("this argument", &arg.value));
                continue;
            };
            let value = match mode {
                Mode::Mut => {
                    let mut spot = self.spot_of(&arg.value);
                    // After a test, the content of an optional value is given alone.
                    while options(&spot.ty) > options(&Type::Value(param.clone())) {
                        spot = spot.some();
                    }
                    let value = self.lend_whole(spot);
                    let to = self.world().passed(Mode::Mut, param);
                    self.convert(value, &to)
                }
                _ => {
                    let ty = self.world().passed(mode, param);
                    self.value_as(&arg.value, &ty)
                }
            };
            let next = args[index + 1..].iter().map(|arg| &arg.value);
            values.push(self.hold_before(value, next));
        }
        values
    }

    fn call_value(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Arg],
        passing: &Passing,
        object: Object<'a>,
        tried: Option<Span>,
    ) -> Typed {
        let spot = match (&callee.kind, object) {
            (ExprKind::Member { name, .. }, Object::Ready(spot)) => {
                self.field_spot(spot, &name.text, callee)
            }
            (ExprKind::Member { .. }, Object::Later(_)) => None,
            _ => Some(self.spot_of(callee)),
        };
        let Some(spot) = spot.map(Spot::object) else {
            return self.failed("this call", expr);
        };
        let Type::Value(Ty::Function {
            modes,
            params,
            result,
            lends,
            throws,
        }) = spot.ty.clone()
        else {
            return self.failed("this call", expr);
        };
        let code = self.lend(spot, false);
        let code = self.hold_before(code, args.iter().map(|arg| &arg.value));
        let values = self.args(args, passing, &params);
        self.release(&values);
        let result = match lends {
            true => self.world().lent(&result, false),
            false => Type::Value(*result),
        };
        let values = values.into_iter().map(|value| value.operand).collect();
        let world = self.world();
        let types = modes.iter().zip(&params);
        let types = types.map(|(mode, ty)| world.passed(*mode, ty)).collect();
        let error = match (can_throw(&throws), tried) {
            (true, Some(span)) => {
                let place = self.local("", Type::Value((*throws).clone()));
                Some((place, self.error_exit(span, place, &throws)))
            }
            (true, None) => {
                return self.failed("a call that can throw, without 'try'", expr);
            }
            (false, _) => None,
        };
        self.end_call(Callee::Value(code.operand, types), values, result, error)
    }

    // What is called

    fn called(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        name: Span,
        target: Target,
        object: &Object<'a>,
    ) -> Option<Signature> {
        let world = self.world();
        let Some(method) = world.method(target) else {
            return self.constructor_signature(expr, target);
        };
        let function = method.function;
        let generics = world.checked.generic_calls.get(&name);
        let generics = generics.map_or(&[][..], |call| &call.args);
        let generics: Vec<Ty> = generics.iter().map(|ty| self.known(ty, name)).collect();
        let own = generics.len().saturating_sub(function.type_params.len());
        let (of_type, own) = generics.split_at(own);
        let is_free = std::ptr::eq(method.owner, method.member);
        let is_static = has_modifier(&method.member.modifiers, rob_ast::ModifierKind::Static);
        let is_native = has_modifier(&method.member.modifiers, rob_ast::ModifierKind::Native);
        let (callee, this, types) = if is_native {
            let types = self.builder.types_for(&method, None, own);
            let params = world.param_types(&method, &types);
            let params = params.iter().zip(&function.params);
            let params = params.map(|(ty, param)| world.passed(param.mode, ty));
            let callee = Callee::Native(function.name.text.clone(), params.collect());
            (callee, None, types)
        } else if is_free {
            let name = self.builder.function(method, None, own);
            let types = self.builder.types_for(&method, None, own);
            (self.named_function(&method, name), None, types)
        } else if is_static {
            let this = self.owner_type(&method, of_type);
            let name = self.builder.function(method, Some(&this), own);
            let types = self.builder.types_for(&method, Some(&this), own);
            (self.named_function(&method, name), None, types)
        } else {
            let is_super = matches!(&callee.kind,
                ExprKind::Member { object, .. } if matches!(object.kind, ExprKind::Super));
            let mut ty = match object {
                Object::Ready(spot) => spot.clone().object().ty.owned(),
                Object::Later(object) => self.ty(object),
                Object::None => return None,
            };
            while let Ty::Shared(inner) = ty {
                ty = *inner;
            }
            if is_super {
                ty = world.base(&ty)?;
            }
            let (callee, this) = self.builder.callee(&ty, &method, own, is_super);
            let types = self.builder.types_for(&method, Some(&ty), own);
            (callee, Some(this), types)
        };
        let result = function.result.as_ref();
        let result = match &callee {
            // It also has the error of the task.
            Callee::Built(name) if name.starts_with("spawn<") => Type::Value(self.ty(expr)),
            _ => self.builder.result_type(result, &method, &types),
        };
        let throws = function.throws.as_ref();
        Some(Signature {
            callee,
            this,
            params: world.param_types(&method, &types),
            result,
            throws: throws
                .map(|ty| world.read(ty, method.origin, &types))
                .filter(can_throw),
            types,
        })
    }

    fn named_function(&self, method: &Method<'a>, name: String) -> Callee {
        match method.origin {
            Some(_) => Callee::Built(name),
            None => Callee::Function(name),
        }
    }

    /// The type before the dot in `Stack.of(1)`.
    fn owner_type(&self, method: &Method<'a>, args: &[Ty]) -> Ty {
        let params = type_params(method.owner).iter();
        let args = params.enumerate().map(|(index, param)| {
            let own = self.types.get(&Target::TypeParam(param.name.span));
            args.get(index).or(own).cloned().unwrap_or(Ty::Unknown)
        });
        let name = crate::world::name_span(&method.owner.kind).unwrap_or(Span::new(0, 0));
        Ty::Named {
            name: self.world().type_text(method.owner),
            decl: match method.origin {
                Some(file) => Target::Std { file, span: name },
                None => Target::Type(name),
            },
            args: args.collect(),
        }
    }

    fn constructor_signature(&mut self, expr: &Expr, target: Target) -> Option<Signature> {
        let world = self.world();
        let ty = match self.ty(expr) {
            Ty::Option(inner) => *inner,
            ty => ty,
        };
        let (decl, origin) = world.declared(&ty)?;
        if !matches!(decl.kind, DeclKind::Class(_)) {
            return None;
        }
        let written = world.constructor(target);
        let params = world.constructor_params(&ty, written).into_iter();
        let params = params.map(|(_, ty)| ty);
        let name = self.builder.constructor(&ty, written);
        Some(Signature {
            callee: match origin {
                Some(_) => Callee::Built(name),
                None => Callee::Function(name),
            },
            this: None,
            params: params.collect(),
            types: world.types_of(&ty),
            result: Type::Value(ty),
            throws: None,
        })
    }

    /// The value of a parameter that the call does not give.
    fn default_value(
        &mut self,
        target: Target,
        index: usize,
        signature: &Signature,
        expr: &'a Expr,
    ) -> Typed {
        let world = self.world();
        let method = world.method(target).map(|method| method.function);
        let (value, mode) = match method.or_else(|| world.constructor(target)) {
            Some(function) => {
                let param = &function.params[index];
                (param.default.as_ref(), param.mode)
            }
            None => {
                let class = world.decl(target).map(|(decl, _)| &decl.kind);
                let Some(DeclKind::Class(class)) = class else {
                    return self.failed("this argument", expr);
                };
                let params = class.constructor.iter().flatten();
                let Some(param) = params.into_iter().nth(index) else {
                    return self.failed("this argument", expr);
                };
                (param.default.as_ref(), Mode::Move)
            }
        };
        let Some(value) = value else {
            return self.failed("this argument", expr);
        };
        if let (Target::Std { .. }, ExprKind::Str(parts)) = (target, &value.kind) {
            // The type checker does not read the standard library.
            if let [] | [StrPart::Text(_)] = &parts[..] {
                let text = parts.iter().map(|part| match part {
                    StrPart::Text(text) => &text[..],
                    StrPart::Interpolation(_) => "",
                });
                let ty = Type::Value(signature.params[index].clone());
                let operand = Operand::Text(text.collect());
                return Typed { operand, ty };
            }
        }
        if !is_constant(value) {
            return self.failed("a default value that is not a constant", value);
        }
        // It cannot use anything around it, so it can be read here.
        let passed = world.passed(mode, &signature.params[index]);
        let types = std::mem::replace(&mut self.types, signature.types.clone());
        let value = match mode {
            Mode::Mut => self.failed("the default value of a 'mut' parameter", value),
            _ => self.value_as(value, &passed),
        };
        self.types = types;
        value
    }

    // Variants

    /// A variant of an enum, with its values.
    pub(super) fn variant(
        &mut self,
        expr: &'a Expr,
        target: Target,
        name: Span,
        args: &'a [Arg],
        want: Want,
    ) -> Typed {
        let world = self.world();
        let ty = self.ty(expr);
        if let Target::Std { .. } = target {
            let Some(arg) = args.first() else {
                let ty = Type::Value(ty);
                let operand = Operand::None;
                return Typed { operand, ty };
            };
            let Ty::Option(inner) = &ty else {
                return self.failed("this value", expr);
            };
            // `Some(x)` in a `view T?` is a view of `x`.
            let is_lent = arg.mode != Mode::Move && want != Want::Own;
            let inner = match is_lent {
                true => world.lent(inner, want == Want::Change),
                false => Type::Value((**inner).clone()),
            };
            let value = self.value_as(&arg.value, &inner);
            if matches!(value.ty, Type::Value(Ty::Prim(Prim::Nothing))) {
                return value;
            }
            // In `Some(None)`, the type of `None` matters.
            let value = match value.operand {
                Operand::None => self.made(value.ty, Value::Use(Operand::None)),
                _ => value,
            };
            return self.made(optional(inner), Value::Convert(value.operand));
        }
        self.builder.methods(&ty);
        let text = world.text(name);
        let fields = world.variant(&ty, text);
        let passing = world.checked.calls.get(&name);
        let mut slots: Vec<Option<Typed>> = vec![None; fields.len()];
        for (index, arg) in args.iter().enumerate() {
            let to = passing.and_then(|passing| passing.params.get(index));
            let to = to.copied().unwrap_or(index);
            let value = self.value_as(&arg.value, &Type::Value(fields[to].1.clone()));
            let next = args[index + 1..].iter().map(|arg| &arg.value);
            slots[to] = Some(self.hold_before(value, next));
        }
        let values: Vec<Typed> = slots.into_iter().flatten().collect();
        self.release(&values);
        let values = values.into_iter().map(|value| value.operand).collect();
        self.made(Type::Value(ty), Value::Variant(text.to_owned(), values))
    }
}

/// The error of a task that throws nothing is `Nothing`.
pub(super) fn can_throw(error: &Ty) -> bool {
    *error != Ty::Prim(Prim::Nothing)
}

/// Whether an expression means the same thing everywhere.
fn is_constant(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(name) => name == "None",
        ExprKind::This | ExprKind::Super | ExprKind::Lambda { .. } => false,
        ExprKind::Member { object, .. } => matches!(object.kind, ExprKind::Ident(_)),
        ExprKind::Call { callee, args, .. } => {
            let is_type = |object: &Expr| {
                matches!(&object.kind,
                ExprKind::Ident(name) if name.starts_with(char::is_uppercase))
            };
            let is_known = match &callee.kind {
                ExprKind::Member { object, .. } => is_type(object),
                _ => is_type(callee),
            };
            is_known && args.iter().all(|arg| is_constant(&arg.value))
        }
        _ => is_simple(expr),
    }
}

impl<'a> Builder<'a> {
    /// What the type parameters of a method stand for.
    pub(super) fn types_for(&self, method: &Method<'a>, this: Option<&Ty>, args: &[Ty]) -> Types {
        let world = self.world;
        let mut types = Types::new();
        if let Some(this) = this {
            let line = world.line(this);
            let owner = line
                .iter()
                .find(|(_, decl, _)| std::ptr::eq(*decl, method.owner));
            types = world.types_of(owner.map_or(this, |(ty, _, _)| ty));
            types.insert(Target::SelfType, this.clone());
        }
        types.extend(world.types(&method.function.type_params, method.origin, args));
        types
    }
}
