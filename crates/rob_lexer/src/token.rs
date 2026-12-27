use logos::Logos;
use rob_span::Span;

/// A token and its position in the source.
#[derive(Debug, Clone, PartialEq)]
pub struct Spanned {
    pub token: Token,
    pub span: Span,
}

/// A piece of a string literal.
#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    /// Literal text, with escapes already decoded.
    Text(String),
    /// The tokens of a `${...}` or `$name` interpolation. Their spans point into the
    /// whole source, not into the string.
    Interpolation { tokens: Vec<Spanned>, span: Span },
}

/// A lexical token.
///
/// Numbers, characters, strings and block comments are only recognized by their first
/// characters here. The driver in `lib.rs` reads the rest and fills in the values.
#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+", skip r"//[^\n]*")]
pub enum Token {
    /// Matches malformed numbers too, such as `12abc`, to report them as a whole.
    #[regex(r"[0-9][0-9A-Za-z_]*", |_| 0)]
    Int(u64),
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9A-Za-z_]*", |_| 0.0)]
    Float(f64),
    #[token("'", |_| '\0')]
    Char(char),
    #[token("\"", |_| Vec::new())]
    Str(Vec<StrPart>),
    #[regex(r"[A-Za-z_][A-Za-z0-9_]*", |lex| lex.slice().to_owned())]
    Ident(String),
    /// The wildcard `_`.
    #[token("_", priority = 3)]
    Underscore,

    // Keywords
    #[token("package")]
    Package,
    #[token("import")]
    Import,
    #[token("as")]
    As,
    #[token("class")]
    Class,
    #[token("interface")]
    Interface,
    #[token("enum")]
    Enum,
    #[token("fun")]
    Fun,
    #[token("init")]
    Init,
    #[token("public")]
    Public,
    #[token("private")]
    Private,
    #[token("open")]
    Open,
    #[token("override")]
    Override,
    #[token("abstract")]
    Abstract,
    #[token("static")]
    Static,
    #[token("native")]
    Native,
    #[token("shared")]
    Shared,
    #[token("weak")]
    Weak,
    #[token("view")]
    View,
    #[token("mut")]
    Mut,
    #[token("move")]
    Move,
    #[token("throws")]
    Throws,
    #[token("throw")]
    Throw,
    #[token("try")]
    Try,
    #[token("catch")]
    Catch,
    #[token("finally")]
    Finally,
    #[token("val")]
    Val,
    #[token("if")]
    If,
    #[token("else")]
    Else,
    #[token("while")]
    While,
    #[token("for")]
    For,
    #[token("in")]
    In,
    #[token("return")]
    Return,
    #[token("yield")]
    Yield,
    #[token("yields")]
    Yields,
    #[token("break")]
    Break,
    #[token("continue")]
    Continue,
    #[token("match")]
    Match,
    #[token("async")]
    Async,
    #[token("await")]
    Await,
    #[token("is")]
    Is,
    #[token("true")]
    True,
    #[token("false")]
    False,
    /// Not in the language: read only to suggest `None`.
    #[token("null")]
    Null,
    #[token("this")]
    This,
    #[token("super")]
    Super,

    // Operators and punctuation
    #[token("->")]
    Arrow,
    #[token("+=")]
    PlusEq,
    #[token("-=")]
    MinusEq,
    #[token("*=")]
    StarEq,
    #[token("/=")]
    SlashEq,
    #[token("%=")]
    PercentEq,
    #[token("&=")]
    AmpEq,
    #[token("|=")]
    PipeEq,
    #[token("^=")]
    CaretEq,
    #[token("<<=")]
    ShlEq,
    #[token("==")]
    EqEq,
    #[token("!=")]
    NotEq,
    #[token("<=")]
    LessEq,
    #[token(">=")]
    GreaterEq,
    #[token("&&")]
    AndAnd,
    #[token("||")]
    OrOr,
    #[token("!!")]
    BangBang,
    #[token("?.")]
    QuestionDot,
    #[token("?:")]
    Elvis,
    #[token("..")]
    DotDot,
    #[token("..=")]
    DotDotEq,
    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("*")]
    Star,
    #[token("/")]
    Slash,
    #[token("%")]
    Percent,
    #[token("&")]
    Amp,
    #[token("|")]
    Pipe,
    #[token("^")]
    Caret,
    #[token("~")]
    Tilde,
    // `>>` stays two tokens: it also closes `List<List<Int>>`.
    #[token("<<")]
    Shl,
    #[token("=")]
    Eq,
    #[token("<")]
    Less,
    #[token(">")]
    Greater,
    #[token("!")]
    Bang,
    #[token("?")]
    Question,
    #[token(".")]
    Dot,
    #[token(",")]
    Comma,
    #[token(":")]
    Colon,
    #[token(";")]
    Semi,
    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token("[")]
    LBracket,
    #[token("]")]
    RBracket,
}
