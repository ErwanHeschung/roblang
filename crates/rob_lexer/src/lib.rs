//! Tokenizer for the Rob language, following `docs/grammar.md` § 2.
//!
//! Simple tokens are recognized by [`logos`]. Strings, characters, numbers and nested
//! block comments are read by hand, because interpolation and nesting are not regular.
//!
//! The lexer never stops at the first problem: it records an error and continues.

mod token;

use std::fmt;

use logos::Logos;
use rob_span::Span;

pub use token::{Spanned, StrPart, Token};

/// How deeply strings can be nested through interpolation. Prevents a stack overflow on
/// hostile input.
const MAX_INTERPOLATION_DEPTH: usize = 32;

/// The result of tokenizing a source file.
#[derive(Debug, Clone, PartialEq)]
pub struct Lexed {
    /// All recognized tokens. An invalid literal is kept with a placeholder value, so that
    /// the parser does not report a second error for it.
    pub tokens: Vec<Spanned>,
    /// The problems found, in source order. The tokens are only reliable if this is empty.
    pub errors: Vec<LexError>,
}

/// A problem found while tokenizing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub kind: LexErrorKind,
    pub span: Span,
}

/// The kinds of lexical errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexErrorKind {
    UnexpectedCharacter,
    InvalidNumber,
    NumberTooLarge,
    InvalidCharLiteral,
    InvalidEscape,
    LoneDollar,
    /// `$name`
    BareInterpolation,
    UnterminatedString,
    UnterminatedInterpolation,
    UnterminatedComment,
    InterpolationTooDeep,
}

impl fmt::Display for LexErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnexpectedCharacter => "unexpected character",
            Self::InvalidNumber => "invalid number",
            Self::NumberTooLarge => "number is too large",
            Self::InvalidCharLiteral => "a character literal must contain exactly one character",
            Self::InvalidEscape => "invalid escape sequence",
            Self::LoneDollar => "'$' must start an interpolation; write '\\$' for a dollar sign",
            Self::BareInterpolation => "an interpolation has braces",
            Self::UnterminatedString => "this string is never closed",
            Self::UnterminatedInterpolation => "this interpolation is never closed",
            Self::UnterminatedComment => "this comment is never closed",
            Self::InterpolationTooDeep => "strings are nested too deeply",
        })
    }
}

/// Tokenizes `source`, collecting every error on the way.
pub fn tokenize(source: &str) -> Lexed {
    tokenize_from(source, 0)
}

/// Like `tokenize`, for the part of `source` that begins at `start`. The positions are those in
/// the whole text.
pub fn tokenize_from(source: &str, start: usize) -> Lexed {
    let mut lexer = Token::lexer(source);
    lexer.bump(start);
    let mut driver = Driver {
        source,
        lexer,
        errors: Vec::new(),
        unterminated: None,
    };
    let (tokens, _) = driver.tokens(0);
    let mut errors = driver.errors;
    errors.extend(driver.unterminated);
    errors.sort_by_key(|error| error.span.start);
    // After a string that is too deep, the text is read as code, so its errors mean nothing.
    let too_deep = |error: &LexError| error.kind == LexErrorKind::InterpolationTooDeep;
    if let Some(first) = errors.iter().position(too_deep) {
        errors.truncate(first + 1);
        errors.retain(|error| {
            let is_unclosed = matches!(
                error.kind,
                LexErrorKind::UnterminatedString | LexErrorKind::UnterminatedInterpolation
            );
            !is_unclosed
        });
    }
    Lexed { tokens, errors }
}

struct Driver<'s> {
    source: &'s str,
    lexer: logos::Lexer<'s, Token>,
    errors: Vec<LexError>,
    /// The outermost literal or comment cut short by the end of the file. Only that one is
    /// reported, since those nested in it are consequences.
    unterminated: Option<LexError>,
}

impl<'s> Driver<'s> {
    /// Reads tokens up to the end of the file, or inside an interpolation (`depth > 0`) up
    /// to its closing brace. The flag tells whether that brace was found.
    fn tokens(&mut self, depth: usize) -> (Vec<Spanned>, bool) {
        let mut tokens: Vec<Spanned> = Vec::new();
        let mut open_braces = 0usize;
        while let Some(result) = self.lexer.next() {
            let start = self.lexer.span().start;
            let Ok(token) = result else {
                self.unexpected(self.span_from(start));
                continue;
            };
            let token = match token {
                Token::Slash if self.lexer.remainder().starts_with('*') => {
                    self.block_comment(start);
                    continue;
                }
                Token::Int(_) => self.number(),
                Token::Float(_) => {
                    if matches!(tokens.last(), Some(t) if t.token == Token::Dot) {
                        if let Some(parts) = self.tuple_indices() {
                            tokens.extend(parts);
                            continue;
                        }
                    }
                    self.number()
                }
                Token::Char(_) => self.char_literal(start),
                Token::Str(_) => self.string(start, depth),
                Token::LBrace => {
                    open_braces += 1;
                    Token::LBrace
                }
                Token::RBrace if depth > 0 && open_braces == 0 => return (tokens, true),
                Token::RBrace => {
                    open_braces = open_braces.saturating_sub(1);
                    Token::RBrace
                }
                other => other,
            };
            let span = self.span_from(start);
            tokens.push(Spanned { token, span });
        }
        (tokens, false)
    }

    /// The span from `start` to the current position.
    fn span_from(&self, start: usize) -> Span {
        Span::new(start, self.lexer.span().end)
    }

    fn error(&mut self, kind: LexErrorKind, span: Span) {
        self.errors.push(LexError { kind, span });
    }

    /// Records an unexpected character, merging a run of them into one error.
    fn unexpected(&mut self, span: Span) {
        if let Some(last) = self.errors.last_mut() {
            if last.kind == LexErrorKind::UnexpectedCharacter && last.span.end == span.start {
                last.span.end = span.end;
                return;
            }
        }
        self.error(LexErrorKind::UnexpectedCharacter, span);
    }

    /// Consumes and returns the next character.
    fn bump_char(&mut self) -> Option<char> {
        let c = self.lexer.remainder().chars().next()?;
        self.lexer.bump(c.len_utf8());
        Some(c)
    }

    /// Consumes `prefix` if it comes next.
    fn eat(&mut self, prefix: &str) -> bool {
        let found = self.lexer.remainder().starts_with(prefix);
        if found {
            self.lexer.bump(prefix.len());
        }
        found
    }

    /// Skips a block comment, which may contain other block comments.
    fn block_comment(&mut self, start: usize) {
        self.eat("*");
        let opening = self.span_from(start);
        let mut depth = 1usize;
        while depth > 0 {
            if self.eat("/*") {
                depth += 1;
            } else if self.eat("*/") {
                depth -= 1;
            } else if self.bump_char().is_none() {
                self.unterminated = Some(LexError {
                    kind: LexErrorKind::UnterminatedComment,
                    span: opening,
                });
                return;
            }
        }
    }

    fn number(&mut self) -> Token {
        self.signed_exponent();
        let (token, error) = parse_number(self.lexer.slice());
        if let Some(kind) = error {
            let span = self.span_from(self.lexer.span().start);
            self.error(kind, span);
        }
        token
    }

    /// Consumes the `+3` of `2.5e+3`. Leaves `0x1e+3` alone, which is an addition.
    fn signed_exponent(&mut self) {
        let Some(mantissa) = self.lexer.slice().strip_suffix(['e', 'E']) else {
            return;
        };
        let decimal = |c: char| c.is_ascii_digit() || c == '_' || c == '.';
        let rest = self.lexer.remainder();
        let signed = rest.strip_prefix(['+', '-']).unwrap_or("");
        if mantissa.chars().all(decimal) && signed.starts_with(|c: char| c.is_ascii_digit()) {
            let len = signed
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(signed.len());
            self.lexer.bump(1 + len);
        }
    }

    /// Splits `0.1` in `pair.0.1`, which is two tuple indices and not a float.
    fn tuple_indices(&self) -> Option<[Spanned; 3]> {
        let (left, right) = self.lexer.slice().split_once('.')?;
        let start = self.lexer.span().start;
        let dot = start + left.len();
        let index = |text: &str, start: usize| match parse_number(text) {
            (Token::Int(value), None) => Some(Spanned {
                token: Token::Int(value),
                span: Span::new(start, start + text.len()),
            }),
            _ => None,
        };
        Some([
            index(left, start)?,
            Spanned {
                token: Token::Dot,
                span: Span::new(dot, dot + 1),
            },
            index(right, dot + 1)?,
        ])
    }

    /// Reads a character literal, after its opening quote.
    fn char_literal(&mut self, start: usize) -> Token {
        let errors_before = self.errors.len();
        let value = match self.lexer.remainder().chars().next() {
            None | Some('\'' | '\n') => None,
            Some('\\') => {
                self.bump_char();
                self.escape()
            }
            Some(c) => {
                self.bump_char();
                Some(c)
            }
        };
        if self.eat("'") {
            if value.is_none() && self.errors.len() == errors_before {
                let span = self.span_from(start);
                self.error(LexErrorKind::InvalidCharLiteral, span); // ''
            }
            return Token::Char(value.unwrap_or('\0'));
        }
        // Too long or never closed. Skip to a closing quote on the same line, if any.
        let line = self.lexer.remainder().split('\n').next().unwrap_or("");
        if let Some(quote) = line.find('\'') {
            self.lexer.bump(quote + 1);
        }
        let span = self.span_from(start);
        self.error(LexErrorKind::InvalidCharLiteral, span);
        Token::Char('\0')
    }

    /// Decodes an escape sequence, after its backslash.
    fn escape(&mut self) -> Option<char> {
        let start = self.lexer.span().end - 1;
        let value = match self.lexer.remainder().chars().next() {
            Some('u') => {
                self.bump_char();
                self.unicode_escape()
            }
            Some(c) => {
                let value = match c {
                    'n' => Some('\n'),
                    't' => Some('\t'),
                    'r' => Some('\r'),
                    '0' => Some('\0'),
                    '\\' | '"' | '\'' | '$' => Some(c),
                    _ => None,
                };
                self.bump_char();
                value
            }
            None => return None, // the enclosing literal is reported as unterminated
        };
        if value.is_none() {
            let span = self.span_from(start);
            self.error(LexErrorKind::InvalidEscape, span);
        }
        value
    }

    /// Reads `{1F600}`, after `\u`.
    fn unicode_escape(&mut self) -> Option<char> {
        if !self.eat("{") {
            return None;
        }
        let rest = self.lexer.remainder();
        let len = rest
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(rest.len());
        self.lexer.bump(len);
        if !self.eat("}") {
            return None;
        }
        char::from_u32(u32::from_str_radix(&rest[..len], 16).ok()?)
    }

    /// Reads a string, after its opening quote.
    fn string(&mut self, start: usize, depth: usize) -> Token {
        let opening = self.span_from(start);
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            let part_start = self.lexer.span().end;
            match self.bump_char() {
                Some('"') => break,
                Some('\\') => text.extend(self.escape()),
                Some('$') => {
                    let Some(tokens) = self.interpolation(part_start, depth) else {
                        continue;
                    };
                    if !text.is_empty() {
                        parts.push(StrPart::Text(std::mem::take(&mut text)));
                    }
                    let span = self.span_from(part_start);
                    parts.push(StrPart::Interpolation { tokens, span });
                }
                Some(c) => text.push(c),
                None => {
                    // An unclosed interpolation in this string is the better explanation.
                    let inner = self.unterminated.as_ref();
                    let explained = inner.is_some_and(|e| {
                        e.kind == LexErrorKind::UnterminatedInterpolation && e.span.start > start
                    });
                    if !explained {
                        self.unterminated = Some(LexError {
                            kind: LexErrorKind::UnterminatedString,
                            span: opening,
                        });
                    }
                    break;
                }
            }
        }
        if !text.is_empty() {
            parts.push(StrPart::Text(text));
        }
        Token::Str(parts)
    }

    /// Reads an interpolation, after its `$`. Returns `None` if it is not one.
    fn interpolation(&mut self, start: usize, depth: usize) -> Option<Vec<Spanned>> {
        if self.eat("{") {
            let opening = self.span_from(start);
            if depth >= MAX_INTERPOLATION_DEPTH {
                self.error(LexErrorKind::InterpolationTooDeep, opening);
                return None;
            }
            let (tokens, closed) = self.tokens(depth + 1);
            if !closed {
                self.unterminated = Some(LexError {
                    kind: LexErrorKind::UnterminatedInterpolation,
                    span: opening,
                });
            }
            return Some(tokens);
        }
        let rest = self.lexer.remainder();
        let len = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let name = &rest[..len];
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            let span = self.span_from(start);
            self.error(LexErrorKind::LoneDollar, span);
            return None;
        }
        self.lexer.bump(len);
        // Lexed again so that a keyword, as in `$this`, gives the right token.
        let token = Token::lexer(name).next()?.ok()?;
        let span = Span::new(start + 1, start + 1 + len);
        debug_assert_eq!(&self.source[span.start..span.end], name);
        self.error(LexErrorKind::BareInterpolation, Span::new(start, span.end));
        Some(vec![Spanned { token, span }])
    }
}

/// Parses a numeric literal. On error, the token holds a placeholder value.
fn parse_number(slice: &str) -> (Token, Option<LexErrorKind>) {
    let (digits, radix) = match slice.get(..2) {
        Some("0x") => (&slice[2..], 16),
        Some("0o") => (&slice[2..], 8),
        Some("0b") => (&slice[2..], 2),
        _ => (slice, 10),
    };
    if radix == 10 && slice.contains(['.', 'e', 'E']) {
        return match parse_float(slice) {
            Some(value) if value.is_finite() => (Token::Float(value), None),
            Some(_) => (Token::Float(0.0), Some(LexErrorKind::NumberTooLarge)),
            None => (Token::Float(0.0), Some(LexErrorKind::InvalidNumber)),
        };
    }
    let valid = digits.starts_with(|c: char| c.is_digit(radix))
        && digits.chars().all(|c| c == '_' || c.is_digit(radix));
    if !valid {
        return (Token::Int(0), Some(LexErrorKind::InvalidNumber));
    }
    match u64::from_str_radix(&digits.replace('_', ""), radix) {
        Ok(value) => (Token::Int(value), None),
        Err(_) => (Token::Int(0), Some(LexErrorKind::NumberTooLarge)),
    }
}

fn parse_float(slice: &str) -> Option<f64> {
    // Every group of digits must start with a digit: `1._5` and `1e_5` are invalid.
    let groups_ok = slice
        .split(['.', 'e', 'E', '+', '-'])
        .filter(|group| !group.is_empty())
        .all(|group| group.starts_with(|c: char| c.is_ascii_digit()));
    if !groups_ok {
        return None;
    }
    slice.replace('_', "").parse().ok()
}
