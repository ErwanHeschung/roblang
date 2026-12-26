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

#[derive(Debug, Clone, PartialEq)]
pub enum Callee {
    /// A function of the program.
    Function(String),
    /// Written by the compiler, or in the standard library.
    Built(String),
    /// Depends on the object, which is the first argument.
    Virtual(String),
    /// A lambda.
    ///
    /// With the types of its parameters.
    Value(Operand, Vec<Type>),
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
            Type::Value(ty) | Type::Ref { ty, .. } => ty.clone(),
            Type::Option(inner) => Ty::Option(Box::new(inner.owned())),
            Type::Tuple(items) => Ty::Tuple(items.iter().map(Type::owned).collect()),
            Type::Iterator { item, .. } => item.owned(),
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

impl Function {
    /// The blocks that start a loop which goes back to them from several places.
    pub fn starts_again(&self) -> std::collections::HashSet<BlockId> {
        let mut once = std::collections::HashSet::new();
        let mut several = std::collections::HashSet::new();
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

    /// The locals whose value is given to something else, or returned.
    pub fn given(&self) -> std::collections::HashSet<LocalId> {
        let mut given = std::collections::HashSet::from([LocalId(0)]);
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

impl Value {
    fn operands(&self) -> Vec<&Operand> {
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
            Value::Variant(_, all) | Value::Tuple(all) | Value::Lambda(_, all) => {
                all.iter().collect()
            }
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
