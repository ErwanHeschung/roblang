//! Writes the code of values: literals, operators and texts.

use inkwell::intrinsics::Intrinsic;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FloatValue, IntValue, PointerValue};
use inkwell::{FloatPredicate, IntPredicate};
use rob_ast::{BinOp, Literal, UnaryOp};
use rob_mir::{Operand, TextPart, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::layout::{behind, content, items, text};

pub(crate) const TEXT: Type = Type::Value(Ty::Prim(Prim::String));

impl<'c> Writer<'c, '_> {
    // Operands

    /// The value of an operand that goes in a place of type `ty`.
    pub(crate) fn operand(&mut self, operand: &Operand, ty: &Type) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(ty);
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                let (address, found) = self.place(place)?;
                if found == Type::Value(Ty::Prim(Prim::Nothing)) {
                    // No code after it runs.
                    return Some(layout.const_zero());
                }
                match is_same(&found, ty) {
                    true => self.adapt(address, &found, ty, false),
                    false => self.unsupported("a change of type"),
                }
            }
            // The absent value is made of zeros, so that its content can be read without harm.
            Operand::None => Some(layout.const_zero()),
            Operand::Literal(literal) => Some(literal_value(literal, layout)),
            Operand::Text(text) => {
                let value = self.text(text);
                match ty {
                    Type::Ref { .. } => Some(self.fixed(value).into()),
                    _ => Some(value),
                }
            }
        }
    }

    /// Where the value of an operand is, behind the references, and its type.
    pub(crate) fn address(&mut self, operand: &Operand) -> Option<(PointerValue<'c>, Type)> {
        let prim = match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                let (address, ty) = self.place(place)?;
                return Some(self.followed(address, &ty));
            }
            Operand::Text(text) => {
                let value = self.text(text);
                return Some((self.fixed(value), TEXT));
            }
            Operand::None => return self.unsupported("this use of 'None'"),
            Operand::Literal(literal) => match literal {
                Literal::Int(_) => Prim::Long,
                Literal::Float(_) => Prim::Double,
                Literal::Char(_) => Prim::Char,
                Literal::Bool(_) => Prim::Bool,
                Literal::Unit => Prim::Unit,
            },
        };
        let ty = Type::Value(Ty::Prim(prim));
        let value = self.operand(operand, &ty)?;
        Some((self.fixed(value), ty))
    }

    /// Puts a constant in the memory of the program.
    pub(crate) fn fixed(&self, value: BasicValueEnum<'c>) -> PointerValue<'c> {
        let global = self.unit.module.add_global(value.get_type(), None, "fixed");
        global.set_initializer(&value);
        global.set_constant(true);
        global.set_linkage(inkwell::module::Linkage::Private);
        global.as_pointer_value()
    }

    pub(crate) fn text(&self, content: &str) -> BasicValueEnum<'c> {
        let long = self.context.i64_type();
        // The zero at the end is only for debuggers.
        let bytes = self.context.const_string(content.as_bytes(), true);
        let data = self.fixed(bytes.into());
        let length = long.const_int(content.len() as u64, false);
        let parts = [data.into(), length.into(), long.const_zero().into()];
        text(self.context).const_named_struct(&parts).into()
    }

    /// Borrows a value for a place of type `to`, or gives it this type. Only a `cast` can give a
    /// more precise one, after a test.
    pub(crate) fn adapt(
        &mut self,
        from: PointerValue<'c>,
        found: &Type,
        to: &Type,
        is_cast: bool,
    ) -> Option<BasicValueEnum<'c>> {
        if found == to {
            return Some(self.load(from, self.layout(to)));
        }
        if *found == Type::Value(Ty::Prim(Prim::Nothing)) {
            // The content of a `None`: nobody reads it.
            return Some(self.layout(to).const_zero());
        }
        if let Some(inner) = content(to) {
            let (from, found) = match found {
                Type::Ref { .. } if options(found) >= options(to) => self.followed(from, found),
                found => (from, found.clone()),
            };
            if options(&found) < options(to) {
                let value = self.adapt(from, &found, &inner, is_cast)?;
                return Some(self.some(value, to));
            }
            let part = content(&found)?;
            let value = self.adapt(self.part(from, &found, 1), &part, &inner, is_cast)?;
            let is_some = self.is_some(from, &found);
            return Some(self.some_if(is_some, value, to));
        }
        if let Type::Ref { mutable, ty } = to {
            return self.reference(from, found, *mutable, ty, is_cast);
        }
        let (from, found) = self.followed(from, found);
        if found == *to {
            return Some(self.load(from, self.layout(to)));
        }
        if let (Some(found_items), Some(to_items)) = (items(&found), items(to)) {
            let mut whole = self.layout(to).into_struct_type().get_undef();
            for (index, (part, to)) in found_items.iter().zip(&to_items).enumerate() {
                let value = self.adapt(self.part(from, &found, index), part, to, is_cast)?;
                let index = u32::try_from(index).expect("a tuple has few parts");
                let filled = self.builder.build_insert_value(whole, value, index, "");
                whole = done(filled).into_struct_value();
            }
            return Some(whole.into());
        }
        if let (Some(from_object), Some(to_object)) = (behind(&found), behind(to)) {
            // The object stays at the same place.
            let object = self.shared_object(from, &from_object);
            let (is_wide, is_wanted_wide) = (self.varies(&from_object), self.varies(&to_object));
            return match &from_object {
                _ if from_object == to_object || is_wide && is_wanted_wide => {
                    Some(self.load(from, self.layout(&found)))
                }
                Type::Value(class) if is_wanted_wide => self.pair(class, object, None),
                _ if is_wide && is_cast => Some(object.into()),
                _ => self.unsupported("a change of type"),
            };
        }
        if behind(&found).is_some() {
            let (from, object) = self.opened(from, &found)?;
            return match object == *to && !self.is_owner(to) {
                true => Some(self.load(from, self.layout(to))),
                false => self.unsupported("this copy of a 'shared' object"),
            };
        }
        match (&found, self.varies(&found), self.varies(to)) {
            // The object keeps its table.
            (_, true, true) => Some(self.load(from, self.layout(to))),
            (Type::Value(class), false, true) => {
                let value = self.load(from, self.layout(&found));
                self.boxed(class, value)
            }
            (_, true, false) if is_cast => {
                let object = self.object_of(from);
                let value = self.load(object, self.layout(to));
                self.runtime("rob_free", &[object.into()]);
                Some(value)
            }
            _ => self.unsupported("a change of type"),
        }
    }

    /// A reference to a value, as one to a `to`.
    fn reference(
        &mut self,
        from: PointerValue<'c>,
        found: &Type,
        mutable: bool,
        to: &Ty,
        is_cast: bool,
    ) -> Option<BasicValueEnum<'c>> {
        let is_mutable = matches!(found, Type::Ref { mutable: true, .. });
        let (mut address, mut ty) = self.followed(from, found);
        if behind(&ty).is_some() && !matches!(to, Ty::Shared(_) | Ty::Weak(_)) {
            (address, ty) = self.opened(address, &ty)?;
        }
        let Type::Value(ty) = &ty else {
            return self.unsupported("a change of type");
        };
        if let (Some(from), Some(object)) = (
            behind(&Type::Value(ty.clone())),
            behind(&Type::Value(to.clone())),
        ) {
            let is_copied = self.unit.is_lent_handle(to, mutable);
            let pointer = address.get_type().into();
            let lent = |writer: &Self, handle: PointerValue<'c>| match is_copied {
                true => writer.load(handle, pointer),
                false => handle.into(),
            };
            return match (self.varies(&from), self.varies(&object)) {
                (true, true) => Some(address.into()),
                (false, false) if from == object => Some(lent(self, address)),
                // The second address of the handle is the handle of a known class.
                (true, false) if is_cast => {
                    let handle = self.second(address);
                    Some(lent(self, handle))
                }
                (false, true) if !mutable && !self.lends_handle() => {
                    let whole = Type::Value(to.clone());
                    let value = self.adapt(address, &Type::Value(ty.clone()), &whole, false)?;
                    let place = self.memory(value.get_type(), "");
                    self.store(place, value);
                    Some(place.into())
                }
                _ => self.unsupported("a change of type"),
            };
        }
        match (self.unit.varies(ty), self.unit.varies(to)) {
            (true, true) if mutable => {
                let layout = self.unit.object_type(true).into();
                if is_mutable {
                    return Some(self.load(from, layout));
                }
                let whole = self.load(address, self.unit.object_type(false).into());
                let whole = whole.into_struct_value();
                let half = |index| done(self.builder.build_extract_value(whole, index, ""));
                let parts = [half(0), half(1), address.into()];
                let mut whole = layout.into_struct_type().get_undef();
                for (index, part) in (0..).zip(parts) {
                    let filled = self.builder.build_insert_value(whole, part, index, "");
                    whole = done(filled).into_struct_value();
                }
                Some(whole.into())
            }
            (true, true) => Some(self.load(address, self.unit.object_type(false).into())),
            (false, true) => self.pair(ty, address, mutable.then_some(None)),
            (true, false) if is_cast => Some(self.object_of(address).into()),
            (false, false) if ty == to => Some(address.into()),
            _ => self.unsupported("a change of type"),
        }
    }

    /// Puts a value in an optional one.
    pub(crate) fn some(&self, value: BasicValueEnum<'c>, to: &Type) -> BasicValueEnum<'c> {
        let layout = self.layout(to);
        if layout.is_pointer_type() {
            return value;
        }
        let is_some = self.context.bool_type().const_int(1, false);
        let whole = layout.into_struct_type().get_undef();
        let whole = done(self.builder.build_insert_value(whole, is_some, 0, ""));
        let whole = done(self.builder.build_insert_value(whole, value, 1, ""));
        whole.into_struct_value().into()
    }

    /// Changes the type of a value.
    pub(crate) fn convert(&mut self, operand: &Operand, to: &Type) -> Option<BasicValueEnum<'c>> {
        if let Operand::Copy(place) | Operand::Move(place) = operand {
            let (address, found) = self.place(place)?;
            return self.adapt(address, &found, to, false);
        }
        let Some(inner) = content(to) else {
            return self.unsupported("a change of type");
        };
        let value = match options(&inner) {
            0 => self.operand(operand, &inner)?,
            _ => self.convert(operand, &inner)?,
        };
        Some(self.some(value, to))
    }

    // Operators

    pub(crate) fn unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        ty: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        let value = self.operand(operand, ty)?;
        Some(match (op, value) {
            (UnaryOp::Plus, value) => value,
            (UnaryOp::Not | UnaryOp::BitNot, BasicValueEnum::IntValue(value)) => {
                done(self.builder.build_not(value, "")).into()
            }
            (UnaryOp::Neg, BasicValueEnum::FloatValue(value)) => {
                done(self.builder.build_float_neg(value, "")).into()
            }
            (UnaryOp::Neg, BasicValueEnum::IntValue(value)) => match operand {
                // The smallest number is written with one that does not exist without the '-'.
                Operand::Literal(_) => value.const_neg().into(),
                _ => {
                    let zero = value.get_type().const_zero();
                    self.checked("ssub", zero, value).into()
                }
            },
            _ => return self.unsupported("this operator"),
        })
    }

    pub(crate) fn binary(
        &mut self,
        op: BinOp,
        a: &Operand,
        b: &Operand,
        to: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        if op == BinOp::Range {
            let int = Type::Value(Ty::Prim(Prim::Int));
            let whole = self.layout(to).into_struct_type().get_undef();
            let (first, last) = (self.operand(a, &int)?, self.operand(b, &int)?);
            let whole = done(self.builder.build_insert_value(whole, first, 0, ""));
            let whole = done(self.builder.build_insert_value(whole, last, 1, ""));
            return Some(whole.into_struct_value().into());
        }
        if op.is_shift() {
            let int = Type::Value(Ty::Prim(Prim::Int));
            let value = self.operand(a, to)?.into_int_value();
            let steps = self.operand(b, &int)?.into_int_value();
            return Some(self.shift(op, value, steps).into());
        }
        // A literal has the type of the other side.
        let ((a, ty), (b, _)) = match (a, b) {
            (Operand::Literal(_), Operand::Literal(_)) if is_arithmetic(op) || op.is_bitwise() => {
                (self.typed(a, to)?, self.typed(b, to)?)
            }
            (Operand::Literal(_), _) => {
                let b = self.address(b)?;
                (self.typed(a, &b.1)?, b)
            }
            (_, Operand::Literal(_)) => {
                let a = self.address(a)?;
                let b = self.typed(b, &a.1)?;
                (a, b)
            }
            _ => (self.address(a)?, self.address(b)?),
        };
        if op == BinOp::Add && ty == TEXT {
            let result = self.new_text();
            self.runtime("rob_text_add", &[result.into(), a.into()]);
            self.runtime("rob_text_add", &[result.into(), b.into()]);
            return Some(self.load(result, self.layout(&TEXT)));
        }
        if matches!(op, BinOp::Eq | BinOp::NotEq) {
            let is_same = self.equal(a, b, &ty)?;
            return Some(match op {
                BinOp::Eq => is_same.into(),
                _ => done(self.builder.build_not(is_same, "")).into(),
            });
        }
        if ty == TEXT {
            let order = self.order(a, b)?;
            let zero = order.get_type().const_zero();
            return self.integers(op, order, zero);
        }
        let layout = self.layout(&ty);
        match (self.load(a, layout), self.load(b, layout)) {
            (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => self.integers(op, a, b),
            (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => self.reals(op, a, b),
            _ => self.unsupported("this operator"),
        }
    }

    fn typed(&mut self, literal: &Operand, ty: &Type) -> Option<(PointerValue<'c>, Type)> {
        let value = self.operand(literal, ty)?;
        Some((self.fixed(value), ty.clone()))
    }

    fn integers(
        &mut self,
        op: BinOp,
        a: IntValue<'c>,
        b: IntValue<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let test = match op {
            BinOp::Add => return Some(self.checked("sadd", a, b).into()),
            BinOp::Sub => return Some(self.checked("ssub", a, b).into()),
            BinOp::Mul => return Some(self.checked("smul", a, b).into()),
            BinOp::Div | BinOp::Rem => return Some(self.divide(op, a, b).into()),
            BinOp::BitAnd => return Some(done(self.builder.build_and(a, b, "")).into()),
            BinOp::BitOr => return Some(done(self.builder.build_or(a, b, "")).into()),
            BinOp::BitXor => return Some(done(self.builder.build_xor(a, b, "")).into()),
            BinOp::Less => IntPredicate::SLT,
            BinOp::LessEq => IntPredicate::SLE,
            BinOp::Greater => IntPredicate::SGT,
            BinOp::GreaterEq => IntPredicate::SGE,
            _ => return self.unsupported("this operator"),
        };
        Some(self.compare(test, a, b).into())
    }

    /// An operation whose result must fit. In a program made for speed, it wraps.
    pub(crate) fn checked(&mut self, name: &str, a: IntValue<'c>, b: IntValue<'c>) -> IntValue<'c> {
        if self.unit.is_release {
            let result = match name {
                "sadd" => self.builder.build_int_add(a, b, ""),
                "ssub" => self.builder.build_int_sub(a, b, ""),
                _ => self.builder.build_int_mul(a, b, ""),
            };
            return done(result);
        }
        let name = format!("llvm.{name}.with.overflow");
        let function = Intrinsic::find(&name).expect("LLVM has this function");
        let function = function.get_declaration(&self.unit.module, &[a.get_type().into()]);
        let function = function.expect("it exists for every integer");
        let call = done(self.builder.build_call(function, &[a.into(), b.into()], ""));
        let both = call.try_as_basic_value().basic();
        let both = both.expect("it has a result").into_struct_value();
        let is_wrong = done(self.builder.build_extract_value(both, 1, ""));
        self.panic_if(is_wrong.into_int_value(), "the result is too large");
        done(self.builder.build_extract_value(both, 0, "")).into_int_value()
    }

    /// Only the last bits of the number of steps count, as in Java: moving an `Int` by 33 is moving
    /// it by 1.
    fn shift(&mut self, op: BinOp, value: IntValue<'c>, steps: IntValue<'c>) -> IntValue<'c> {
        let ty = value.get_type();
        let last = steps
            .get_type()
            .const_int(u64::from(ty.get_bit_width() - 1), false);
        let steps = done(self.builder.build_and(steps, last, ""));
        let steps = done(self.builder.build_int_cast_sign_flag(steps, ty, false, ""));
        done(match op {
            BinOp::Shl => self.builder.build_left_shift(value, steps, ""),
            _ => {
                let keeps_sign = op == BinOp::Shr;
                self.builder.build_right_shift(value, steps, keeps_sign, "")
            }
        })
    }

    fn divide(&mut self, op: BinOp, a: IntValue<'c>, b: IntValue<'c>) -> IntValue<'c> {
        let ty = a.get_type();
        let is_zero = self.compare(IntPredicate::EQ, b, ty.const_zero());
        self.panic_if(is_zero, "division by zero");
        // The smallest number divided by -1 does not fit, and the computer refuses it.
        let is_minus_one = self.compare(IntPredicate::EQ, b, ty.const_all_ones());
        if op == BinOp::Rem {
            let one = ty.const_int(1, false);
            let b = done(self.builder.build_select(is_minus_one, one, b, ""));
            return done(self.builder.build_int_signed_rem(a, b.into_int_value(), ""));
        }
        if self.unit.is_release {
            // `x / -1` is `-x`, which wraps.
            let minus = done(self.builder.build_int_neg(a, ""));
            let one = ty.const_int(1, false);
            let b = done(self.builder.build_select(is_minus_one, one, b, ""));
            let result = self.builder.build_int_signed_div(a, b.into_int_value(), "");
            let result = done(result);
            let result = self.builder.build_select(is_minus_one, minus, result, "");
            return done(result).into_int_value();
        }
        let smallest = ty.const_int(1 << (ty.get_bit_width() - 1), false);
        let is_smallest = self.compare(IntPredicate::EQ, a, smallest);
        let is_wrong = done(self.builder.build_and(is_minus_one, is_smallest, ""));
        self.panic_if(is_wrong, "the result is too large");
        done(self.builder.build_int_signed_div(a, b, ""))
    }

    fn reals(
        &mut self,
        op: BinOp,
        a: FloatValue<'c>,
        b: FloatValue<'c>,
    ) -> Option<BasicValueEnum<'c>> {
        let builder = &self.builder;
        let test = match op {
            BinOp::Add => return Some(done(builder.build_float_add(a, b, "")).into()),
            BinOp::Sub => return Some(done(builder.build_float_sub(a, b, "")).into()),
            BinOp::Mul => return Some(done(builder.build_float_mul(a, b, "")).into()),
            BinOp::Div => return Some(done(builder.build_float_div(a, b, "")).into()),
            BinOp::Rem => return Some(done(builder.build_float_rem(a, b, "")).into()),
            BinOp::Less => FloatPredicate::OLT,
            BinOp::LessEq => FloatPredicate::OLE,
            BinOp::Greater => FloatPredicate::OGT,
            BinOp::GreaterEq => FloatPredicate::OGE,
            _ => return self.unsupported("this operator"),
        };
        Some(done(builder.build_float_compare(test, a, b, "")).into())
    }

    // Texts

    /// An empty text, to complete.
    pub(crate) fn new_text(&self) -> PointerValue<'c> {
        let ty = self.layout(&TEXT);
        let text = self.memory(ty, "");
        self.store(text, ty.const_zero());
        text
    }

    /// `"a ${b}"`
    pub(crate) fn interpolate(&mut self, parts: &[TextPart]) -> Option<BasicValueEnum<'c>> {
        // A text that is given away goes on in its own memory.
        let (result, parts) = match parts.split_first() {
            Some((TextPart::Value(Operand::Move(first)), rest)) => match self.place(first)? {
                (place, TEXT) => (place, rest),
                _ => (self.new_text(), parts),
            },
            _ => (self.new_text(), parts),
        };
        for part in parts {
            match part {
                TextPart::Text(part) => self.add_fixed(result, part),
                TextPart::Value(operand) => {
                    let (address, ty) = self.address(operand)?;
                    self.add_text(result, address, &ty)?;
                }
            }
        }
        Some(self.load(result, self.layout(&TEXT)))
    }

    pub(crate) fn add_fixed(&mut self, to: PointerValue<'c>, part: &str) {
        let part = self.fixed(self.text(part));
        self.runtime("rob_text_add", &[to.into(), part.into()]);
    }

    // Panics

    /// Stops the program with this message.
    pub(crate) fn panic(&mut self, message: &str) {
        let message = self.fixed(self.text(message));
        self.panic_with(message);
    }

    pub(crate) fn panic_with(&mut self, message: PointerValue<'c>) {
        let name = format!("{}\0", self.name);
        let name = self.context.const_string(name.as_bytes(), false);
        let name = self.fixed(name.into());
        self.runtime("rob_panic", &[name.into(), message.into()]);
        done(self.builder.build_unreachable());
    }

    pub(crate) fn panic_if(&mut self, test: IntValue<'c>, message: &str) {
        let (wrong, right) = (self.new_block("panic"), self.new_block("ok"));
        self.branch(test, wrong, right);
        self.builder.position_at_end(wrong);
        self.panic(message);
        self.builder.position_at_end(right);
    }
}

fn is_arithmetic(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
    )
}

/// The number of `?` in a type.
fn options(ty: &Type) -> usize {
    match (ty, content(ty)) {
        (_, Some(inner)) => 1 + options(&inner),
        (Type::Ref { ty, .. }, _) => options(&Type::Value(ty.clone())),
        _ => 0,
    }
}

/// Whether two types are the same, even if only one of them allows changes.
fn is_same(a: &Type, b: &Type) -> bool {
    if let (Type::Ref { ty: a, .. }, Type::Ref { ty: b, .. }) = (a, b) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (content(a), content(b)) {
        return is_same(&a, &b);
    }
    if let (Some(a), Some(b)) = (items(a), items(b)) {
        return a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| is_same(a, b));
    }
    a == b
}

/// The type checker made sure that the literal is right for the type.
fn literal_value<'c>(literal: &Literal, ty: BasicTypeEnum<'c>) -> BasicValueEnum<'c> {
    match (literal, ty) {
        (Literal::Int(value), BasicTypeEnum::IntType(ty)) => ty.const_int(*value, false).into(),
        (Literal::Int(value), BasicTypeEnum::FloatType(ty)) => ty.const_float(*value as f64).into(),
        (Literal::Float(value), BasicTypeEnum::FloatType(ty)) => ty.const_float(*value).into(),
        (Literal::Char(value), BasicTypeEnum::IntType(ty)) => {
            ty.const_int(u64::from(u32::from(*value)), false).into()
        }
        (Literal::Bool(value), BasicTypeEnum::IntType(ty)) => {
            ty.const_int(u64::from(*value), false).into()
        }
        (_, ty) => ty.const_zero(),
    }
}
