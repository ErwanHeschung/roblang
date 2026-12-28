//! Checks that a program is valid: each value exists when it is used, and ends exactly once.
//!
//! Each local is followed on every path, with the values of the flags that protect it. An error here
//! is a bug of the compiler.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rob_ast::Literal;

use crate::text::place_text;
use crate::visit;
use crate::{
    BlockId, Callee, Drop, End, Function, LocalId, Operand, Place, Program, Root, StatementKind,
    Step, TextPart, Type, Value,
};

/// Returns what is wrong, in plain words.
pub fn verify(program: &Program) -> Vec<String> {
    let mut problems = Vec::new();
    let mut names = HashSet::new();
    for function in &program.functions {
        if !names.insert(&function.name) {
            problems.push(format!("two functions are named '{}'", function.name));
        }
    }
    for function in &program.functions {
        let mut verifier = Verifier::new(function);
        verifier.run();
        for block in &function.blocks {
            let called = block.statements.iter().filter_map(|item| match &item.kind {
                StatementKind::Set(_, Value::Each(callee, _)) => Some(callee),
                _ => None,
            });
            let called = called.chain(match &block.end {
                End::Call { callee, .. } => Some(callee),
                _ => None,
            });
            for callee in called {
                let Callee::Function(name) = callee else {
                    continue;
                };
                if !names.contains(name) {
                    let text = format!("'{}' calls '{name}', which does not exist", function.name);
                    problems.push(text);
                }
            }
        }
        problems.extend(verifier.problems);
    }
    problems
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct State {
    /// The parts of each local that have no value. An empty path is the whole local.
    missing: BTreeMap<LocalId, BTreeSet<Vec<Step>>>,
    /// The flags whose value is known.
    flags: BTreeMap<LocalId, bool>,
}

struct Verifier<'p> {
    function: &'p Function,
    /// The code that concerns each local, by block.
    uses: Vec<Uses>,
    /// The locals that a flag protects.
    has_flags: HashSet<LocalId>,
    before: Vec<Vec<BlockId>>,
    dominators: Dominators,
    /// The blocks that can reach the end of the function.
    ending: HashSet<BlockId>,
    /// The local that is followed.
    local: LocalId,
    block: BlockId,
    problems: BTreeSet<String>,
}

#[derive(Default)]
struct Uses {
    /// The statements to read in each block. The end of the block comes after them.
    blocks: HashMap<BlockId, BTreeSet<usize>>,
}

/// The blocks that lead to each one.
fn before(function: &Function) -> Vec<Vec<BlockId>> {
    let mut before = vec![Vec::new(); function.blocks.len()];
    for (index, block) in function.blocks.iter().enumerate() {
        for next in visit::targets(&mut block.end.clone()) {
            before[next.0].push(BlockId(index));
        }
    }
    before
}

/// The blocks that lead to some others, without what comes before `start`.
fn reaching(
    before: &[Vec<BlockId>],
    blocks: impl Iterator<Item = BlockId>,
    start: Option<BlockId>,
) -> HashSet<BlockId> {
    let mut found = HashSet::new();
    let mut todo: Vec<BlockId> = blocks.collect();
    while let Some(block) = todo.pop() {
        if found.insert(block) && Some(block) != start {
            todo.extend(&before[block.0]);
        }
    }
    found
}

/// For each block, the closest one that comes before it on every path.
struct Dominators {
    closest: Vec<BlockId>,
    /// The position of each block in an order where the closest one always comes first.
    position: Vec<usize>,
}

impl Dominators {
    fn new(function: &Function, before: &[Vec<BlockId>]) -> Self {
        let count = function.blocks.len();
        let next = function.blocks.iter().map(|block| {
            let mut end = block.end.clone();
            let next = visit::targets(&mut end);
            next.into_iter().map(|block| *block).collect()
        });
        let next: Vec<Vec<BlockId>> = next.collect();
        // Each block is added after all those that follow it.
        let mut order = Vec::new();
        let mut seen = HashSet::from([BlockId(0)]);
        let mut open = vec![(BlockId(0), 0)];
        while let Some((block, index)) = open.pop() {
            match next[block.0].get(index) {
                Some(to) => {
                    open.push((block, index + 1));
                    if seen.insert(*to) {
                        open.push((*to, 0));
                    }
                }
                None => order.push(block),
            }
        }
        order.reverse();
        let mut position = vec![usize::MAX; count];
        for (index, block) in order.iter().enumerate() {
            position[block.0] = index;
        }
        let mut found = Self {
            closest: vec![BlockId(0); count],
            position,
        };
        let mut known = HashSet::from([BlockId(0)]);
        let mut has_changed = true;
        while has_changed {
            has_changed = false;
            for &block in &order[1..] {
                let ready = before[block.0].iter().copied();
                let ready = ready.filter(|block| known.contains(block));
                let Some(new) = ready.reduce(|a, b| found.common(a, b)) else {
                    continue;
                };
                if known.insert(block) || found.closest[block.0] != new {
                    found.closest[block.0] = new;
                    has_changed = true;
                }
            }
        }
        found
    }

    /// The last block that comes before both, on every path.
    fn common(&self, mut a: BlockId, mut b: BlockId) -> BlockId {
        while a != b {
            if self.position[a.0] > self.position[b.0] {
                a = self.closest[a.0];
            } else {
                b = self.closest[b.0];
            }
        }
        a
    }
}

/// An optional value without its content has nothing left.
fn short(path: &[Step]) -> Vec<Step> {
    let mut path = path.to_vec();
    while path.last() == Some(&Step::Some) {
        path.pop();
    }
    path
}

impl State {
    fn is_gone(&self, local: LocalId, path: &[Step]) -> bool {
        let missing = self.missing.get(&local);
        missing.is_some_and(|parts| parts.iter().any(|part| path.starts_with(part)))
    }

    /// The missing parts of a value that exists.
    fn holes(&self, local: LocalId, path: &[Step]) -> Vec<&Vec<Step>> {
        let missing = self.missing.get(&local).into_iter().flatten();
        missing.filter(|part| part.starts_with(path)).collect()
    }

    fn remove(&mut self, local: LocalId, path: &[Step]) {
        let path = short(path);
        let parts = self.missing.entry(local).or_default();
        parts.retain(|part| !part.starts_with(&path));
        parts.insert(path);
    }

    fn add(&mut self, local: LocalId, path: &[Step]) {
        if let Some(parts) = self.missing.get_mut(&local) {
            parts.retain(|part| !part.starts_with(path));
            if parts.is_empty() {
                self.missing.remove(&local);
            }
        }
    }
}

impl<'p> Verifier<'p> {
    fn new(function: &'p Function) -> Self {
        let mut uses: Vec<Uses> = Vec::new();
        uses.resize_with(function.locals.len(), Uses::default);
        let mut flags = HashMap::new();
        for (index, block) in function.blocks.iter().enumerate() {
            let id = BlockId(index);
            for (position, statement) in block.statements.iter().enumerate() {
                let mut statement = statement.clone();
                visit::statement(&mut statement, &mut |local| {
                    uses[local.0].blocks.entry(id).or_default().insert(position);
                });
                if let StatementKind::Drop(drop) = &mut statement.kind {
                    if let Root::Local(local) = drop.place.root {
                        visit::drop_flags(drop, &mut |flag| {
                            flags.insert(*flag, local);
                        });
                    }
                }
            }
            if matches!(block.end, End::Return | End::Throw(_)) {
                // Where the result matters.
                uses[0].blocks.entry(id).or_default();
            }
            visit::end(&mut block.end.clone(), &mut |local| {
                uses[local.0].blocks.entry(id).or_default();
            });
        }
        // The value of a flag matters for the local that it protects.
        let mut has_flags = HashSet::new();
        for (flag, local) in flags {
            has_flags.insert(local);
            for (block, statements) in uses[flag.0].blocks.clone() {
                uses[local.0]
                    .blocks
                    .entry(block)
                    .or_default()
                    .extend(statements);
            }
        }
        let ends = function.blocks.iter().enumerate();
        let ends = ends.filter(|(_, block)| matches!(block.end, End::Return | End::Throw(_)));
        let before = before(function);
        let ending = reaching(&before, ends.map(|(index, _)| BlockId(index)), None);
        Self {
            function,
            uses,
            has_flags,
            dominators: Dominators::new(function, &before),
            before,
            ending,
            local: LocalId(0),
            block: BlockId(0),
            problems: BTreeSet::new(),
        }
    }

    fn run(&mut self) {
        for index in 0..self.function.locals.len() {
            self.local = LocalId(index);
            self.follow();
        }
    }

    /// Follows a local on every path, from its first value to its last use.
    fn follow(&mut self) {
        let function = self.function;
        let local = self.local;
        let uses = std::mem::take(&mut self.uses[local.0].blocks);
        let is_given = (1..1 + function.params + function.captures).contains(&local.0);
        let start = match is_given || self.has_flags.contains(&local) {
            true => BlockId(0),
            false => match self.common_dominator(uses.keys().copied()) {
                Some(block) => block,
                None => return,
            },
        };
        let region = reaching(&self.before, uses.keys().copied(), Some(start));
        let mut state = State::default();
        if !is_given {
            state.remove(local, &[]);
        }
        let mut todo = vec![(start, state)];
        let mut seen: HashSet<(BlockId, State)> = HashSet::new();
        while let Some((block, mut state)) = todo.pop() {
            self.block = block;
            if !region.contains(&block) && block != start {
                // Nothing uses it any more.
                if self.ending.contains(&block) {
                    self.nothing_left(&state);
                }
                continue;
            }
            if !seen.insert((block, state.clone())) {
                continue;
            }
            let code = &function.blocks[block.0];
            for position in uses.get(&block).into_iter().flatten() {
                match &code.statements[*position].kind {
                    StatementKind::Set(to, value) => self.set(&mut state, to, value),
                    StatementKind::Drop(drop) => self.drop(&mut state, drop),
                    StatementKind::Leave(from) => self.read(&state, &Place::local(*from), true),
                }
            }
            self.end(state, &code.end, &mut todo);
        }
    }

    /// The last block that comes before all these ones, on every path.
    fn common_dominator(&self, mut blocks: impl Iterator<Item = BlockId>) -> Option<BlockId> {
        let first = blocks.next()?;
        Some(blocks.fold(first, |a, b| self.dominators.common(a, b)))
    }

    fn report(&mut self, what: &str, place: &Place) {
        let place = place_text(self.function, place);
        let (name, block) = (&self.function.name, self.block.0);
        self.problems
            .insert(format!("'{name}', b{block}: '{place}' {what}"));
    }

    /// The local of a place, if it is the one that is followed.
    fn followed(&self, place: &Place) -> Option<LocalId> {
        match place.root {
            Root::Local(local) if local == self.local => Some(local),
            _ => None,
        }
    }

    fn read(&mut self, state: &State, place: &Place, is_whole: bool) {
        let Some(local) = self.followed(place) else {
            return;
        };
        if state.is_gone(local, &place.path) {
            self.report("is used without a value", place);
        } else if is_whole && !state.holes(local, &place.path).is_empty() {
            self.report("is used without all its parts", place);
        }
    }

    fn operand(&mut self, state: &mut State, operand: &Operand) {
        match operand {
            Operand::Copy(place) => self.read(state, place, true),
            Operand::Move(place) => {
                self.read(state, place, true);
                if let Some(local) = self.followed(place) {
                    state.remove(local, &place.path);
                }
            }
            Operand::Literal(_) | Operand::Text(_) | Operand::None => {}
        }
    }

    fn value(&mut self, state: &mut State, value: &Value) {
        match value {
            Value::Use(from)
            | Value::Unary(_, from)
            | Value::Convert(from)
            | Value::Cast(from)
            | Value::IsType(from, _)
            | Value::Shared(from)
            | Value::Weak(from)
            | Value::Iterate(from) => self.operand(state, from),
            Value::Lend { place, .. } | Value::Share(place) => self.read(state, place, true),
            Value::IsSome(place) | Value::IsVariant(place, _) => self.read(state, place, false),
            Value::Binary(_, a, b) => {
                self.operand(state, a);
                self.operand(state, b);
            }
            Value::Variant(_, all)
            | Value::Tuple(all)
            | Value::Lambda(_, all)
            | Value::Each(_, all) => {
                all.iter().for_each(|from| self.operand(state, from));
            }
            Value::Text(parts) => {
                for part in parts {
                    if let TextPart::Value(from) = part {
                        self.operand(state, from);
                    }
                }
            }
            Value::Empty(_) => {}
        }
    }

    fn set(&mut self, state: &mut State, to: &Place, value: &Value) {
        self.value(state, value);
        if let (Root::Local(flag), Value::Use(Operand::Literal(Literal::Bool(value)))) =
            (&to.root, value)
        {
            state.flags.insert(*flag, *value);
        }
        let Some(local) = self.followed(to) else {
            return;
        };
        // A text that gets longer in the content of an optional value: this value exists again.
        let is_longer = match value {
            Value::Text(parts) => {
                matches!(parts.first(), Some(TextPart::Value(Operand::Move(from))) if from == to)
            }
            _ => false,
        };
        let path = match is_longer {
            true => short(&to.path),
            false => to.path.clone(),
        };
        if path.is_empty() {
            self.fill(state, local);
        } else {
            let is_new = matches!(value, Value::Use(Operand::Move(_)));
            if is_new && !state.is_gone(local, &path) {
                self.report("is replaced, but its old value is not destroyed", to);
            }
            if state.is_gone(local, &path[..path.len() - 1]) {
                self.report("is a part of something without a value", to);
            }
            state.add(local, &path);
        }
        if let Value::Empty(fields) = value {
            for field in fields {
                state.remove(local, &[Step::Field(field.clone())]);
            }
        }
    }

    /// A local receives a value.
    fn fill(&mut self, state: &mut State, local: LocalId) {
        if local != self.local {
            return;
        }
        let is_owned = self.function.locals[local.0].is_owned;
        if is_owned && !state.is_gone(local, &[]) {
            let place = Place::local(local);
            self.report("receives a value, but the old one is not destroyed", &place);
        }
        state.add(local, &[]);
    }

    fn drop(&mut self, state: &mut State, drop: &Drop) {
        let Some(local) = self.followed(&drop.place) else {
            return;
        };
        let is_true = |verifier: &mut Self, flag: &LocalId| {
            let flag_value = state.flags.get(flag).copied();
            if flag_value.is_none() {
                verifier.report("has no value that is known", &Place::local(*flag));
            }
            flag_value.unwrap_or(false)
        };
        let path = short(&drop.place.path);
        let is_gone = drop.gone.is_some_and(|flag| is_true(self, &flag));
        // The same flag stands for the parts of several variants.
        let mut expected: BTreeMap<Option<LocalId>, Vec<Vec<Step>>> = BTreeMap::new();
        for (part, flag) in &drop.parts {
            if flag.is_none_or(|flag| is_true(self, &flag)) {
                expected.entry(*flag).or_default().push(short(part));
            }
        }
        let is_empty = expected.values().flatten().any(|part| *part == path);
        let is_missing = state.is_gone(local, &path);
        match (is_gone || is_empty, is_missing) {
            (true, true) => return,
            (true, false) => self.report("is not destroyed", &drop.place),
            (false, true) => self.report("is destroyed twice", &drop.place),
            (false, false) => {
                let holes = state.holes(local, &path);
                let is_known = |hole: &&&Vec<Step>| {
                    expected
                        .values()
                        .flatten()
                        .any(|part| hole.starts_with(part))
                };
                let is_wrong = !holes.iter().all(|hole| is_known(&hole));
                let mut parts = expected.values();
                let is_lost = !parts.all(|parts| parts.iter().any(|p| state.is_gone(local, p)));
                if is_wrong {
                    self.report("is destroyed, but a part is already gone", &drop.place);
                }
                if is_lost {
                    self.report(
                        "is destroyed without a part that is still there",
                        &drop.place,
                    );
                }
            }
        }
        state.remove(local, &path);
    }

    fn end(&mut self, mut state: State, end: &End, todo: &mut Vec<(BlockId, State)>) {
        match end {
            End::Goto(to) => todo.push((*to, state)),
            End::If(condition, then, otherwise) => {
                self.operand(&mut state, condition);
                todo.push((*then, state.clone()));
                todo.push((*otherwise, state));
            }
            End::Call {
                callee,
                args,
                result,
                next,
                error,
            } => {
                match callee {
                    Callee::Value(from, _) => self.operand(&mut state, from),
                    Callee::Body(from) => self.read(&state, &Place::local(*from), true),
                    _ => {}
                }
                for arg in args {
                    self.operand(&mut state, arg);
                }
                if let Some((local, block)) = error {
                    let mut state = state.clone();
                    self.fill(&mut state, *local);
                    todo.push((*block, state));
                }
                self.fill(&mut state, *result);
                todo.push((*next, state));
            }
            End::Next {
                from,
                item,
                next,
                end,
            } => {
                self.read(&state, &Place::local(*from), true);
                todo.push((*end, state.clone()));
                self.fill(&mut state, *item);
                todo.push((*next, state));
            }
            End::Return => {
                let is_unit = matches!(&self.function.locals[0].ty,
                    Type::Value(ty) if ty.to_string() == "Unit");
                if !is_unit {
                    self.read(&state, &Place::local(LocalId(0)), true);
                }
                self.nothing_left(&state);
            }
            End::Throw(error) => {
                if self.function.throws.is_none() {
                    let name = &self.function.name;
                    self.problems.insert(format!("'{name}' cannot throw"));
                }
                self.operand(&mut state, error);
                let result = LocalId(0);
                let is_owned = self.function.locals[0].is_owned;
                if self.local == result && is_owned && !state.is_gone(result, &[]) {
                    self.report("is not destroyed", &Place::local(result));
                }
                self.nothing_left(&state);
            }
            End::Panic(_) | End::Unreachable => {}
        }
    }

    /// Everything that the function owns must be destroyed, and what it borrows must be complete.
    fn nothing_left(&mut self, state: &State) {
        let id = self.local;
        let is_owned = self.function.locals[id.0].is_owned;
        let is_gone = state.is_gone(id, &[]);
        if id == LocalId(0) || is_gone {
            return;
        }
        if is_owned {
            self.report("is not destroyed", &Place::local(id));
        } else if !state.holes(id, &[]).is_empty() {
            self.report("does not get back all its parts", &Place::local(id));
        }
    }
}
