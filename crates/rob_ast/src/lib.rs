//! Abstract syntax tree for the Rob language.
//!
//! Every node that a diagnostic may point to carries a [`Span`].

mod sexpr;
mod types;
mod walk;

use rob_span::Span;

pub use walk::{walk_block, walk_expr, walk_statement, Node};

pub use sexpr::Sexpr;
pub use types::types_of;

/// A name written in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

/// How a parameter, an argument or a loop takes its value (ADR 0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
        throws: Option<Box<Type>>,
    },
    Tuple(Vec<Type>),
    /// The number in `Array<Int, 8>`.
    Size(u64),
    /// `T?`. A qualifier binds tighter: `shared T?` is an optional shared handle.
    Optional(Box<Type>),
    Shared(Box<Type>),
    Weak(Box<Type>),
    /// `view T`, `view(source) T` or `mut view T`.
    View {
        mutable: bool,
        /// The parameters it can borrow from, if they are written.
        sources: Vec<Name>,
        inner: Box<Type>,
    },
    /// Not written: the type of the value. Only for the parts of a tuple.
    Inferred,
}

/// The variable that holds a tuple whose parts have names. No code can use it.
pub const TUPLE_NAME: &str = "this tuple";

impl Type {
    /// Whether the value gives a part of this type.
    pub fn is_inferred(&self) -> bool {
        match &self.kind {
            TypeKind::Inferred => true,
            TypeKind::Tuple(items) => items.iter().any(Self::is_inferred),
            TypeKind::View { inner, .. } => inner.is_inferred(),
            _ => false,
        }
    }

    /// The same type without `view`.
    pub fn without_view(&self) -> Type {
        let kind = match &self.kind {
            TypeKind::View { inner, .. } => return (**inner).clone(),
            TypeKind::Optional(inner) => TypeKind::Optional(Box::new(inner.without_view())),
            kind => kind.clone(),
        };
        Type {
            kind,
            span: self.span,
        }
    }

    /// `mut view T`, and the names in `view(a, b) T`. `None` if this is not a view.
    pub fn view_parts(&self) -> Option<(bool, &[Name])> {
        match &self.kind {
            TypeKind::View {
                mutable, sources, ..
            } => Some((*mutable, sources)),
            TypeKind::Optional(inner) => inner.view_parts(),
            _ => None,
        }
    }

    /// Whether a value of this type belongs to someone else. `view T?` is an optional view.
    pub fn is_view(&self) -> bool {
        self.view_parts().is_some()
    }
}

// Expressions

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    /// The `values` of `yield each values`, if this is what it reads, and the marker before it.
    pub fn yielded_values(&self) -> Option<(Mode, &Expr)> {
        let ExprKind::Block(block) = &self.kind else {
            return None;
        };
        match block.statements.first().map(|statement| &statement.kind) {
            Some(StmtKind::For {
                each: Some(mode),
                iterable,
                ..
            }) => Some((*mode, iterable)),
            _ => None,
        }
    }
}

/// A literal constant.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// Unsigned: a leading `-` is a separate unary operator.
    Int(u64),
    Float(f64),
    Char(char),
    Bool(bool),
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
    BitNot,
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
            Self::BitNot => "~",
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
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    /// Keeps the sign.
    Shr,
    /// `>>>`: zeros come from the left.
    UnsignedShr,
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
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::BitAnd => "&",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::UnsignedShr => ">>>",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
        }
    }

    pub fn is_shift(self) -> bool {
        matches!(self, Self::Shl | Self::Shr | Self::UnsignedShr)
    }

    /// Whether it works on the bits of an integer.
    pub fn is_bitwise(self) -> bool {
        self.is_shift() || matches!(self, Self::BitOr | Self::BitXor | Self::BitAnd)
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
    Call {
        callee: Box<Expr>,
        type_args: Vec<Type>,
        args: Vec<Arg>,
    },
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
        /// `Move` if the names of the patterns can take the parts of the value. Never `Mut`.
        mode: Mode,
        subject: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Block(Block),
    Return(Option<Box<Expr>>),
    /// `yield value`. If it `is_each`, `yield each values` is read as the block
    /// `{ for (x: T in values) { yield x; } }`: see `Expr::yielded_values`.
    Yield {
        value: Box<Expr>,
        is_each: bool,
    },
    Throw(Box<Expr>),
    Break,
    Continue,
    /// Could not be parsed. The error is already reported.
    Error,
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
    /// `-1`: a number after a `-`.
    Negative(Literal),
    /// `'a'..='z'`: from the first literal to the last one, included.
    Range(Box<Pattern>, Box<Pattern>),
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
    /// `1 | 2`: one of them is enough. Each one declares the same names.
    Or(Vec<Pattern>),
}

impl Pattern {
    /// The names of variables in it. A name that begins with an uppercase letter is a variant.
    pub fn variables(&self) -> Vec<Span> {
        match &self.kind {
            PatternKind::Name(name) if !name.text.starts_with(char::is_uppercase) => {
                vec![name.span]
            }
            PatternKind::Variant { fields, .. } => {
                fields.iter().flat_map(|(_, p)| p.variables()).collect()
            }
            PatternKind::Tuple(items) | PatternKind::Or(items) => {
                items.iter().flat_map(Self::variables).collect()
            }
            _ => Vec::new(),
        }
    }
}

/// The pattern of `value is Token.Int(_)`. The parser reads it as a `match` whose last arm, `_`, is
/// written nowhere.
pub fn question(arms: &[MatchArm]) -> Option<&Pattern> {
    match arms {
        [asked, other] if other.pattern.span.start == other.pattern.span.end => {
            Some(&asked.pattern)
        }
        _ => None,
    }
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
        /// `parallel for`: several threads share the turns.
        is_parallel: bool,
        /// `Mode::Mut` when each element can change, `Mode::Move` when it is consumed.
        mode: Mode,
        /// `_` when the body does not use the element.
        name: Name,
        ty: Type,
        /// For the loop that `yield each mut values` means: the `mut`.
        each: Option<Mode>,
        iterable: Expr,
        body: Block,
    },
    Try {
        body: Block,
        catches: Vec<Catch>,
        finally: Option<Block>,
    },
}

impl StmtKind {
    /// Whether it is the variable of a part of a tuple: the source only has its name.
    pub fn is_part(&self) -> bool {
        let StmtKind::Let { value, .. } = self else {
            return false;
        };
        match value.as_ref().map(|value| &value.kind) {
            Some(ExprKind::TupleIndex { tuple, .. }) => {
                matches!(&tuple.kind, ExprKind::Ident(name) if name == TUPLE_NAME)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Catch {
    pub name: Name,
    pub ty: Type,
    pub body: Block,
}

// Declarations

/// A whole source file.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub package: Option<Vec<Name>>,
    pub imports: Vec<Import>,
    pub declarations: Vec<Decl>,
}

/// `import a.b.C as D;`, or `import a.b.*;`
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub path: Vec<Name>,
    pub wildcard: bool,
    pub alias: Option<Name>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierKind {
    Private,
    Open,
    Override,
    Abstract,
    Static,
    /// Its code is in C.
    Native,
}

impl ModifierKind {
    /// The source keyword for this modifier.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Open => "open",
            Self::Override => "override",
            Self::Abstract => "abstract",
            Self::Static => "static",
            Self::Native => "native",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modifier {
    pub kind: ModifierKind,
    pub span: Span,
}

/// A declaration, at the top level or inside a type.
#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub modifiers: Vec<Modifier>,
    pub kind: DeclKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeclKind {
    Class(Class),
    Interface(Interface),
    Enum(Enum),
    Function(Function),
    Alias(Alias),
    /// A field, or a constant at the top level.
    Field(Field),
    /// `User(name: String) { ... }` in the class `User`. Its name is the one of the class.
    Constructor(Function),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Class {
    pub is_data: bool,
    pub name: Name,
    pub type_params: Vec<TypeParam>,
    /// The fields of a `data class`, which has a single constructor.
    pub constructor: Option<Vec<ConstructorParam>>,
    pub supertypes: Vec<Type>,
    pub members: Vec<Decl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Interface {
    pub name: Name,
    pub type_params: Vec<TypeParam>,
    pub supertypes: Vec<Type>,
    pub members: Vec<Decl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Enum {
    pub name: Name,
    pub type_params: Vec<TypeParam>,
    pub supertypes: Vec<Type>,
    pub variants: Vec<Variant>,
    pub members: Vec<Decl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: Name,
    pub fields: Vec<(Name, Type)>,
}

/// `type Users = Map<String, User>;`: a short name for a type.
#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    pub name: Name,
    pub type_params: Vec<TypeParam>,
    pub ty: Type,
}

/// `T: A + B`
#[derive(Debug, Clone, PartialEq)]
pub struct TypeParam {
    pub name: Name,
    pub bounds: Vec<Type>,
}

impl Class {
    /// The fields between the parentheses of a `data class`.
    pub fn header(&self) -> impl Iterator<Item = &ConstructorParam> + Clone {
        self.constructor.iter().flatten()
    }

    /// What is written in the class to make its objects.
    pub fn constructors(&self) -> impl Iterator<Item = (&Decl, &Function)> {
        self.members.iter().filter_map(|member| match &member.kind {
            DeclKind::Constructor(function) => Some((member, function)),
            _ => None,
        })
    }
}

/// `super(...)` or `this(...)`, before the rest of a constructor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstCall<'a> {
    pub callee: &'a Expr,
    pub args: &'a [Arg],
}

impl FirstCall<'_> {
    /// `this(...)`: another constructor of the class makes the object.
    pub fn is_this(&self) -> bool {
        matches!(self.callee.kind, ExprKind::This)
    }
}

impl Function {
    /// The call that begins a constructor.
    pub fn first_call(&self) -> Option<FirstCall<'_>> {
        let body = self.body.as_ref()?;
        let first = match (body.statements.first(), &body.value) {
            (Some(statement), _) => match &statement.kind {
                StmtKind::Expr(expr) => expr,
                _ => return None,
            },
            (None, value) => value.as_deref()?,
        };
        let ExprKind::Call { callee, args, .. } = &first.kind else {
            return None;
        };
        let is_first = matches!(callee.kind, ExprKind::This | ExprKind::Super);
        is_first.then_some(FirstCall { callee, args })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstructorParam {
    pub modifiers: Vec<Modifier>,
    pub mutable: bool,
    pub name: Name,
    pub ty: Type,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// What a method does with `this`. Always `Read` for a free function.
    pub receiver: Mode,
    pub is_async: bool,
    /// `test "name" { ... }`. Its name is `test "name"`, so no code can call it.
    pub is_test: bool,
    pub name: Name,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    /// `None` means `Unit`.
    pub result: Option<Type>,
    /// `: yields T`. The function gives several values of type `result`, one by one, to a loop.
    pub yields: bool,
    pub throws: Option<Type>,
    /// `where T: A`: bounds on the type parameters of the enclosing type.
    pub bounds: Vec<TypeParam>,
    /// `None` when the signature ends with a semicolon.
    pub body: Option<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub mode: Mode,
    pub name: Name,
    pub ty: Type,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub mutable: bool,
    pub name: Name,
    pub ty: Type,
    pub value: Option<Expr>,
}
