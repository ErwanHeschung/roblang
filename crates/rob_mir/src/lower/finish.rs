//! Cleans a function once its code is written.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use rob_ast::Literal;

use super::Body;
use crate::visit;
use crate::{Block, BlockId, End, Function, LocalId, Operand, Place, Root, StatementKind, Value};

fn single(place: &Place) -> Option<LocalId> {
    match place.root {
        Root::Local(id) if place.path.is_empty() => Some(id),
        _ => None,
    }
}

impl Body<'_, '_> {
    /// Adds the function to the program. `params` counts the parameters, which are the first
    /// locals after the result.
    pub(super) fn finish(mut self, params: usize) {
        let mut entry = std::mem::take(&mut self.entry);
        let first = self.blocks[0].0.first().map(|statement| statement.at);
        for statement in &mut entry {
            statement.at = first.unwrap_or(self.ends_at[0]);
        }
        entry.append(&mut self.blocks[0].0);
        self.blocks[0].0 = entry;
        let blocks = std::mem::take(&mut self.blocks).into_iter();
        let blocks = blocks.zip(std::mem::take(&mut self.ends_at));
        let mut blocks: Vec<Block> = blocks
            .map(|((statements, end), end_at)| Block {
                statements,
                end: end.unwrap_or(End::Unreachable),
                end_at,
            })
            .collect();
        for block in &mut blocks {
            // A debugger must not come back to the start of an `if` or a `try` at its end.
            if let (End::Goto(_), Some(last)) = (&block.end, block.statements.last()) {
                block.end_at = last.at;
            }
        }
        self.settle_flags(&mut blocks);
        shorten(&mut blocks);
        let mut blocks = in_order(blocks);
        self.remove_flags(&mut blocks);
        self.remove_references(&mut blocks);

        let captures: Vec<LocalId> = self.captures.iter().map(|c| c.local).collect();
        let mut used: HashSet<LocalId> = HashSet::new();
        each_local(&mut blocks, &mut |id| {
            used.insert(*id);
        });
        let signature = (0..=params).map(LocalId).chain(captures.iter().copied());
        let mut kept: Vec<LocalId> = signature.collect();
        let others = (params + 1..self.locals.len()).map(LocalId);
        kept.extend(others.filter(|id| used.contains(id) && !captures.contains(id)));
        let numbers: HashMap<LocalId, LocalId> = kept
            .iter()
            .enumerate()
            .map(|(new, old)| (*old, LocalId(new)))
            .collect();
        each_local(&mut blocks, &mut |id| *id = numbers[id]);
        let locals = kept.iter().map(|id| self.locals[id.0].clone()).collect();
        self.builder.program.functions.push(Function {
            name: self.name,
            locals,
            params,
            captures: captures.len(),
            throws: self.throws,
            blocks,
            at: self.start,
            scopes: self.scopes,
        });
    }

    /// Removes the references that nothing reads.
    fn remove_references(&self, blocks: &mut [Block]) {
        let mut uses: HashMap<LocalId, usize> = HashMap::new();
        each_local(blocks, &mut |id| *uses.entry(*id).or_default() += 1);
        for block in blocks {
            block.statements.retain(|statement| match &statement.kind {
                StatementKind::Set(place, Value::Lend { .. }) => single(place)
                    .is_none_or(|id| uses[&id] > 1 || !self.locals[id.0].name.is_empty()),
                _ => true,
            });
        }
    }

    /// Finds the flags that always have the same value where a `drop` reads them. A `drop` for a
    /// value that is never there goes away.
    fn settle_flags(&self, blocks: &mut [Block]) {
        if self.flags.is_empty() {
            return;
        }
        // The flags with a known value at the start of each block that can run.
        let mut starts: HashMap<BlockId, HashMap<LocalId, bool>> = HashMap::new();
        starts.insert(BlockId(0), HashMap::new());
        let mut todo = vec![BlockId(0)];
        while let Some(id) = todo.pop() {
            let mut known = starts[&id].clone();
            let block = &mut blocks[id.0];
            for statement in &block.statements {
                self.follow_flags(&statement.kind, &mut known);
            }
            for next in visit::targets(&mut block.end) {
                match starts.entry(*next) {
                    Entry::Vacant(start) => {
                        start.insert(known.clone());
                    }
                    Entry::Occupied(mut start) => {
                        let start = start.get_mut();
                        let count = start.len();
                        start.retain(|flag, value| known.get(flag) == Some(value));
                        if start.len() == count {
                            continue;
                        }
                    }
                }
                todo.push(*next);
            }
        }
        for (id, mut known) in starts {
            blocks[id.0].statements.retain_mut(|statement| {
                self.follow_flags(&statement.kind, &mut known);
                let StatementKind::Drop(drop) = &mut statement.kind else {
                    return true;
                };
                let value = |flag: &Option<LocalId>| flag.and_then(|flag| known.get(&flag));
                match value(&drop.gone) {
                    Some(true) => return false,
                    Some(false) => drop.gone = None,
                    None => {}
                }
                drop.parts.retain_mut(|(_, flag)| match value(flag) {
                    Some(true) => {
                        *flag = None;
                        true
                    }
                    Some(false) => false,
                    None => true,
                });
                true
            });
        }
    }

    fn follow_flags(&self, statement: &StatementKind, known: &mut HashMap<LocalId, bool>) {
        let StatementKind::Set(place, value) = statement else {
            return;
        };
        let Some(flag) = single(place).filter(|id| self.flags.contains(id)) else {
            return;
        };
        match value {
            Value::Use(Operand::Literal(Literal::Bool(value))) => known.insert(flag, *value),
            _ => known.remove(&flag),
        };
    }

    /// Removes the flags, and the values of flags, that no `drop` reads.
    fn remove_flags(&self, blocks: &mut [Block]) {
        let mut read = HashSet::new();
        for statement in blocks.iter_mut().flat_map(|block| &mut block.statements) {
            if let StatementKind::Drop(drop) = &mut statement.kind {
                visit::drop_flags(drop, &mut |id| {
                    read.insert(*id);
                });
            }
        }
        for block in blocks {
            // Backwards, to also remove a value that is replaced before a `drop` reads it.
            let mut replaced = HashSet::new();
            let mut kept = Vec::new();
            for mut statement in std::mem::take(&mut block.statements).into_iter().rev() {
                let is_kept = match &mut statement.kind {
                    StatementKind::Set(place, Value::Use(Operand::Literal(Literal::Bool(_)))) => {
                        let flag = single(place).filter(|id| self.flags.contains(id));
                        flag.is_none_or(|id| read.contains(&id) && replaced.insert(id))
                    }
                    StatementKind::Set(..) | StatementKind::Leave(_) => true,
                    StatementKind::Drop(drop) => {
                        visit::drop_flags(drop, &mut |id| {
                            replaced.remove(id);
                        });
                        true
                    }
                };
                if is_kept {
                    kept.push(statement);
                }
            }
            kept.reverse();
            block.statements = kept;
        }
    }
}

fn each_local(blocks: &mut [Block], change: &mut dyn FnMut(&mut LocalId)) {
    for block in blocks {
        for statement in &mut block.statements {
            visit::statement(statement, change);
        }
        visit::end(&mut block.end, change);
    }
}

/// Skips the blocks that only go to another one, and joins those that always follow each other.
fn shorten(blocks: &mut [Block]) {
    let next = |blocks: &[Block], from: BlockId| {
        let mut to = from;
        for _ in 0..blocks.len() {
            match blocks[to.0] {
                Block {
                    ref statements,
                    end: End::Goto(after),
                    ..
                } if statements.is_empty() => to = after,
                _ => break,
            }
        }
        to
    };
    for block in 0..blocks.len() {
        let mut end = blocks[block].end.clone();
        for target in visit::targets(&mut end) {
            *target = next(blocks, *target);
        }
        blocks[block].end = end;
    }
    let mut before = vec![0; blocks.len()];
    before[0] = 1;
    for block in order(blocks) {
        for target in visit::targets(&mut blocks[block.0].end) {
            before[target.0] += 1;
        }
    }
    for block in order(blocks) {
        while let End::Goto(to) = blocks[block.0].end {
            if before[to.0] != 1 || to == block {
                break;
            }
            let mut joined = std::mem::take(&mut blocks[to.0].statements);
            let end = std::mem::replace(&mut blocks[to.0].end, End::Unreachable);
            blocks[block.0].statements.append(&mut joined);
            blocks[block.0].end = end;
            blocks[block.0].end_at = blocks[to.0].end_at;
        }
    }
}

/// The blocks that can run, each one followed by the next ones.
fn order(blocks: &mut [Block]) -> Vec<BlockId> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    let mut todo = vec![BlockId(0)];
    while let Some(block) = todo.pop() {
        if seen.insert(block) {
            order.push(block);
            let next = visit::targets(&mut blocks[block.0].end);
            todo.extend(next.into_iter().rev().map(|block| *block));
        }
    }
    order
}

fn in_order(mut blocks: Vec<Block>) -> Vec<Block> {
    let order = order(&mut blocks);
    let numbers = order.iter().enumerate();
    let numbers: HashMap<BlockId, BlockId> =
        numbers.map(|(new, old)| (*old, BlockId(new))).collect();
    let all = order.iter().map(|block| {
        let empty = Block {
            statements: Vec::new(),
            end: End::Unreachable,
            end_at: 0,
        };
        let mut block = std::mem::replace(&mut blocks[block.0], empty);
        for target in visit::targets(&mut block.end) {
            *target = numbers[target];
        }
        block
    });
    all.collect()
}
