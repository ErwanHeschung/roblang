//! Abstract syntax tree for the Rob language.
//!
//! Covers types, expressions, patterns and statements. Declarations come next. Every node
//! that a diagnostic may point to carries a [`Span`].

mod sexpr;

pub use sexpr::Sexpr;

/// A half-open byte range `[start, end)` into the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    /// Creates a span from a start and end byte offset.
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// A name written in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

/// How a parameter, an argument or a loop takes its value (ADR 0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// No marker: read-only borrow, or a copy.
    Read,
    Mut,
    Move,
}

// Types

#[derive(Debug, Clone, PartialEq)]
pub struct Type {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Named {
        path: Vec<Name>,
        args: Vec<Type>,
    },
    Function {
        params: Vec<(Mode, Type)>,
        result: Box<Type>,
    },
    Tuple(Vec<Type>),
    /// `T?`. A qualifier binds tighter: `shared T?` is an optional shared handle.
    Optional(Box<Type>),
    Shared(Box<Type>),
    Weak(Box<Type>),
    /// `view T`, or `view(source) T`.
    View {
        source: Option<Name>,
        inner: Box<Type>,
    },
}

// Expressions

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

/// A literal constant.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// Unsigned: a leading `-` is a separate unary operator.
    Int(u64),
    Float(f64),
    Char(char),
    Bool(bool),
    Null,
    /// The unit value `()`.
    Unit,
}

/// A piece of a string.
#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Text(String),
    Interpolation(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
    Plus,
    Await,
    /// Marks a call that can throw.
    Try,
    /// Allocates a shared value.
    Shared,
}

impl UnaryOp {
    /// The source symbol for this operator.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Not => "!",
            Self::Neg => "-",
            Self::Plus => "+",
            Self::Await => "await",
            Self::Try => "try",
            Self::Shared => "shared",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Elvis,
    Or,
    And,
    Eq,
    NotEq,
    Less,
    Greater,
    LessEq,
    GreaterEq,
    Range,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl BinOp {
    /// The source symbol for this operator.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Elvis => "?:",
            Self::Or => "||",
            Self::And => "&&",
            Self::Eq => "==",
            Self::NotEq => "!=",
            Self::Less => "<",
            Self::Greater => ">",
            Self::LessEq => "<=",
            Self::GreaterEq => ">=",
            Self::Range => "..",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Literal(Literal),
    Str(Vec<StrPart>),
    Ident(String),
    This,
    Super,
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `target = value`, or `target += value` when `op` is set.
    Assign {
        op: Option<BinOp>,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    /// `value is T`
    Is {
        value: Box<Expr>,
        ty: Type,
    },
    /// `value as T`
    Cast {
        value: Box<Expr>,
        ty: Type,
    },
    /// `object.name`, or `object?.name` when `safe`.
    Member {
        object: Box<Expr>,
        name: Name,
        safe: bool,
    },
    /// `tuple.0`
    TupleIndex {
        tuple: Box<Expr>,
        index: u64,
    },
    /// `object[index]`
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<Type>,
        args: Vec<Arg>,
    },
    /// `value!!`
    NonNull(Box<Expr>),
    /// `weak(value)`
    Weak(Box<Expr>),
    Lambda {
        /// Written `move (...) -> ...`: takes ownership of what it captures.
        captures_by_move: bool,
        params: Vec<LambdaParam>,
        body: Box<Expr>,
    },
    Tuple(Vec<Expr>),
    If {
        condition: Box<Expr>,
        then: Block,
        /// Another `If`, or a `Block`.
        otherwise: Option<Box<Expr>>,
    },
    Match {
        subject: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Block(Block),
    Return(Option<Box<Expr>>),
    Throw(Box<Expr>),
    Break,
    Continue,
}

/// An argument of a call.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: Option<Name>,
    pub mode: Mode,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaParam {
    pub mode: Mode,
    pub name: Name,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
}

// Patterns

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatternKind {
    Wildcard,
    Literal(Literal),
    /// A string without interpolation.
    Str(String),
    /// A single name, which is either a new binding or a variant without fields. Name
    /// resolution decides.
    Name(Name),
    Variant {
        path: Vec<Name>,
        fields: Vec<(Option<Name>, Pattern)>,
    },
    Tuple(Vec<Pattern>),
}

// Statements

/// Statements between braces.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub statements: Vec<Stmt>,
    /// The last expression when it has no semicolon: the value of the block.
    pub value: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `name: T = value;`
    Let {
        mutable: bool,
        name: Name,
        ty: Type,
        value: Option<Expr>,
    },
    Expr(Expr),
    While {
        condition: Expr,
        body: Block,
    },
    For {
        /// `Mode::Move` when each element is consumed.
        mode: Mode,
        name: Name,
        ty: Type,
        iterable_mode: Mode,
        iterable: Expr,
        body: Block,
    },
    Try {
        body: Block,
        catches: Vec<Catch>,
        finally: Option<Block>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Catch {
    pub name: Name,
    pub ty: Type,
    pub body: Block,
}
