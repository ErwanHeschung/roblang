//! Writes the code of values: literals, operators, texts, and what is done to each part of a value.

use inkwell::intrinsics::Intrinsic;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FloatValue, IntValue, PointerValue};
use inkwell::{FloatPredicate, IntPredicate};
use rob_ast::{BinOp, Literal, UnaryOp};
use rob_mir::{LocalId, Operand, Step, TextPart, Type};
use rob_types::{Prim, Ty};

use crate::function::{done, Writer};
use crate::layout::{content, items, text};

/// The parts of a value that `drop` must keep: always, or only if the flag is true.
type Parts<'a> = [(&'a [Step], Option<LocalId>)];

const TEXT: Type = Type::Value(Ty::Prim(Prim::String));

impl<'c> Writer<'c, '_> {
    // Operands

    /// The value of an operand that goes in a place of type `ty`.
    pub(crate) fn operand(&mut self, operand: &Operand, ty: &Type) -> Option<BasicValueEnum<'c>> {
        let layout = self.layout(ty);
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                let (address, found) = self.place(place)?;
                if self.layout(&found) != layout {
                    return self.unsupported("a change of type");
                }
                Some(self.load(address, layout))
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
    fn fixed(&self, value: BasicValueEnum<'c>) -> PointerValue<'c> {
        let global = self.module.add_global(value.get_type(), None, "fixed");
        global.set_initializer(&value);
        global.set_constant(true);
        global.set_linkage(inkwell::module::Linkage::Private);
        global.as_pointer_value()
    }

    fn text(&self, content: &str) -> BasicValueEnum<'c> {
        let long = self.context.i64_type();
        let bytes = self.context.const_string(content.as_bytes(), false);
        let data = self.fixed(bytes.into());
        let length = long.const_int(content.len() as u64, false);
        let parts = [data.into(), length.into(), long.const_zero().into()];
        text(self.context).const_named_struct(&parts).into()
    }

    /// Borrows a value for a place of type `to`.
    pub(crate) fn lend(
        &mut self,
        from: PointerValue<'c>,
        found: &Type,
        to: &Type,
    ) -> Option<BasicValueEnum<'c>> {
        if let Type::Ref { .. } = to {
            return Some(self.followed(from, found).0.into());
        }
        if self.layout(found) == self.layout(to) && !matches!(to, Type::Option(_) | Type::Tuple(_))
        {
            return Some(self.load(from, self.layout(to)));
        }
        // An optional value or a tuple becomes one whose parts are borrowed.
        let mut whole = self.layout(to).into_struct_type().get_undef();
        let parts = match (content(found), content(to), items(found), items(to)) {
            (Some(found), Some(to), ..) => vec![(1, found, to)],
            (_, _, Some(found), Some(to)) => {
                let parts = found.into_iter().zip(to).enumerate();
                parts
                    .map(|(index, (found, to))| (index, found, to))
                    .collect()
            }
            _ => return self.unsupported("a change of type"),
        };
        if content(to).is_some() {
            let is_some = self.is_some(from, found);
            whole =
                done(self.builder.build_insert_value(whole, is_some, 0, "")).into_struct_value();
        }
        for (index, part, to) in parts {
            let part = self.lend(self.part(from, found, index), &part, &to)?;
            let index = u32::try_from(index).expect("a value has few parts");
            whole =
                done(self.builder.build_insert_value(whole, part, index, "")).into_struct_value();
        }
        Some(whole.into())
    }

    /// Changes the type of a value. For now, only to put it in an optional one.
    pub(crate) fn convert(&mut self, operand: &Operand, to: &Type) -> Option<BasicValueEnum<'c>> {
        let Some(inner) = content(to) else {
            return self.unsupported("a change of type");
        };
        let value = self.operand(operand, &inner)?;
        let is_some = self.context.bool_type().const_int(1, false);
        let whole = self.layout(to).into_struct_type().get_undef();
        let whole = done(self.builder.build_insert_value(whole, is_some, 0, ""));
        let whole = done(self.builder.build_insert_value(whole, value, 1, ""));
        Some(whole.into_struct_value().into())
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
            (UnaryOp::Not, BasicValueEnum::IntValue(value)) => {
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
        // A literal has the type of the other side.
        let ((a, ty), (b, _)) = match (a, b) {
            (Operand::Literal(_), Operand::Literal(_)) if is_arithmetic(op) => {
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
            let order = self.runtime("rob_text_compare", &[a.into(), b.into()])?;
            let order = order.into_int_value();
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
            BinOp::Less => IntPredicate::SLT,
            BinOp::LessEq => IntPredicate::SLE,
            BinOp::Greater => IntPredicate::SGT,
            BinOp::GreaterEq => IntPredicate::SGE,
            _ => return self.unsupported("this operator"),
        };
        Some(self.compare(test, a, b).into())
    }

    /// An operation whose result must fit. In an executable made for speed, it will wrap (#34).
    fn checked(&mut self, name: &str, a: IntValue<'c>, b: IntValue<'c>) -> IntValue<'c> {
        let name = format!("llvm.{name}.with.overflow");
        let function = Intrinsic::find(&name).expect("LLVM has this function");
        let function = function.get_declaration(self.module, &[a.get_type().into()]);
        let function = function.expect("it exists for every integer");
        let call = done(self.builder.build_call(function, &[a.into(), b.into()], ""));
        let both = call.try_as_basic_value().basic();
        let both = both.expect("it has a result").into_struct_value();
        let is_wrong = done(self.builder.build_extract_value(both, 1, ""));
        self.panic_if(is_wrong.into_int_value(), "the result is too large");
        done(self.builder.build_extract_value(both, 0, "")).into_int_value()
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

    // What is done to each part of a value

    /// Whether two values of the same type are equal.
    pub(crate) fn equal(
        &mut self,
        a: PointerValue<'c>,
        b: PointerValue<'c>,
        ty: &Type,
    ) -> Option<IntValue<'c>> {
        let (a, _) = self.followed(a, ty);
        let (b, ty) = self.followed(b, ty);
        let bool = self.context.bool_type();
        if let Some(inner) = content(&ty) {
            let is_a = self.is_some(a, &ty);
            let is_b = self.is_some(b, &ty);
            let result = self.memory(bool.into(), "");
            let is_same = self.compare(IntPredicate::EQ, is_a, is_b);
            self.store(result, is_same);
            let are_both = done(self.builder.build_and(is_a, is_b, ""));
            self.when(are_both, |writer| {
                let (a, b) = (writer.part(a, &ty, 1), writer.part(b, &ty, 1));
                let is_same = writer.equal(a, b, &inner)?;
                writer.store(result, is_same);
                Some(())
            })?;
            return Some(self.load(result, bool.into()).into_int_value());
        }
        if let Some(items) = items(&ty) {
            let mut all = bool.const_int(1, false);
            for (index, item) in items.iter().enumerate() {
                let (a, b) = (self.part(a, &ty, index), self.part(b, &ty, index));
                let is_same = self.equal(a, b, item)?;
                all = done(self.builder.build_and(all, is_same, ""));
            }
            return Some(all);
        }
        if ty == TEXT {
            let order = self.runtime("rob_text_compare", &[a.into(), b.into()])?;
            let order = order.into_int_value();
            let zero = order.get_type().const_zero();
            return Some(self.compare(IntPredicate::EQ, order, zero));
        }
        if ty == Type::Value(Ty::Prim(Prim::Unit)) {
            return Some(bool.const_int(1, false));
        }
        let layout = self.layout(&ty);
        match (self.load(a, layout), self.load(b, layout)) {
            (BasicValueEnum::IntValue(a), BasicValueEnum::IntValue(b)) => {
                Some(self.compare(IntPredicate::EQ, a, b))
            }
            (BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => {
                let test = FloatPredicate::OEQ;
                Some(done(self.builder.build_float_compare(test, a, b, "")))
            }
            _ => self.unsupported("this comparison"),
        }
    }

    /// Destroys a value, without some of its parts.
    pub(crate) fn drop(
        &mut self,
        address: PointerValue<'c>,
        ty: &Type,
        kept: &Parts,
    ) -> Option<()> {
        let mut flag = None;
        for (path, gone) in kept {
            if path.is_empty() {
                match gone {
                    None => return Some(()),
                    // At most one: a value is given away once.
                    gone => flag = *gone,
                }
            }
        }
        if flag.is_some() {
            let rest = kept.iter().filter(|(path, _)| !path.is_empty()).copied();
            let rest: Vec<_> = rest.collect();
            return self.unless(flag, |writer| writer.drop(address, ty, &rest));
        }
        let inside = |step: &Step| -> Vec<_> {
            let kept = kept.iter().filter(|(path, _)| path[0] == *step);
            kept.map(|(path, gone)| (&path[1..], *gone)).collect()
        };
        if *ty == TEXT {
            self.runtime("rob_text_free", &[address.into()]);
        } else if let Some(inner) = content(ty).filter(is_owner) {
            let is_some = self.is_some(address, ty);
            let kept = inside(&Step::Some);
            self.when(is_some, |writer| {
                writer.drop(writer.part(address, ty, 1), &inner, &kept)
            })?;
        } else if let Some(items) = items(ty) {
            for (index, item) in items.iter().enumerate().filter(|(_, item)| is_owner(item)) {
                let kept = inside(&Step::Item(index));
                self.drop(self.part(address, ty, index), item, &kept)?;
            }
        }
        Some(())
    }

    // Texts

    /// An empty text, to complete.
    fn new_text(&self) -> PointerValue<'c> {
        let ty = self.layout(&TEXT);
        let text = self.memory(ty, "");
        self.store(text, ty.const_zero());
        text
    }

    /// `"a ${b}"`
    pub(crate) fn interpolate(&mut self, parts: &[TextPart]) -> Option<BasicValueEnum<'c>> {
        let result = self.new_text();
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

    fn add_fixed(&mut self, to: PointerValue<'c>, part: &str) {
        let part = self.fixed(self.text(part));
        self.runtime("rob_text_add", &[to.into(), part.into()]);
    }

    /// Adds a value at the end of a text.
    pub(crate) fn add_text(
        &mut self,
        to: PointerValue<'c>,
        address: PointerValue<'c>,
        ty: &Type,
    ) -> Option<()> {
        let (address, ty) = self.followed(address, ty);
        if let Some(inner) = content(&ty) {
            let is_some = self.is_some(address, &ty);
            let is_none = done(self.builder.build_not(is_some, ""));
            self.when(is_none, |writer| {
                writer.add_fixed(to, "None");
                Some(())
            })?;
            return self.when(is_some, |writer| {
                writer.add_fixed(to, "Some(");
                writer.add_text(to, writer.part(address, &ty, 1), &inner)?;
                writer.add_fixed(to, ")");
                Some(())
            });
        }
        if let Some(items) = items(&ty) {
            for (index, item) in items.iter().enumerate() {
                self.add_fixed(to, if index == 0 { "(" } else { ", " });
                self.add_text(to, self.part(address, &ty, index), item)?;
            }
            self.add_fixed(to, ")");
            return Some(());
        }
        let Type::Value(Ty::Prim(prim)) = ty else {
            return self.unsupported("the text of this value");
        };
        let (name, value) = match prim {
            Prim::Unit | Prim::Nothing => {
                self.add_fixed(to, "()");
                return Some(());
            }
            Prim::String => ("rob_text_add", address.into()),
            Prim::Bool => {
                let bool = self.context.bool_type();
                let value = self.load(address, bool.into()).into_int_value();
                let yes = self.fixed(self.text("true"));
                let no = self.fixed(self.text("false"));
                let text = done(self.builder.build_select(value, yes, no, ""));
                ("rob_text_add", text)
            }
            Prim::Byte | Prim::Short | Prim::Int | Prim::Long => {
                let value = self.load(address, self.layout(&ty)).into_int_value();
                let long = self.context.i64_type();
                let value = done(self.builder.build_int_cast_sign_flag(value, long, true, ""));
                ("rob_text_add_int", value.into())
            }
            Prim::Char => ("rob_text_add_char", self.load(address, self.layout(&ty))),
            Prim::Float => ("rob_text_add_float", self.load(address, self.layout(&ty))),
            Prim::Double => ("rob_text_add_double", self.load(address, self.layout(&ty))),
        };
        self.runtime(name, &[to.into(), value]);
        Some(())
    }

    // Panics

    /// Stops the program with this message.
    pub(crate) fn panic(&mut self, message: &str) {
        let message = self.fixed(self.text(message));
        self.panic_with(message);
    }

    pub(crate) fn panic_with(&mut self, message: PointerValue<'c>) {
        let name = format!("{}\0", self.code.name);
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

/// Whether a value of this type has something to destroy.
fn is_owner(ty: &Type) -> bool {
    match (content(ty), items(ty)) {
        (Some(inner), _) => is_owner(&inner),
        (_, Some(items)) => items.iter().any(is_owner),
        _ => !matches!(ty, Type::Ref { .. } | Type::Value(Ty::Prim(_))) || *ty == TEXT,
    }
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
