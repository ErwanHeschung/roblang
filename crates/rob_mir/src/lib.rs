//! The middle representation (MIR): a program made of simple steps, close to the machine.
//!
//! `docs/mir.md` describes it. Compared to the source:
//!
//! - each version of a generic function is separate, so every type is known;
//! - the control flow is a graph of blocks, with an edge for each error;
//! - what is borrowed, moved, copied and destroyed is written.

mod counts;
mod lower;
mod text;
mod verify;
mod visit;
mod world;

use std::collections::HashSet;

use rob_ast::{BinOp, Literal, UnaryOp};
use rob_span::Span;
use rob_types::Ty;

pub use lower::lower;
pub use text::to_text;
pub use verify::verify;

#[derive(Debug, Clone, Default)]
pub struct Program {
    /// The methods that depend on the object, and are called.
    pub virtuals: Vec<Virtual>,
    /// The types whose objects are used without knowing it.
    pub objects: Vec<Object>,
    /// The classes and enums of the values, each one after those that it contains.
    pub types: Vec<TypeInfo>,
    /// The constants and the static fields. The function `value of A` gives the value of `A`. Each
    /// one comes after those that its value needs.
    pub globals: Vec<Global>,
    pub functions: Vec<Function>,
}

/// A method that depends on the object.
#[derive(Debug, Clone)]
pub struct Virtual {
    /// With the type that the caller knows, such as `Shape.area`.
    pub name: String,
    /// The first one is the object.
    pub params: Vec<Type>,
    pub result: Type,
    pub throws: Option<Ty>,
}

/// A type whose objects can be used as an interface or an open class.
#[derive(Debug, Clone)]
pub struct Object {
    pub ty: Ty,
    /// The interfaces and the open classes that it has, with itself.
    pub supertypes: Vec<Ty>,
    /// The function that runs for each method that depends on the object.
    pub methods: Vec<(String, String)>,
}

/// What the objects of a type contain.
#[derive(Debug, Clone)]
pub struct TypeInfo {
    pub ty: Ty,
    pub kind: TypeKind,
    /// A value of this type can be of a more precise class.
    pub varies: bool,
    /// It is copied byte by byte, and never lent.
    pub is_plain: bool,
    /// The functions that the program writes for `clone`, `equals`, `hash`, `toString`
    /// and `compareTo`. The others work on each field.
    pub written: Vec<(&'static str, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeKind {
    /// The names and the types of the fields. Those of the base class come first.
    Class(Vec<(String, Ty)>),
    /// The names of the variants, and the types of their values.
    Enum(Vec<(String, Vec<Ty>)>),
    Interface,
}

#[derive(Debug, Clone)]
pub struct Global {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone)]
pub struct Function {
    /// Unique in the program, such as `Stack<Int>.push`.
    pub name: String,
    /// The first one receives the result. The parameters follow, then the captures.
    pub locals: Vec<Local>,
    pub params: usize,
    /// How many values a lambda has from the function around.
    pub captures: usize,
    /// The type of the error that it can throw.
    pub throws: Option<Ty>,
    /// It starts with the first one.
    pub blocks: Vec<Block>,
    /// Where it is in the source. `None` if the compiler or the standard library writes it.
    pub at: Option<usize>,
    /// The parts of the source where its variables have a meaning.
    pub scopes: Vec<Span>,
}

#[derive(Debug, Clone)]
pub struct Local {
    /// Empty for a value that the source does not name.
    pub name: String,
    pub ty: Type,
    /// The value must be destroyed, or given away, on every path.
    pub is_owned: bool,
    /// Where the source declares it, if it is a variable.
    pub at: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub usize);

/// What a local contains.
#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Value(Ty),
    /// The address of a value that belongs to someone else.
    Ref {
        mutable: bool,
        ty: Ty,
    },
    /// Optional, with a part that is borrowed: `view T?`.
    Option(Box<Type>),
    /// A tuple with a part that is borrowed.
    Tuple(Vec<Type>),
    /// Reads elements of this type, one by one.
    Iterator {
        item: Box<Type>,
        /// The collection.
        from: Ty,
        /// The collection belongs to it.
        is_owner: bool,
    },
    /// A call that is ready, of a function that yields values of this type.
    Generator(Box<Type>),
    /// The code of a loop, which receives values of this type. A function that yields has one, as
    /// its last parameter.
    Body(Box<Type>),
    /// A `Mutex` with this content, which this thread has locked. Its end unlocks it.
    Lock(Ty),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Root {
    Local(LocalId),
    Global(String),
}

/// A part of a value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    Field(String),
    /// Of a tuple.
    Item(usize),
    /// The content of an optional value that exists.
    Some,
    /// A value of a variant, by its position.
    Variant(String, usize),
    /// Follows a reference, or a `shared` handle.
    Deref,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    pub root: Root,
    pub path: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// The original stays valid. For a plain value or a reference.
    Copy(Place),
    /// The original must not be used after.
    Move(Place),
    Literal(Literal),
    Text(String),
    /// The absent value.
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TextPart {
    Text(String),
    Value(Operand),
}

/// How a local gets its value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Use(Operand),
    /// Borrows a value. An optional value or a tuple becomes one whose parts are borrowed.
    Lend {
        place: Place,
        mutable: bool,
    },
    /// Copies a value that contains `shared` or `weak` handles, and counts them. If its parts are
    /// borrowed, the copy has the parts themselves.
    Share(Place),
    Unary(UnaryOp, Operand),
    Binary(BinOp, Operand, Operand),
    /// Gives the value the type of its target: puts it in an optional value, reads a `shared`
    /// object, or uses a class as one of its interfaces.
    Convert(Operand),
    /// Like `Convert`, to a more precise type. Stops the program if it is not the right one.
    Cast(Operand),
    /// Whether the object has this type.
    IsType(Operand, Ty),
    /// Whether an optional value exists.
    IsSome(Place),
    IsVariant(Place, String),
    /// An object with these fields, which have no value yet.
    Empty(Vec<String>),
    Variant(String, Vec<Operand>),
    Tuple(Vec<Operand>),
    /// Puts a value in memory that several handles share.
    Shared(Operand),
    /// From a `shared` handle.
    Weak(Operand),
    /// The code, and what it keeps from the function around.
    Lambda(String, Vec<Operand>),
    Text(Vec<TextPart>),
    /// Reads a collection one element at a time.
    Iterate(Operand),
    /// The call of a function that yields. It runs at the `End::Next` of the loop, which gives it the
    /// last argument.
    Each(Callee, Vec<Operand>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub kind: StatementKind,
    /// Where it comes from in the source, in bytes.
    pub at: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatementKind {
    Set(Place, Value),
    Drop(Drop),
    /// The code leaves the loop that reads this `Type::Generator`. The function that yields
    /// destroys what it has, before the next statement.
    Leave(LocalId),
}

/// Destroys a value.
#[derive(Debug, Clone, PartialEq)]
pub struct Drop {
    pub place: Place,
    /// Nothing happens if this local is true.
    pub gone: Option<LocalId>,
    /// The parts that must not be destroyed: always, or only if a local is true.
    pub parts: Vec<(Vec<Step>, Option<LocalId>)>,
}

/// The name of the `Callee::Built` that gives each number of a range, or each element of a list, to a
/// loop whose turns several threads share.
pub const PARALLEL: &str = "parallel";

#[derive(Debug, Clone, PartialEq)]
pub enum Callee {
    /// A function of the program.
    Function(String),
    /// Written by the compiler, or in the standard library.
    Built(String),
    /// A function of C, with the types of its parameters.
    Native(String, Vec<Type>),
    /// Depends on the object, which is the first argument.
    Virtual(String),
    /// A lambda.
    ///
    /// With the types of its parameters.
    Value(Operand, Vec<Type>),
    /// The code of the loop that reads what this function yields: a `Type::Body`. The result is false
    /// if the loop stops.
    Body(LocalId),
}

/// What a loop does with each value of a function that yields.
#[derive(Debug, Clone)]
pub struct Turn {
    /// The block that ends with the `End::Next`.
    pub head: BlockId,
    /// Those that run at each turn, until the next one or a `StatementKind::Leave`.
    pub blocks: HashSet<BlockId>,
    /// The locals that they use, and that something else uses too.
    pub shared: std::collections::BTreeSet<LocalId>,
    /// Those that nothing else uses.
    pub own: std::collections::BTreeSet<LocalId>,
}

/// How a block ends.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    Goto(BlockId),
    If(Operand, BlockId, BlockId),
    Call {
        callee: Callee,
        args: Vec<Operand>,
        result: LocalId,
        next: BlockId,
        /// Where an error goes, and which local receives it.
        error: Option<(LocalId, BlockId)>,
    },
    /// Reads the next element of a collection, if there is one.
    Next {
        from: LocalId,
        item: LocalId,
        next: BlockId,
        /// Where to go after the last one.
        end: BlockId,
    },
    Return,
    Throw(Operand),
    /// Stops the program.
    Panic(String),
    Unreachable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub end: End,
    /// Where the end comes from in the source.
    pub end_at: usize,
}

/// Something that the compiler cannot translate yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    pub what: String,
    pub span: Span,
}

impl Type {
    /// The type of a copy that owns everything.
    pub fn owned(&self) -> Ty {
        match self {
            Type::Value(ty) | Type::Ref { ty, .. } | Type::Lock(ty) => ty.clone(),
            Type::Option(inner) => Ty::Option(Box::new(inner.owned())),
            Type::Tuple(items) => Ty::Tuple(items.iter().map(Type::owned).collect()),
            Type::Iterator { item, .. } | Type::Generator(item) | Type::Body(item) => item.owned(),
        }
    }
}

impl Place {
    pub fn local(local: LocalId) -> Self {
        Self {
            root: Root::Local(local),
            path: Vec::new(),
        }
    }

    #[must_use]
    pub fn step(mut self, step: Step) -> Self {
        self.path.push(step);
        self
    }
}

/// The methods that leave a list at the same address, with the same size.
pub const KEEP_LIST: [&str; 7] = ["get", "getMut", "set", "swap", "size", "isEmpty", "slice"];

impl Function {
    /// The blocks that start a loop which goes back to them from several places.
    pub fn starts_again(&self) -> HashSet<BlockId> {
        let mut once = HashSet::new();
        let mut several = HashSet::new();
        for (index, block) in self.blocks.iter().enumerate() {
            for to in visit::targets(&mut block.end.clone()) {
                // The blocks of a loop come after its start.
                if to.0 <= index && !once.insert(*to) {
                    several.insert(*to);
                }
            }
        }
        several
    }

    /// The loops that read a function which yields.
    pub fn turns(&self) -> Vec<Turn> {
        let mut turns = Vec::new();
        for (index, block) in self.blocks.iter().enumerate() {
            let End::Next {
                from, item, next, ..
            } = &block.end
            else {
                continue;
            };
            if matches!(self.locals[from.0].ty, Type::Generator(_)) {
                turns.push(self.turn(BlockId(index), *from, *item, *next));
            }
        }
        turns
    }

    fn turn(&self, head: BlockId, from: LocalId, item: LocalId, next: BlockId) -> Turn {
        let mut blocks = HashSet::new();
        let mut todo = vec![next];
        while let Some(id) = todo.pop() {
            if id == head || !blocks.insert(id) {
                continue;
            }
            let block = &self.blocks[id.0];
            if block.leaves(from).is_none() {
                todo.extend(
                    visit::targets(&mut block.end.clone())
                        .into_iter()
                        .map(|id| *id),
                );
            }
        }
        let signature = 0..=self.params + self.captures;
        let mut outside: HashSet<LocalId> = signature.map(LocalId).collect();
        let mut inside = HashSet::from([item]);
        for (index, block) in self.blocks.iter().enumerate() {
            let id = BlockId(index);
            let all = block.statements.len();
            let last = match blocks.contains(&id) {
                true => {
                    let last = block.leaves(from).unwrap_or(all);
                    inside.extend(block.uses(0..=last));
                    last + 1
                }
                false => 0,
            };
            match id == head {
                // Its end gives the variable of the loop to each turn.
                true if all == 0 => {}
                true => outside.extend(block.uses(last..=all - 1)),
                false => outside.extend(block.uses(last..=all)),
            }
        }
        inside.remove(&from);
        let (shared, own) = inside.into_iter().partition(|id| outside.contains(id));
        Turn {
            head,
            blocks,
            shared,
            own,
        }
    }

    /// The locals that are only read, or used by methods which keep the number of elements of a
    /// collection. If it is a `mut view` of a list, the list stays at the same address.
    pub fn steady(&self) -> HashSet<LocalId> {
        let mut steady: HashSet<LocalId> = (0..self.locals.len()).map(LocalId).collect();
        let mut note = |local: &mut LocalId| {
            steady.remove(local);
        };
        // The locals that are the view of the same list as another one.
        let mut same = Vec::new();
        for block in &self.blocks {
            for statement in &block.statements {
                match statement.kind.clone() {
                    // It starts to be the view of another list.
                    StatementKind::Set(place, mut value) if place.path.is_empty() => {
                        match (&place.root, value.viewed()) {
                            (Root::Local(to), Some(from)) => same.push((*to, from)),
                            _ => visit::value(&mut value, &mut note),
                        }
                    }
                    kind => visit::statement(&mut Statement { kind, ..*statement }, &mut note),
                }
            }
            let mut end = block.end.clone();
            if let End::Call {
                callee: Callee::Built(name),
                args,
                ..
            } = &mut end
            {
                let method = name.rsplit('.').next();
                let is_whole =
                    |arg: &Operand| matches!(arg, Operand::Copy(place) if place.path.is_empty());
                if method.is_some_and(|name| KEEP_LIST.contains(&name))
                    && args.first().is_some_and(is_whole)
                {
                    args.remove(0);
                }
            }
            if let End::Call { result, .. } = &mut end {
                *result = LocalId(0);
            }
            visit::end(&mut end, &mut note);
        }
        // A list that moves when it is changed through one of them moves for the others.
        let mut count = usize::MAX;
        while steady.len() < count {
            count = steady.len();
            for (to, from) in &same {
                let reads = matches!(self.locals[to.0].ty, Type::Ref { mutable: false, .. });
                if !reads && !steady.contains(to) {
                    steady.remove(from);
                }
            }
        }
        steady
    }

    /// The locals whose value is given to something else, or returned.
    pub fn given(&self) -> HashSet<LocalId> {
        let mut given = HashSet::from([LocalId(0)]);
        let mut note = |operand: &Operand| {
            if let Operand::Move(place) = operand {
                if let Root::Local(local) = place.root {
                    given.insert(local);
                }
            }
        };
        for block in &self.blocks {
            for statement in &block.statements {
                if let StatementKind::Set(_, value) = &statement.kind {
                    value.operands().into_iter().for_each(&mut note);
                }
            }
            match &block.end {
                End::Call { callee, args, .. } => {
                    if let Callee::Value(code, _) = callee {
                        note(code);
                    }
                    args.iter().for_each(&mut note);
                }
                End::If(operand, ..) | End::Throw(operand) => note(operand),
                _ => {}
            }
        }
        given
    }
}

impl Block {
    /// The statement that leaves this loop.
    pub fn leaves(&self, from: LocalId) -> Option<usize> {
        let is_it = |item: &Statement| item.kind == StatementKind::Leave(from);
        self.statements.iter().position(is_it)
    }

    /// Where it can go.
    pub fn after(&self) -> Vec<BlockId> {
        let mut end = self.end.clone();
        visit::targets(&mut end).into_iter().map(|id| *id).collect()
    }

    /// The locals that it writes itself, not through their address, until it leaves the loop `from`.
    pub fn written(&self, from: LocalId) -> Vec<LocalId> {
        let last = self.leaves(from);
        let statements = &self.statements[..last.unwrap_or(self.statements.len())];
        let mut written = Vec::new();
        for statement in statements {
            if let StatementKind::Set(place, _) = &statement.kind {
                if let (Root::Local(id), false) = (&place.root, place.path.contains(&Step::Deref)) {
                    written.push(*id);
                }
            }
        }
        if let (End::Call { result, error, .. }, None) = (&self.end, last) {
            written.push(*result);
            written.extend(error.iter().map(|(id, _)| *id));
        }
        written
    }

    /// The locals that some of its statements use. Its end comes after them.
    pub fn uses(&self, statements: std::ops::RangeInclusive<usize>) -> HashSet<LocalId> {
        let mut used = HashSet::new();
        let mut note = |local: &mut LocalId| {
            used.insert(*local);
        };
        for (index, statement) in self.statements.iter().enumerate() {
            if statements.contains(&index) {
                visit::statement(&mut statement.clone(), &mut note);
            }
        }
        if statements.contains(&self.statements.len()) {
            visit::end(&mut self.end.clone(), &mut note);
        }
        used
    }
}

impl Value {
    /// The local that is a view of the same thing, if this value is only a copy of it.
    pub fn viewed(&self) -> Option<LocalId> {
        let (place, path): (_, &[Step]) = match self {
            Value::Use(Operand::Copy(place)) => (place, &[]),
            Value::Lend { place, .. } => (place, &[Step::Deref]),
            _ => return None,
        };
        match place.root {
            Root::Local(local) if place.path == path => Some(local),
            _ => None,
        }
    }

    pub fn operands(&self) -> Vec<&Operand> {
        match self {
            Value::Use(from)
            | Value::Unary(_, from)
            | Value::Convert(from)
            | Value::Cast(from)
            | Value::IsType(from, _)
            | Value::Shared(from)
            | Value::Weak(from)
            | Value::Iterate(from) => vec![from],
            Value::Binary(_, a, b) => vec![a, b],
            Value::Variant(_, all)
            | Value::Tuple(all)
            | Value::Lambda(_, all)
            | Value::Each(_, all) => all.iter().collect(),
            Value::Text(parts) => {
                let parts = parts.iter().filter_map(|part| match part {
                    TextPart::Value(from) => Some(from),
                    TextPart::Text(_) => None,
                });
                parts.collect()
            }
            Value::Lend { .. }
            | Value::Share(_)
            | Value::IsSome(_)
            | Value::IsVariant(..)
            | Value::Empty(_) => Vec::new(),
        }
    }
}
