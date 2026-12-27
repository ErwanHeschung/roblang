//! The MIR as text, for the people who work on the compiler.

use std::collections::HashMap;
use std::fmt::{self, Write};

use rob_ast::Literal;
use rob_types::Ty;

use crate::{
    Callee, Drop, End, Function, Local, LocalId, Object, Operand, Place, Program, Root,
    StatementKind, Step, TextPart, Type, TypeInfo, TypeKind, Value, Virtual,
};

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Value(ty) => write!(f, "{ty}"),
            Type::Ref { mutable, ty } => {
                let mark = if *mutable { "mut " } else { "" };
                match ty {
                    // Not the same as an optional reference.
                    Ty::Option(_) => write!(f, "&{mark}({ty})"),
                    _ => write!(f, "&{mark}{ty}"),
                }
            }
            Type::Option(inner) => write!(f, "{inner}?"),
            Type::Tuple(items) => {
                let items: Vec<String> = items.iter().map(Type::to_string).collect();
                write!(f, "({})", items.join(", "))
            }
            Type::Iterator { item, is_owner, .. } => {
                write!(f, "each {}{item}", if *is_owner { "move " } else { "" })
            }
            Type::Generator(item) => write!(f, "each {item}"),
            Type::Body(item) => write!(f, "body({item})"),
            Type::Lock(content) => write!(f, "lock({content})"),
        }
    }
}

struct Writer<'f> {
    locals: &'f [Local],
    /// How many locals have each name.
    counts: HashMap<&'f str, usize>,
}

impl<'f> Writer<'f> {
    fn new(locals: &'f [Local]) -> Self {
        let mut counts = HashMap::new();
        for local in locals {
            *counts.entry(&local.name[..]).or_default() += 1;
        }
        Self { locals, counts }
    }

    fn local(&self, id: LocalId) -> String {
        let name = &self.locals[id.0].name;
        match name.is_empty() {
            true => format!("_{}", id.0),
            false if self.counts[&name[..]] > 1 => format!("{name}_{}", id.0),
            false => name.clone(),
        }
    }

    fn place(&self, place: &Place) -> String {
        let mut text = match &place.root {
            Root::Local(id) => self.local(*id),
            Root::Global(name) => name.clone(),
        };
        for step in &place.path {
            match step {
                Step::Field(name) => write!(text, ".{name}"),
                Step::Item(index) => write!(text, ".{index}"),
                Step::Some => write!(text, "!"),
                Step::Variant(name, index) => write!(text, ".{name}.{index}"),
                Step::Deref => write!(text, "^"),
            }
            .expect("a string can grow");
        }
        text
    }

    fn operand(&self, operand: &Operand) -> String {
        match operand {
            Operand::Copy(place) => self.place(place),
            Operand::Move(place) => format!("move {}", self.place(place)),
            Operand::Literal(literal) => match literal {
                Literal::Int(value) => value.to_string(),
                Literal::Float(value) => format!("{value:?}"),
                Literal::Char(value) => format!("{value:?}"),
                Literal::Bool(value) => value.to_string(),
                Literal::Unit => "()".to_owned(),
            },
            Operand::Text(text) => format!("{text:?}"),
            Operand::None => "None".to_owned(),
        }
    }

    fn operands(&self, operands: &[Operand]) -> String {
        let operands: Vec<String> = operands.iter().map(|o| self.operand(o)).collect();
        operands.join(", ")
    }

    fn value(&self, value: &Value) -> String {
        let one = |operand| self.operand(operand);
        match value {
            Value::Use(operand) => one(operand),
            Value::Lend { place, mutable } => {
                format!(
                    "&{}{}",
                    if *mutable { "mut " } else { "" },
                    self.place(place)
                )
            }
            Value::Share(place) => format!("share {}", self.place(place)),
            Value::Unary(op, operand) => format!("{}{}", op.symbol(), one(operand)),
            Value::Binary(op, a, b) => format!("{} {} {}", one(a), op.symbol(), one(b)),
            Value::Convert(operand) => format!("convert {}", one(operand)),
            Value::Cast(operand) => format!("cast {}", one(operand)),
            Value::IsType(operand, ty) => format!("{} is {ty}", one(operand)),
            Value::IsSome(place) => format!("{} is Some", self.place(place)),
            Value::IsVariant(place, name) => format!("{} is {name}", self.place(place)),
            Value::Empty(_) => "empty object".to_owned(),
            Value::Variant(name, fields) => format!("{name}({})", self.operands(fields)),
            Value::Tuple(items) => format!("({})", self.operands(items)),
            Value::Shared(operand) => format!("shared {}", one(operand)),
            Value::Weak(operand) => format!("weak {}", one(operand)),
            Value::Lambda(name, captures) => format!("lambda {name}({})", self.operands(captures)),
            Value::Text(parts) => {
                let parts = parts.iter().map(|part| match part {
                    TextPart::Text(text) => format!("{text:?}"),
                    TextPart::Value(value) => one(value),
                });
                format!("text {}", parts.collect::<Vec<_>>().join(" + "))
            }
            Value::Iterate(operand) => format!("each of {}", one(operand)),
            Value::Each(callee, args) => {
                format!("each {}({})", self.callee(callee), self.operands(args))
            }
        }
    }

    fn drop(&self, drop: &Drop) -> String {
        let mut text = format!("drop {}", self.place(&drop.place));
        for (path, gone) in &drop.parts {
            let place = Place {
                root: drop.place.root.clone(),
                path: path.clone(),
            };
            write!(text, " except {}", self.place(&place)).expect("a string can grow");
            if let Some(gone) = gone {
                write!(text, " if {}", self.local(*gone)).expect("a string can grow");
            }
        }
        if let Some(gone) = drop.gone {
            write!(text, " unless {}", self.local(gone)).expect("a string can grow");
        }
        text
    }

    fn callee(&self, callee: &Callee) -> String {
        match callee {
            Callee::Function(name) => name.clone(),
            Callee::Built(name) => format!("std {name}"),
            Callee::Native(name, _) => format!("native {name}"),
            Callee::Virtual(name) => format!("virtual {name}"),
            Callee::Value(value, _) => format!("call {}", self.operand(value)),
            Callee::Body(body) => format!("yield {}", self.local(*body)),
        }
    }

    fn end(&self, end: &End) -> String {
        match end {
            End::Goto(to) => format!("goto b{}", to.0),
            End::If(condition, then, otherwise) => format!(
                "if {} goto b{} else b{}",
                self.operand(condition),
                then.0,
                otherwise.0
            ),
            End::Call {
                callee,
                args,
                result,
                next,
                error,
            } => {
                let callee = self.callee(callee);
                let mut text = format!(
                    "{} = {callee}({}) -> b{}",
                    self.local(*result),
                    self.operands(args),
                    next.0
                );
                if let Some((local, block)) = error {
                    write!(text, ", error {} -> b{}", self.local(*local), block.0)
                        .expect("a string can grow");
                }
                text
            }
            End::Next {
                from,
                item,
                next,
                end,
            } => format!(
                "{} = next {} -> b{}, end b{}",
                self.local(*item),
                self.local(*from),
                next.0,
                end.0
            ),
            End::Return => "return".to_owned(),
            End::Throw(error) => format!("throw {}", self.operand(error)),
            End::Panic(message) => format!("panic {message:?}"),
            End::Unreachable => "unreachable".to_owned(),
        }
    }
}

/// A place, with the names of the function.
pub(crate) fn place_text(function: &Function, place: &Place) -> String {
    let locals = &function.locals;
    Writer::new(locals).place(place)
}

fn function(out: &mut String, function: &Function) -> fmt::Result {
    let writer = Writer::new(&function.locals);
    let show = |id: usize| format!("{}: {}", writer.local(LocalId(id)), function.locals[id].ty);
    let signature = function.params + function.captures;
    let params: Vec<String> = (1..=function.params).map(show).collect();
    let captures: Vec<String> = (function.params + 1..=signature).map(show).collect();
    let captures = match captures.is_empty() {
        true => String::new(),
        false => format!(" [{}]", captures.join(", ")),
    };
    write!(
        out,
        "fun {}{captures}({}): {}",
        function.name,
        params.join(", "),
        function.locals[0].ty
    )?;
    if let Some(error) = &function.throws {
        write!(out, " throws {error}")?;
    }
    writeln!(out)?;
    for id in signature + 1..function.locals.len() {
        writeln!(out, "    {}", show(id))?;
    }
    for (id, block) in function.blocks.iter().enumerate() {
        writeln!(out, "  b{id}:")?;
        for statement in &block.statements {
            let text = match &statement.kind {
                StatementKind::Set(place, value) => {
                    format!("{} = {}", writer.place(place), writer.value(value))
                }
                StatementKind::Drop(drop) => writer.drop(drop),
                StatementKind::Leave(from) => format!("leave {}", writer.local(*from)),
            };
            writeln!(out, "    {text}")?;
        }
        writeln!(out, "    {}", writer.end(&block.end))?;
    }
    Ok(())
}

fn type_info(out: &mut String, info: &TypeInfo) -> fmt::Result {
    match &info.kind {
        TypeKind::Class(fields) => {
            let open = if info.varies { "open " } else { "" };
            writeln!(out, "{open}class {}", info.ty)?;
            for (name, ty) in fields {
                writeln!(out, "    {name}: {ty}")?;
            }
        }
        TypeKind::Interface => writeln!(out, "interface {}", info.ty)?,
        TypeKind::Enum(variants) => {
            writeln!(out, "enum {}", info.ty)?;
            for (name, types) in variants {
                let types: Vec<String> = types.iter().map(Ty::to_string).collect();
                writeln!(out, "    {name}({})", types.join(", "))?;
            }
        }
    }
    for (_, function) in &info.written {
        writeln!(out, "    fun {function}")?;
    }
    writeln!(out)
}

fn virtual_method(out: &mut String, method: &Virtual) -> fmt::Result {
    let params: Vec<String> = method.params.iter().map(Type::to_string).collect();
    let params = params.join(", ");
    write!(out, "virtual {}({params}): {}", method.name, method.result)?;
    if let Some(error) = &method.throws {
        write!(out, " throws {error}")?;
    }
    writeln!(out, "\n")
}

fn object_info(out: &mut String, object: &Object) -> fmt::Result {
    let supertypes: Vec<String> = object.supertypes.iter().map(Ty::to_string).collect();
    writeln!(out, "object {}: {}", object.ty, supertypes.join(", "))?;
    for (method, function) in &object.methods {
        writeln!(out, "    {method} = {function}")?;
    }
    writeln!(out)
}

pub fn to_text(program: &Program) -> String {
    let mut out = String::new();
    for info in &program.types {
        type_info(&mut out, info).expect("a string can grow");
    }
    for method in &program.virtuals {
        virtual_method(&mut out, method).expect("a string can grow");
    }
    for object in &program.objects {
        object_info(&mut out, object).expect("a string can grow");
    }
    for global in &program.globals {
        writeln!(out, "global {}: {}\n", global.name, global.ty).expect("a string can grow");
    }
    for (index, item) in program.functions.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        function(&mut out, item).expect("a string can grow");
    }
    out
}
