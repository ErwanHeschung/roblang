//! Recursive-descent parser for the Rob language, following `docs/grammar.md`.
//!
//! Parsing stops at the first syntax error; reporting several per file is a separate step.

mod decl;
mod expr;
mod pattern;
mod stmt;
mod ty;

use std::fmt;

use rob_ast::{Block, Expr, File, ModifierKind, Name};
use rob_lexer::{tokenize, LexErrorKind, Spanned, Token};
use rob_span::Span;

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
    /// The source could not be tokenized.
    Lex(LexErrorKind),
    /// Something else was expected here. `found` is source text, or `None` at the end.
    Expected {
        expected: &'static str,
        found: Option<String>,
    },
    /// The left side of an assignment is not a variable, a field or an element.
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
    /// The same modifier twice, or both `public` and `private`.
    ConflictingModifiers(ModifierKind, ModifierKind),
    /// `mut fun` or `move fun` on a free function.
    ReceiverModeOutsideType,
    ConstantWithoutValue,
    TooDeep,
}

impl fmt::Display for ParseErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lex(kind) => write!(f, "{kind}"),
            Self::Expected { expected, found } => match found {
                Some(found) => write!(f, "expected {expected}, found '{found}'"),
                None => write!(f, "expected {expected}, found the end of the input"),
            },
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
            Self::TooDeep => f.write_str("this code is nested too deeply"),
        }
    }
}

type Result<T> = std::result::Result<T, ParseError>;

/// Parses a whole source file.
pub fn parse_file(source: &str) -> Result<File> {
    parse_all(source, |parser| parser.file())
}

/// Parses `source` as a single expression.
pub fn parse_expr(source: &str) -> Result<Expr> {
    parse_all(source, |parser| parser.expr())
}

/// Parses `source` as a block, braces included.
pub fn parse_block(source: &str) -> Result<Block> {
    parse_all(source, |parser| parser.block())
}

fn parse_all<T>(source: &str, parse: impl FnOnce(&mut Parser) -> Result<T>) -> Result<T> {
    let lexed = tokenize(source);
    if let Some(error) = lexed.errors.first() {
        return Err(ParseError {
            kind: ParseErrorKind::Lex(error.kind),
            span: error.span,
        });
    }
    let end = Span::new(source.len(), source.len());
    let mut parser = Parser::new(source, &lexed.tokens, end, 0);
    let node = parse(&mut parser)?;
    parser.expect_end()?;
    Ok(node)
}

struct Parser<'a> {
    source: &'a str,
    tokens: &'a [Spanned],
    pos: usize,
    /// Where the input ends, for errors past the last token.
    end: Span,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, tokens: &'a [Spanned], end: Span, depth: usize) -> Self {
        Self {
            source,
            tokens,
            pos: 0,
            end,
            depth,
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
            _ => Err(self.expected(expected)),
        }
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

    /// An error saying that the current token is not the expected one.
    fn expected(&self, expected: &'static str) -> ParseError {
        let span = self.span();
        let text = &self.source[span.start..span.end];
        let found = (!text.is_empty()).then(|| text.to_owned());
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
