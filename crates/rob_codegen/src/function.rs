//! Writes the LLVM code of one function.
//!
//! Each local has a place in the memory of the function, and LLVM moves it to a register when it
//! optimizes. A `Unit` local has none: it contains nothing.

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};
use rob_ast::Literal;
use rob_mir::{BlockId, End, Function, LocalId, Operand, Place, Root, Statement, Type, Value};
use rob_types::{Prim, Ty};

/// Why the functions of the builder cannot fail.
pub(crate) const POSITION: &str = "the builder is inside a block, and the types are right";

/// The name of a function in the executable. `main` is the one that the system calls.
pub(crate) fn symbol(name: &str) -> String {
    format!("rob.{name}")
}

/// The type of a local. `None` if it contains nothing.
struct Layout<'c>(Option<BasicTypeEnum<'c>>);

struct Writer<'c, 'p> {
    context: &'c Context,
    builder: Builder<'c>,
    code: &'p Function,
    /// Where each local is.
    locals: Vec<Option<(PointerValue<'c>, BasicTypeEnum<'c>)>>,
    blocks: Vec<BasicBlock<'c>>,
    /// What cannot be translated yet.
    missing: Vec<String>,
}

/// Adds a function to the module, or says what it cannot translate.
pub(crate) fn translate<'c>(
    context: &'c Context,
    module: &Module<'c>,
    code: &Function,
) -> Result<(), Vec<String>> {
    let mut missing = Vec::new();
    if code.throws.is_some() {
        missing.push("a function that throws".to_owned());
    }
    if code.captures > 0 {
        missing.push("a lambda".to_owned());
    }
    let mut layouts = Vec::new();
    for local in &code.locals {
        match layout(context, &local.ty) {
            Some(layout) => layouts.push(layout),
            None => missing.push(format!("the type '{}'", local.ty)),
        }
    }
    missing.dedup();
    if !missing.is_empty() {
        return Err(missing);
    }

    let function = declare(context, module, code, &layouts);
    let builder = context.create_builder();
    let start = context.append_basic_block(function, "start");
    let blocks = 0..code.blocks.len();
    let blocks: Vec<_> = blocks
        .map(|index| context.append_basic_block(function, &format!("b{index}")))
        .collect();
    builder.position_at_end(start);
    let locals = layouts.iter().zip(&code.locals).map(|(layout, local)| {
        let ty = layout.0?;
        let place = builder.build_alloca(ty, &local.name).expect(POSITION);
        Some((place, ty))
    });
    let locals: Vec<_> = locals.collect();
    let params = locals[1..=code.params].iter().flatten();
    for ((place, _), value) in params.zip(function.get_param_iter()) {
        builder.build_store(*place, value).expect(POSITION);
    }
    builder
        .build_unconditional_branch(blocks[0])
        .expect(POSITION);

    let mut writer = Writer {
        context,
        builder,
        code,
        locals,
        blocks,
        missing,
    };
    writer.blocks();
    match writer.missing.is_empty() {
        true => Ok(()),
        false => Err(writer.missing),
    }
}

fn declare<'c>(
    context: &'c Context,
    module: &Module<'c>,
    code: &Function,
    layouts: &[Layout<'c>],
) -> FunctionValue<'c> {
    let params = layouts[1..=code.params].iter().filter_map(|l| l.0);
    let params: Vec<BasicMetadataTypeEnum> = params.map(Into::into).collect();
    let ty = match layouts[0].0 {
        Some(result) => result.fn_type(&params, false),
        None => context.void_type().fn_type(&params, false),
    };
    module.add_function(&symbol(&code.name), ty, Some(Linkage::Internal))
}

/// `None` if the type cannot be translated yet.
fn layout<'c>(context: &'c Context, ty: &Type) -> Option<Layout<'c>> {
    let Type::Value(Ty::Prim(prim)) = ty else {
        return None;
    };
    Some(Layout(Some(match prim {
        Prim::Byte => context.i8_type().into(),
        Prim::Short => context.i16_type().into(),
        Prim::Int | Prim::Char => context.i32_type().into(),
        Prim::Long => context.i64_type().into(),
        Prim::Float => context.f32_type().into(),
        Prim::Double => context.f64_type().into(),
        Prim::Bool => context.bool_type().into(),
        Prim::Unit => return Some(Layout(None)),
        Prim::String | Prim::Nothing => return None,
    })))
}

impl<'c> Writer<'c, '_> {
    fn blocks(&mut self) {
        let code = self.code;
        for (index, block) in code.blocks.iter().enumerate() {
            self.builder.position_at_end(self.blocks[index]);
            for statement in &block.statements {
                self.statement(statement);
            }
            self.end(&block.end);
        }
    }

    /// Notes what cannot be translated yet, once.
    fn unsupported(&mut self, what: &str) {
        if !self.missing.iter().any(|known| known == what) {
            self.missing.push(what.to_owned());
        }
    }

    fn statement(&mut self, statement: &Statement) {
        let Statement::Set(to, value) = statement else {
            return self.unsupported("the end of a value");
        };
        let Some(to) = self.local(to) else {
            return self.unsupported("a part of a value");
        };
        let Some((place, ty)) = self.locals[to.0] else {
            return;
        };
        let operand = match value {
            Value::Use(operand) => operand,
            Value::Unary(..) | Value::Binary(..) => return self.unsupported("an operator"),
            _ => return self.unsupported("this kind of value"),
        };
        if let Some(value) = self.operand(operand, ty) {
            self.builder.build_store(place, value).expect(POSITION);
        }
    }

    fn end(&mut self, end: &End) {
        match end {
            End::Goto(to) => {
                let to = self.block(*to);
                self.builder.build_unconditional_branch(to).expect(POSITION);
            }
            End::Return => {
                let result = self.locals[0].map(|(place, ty)| self.load(place, ty));
                match &result {
                    Some(result) => self.builder.build_return(Some(result)),
                    None => self.builder.build_return(None),
                }
                .expect(POSITION);
            }
            End::Unreachable => {
                self.builder.build_unreachable().expect(POSITION);
            }
            End::If(..) => self.unsupported("a condition"),
            End::Call { .. } => self.unsupported("a call"),
            End::Next { .. } => self.unsupported("a loop"),
            End::Throw(_) => self.unsupported("an error"),
            End::Panic(_) => self.unsupported("a stop of the program"),
        }
    }

    fn block(&self, id: BlockId) -> BasicBlock<'c> {
        self.blocks[id.0]
    }

    fn load(&self, place: PointerValue<'c>, ty: BasicTypeEnum<'c>) -> BasicValueEnum<'c> {
        self.builder.build_load(ty, place, "").expect(POSITION)
    }

    /// The local that this place is, if it is a whole one.
    fn local(&self, place: &Place) -> Option<LocalId> {
        match place.root {
            Root::Local(id) if place.path.is_empty() => Some(id),
            _ => None,
        }
    }

    /// The value of an operand that goes in a place of type `ty`.
    fn operand(&mut self, operand: &Operand, ty: BasicTypeEnum<'c>) -> Option<BasicValueEnum<'c>> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                let Some(local) = self.local(place) else {
                    self.unsupported("a part of a value");
                    return None;
                };
                let (place, ty) = self.locals[local.0]?;
                Some(self.load(place, ty))
            }
            Operand::Literal(literal) => self.literal(literal, ty),
            Operand::Text(_) => {
                self.unsupported("a text");
                None
            }
            Operand::None => {
                self.unsupported("'None'");
                None
            }
        }
    }

    fn literal(&self, literal: &Literal, ty: BasicTypeEnum<'c>) -> Option<BasicValueEnum<'c>> {
        Some(match (literal, ty) {
            (Literal::Int(value), BasicTypeEnum::IntType(ty)) => {
                // The type checker refuses a number that does not fit.
                ty.const_int(*value, false).into()
            }
            (Literal::Int(value), BasicTypeEnum::FloatType(ty)) => {
                ty.const_float(*value as f64).into()
            }
            (Literal::Float(value), BasicTypeEnum::FloatType(ty)) => ty.const_float(*value).into(),
            (Literal::Char(value), _) => {
                let code = u64::from(u32::from(*value));
                self.context.i32_type().const_int(code, false).into()
            }
            (Literal::Bool(value), _) => {
                let value = u64::from(*value);
                self.context.bool_type().const_int(value, false).into()
            }
            _ => return None,
        })
    }
}
