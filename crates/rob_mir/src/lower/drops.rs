//! Where the values are destroyed.
//!
//! `rob_ownership` knows it for the variables. The new values that have no name are destroyed at
//! the end of their statement, which is decided here.

use rob_ownership::{Exit, Missing, Owned, Step as Planned};
use rob_span::Span;
use rob_types::Ty;

use super::place::Spot;
use super::{Body, Handler, Loop, Reading, Typed};
use crate::{
    BlockId, Callee, Drop, End, LocalId, Operand, Place, Root, StatementKind, Step, Type, Value,
};

/// A new value to destroy at the end of the statement.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub local: LocalId,
    gone: Option<Gone>,
    parts: Vec<(Vec<Step>, LocalId)>,
}

impl Pending {
    fn new(local: LocalId) -> Self {
        Self {
            local,
            gone: None,
            parts: Vec::new(),
        }
    }
}

/// A local that is true when the value is not there.
#[derive(Debug, Clone, Copy)]
struct Gone {
    flag: LocalId,
    /// When the statement starts.
    at_start: bool,
}

/// How many of them stay when the code jumps.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Stays {
    pub loops: usize,
    pub handlers: usize,
    pub pending: usize,
}

impl Reading {
    /// Whether the value is new at each turn of the loop.
    fn creates(&self, value: Owned) -> bool {
        let span = match value {
            Owned::This => return false,
            Owned::Variable(span) | Owned::Temporary(span) | Owned::Elements(span) => span,
        };
        let is_in = |around: Span| around.start <= span.start && span.end <= around.end;
        span == self.name || is_in(self.body) && !is_in(self.iterable)
    }
}

impl<'a> Body<'_, 'a> {
    /// Finds what the exits of this code test when the program runs.
    pub(super) fn find_exits(&mut self, code: Span) {
        let drops = self.world().drops;
        for ((span, _), steps) in drops {
            if span.start < code.start || code.end < span.end {
                continue;
            }
            for step in steps {
                let Planned::Drop(drop) = step else {
                    continue;
                };
                if let Owned::Temporary(span) = drop.value {
                    self.temporaries.entry(span).or_default();
                }
                let mut paths: Vec<&Vec<String>> = Vec::new();
                paths.extend(drop.is_tested.then_some(&drop.fields));
                let missing = drop.missing.iter().filter(|part| part.is_tested);
                paths.extend(missing.map(|part| &part.fields));
                for path in paths {
                    let key = (drop.value, path.clone());
                    if !self.gone.contains_key(&key) {
                        // A variable or a new value is not there yet.
                        let flag = self.flag(path.is_empty());
                        self.gone.insert(key, flag);
                    }
                }
            }
        }
    }

    /// The value exists now, with all its parts.
    pub(super) fn arrive(&mut self, value: Owned) {
        self.fill(value, &[]);
    }

    /// A part of a value is replaced.
    pub(super) fn fill(&mut self, value: Owned, path: &[String]) {
        let flags = self.gone.iter();
        let flags = flags.filter(|((owner, part), _)| *owner == value && part.starts_with(path));
        let mut flags: Vec<LocalId> = flags.map(|(_, flag)| *flag).collect();
        flags.sort_unstable();
        for flag in flags {
            self.set_flag(flag, false);
        }
    }

    /// The value has not been given yet.
    pub(super) fn absent(&mut self, value: Owned, path: &[String]) {
        if let Some(flag) = self.gone.get(&(value, path.to_vec())) {
            self.set_flag(*flag, true);
        }
    }

    /// Notes that a value leaves its place.
    pub(super) fn moved(&mut self, spot: &Spot) {
        if let Some((owner, path)) = &spot.origin {
            self.absent(*owner, path);
            let steps = spot.place.path.clone();
            let known = self.parts.entry((*owner, path.clone())).or_default();
            if !known.contains(&steps) {
                known.push(steps);
            }
        }
        let Root::Local(local) = spot.place.root else {
            return;
        };
        let Some(index) = self.pending.iter().position(|item| item.local == local) else {
            return;
        };
        let path = &spot.place.path;
        let known = match path.is_empty() {
            true => self.pending[index].gone.map(|gone| gone.flag),
            false => {
                let parts = &self.pending[index].parts;
                parts.iter().find(|(p, _)| p == path).map(|(_, flag)| *flag)
            }
        };
        let flag = match known {
            Some(flag) => flag,
            None => {
                let flag = self.flag(false);
                let pending = &mut self.pending[index];
                match path.is_empty() {
                    true => {
                        pending.gone = Some(Gone {
                            flag,
                            at_start: false,
                        });
                    }
                    false => pending.parts.push((path.clone(), flag)),
                }
                flag
            }
        };
        self.set_flag(flag, true);
    }

    // New values

    /// Keeps a new value until the end of the statement, or of the block if a view reads it.
    pub(super) fn keep(&mut self, local: LocalId, ty: Type, span: Span) -> Spot {
        let mut spot = Spot::local(local, ty);
        if !self.locals[local.0].is_owned {
            return spot;
        }
        if self.temporaries.contains_key(&span) {
            let value = Owned::Temporary(span);
            spot.origin = Some((value, Vec::new()));
            self.arrive(value);
            self.temporaries.insert(span, Some(spot.clone()));
        } else {
            self.pend(local, self.depth != self.statement_depth);
        }
        spot
    }

    /// How many new values end with the statement.
    pub(super) fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Keeps a `Mutex` locked until the end of the statement.
    pub(super) fn keep_lock(&mut self, lock: &Typed) {
        if let Operand::Move(Place {
            root: Root::Local(local),
            ..
        }) = lock.operand
        {
            self.pend(local, self.depth != self.statement_depth);
        }
    }

    fn pend(&mut self, local: LocalId, is_optional: bool) {
        let gone = is_optional.then(|| {
            let flag = self.flag(true);
            self.set_flag(flag, false);
            let at_start = true;
            Gone { flag, at_start }
        });
        self.pending.push(Pending {
            local,
            gone,
            parts: Vec::new(),
        });
    }

    /// Keeps the value of an argument while the next ones are computed.
    pub(super) fn hold(&mut self, value: Typed) -> Typed {
        let is_ready = match &value.operand {
            Operand::Copy(place) | Operand::Move(place) => {
                place.path.is_empty()
                    && matches!(place.root, Root::Local(id) if self.locals[id.0].name.is_empty())
            }
            _ => true,
        };
        let value = match is_ready {
            true => value,
            false => {
                let local = self.temporary(value.ty.clone(), Value::Use(value.operand.clone()));
                let place = Place::local(local);
                let operand = match value.operand {
                    Operand::Move(_) => Operand::Move(place),
                    _ => Operand::Copy(place),
                };
                Typed {
                    operand,
                    ty: value.ty,
                }
            }
        };
        if let Operand::Move(place) = &value.operand {
            if let Root::Local(local) = place.root {
                self.pend(local, false);
            }
        }
        value
    }

    /// The arguments are used now.
    pub(super) fn release(&mut self, values: &[Typed]) {
        for value in values {
            if let Operand::Move(place) = &value.operand {
                if !place.path.is_empty() {
                    continue; // the other parts are still there
                }
                self.pending
                    .retain(|item| Root::Local(item.local) != place.root);
            }
        }
    }

    /// Reads a statement, then destroys the new values that it created.
    pub(super) fn whole<R>(&mut self, read: impl FnOnce(&mut Self) -> R) -> R {
        let base = self.pending.len();
        let depth = std::mem::replace(&mut self.statement_depth, self.depth);
        let result = read(self);
        while self.pending.len() > base {
            let pending = self.pending.pop().expect("not empty");
            self.drop_pending(&pending, true);
        }
        self.statement_depth = depth;
        result
    }

    fn drop_pending(&mut self, pending: &Pending, is_end: bool) {
        self.statement(StatementKind::Drop(Drop {
            place: Place::local(pending.local),
            gone: pending.gone.map(|gone| gone.flag),
            parts: pending
                .parts
                .iter()
                .map(|(path, flag)| (path.clone(), Some(*flag)))
                .collect(),
        }));
        // For the next turn of a loop.
        if is_end {
            if let Some(gone) = pending.gone {
                self.set_flag(gone.flag, gone.at_start);
            }
            for (_, flag) in &pending.parts {
                self.set_flag(*flag, false);
            }
        }
    }

    // Exits

    /// Destroys what ends with a block.
    pub(super) fn leave_block(&mut self, span: Span, exit: Exit) {
        // At the '}'.
        self.at = span.end.saturating_sub(1).max(span.start);
        let stays = Stays {
            loops: self.loops.len(),
            handlers: self.handlers.len(),
            pending: self.pending.len(),
        };
        self.leave(span, exit, stays, None);
    }

    /// Destroys what a jump leaves, and runs the `finally` blocks on the way. Returns whether an
    /// error was caught for sure.
    pub(super) fn leave(
        &mut self,
        span: Span,
        exit: Exit,
        stays: Stays,
        error: Option<(LocalId, &Ty)>,
    ) -> bool {
        let Stays {
            loops,
            handlers,
            pending,
        } = stays;
        // The loops that are not left yet.
        let mut inside = self.loops.len();
        let kept = error.map(|(local, _)| local).or(self.returned);
        let mut new_values: Vec<Pending> = self.pending.clone();
        let mut drop_new = |body: &mut Self, inside: &mut usize, count: usize| {
            while new_values.len() > count {
                let item = new_values.pop().expect("not empty");
                let index = new_values.len();
                body.leave_loops(inside, loops, |around| index < around.pending);
                body.drop_pending(&item, !body.loops.is_empty());
            }
        };
        let steps = self.world().drops.get(&(span, exit));
        let mut steps = steps.map_or(&[][..], |steps| &steps[..]);
        if self.handlers.len() == handlers {
            drop_new(self, &mut inside, pending);
        }
        let open: Vec<Handler> = self.handlers[handlers..].to_vec();
        for (index, handler) in open.iter().enumerate().rev() {
            drop_new(self, &mut inside, handler.pending.max(pending));
            self.drop_first(&mut steps, &mut inside, loops);
            self.leave_loops(&mut inside, loops, |around| {
                handlers + index < around.handlers
            });
            if let (Some((local, ty)), false) = (error, handler.catches.is_empty()) {
                if steps.first() == Some(&Planned::Catch(handler.body)) {
                    steps = &steps[1..];
                }
                if self.dispatch(handler, local, ty) {
                    return true;
                }
            }
            if let Some(finally) = handler.finally {
                if steps.first() == Some(&Planned::Finally(finally.span)) {
                    steps = &steps[1..];
                }
                // An error in this block is for the `try` around.
                let inner = self.handlers.split_off(handlers + index);
                // The loops around the `try` are still there: this block can go to their next turn.
                let around = self
                    .loops
                    .iter()
                    .take_while(|l| l.handlers <= handlers + index);
                let left = self.loops.split_off(around.count());
                let mut open: Vec<Pending> = self.pending.clone();
                open.truncate(handler.pending);
                // The value that leaves the function is lost if this block does not end.
                open.extend(
                    kept.filter(|id| self.locals[id.0].is_owned)
                        .map(Pending::new),
                );
                let open = std::mem::replace(&mut self.pending, open);
                let returned = self.returned.take();
                self.block(finally, None);
                self.returned = returned;
                self.pending = open;
                self.handlers.extend(inner);
                self.loops.extend(left);
            }
        }
        drop_new(self, &mut inside, pending);
        self.drop_first(&mut steps, &mut inside, loops);
        self.leave_loops(&mut inside, loops, |_| true);
        false
    }

    /// Leaves the loops for which this is true, from the last one. The functions that yield to them
    /// destroy what they have.
    fn leave_loops(&mut self, inside: &mut usize, stay: usize, is_left: impl Fn(&Loop) -> bool) {
        while *inside > stay && is_left(&self.loops[*inside - 1]) {
            *inside -= 1;
            if let Some(reading) = self.loops[*inside].reading {
                self.statement(StatementKind::Leave(reading.from));
            }
        }
    }

    /// Goes to the `catch` that accepts the error. Returns whether there is always one.
    fn dispatch(&mut self, handler: &Handler, error: LocalId, ty: &Ty) -> bool {
        for catch in &handler.catches {
            let is_sure = self.world().is_subtype(ty, &catch.ty);
            if !is_sure && !self.world().is_subtype(&catch.ty, ty) {
                continue;
            }
            let next = (!is_sure).then(|| {
                let operand = Operand::Copy(Place::local(error));
                let test = Value::IsType(operand, catch.ty.clone());
                let test = self.temporary(Type::Value(Ty::Prim(rob_types::Prim::Bool)), test);
                let (then, otherwise) = self.branch(Operand::Copy(Place::local(test)));
                self.current = then;
                otherwise
            });
            let error = Operand::Move(Place::local(error));
            let value = match (*ty == catch.ty, is_sure) {
                (true, _) => Value::Use(error),
                (_, true) => {
                    self.builder.note_objects(ty, &catch.ty);
                    Value::Convert(error)
                }
                _ => Value::Cast(error),
            };
            self.set(Place::local(catch.error), value);
            self.goto(catch.block);
            match next {
                Some(next) => self.current = next,
                None => return true,
            }
        }
        false
    }

    /// Where an error goes, with everything that it destroys on the way.
    pub(super) fn error_exit(&mut self, span: Span, error: LocalId, ty: &Ty) -> BlockId {
        let block = self.new_block();
        let before = std::mem::replace(&mut self.current, block);
        self.throw(span, error, ty);
        self.current = before;
        block
    }

    pub(super) fn throw(&mut self, span: Span, error: LocalId, ty: &Ty) {
        if self.leave(span, Exit::Error, Stays::default(), Some((error, ty))) {
            return;
        }
        let operand = Operand::Move(Place::local(error));
        if self.throws.is_none() {
            return self.fail(error, ty); // only a test lets errors through without saying it
        }
        let operand = match self.throws.clone() {
            Some(throws) if throws != *ty => {
                self.builder.note_objects(ty, &throws);
                let error = self.temporary(Type::Value(throws), Value::Convert(operand));
                Operand::Move(Place::local(error))
            }
            _ => operand,
        };
        self.end(End::Throw(operand));
    }

    /// Stops the program with the message of an error.
    fn fail(&mut self, error: LocalId, ty: &Ty) {
        let error = Typed {
            operand: Operand::Copy(Place::local(error)),
            ty: Type::Value(ty.clone()),
        };
        let method = self.world().std_method("Error", "message");
        let method = method.expect("the standard library has it");
        let (callee, this) = self.builder.callee(ty, &method, &[], false);
        let message = self.read_method(callee, &this, &[error], rob_types::Prim::String);
        let message = self.typed_spot(message);
        let message = self.lend(message, false);
        let nothing = Type::Value(Ty::Prim(rob_types::Prim::Nothing));
        let callee = Callee::Built("panic".to_owned());
        self.end_call(callee, vec![message.operand], nothing, None);
    }

    /// The drops before the next `catch` or `finally`.
    fn drop_first(&mut self, steps: &mut &[Planned], inside: &mut usize, loops: usize) {
        while let Some((Planned::Drop(drop), rest)) = steps.split_first() {
            *steps = rest;
            let value = drop.value;
            self.leave_loops(inside, loops, |around| {
                let reading = around.reading.as_ref();
                reading.is_none_or(|reading| !reading.creates(value))
            });
            self.planned_drop(drop);
        }
    }

    fn owned_spot(&self, value: Owned) -> Option<Spot> {
        match value {
            Owned::This => self.this.clone(),
            Owned::Variable(name) => self.variables.get(&name).cloned(),
            Owned::Temporary(span) => self.temporaries.get(&span).cloned().flatten(),
            Owned::Elements(list) => {
                let local = *self.iterators.get(&list)?;
                Some(Spot::local(local, self.locals[local.0].ty.clone()))
            }
        }
    }

    /// The steps that lead to a part of a value. The same position can exist in several variants.
    fn steps(&self, value: Owned, spot: &Spot, fields: &[String]) -> Vec<Vec<Step>> {
        if let Some(steps) = self.parts.get(&(value, fields.to_vec())) {
            return steps.clone();
        }
        let mut path = spot.place.path.clone();
        if matches!(spot.ty, Type::Ref { .. }) && !fields.is_empty() {
            path.push(Step::Deref);
        }
        for field in fields {
            let step = match field.parse::<usize>() {
                // Without any move, the variant is not known.
                Ok(_) if matches!(value, Owned::Temporary(_)) => return Vec::new(),
                Ok(index) => Step::Item(index),
                Err(_) => Step::Field(field.clone()),
            };
            path.push(step);
        }
        vec![path]
    }

    /// Whether there is something to destroy at the end of `path`, which starts from the local of
    /// `spot`. A generic part can be `Copy` in this version.
    fn is_destroyed(&self, spot: &Spot, path: &[Step]) -> bool {
        let Root::Local(local) = spot.place.root else {
            return true;
        };
        let mut ty = self.locals[local.0].ty.owned();
        for step in path {
            let next = match (step, &ty) {
                (Step::Deref, Ty::Shared(inner)) | (Step::Some, Ty::Option(inner)) => {
                    Some((**inner).clone())
                }
                (Step::Deref, ty) => Some(ty.clone()),
                (Step::Item(index), Ty::Tuple(items)) => items.get(*index).cloned(),
                (Step::Field(name), ty) => self.world().field(ty, name),
                (Step::Variant(name, index), ty) => {
                    let mut parts = self.world().variant(ty, name).into_iter();
                    parts.nth(*index).map(|(_, ty)| ty)
                }
                _ => None,
            };
            match next {
                Some(next) => ty = next,
                None => return true,
            }
        }
        !self.world().is_plain(&ty)
    }

    fn planned_drop(&mut self, drop: &rob_ownership::Drop) {
        let Some(spot) = self.owned_spot(drop.value) else {
            return; // its code never runs
        };
        // The values whose type is `Copy` in this version have nothing to destroy.
        if drop.fields.is_empty() && !self.world().is_owned(&spot.ty) {
            return;
        }
        let Some(path) = self
            .steps(drop.value, &spot, &drop.fields)
            .into_iter()
            .next()
        else {
            return;
        };
        let root = spot.place.root.clone();
        let mut parts = Vec::new();
        for Missing { fields, is_tested } in &drop.missing {
            let flag = self.gone.get(&(drop.value, fields.clone())).copied();
            for path in self.steps(drop.value, &spot, fields) {
                if self.is_destroyed(&spot, &path) {
                    parts.push((path, flag.filter(|_| *is_tested)));
                }
            }
        }
        let gone = self.gone.get(&(drop.value, drop.fields.clone())).copied();
        let gone = gone.filter(|_| drop.is_tested);
        let place = Place { root, path };
        self.statement(StatementKind::Drop(Drop { place, gone, parts }));
        if let (Owned::Temporary(_), Some(gone)) = (drop.value, gone) {
            self.set_flag(gone, true); // for the next turn of a loop
        }
    }

    /// The old value of an assignment, once the new one is ready.
    pub(super) fn drop_target(&mut self, span: Span, target: &Spot, is_followed: bool) {
        if !is_followed {
            // Reached through a call, so it is always there.
            if self.world().is_owned(&target.ty) {
                self.statement(StatementKind::Drop(Drop {
                    place: target.place.clone(),
                    gone: None,
                    parts: Vec::new(),
                }));
            }
            return;
        }
        let steps = self.world().drops.get(&(span, Exit::Assign));
        for step in steps.into_iter().flatten() {
            let Planned::Drop(drop) = step else {
                continue;
            };
            if !self.world().is_owned(&target.ty) {
                continue;
            }
            let gone = self.gone.get(&(drop.value, drop.fields.clone())).copied();
            let mut parts = Vec::new();
            let Some(spot) = self.owned_spot(drop.value) else {
                continue; // its code never runs
            };
            for Missing { fields, is_tested } in &drop.missing {
                let flag = self.gone.get(&(drop.value, fields.clone())).copied();
                for path in self.steps(drop.value, &spot, fields) {
                    if self.is_destroyed(&spot, &path) {
                        parts.push((path, flag.filter(|_| *is_tested)));
                    }
                }
            }
            self.statement(StatementKind::Drop(Drop {
                place: target.place.clone(),
                gone: gone.filter(|_| drop.is_tested),
                parts,
            }));
        }
    }
}
