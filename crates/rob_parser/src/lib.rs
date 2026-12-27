//! Recursive-descent parser for the Rob language, following `docs/grammar.md`.
//!
//! [`parse_file`] continues after a syntax error, to report several of them at once.

mod decl;
mod diagnostic;
mod expr;
mod foreign;
mod pattern;
mod recovery;
mod spelling;
mod stmt;
mod ty;

use std::fmt;

use rob_ast::{Block, Expr, File, ModifierKind, Name};
use rob_lexer::{tokenize_from, LexErrorKind, Spanned, Token};
use rob_span::Span;

pub use foreign::Foreign;

/// How deeply constructs can be nested. Prevents a stack overflow on hostile input.
const MAX_DEPTH: usize = 128;

/// An error produced while parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub kind: ParseErrorKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseErrorKind {
    /// Syntax from another language.
    Foreign(Box<Foreign>),
    /// Rob writes the same thing in another way.
    OtherSpelling(Box<Foreign>),
    /// The source could not be tokenized.
    Lex(LexErrorKind),
    /// Something else was expected here. `found` is source text, or `None` at the end.
    Expected {
        expected: &'static str,
        found: Option<String>,
    },
    /// A forgotten semicolon, at the end of a line or of a block.
    MissingSemicolon {
        found: Option<String>,
    },
    /// A forgotten comma after an arm of a `match`.
    MissingComma {
        found: Option<String>,
    },
    /// The left side of an assignment is not a variable, a field or an element.
    /// `class Door(open: Bool)`
    KeywordAsName {
        word: String,
        expected: &'static str,
    },
    /// `(1, move name)`: the value moves without the word.
    NeedlessMove,
    InvalidAssignmentTarget,
    /// `a..b..c` or `a is T is U`.
    NotChainable(&'static str),
    /// `if` used as a value needs an `else`.
    MissingElse,
    /// `try { ... }` without `catch` or `finally`.
    TryWithoutHandler,
    /// `try { ... } catch ...` used as a value.
    TryBlockAsValue,
    /// A pattern contains a string with an interpolation.
    InterpolatedPattern,
    /// `9..=0` in a pattern.
    EmptyRange,
    /// The same modifier twice, or both `public` and `private`.
    ConflictingModifiers(ModifierKind, ModifierKind),
    /// `mut fun` or `move fun` on a free function.
    ReceiverModeOutsideType,
    ConstantWithoutValue,
    /// A class, interface or enum inside another one.
    NestedType,
    ImportAfterDeclaration,
    /// A function or a type inside a function.
    LocalDeclaration,
    /// `yield` in a function without `yields`, in a lambda, or in a `finally`.
    MisplacedYield,
    TooDeep,
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lex(kind) => write!(f, "{kind}"),
            Self::Expected { expected, found } => write_expected(f, expected, found),
            Self::MissingSemicolon { found } => write_expected(f, "';'", found),
            Self::MissingComma { found } => write_expected(f, "',' or '}'", found),
            Self::Foreign(advice) | Self::OtherSpelling(advice) => f.write_str(&advice.message),
            Self::KeywordAsName { word, expected } => {
                write!(f, "'{word}' is a keyword, so it cannot be {expected}")
            }
            Self::NeedlessMove => f.write_str("'move' is not written here"),
            Self::InvalidAssignmentTarget => {
                f.write_str("only a variable, a field or an element can be assigned")
            }
            Self::NotChainable(op) => write!(f, "'{op}' cannot be chained; add parentheses"),
            Self::MissingElse => f.write_str("an 'if' used as a value needs an 'else'"),
            Self::TryWithoutHandler => {
                f.write_str("a 'try' block needs at least one 'catch' or 'finally'")
            }
            Self::TryBlockAsValue => f.write_str("a 'try' block cannot be used as a value"),
            Self::InterpolatedPattern => f.write_str("a pattern cannot contain an interpolation"),
            Self::EmptyRange => f.write_str("this range is empty: its end is before its start"),
            Self::ConflictingModifiers(first, second) if first == second => {
                write!(f, "'{}' is written twice", first.symbol())
            }
            Self::ConflictingModifiers(first, second) => write!(
                f,
                "'{}' and '{}' cannot be used together",
                first.symbol(),
                second.symbol()
            ),
            Self::ReceiverModeOutsideType => {
                f.write_str("only a method can be 'mut fun' or 'move fun'")
            }
            Self::ConstantWithoutValue => f.write_str("a constant needs a value"),
            Self::NestedType => {
                f.write_str("types cannot be nested; move this one to the top level")
            }
            Self::ImportAfterDeclaration => {
                f.write_str("imports must come before the declarations")
            }
            Self::LocalDeclaration => {
                f.write_str("functions and types cannot be declared inside a function")
            }
            Self::MisplacedYield => {
                f.write_str("only a function that says 'yields' can 'yield' a value")
            }
            Self::TooDeep => f.write_str("this code is nested too deeply"),
        }
    }
}

fn write_expected(
    f: &mut fmt::Formatter<'_>,
    expected: &str,
    found: &Option<String>,
) -> fmt::Result {
    match found {
        Some(found) => write!(f, "expected {expected}, found '{found}'"),
        None => write!(f, "expected {expected}, found the end of the input"),
    }
}

type Result<T> = std::result::Result<T, ParseError>;

/// The result of parsing a source file.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    /// What could be understood. Parts with an error are left out.
    pub file: File,
    /// The lexical and syntax errors, in source order. The tree is only complete if this is
    /// empty.
    pub errors: Vec<ParseError>,
}

/// Parses a whole source file, collecting every error on the way.
pub fn parse_file(source: &str) -> Parsed {
    parse_file_from(source, 0)
}

/// Like `parse_file`, for the file that begins at `start` in `source` and goes to its end. The
/// positions are those in the whole text.
pub fn parse_file_from(source: &str, start: usize) -> Parsed {
    let (file, errors) = parse_all(source, start, |parser| parser.file());
    Parsed { file, errors }
}

/// Parses `source` as a single expression. Returns the first error, if any.
pub fn parse_expr(source: &str) -> Result<Expr> {
    parse_one(source, |parser| parser.expr())
}

/// Parses `source` as a block, braces included. Returns the first error, if any.
pub fn parse_block(source: &str) -> Result<Block> {
    parse_one(source, |parser| parser.block())
}

fn parse_one<T>(source: &str, parse: impl FnOnce(&mut Parser) -> Result<T>) -> Result<T> {
    let (node, errors) = parse_all(source, 0, |parser| {
        let node = parse(parser);
        match node.and_then(|node| parser.expect_end().map(|()| node)) {
            Ok(node) => Some(node),
            Err(error) => {
                parser.record(error);
                None
            }
        }
    });
    match (node, errors.into_iter().next()) {
        (Some(node), None) => Ok(node),
        (_, Some(error)) => Err(error),
        (None, None) => unreachable!("a failure is always recorded"),
    }
}

fn parse_all<T>(
    source: &str,
    start: usize,
    parse: impl FnOnce(&mut Parser) -> T,
) -> (T, Vec<ParseError>) {
    let lexed = tokenize_from(source, start);
    let end = Span::new(source.len(), source.len());
    let mut parser = Parser::new(source, &lexed.tokens, end, 0);
    let node = parse(&mut parser);
    let errors = recovery::merge_errors(source, lexed.errors, parser.errors);
    (node, errors)
}

struct Parser<'a> {
    source: &'a str,
    tokens: &'a [Spanned],
    pos: usize,
    /// Where the input ends, for errors past the last token.
    end: Span,
    depth: usize,
    errors: Vec<ParseError>,
    /// What `yield` gives here. `None` if it is not possible.
    yields: Option<rob_ast::Type>,
    /// Set when parsing was abandoned. Later errors are ignored.
    stopped: bool,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, tokens: &'a [Spanned], end: Span, depth: usize) -> Self {
        Self {
            source,
            tokens,
            pos: 0,
            end,
            depth,
            errors: Vec::new(),
            yields: None,
            stopped: false,
        }
    }

    fn peek(&self) -> Option<&'a Token> {
        self.peek_at(0)
    }

    /// The token `offset` places after the current one.
    fn peek_at(&self, offset: usize) -> Option<&'a Token> {
        self.tokens.get(self.pos + offset).map(|t| &t.token)
    }

    fn at(&self, token: &Token) -> bool {
        self.peek() == Some(token)
    }

    /// The span of the current token, or the end of the input.
    fn span(&self) -> Span {
        self.tokens.get(self.pos).map_or(self.end, |t| t.span)
    }

    /// The span from `start` to the last consumed token.
    fn span_from(&self, start: usize) -> Span {
        let end = match self.pos.checked_sub(1) {
            Some(last) => self.tokens[last].span.end,
            None => start,
        };
        Span::new(start, end.max(start))
    }

    /// Consumes the current token if it is `token`.
    fn eat(&mut self, token: &Token) -> bool {
        let found = self.at(token);
        if found {
            self.pos += 1;
        }
        found
    }

    fn expect(&mut self, token: &Token, expected: &'static str) -> Result<()> {
        if self.eat(token) {
            return Ok(());
        }
        Err(self.expected(expected))
    }

    fn expect_end(&self) -> Result<()> {
        match self.peek() {
            Some(_) => Err(self.expected("the end of the input")),
            None => Ok(()),
        }
    }

    /// The closing semicolon. An error points right after the previous token, which is
    /// where it is missing.
    fn semicolon(&mut self) -> Result<()> {
        if self.eat(&Token::Semi) {
            return Ok(());
        }
        let mut error = self.expected("';'");
        let end = self.span_from(0).end;
        error.span = Span::new(end, end);
        if self.at_line_start() || matches!(self.peek(), None | Some(Token::RBrace)) {
            // Just forgotten: the next item starts here.
            let found = self.found();
            self.report(ParseErrorKind::MissingSemicolon { found }, error.span);
            return Ok(());
        }
        Err(error)
    }

    fn name(&mut self, expected: &'static str) -> Result<Name> {
        let span = self.span();
        match self.peek() {
            Some(Token::Ident(text)) => {
                self.pos += 1;
                let text = text.clone();
                Ok(Name { text, span })
            }
            _ if self.is_keyword(self.pos) && !self.at_line_start() => {
                self.error(self.keyword_as_name(self.pos, expected), span)
            }
            _ => Err(self.expected(expected)),
        }
    }

    fn is_keyword(&self, index: usize) -> bool {
        self.tokens.get(index).is_some_and(|found| {
            let is_word = self.source[found.span.start..].starts_with(char::is_alphabetic);
            is_word && !matches!(found.token, Token::Ident(_))
        })
    }

    fn keyword_as_name(&self, index: usize, expected: &'static str) -> ParseErrorKind {
        let span = self.tokens[index].span;
        let word = self.source[span.start..span.end].to_owned();
        ParseErrorKind::KeywordAsName { word, expected }
    }

    /// Where the keyword of `open: Bool` is, if it is written as a name. It can already be read,
    /// as a modifier.
    fn keyword_before_colon(&self) -> Option<usize> {
        let index = match self.at(&Token::Colon) {
            true => self.pos.checked_sub(1)?,
            false => self.pos,
        };
        let is_name = self.tokens.get(index + 1).map(|t| &t.token) == Some(&Token::Colon);
        (is_name && self.is_keyword(index)).then_some(index)
    }

    /// `IDENT ('.' IDENT)*`
    fn path(&mut self, expected: &'static str) -> Result<Vec<Name>> {
        let mut path = vec![self.name(expected)?];
        while self.eat(&Token::Dot) {
            path.push(self.name("a name after '.'")?);
        }
        Ok(path)
    }

    /// Items separated by commas, up to `close`, which is consumed.
    fn comma_list<T>(
        &mut self,
        close: &Token,
        expected: &'static str,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        if self.eat(close) {
            return Ok(items);
        }
        loop {
            items.push(item(self)?);
            if !self.eat(&Token::Comma) {
                self.expect(close, expected)?;
                return Ok(items);
            }
        }
    }

    fn error<T>(&self, kind: ParseErrorKind, span: Span) -> Result<T> {
        Err(ParseError { kind, span })
    }

    /// The text of the current token, or `None` at the end of the input.
    fn found(&self) -> Option<String> {
        let span = self.span();
        let text = &self.source[span.start..span.end];
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// An error saying that the current token is not the expected one.
    fn expected(&self, expected: &'static str) -> ParseError {
        let span = self.span();
        let found = self.found();
        ParseError {
            kind: ParseErrorKind::Expected { expected, found },
            span,
        }
    }

    /// Runs `parse` one nesting level deeper.
    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return self.error(ParseErrorKind::TooDeep, self.span());
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }
}
