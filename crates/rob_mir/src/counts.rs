//! Removes the counts of owners that change nothing.
//!
//! A variable that walks through `shared` objects is one more owner of each of them, for a moment.
//! In a function that destroys nothing, those who own the objects when it starts still own them
//! when it ends. The variable can then read the handles without being an owner.

use std::collections::{HashMap, HashSet};

use rob_types::Ty;

use crate::{
    Callee, End, Function, LocalId, Operand, Place, Program, Root, Statement, StatementKind, Step,
    Type, Value,
};

pub(crate) fn remove(program: &mut Program) {
    let readers: Vec<HashSet<LocalId>> = program.functions.iter().map(readers).collect();
    let mut calm: HashMap<&str, Vec<&str>> = HashMap::new();
    for (function, readers) in program.functions.iter().zip(&readers) {
        if let Some(calls) = calls_if_calm(function, readers) {
            calm.insert(&function.name, calls);
        }
    }
    // A function is only calm if all those that it calls are.
    loop {
        let is_wrong = |calls: &Vec<&str>| calls.iter().any(|name| !calm.contains_key(name));
        let wrong = calm.iter().filter(|(_, calls)| is_wrong(calls));
        let wrong: Vec<&str> = wrong.map(|(name, _)| *name).collect();
        if wrong.is_empty() {
            break;
        }
        for name in wrong {
            calm.remove(name);
        }
    }
    let functions = program.functions.iter();
    let is_calm: Vec<bool> = functions.map(|f| calm.contains_key(&f.name[..])).collect();
    let functions = program.functions.iter_mut().zip(readers).zip(is_calm);
    for ((function, readers), is_calm) in functions {
        if is_calm && !readers.is_empty() {
            stop_counting(function, &readers);
        }
        give_last_owners(function);
    }
}

/// `a = share b`, then `drop b`: `a` can be the owner that `b` was.
fn give_last_owners(function: &mut Function) {
    let locals = &function.locals;
    for block in &mut function.blocks {
        let mut index = 0;
        while index < block.statements.len() {
            let (first, rest) = block.statements.split_at_mut(index + 1);
            index += 1;
            let StatementKind::Set(to, value) = &mut first[index - 1].kind else {
                continue;
            };
            let Value::Share(from) = value else { continue };
            let Some(owner) = handle_of(from) else {
                continue;
            };
            let local = &locals[owner.0];
            if !local.is_owned || !is_handle(&local.ty) || to.root == from.root {
                continue;
            }
            // Only the end of other values can come between them.
            let ends = rest.iter().map_while(|statement| match &statement.kind {
                StatementKind::Drop(drop) => Some(drop),
                StatementKind::Set(..) | StatementKind::Leave(_) => None,
            });
            let is_it = |drop: &crate::Drop| {
                let is_whole = drop.gone.is_none() && drop.parts.is_empty();
                is_whole && whole(&drop.place) == Some(owner)
            };
            let Some(position) = ends.into_iter().position(is_it) else {
                continue;
            };
            *value = Value::Use(Operand::Move(from.clone()));
            block.statements.remove(index + position);
        }
    }
}

fn is_handle(ty: &Type) -> bool {
    match ty {
        Type::Value(Ty::Option(inner)) => matches!(**inner, Ty::Shared(_)),
        Type::Value(ty) => matches!(ty, Ty::Shared(_)),
        _ => false,
    }
}

/// The local, if the place is its handle, and not something behind it.
fn handle_of(place: &Place) -> Option<LocalId> {
    match place.root {
        Root::Local(id) if !place.path.contains(&Step::Deref) => Some(id),
        _ => None,
    }
}

fn whole(place: &Place) -> Option<LocalId> {
    handle_of(place).filter(|_| place.path.is_empty())
}

/// The locals that only copy handles that are somewhere else, and never give them away, except to
/// each other.
fn readers(function: &Function) -> HashSet<LocalId> {
    let first = 1 + function.params + function.captures;
    let locals = function.locals.iter().enumerate().skip(first);
    let locals = locals.filter(|(_, local)| local.is_owned && is_handle(&local.ty));
    let mut readers: HashSet<LocalId> = locals.map(|(index, _)| LocalId(index)).collect();
    while !readers.is_empty() {
        let mut wrong = HashSet::new();
        for block in &function.blocks {
            for statement in &block.statements {
                if let StatementKind::Set(to, value) = &statement.kind {
                    note_wrong(to, value, &readers, &mut wrong);
                }
            }
            match &block.end {
                End::Call {
                    callee,
                    args,
                    result,
                    error,
                    ..
                } => {
                    let code = match callee {
                        Callee::Value(code, _) => Some(code),
                        _ => None,
                    };
                    wrong.extend(args.iter().chain(code).filter_map(given));
                    wrong.insert(*result);
                    wrong.extend(error.iter().map(|(local, _)| *local));
                }
                End::Next { from, item, .. } => wrong.extend([*from, *item]),
                End::If(operand, ..) | End::Throw(operand) => wrong.extend(given(operand)),
                End::Goto(_) | End::Return | End::Panic(_) | End::Unreachable => {}
            }
        }
        let count = readers.len();
        readers.retain(|id| !wrong.contains(id));
        if readers.len() == count {
            break;
        }
    }
    readers
}

fn given(operand: &Operand) -> Option<LocalId> {
    match operand {
        Operand::Move(place) => handle_of(place),
        _ => None,
    }
}

fn note_wrong(to: &Place, value: &Value, readers: &HashSet<LocalId>, wrong: &mut HashSet<LocalId>) {
    let target = handle_of(to).filter(|id| readers.contains(id));
    let is_read = |operand: &Operand| given(operand).is_some_and(|id| readers.contains(&id));
    let is_right = match value {
        Value::Share(_) | Value::Use(Operand::None) => true,
        Value::Use(from) => is_read(from),
        Value::Convert(from) => is_read(from) || *from == Operand::None,
        _ => false,
    };
    if let Some(target) = target {
        if !is_right || whole(to).is_none() {
            wrong.insert(target);
        }
    }
    match value {
        // Another owner can be made there.
        Value::Use(_) => {}
        Value::Convert(_) if target.is_some() => {}
        Value::Lend {
            place,
            mutable: true,
        } => wrong.extend(handle_of(place)),
        value => wrong.extend(value.operands().into_iter().filter_map(given)),
    }
}

/// The functions that it calls, if nothing else in it can destroy an object.
fn calls_if_calm<'f>(function: &'f Function, readers: &HashSet<LocalId>) -> Option<Vec<&'f str>> {
    let mut calls = Vec::new();
    for block in &function.blocks {
        for Statement { kind, .. } in &block.statements {
            match kind {
                StatementKind::Set(_, Value::Cast(_) | Value::Each(..))
                | StatementKind::Leave(_) => return None,
                StatementKind::Set(..) => {}
                StatementKind::Drop(drop) => {
                    let local = handle_of(&drop.place)?;
                    let is_simple = matches!(function.locals[local.0].ty, Type::Value(Ty::Prim(_)));
                    if !is_simple && !readers.contains(&local) {
                        return None;
                    }
                }
            }
        }
        if let End::Call { callee, .. } = &block.end {
            match callee {
                Callee::Function(name) => calls.push(&name[..]),
                Callee::Built(name) if only_reads(name) => {}
                _ => return None,
            }
        }
    }
    Some(calls)
}

fn only_reads(name: &str) -> bool {
    let is_list = name.starts_with("List<");
    name.starts_with("std assert(")
        || is_list
            && [".get", ".size", ".isEmpty"]
                .iter()
                .any(|m| name.ends_with(m))
}

fn stop_counting(function: &mut Function, readers: &HashSet<LocalId>) {
    let is_reader = |id: Option<LocalId>| id.is_some_and(|id| readers.contains(&id));
    for block in &mut function.blocks {
        block.statements.retain(|statement| match &statement.kind {
            StatementKind::Drop(drop) => !is_reader(handle_of(&drop.place)),
            StatementKind::Set(..) | StatementKind::Leave(_) => true,
        });
        for statement in &mut block.statements {
            let StatementKind::Set(to, value) = &mut statement.kind else {
                continue;
            };
            let to_reader = is_reader(whole(to));
            let new = match value {
                // The parts of a borrowed value can be references to the handles.
                Value::Share(place) if to_reader => Value::Convert(Operand::Copy(place.clone())),
                Value::Use(Operand::Move(from)) if is_reader(handle_of(from)) => match to_reader {
                    true => Value::Use(Operand::Copy(from.clone())),
                    false => Value::Share(from.clone()),
                },
                Value::Convert(Operand::Move(from)) if is_reader(handle_of(from)) => {
                    Value::Convert(Operand::Copy(from.clone()))
                }
                _ => continue,
            };
            *value = new;
        }
    }
    for id in readers {
        function.locals[id.0].is_owned = false;
    }
}
