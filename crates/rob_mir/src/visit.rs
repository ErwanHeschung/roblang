//! Reading or changing every local of a function.

use crate::{
    BlockId, Callee, Drop, End, LocalId, Operand, Place, Root, Statement, StatementKind, TextPart,
    Value,
};

type Visit<'v> = &'v mut dyn FnMut(&mut LocalId);

fn place(place: &mut Place, visit: Visit) {
    if let Root::Local(id) = &mut place.root {
        visit(id);
    }
}

fn operand(operand: &mut Operand, visit: Visit) {
    if let Operand::Copy(at) | Operand::Move(at) = operand {
        place(at, visit);
    }
}

pub(crate) fn drop_locals(drop: &mut Drop, visit: Visit) {
    place(&mut drop.place, visit);
    drop_flags(drop, visit);
}

pub(crate) fn drop_flags(drop: &mut Drop, visit: Visit) {
    let parts = drop.parts.iter_mut().map(|(_, flag)| flag);
    for flag in parts.chain([&mut drop.gone]).flatten() {
        visit(flag);
    }
}

pub(crate) fn value(value: &mut Value, visit: Visit) {
    match value {
        Value::Use(from)
        | Value::Unary(_, from)
        | Value::Convert(from)
        | Value::Cast(from)
        | Value::IsType(from, _)
        | Value::Shared(from)
        | Value::Weak(from)
        | Value::Iterate(from) => operand(from, visit),
        Value::Lend { place: at, .. }
        | Value::Share(at)
        | Value::IsSome(at)
        | Value::IsVariant(at, _) => place(at, visit),
        Value::Binary(_, a, b) => {
            operand(a, visit);
            operand(b, visit);
        }
        Value::Empty(_) => {}
        Value::Variant(_, all)
        | Value::Tuple(all)
        | Value::Lambda(_, all)
        | Value::Each(_, all) => {
            all.iter_mut().for_each(|from| operand(from, visit));
        }
        Value::Text(parts) => {
            for part in parts {
                if let TextPart::Value(from) = part {
                    operand(from, visit);
                }
            }
        }
    }
}

pub(crate) fn statement(statement: &mut Statement, visit: Visit) {
    match &mut statement.kind {
        StatementKind::Set(to, from) => {
            place(to, visit);
            value(from, visit);
        }
        StatementKind::Drop(drop) => drop_locals(drop, visit),
        StatementKind::Leave(from) => visit(from),
    }
}

pub(crate) fn end(end: &mut End, visit: Visit) {
    match end {
        End::If(condition, ..) => operand(condition, visit),
        End::Call {
            callee,
            args,
            result,
            error,
            ..
        } => {
            match callee {
                Callee::Value(from, _) => operand(from, visit),
                Callee::Body(from) => visit(from),
                _ => {}
            }
            args.iter_mut().for_each(|from| operand(from, visit));
            visit(result);
            if let Some((local, _)) = error {
                visit(local);
            }
        }
        End::Next { from, item, .. } => {
            visit(from);
            visit(item);
        }
        End::Throw(error) => operand(error, visit),
        End::Goto(_) | End::Return | End::Panic(_) | End::Unreachable => {}
    }
}

/// The blocks that can follow.
pub(crate) fn targets(end: &mut End) -> Vec<&mut BlockId> {
    match end {
        End::Goto(to) => vec![to],
        End::If(_, a, b) => vec![a, b],
        End::Next { next, end, .. } => vec![next, end],
        End::Call { next, error, .. } => {
            let error = error.iter_mut().map(|(_, block)| block);
            std::iter::once(next).chain(error).collect()
        }
        End::Return | End::Throw(_) | End::Panic(_) | End::Unreachable => Vec::new(),
    }
}
