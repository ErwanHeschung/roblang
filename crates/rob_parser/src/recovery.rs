//! Continuing after a syntax error, to report several of them per file.
//!
//! An error is recorded where a list of independent items is parsed: the statements of a
//! block, the arms of a `match`, the members of a type and the declarations of a file. The
//! parser then skips to a point where the next item is likely to start.

use rob_lexer::{LexError, LexErrorKind, Token};

use crate::{ParseError, ParseErrorKind, Parser, Result};

impl Parser<'_> {
    /// Records an error that does not prevent the parser from continuing.
    pub(crate) fn report(&mut self, kind: ParseErrorKind, span: rob_span::Span) {
        self.record(ParseError { kind, span });
    }

    pub(crate) fn record(&mut self, error: ParseError) {
        if self.stopped {
            return;
        }
        if error.kind == ParseErrorKind::TooDeep {
            // Not worth recovering: skip everything that is left.
            self.stopped = true;
            self.pos = self.tokens.len();
        }
        // A second error at the same place is a consequence of the first.
        let is_new = |last: &ParseError| last.span.start != error.span.start;
        if self.errors.last().is_none_or(is_new) {
            self.errors.push(error);
        }
    }

    /// Runs `parse`. If it fails, records the error and skips to the next item.
    pub(crate) fn recovering<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Option<T> {
        let start = self.pos;
        match parse(self) {
            Ok(node) => Some(node),
            Err(error) => {
                self.record(error);
                self.skip_item(start);
                None
            }
        }
    }

    /// Skips past the next `;` or the next `{ ... }`. Stops before a `}` that closes the
    /// enclosing construct, and before a new declaration.
    fn skip_item(&mut self, start: usize) {
        let mut depth = 0usize;
        while let Some(token) = self.peek() {
            match token {
                Token::Semi if depth == 0 => {
                    self.pos += 1;
                    return;
                }
                Token::LBrace => depth += 1,
                Token::RBrace if depth == 0 => return,
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 && !self.continues_after_brace() {
                        self.pos += 1;
                        return;
                    }
                }
                _ if depth == 0 && self.pos > start && self.at_declaration() => return,
                _ => {}
            }
            self.pos += 1;
        }
    }

    /// Whether the token after the current `}` still belongs to the same item.
    fn continues_after_brace(&self) -> bool {
        use Token::*;
        matches!(
            self.peek_at(1),
            Some(
                RParen
                    | RBracket
                    | Comma
                    | Dot
                    | QuestionDot
                    | Semi
                    | Else
                    | Catch
                    | Finally
                    | LBrace
            )
        )
    }

    /// Skips to the next arm of a `match`, or before its closing brace.
    pub(crate) fn skip_arm(&mut self) {
        let mut depth = 0usize;
        while let Some(token) = self.peek() {
            match token {
                Token::LBrace | Token::LParen | Token::LBracket => depth += 1,
                Token::RBrace if depth == 0 => return,
                Token::RBrace | Token::RParen | Token::RBracket => {
                    depth = depth.saturating_sub(1);
                }
                Token::Comma if depth == 0 => {
                    self.pos += 1;
                    return;
                }
                _ if depth == 0 && self.at_declaration() => return,
                _ => {}
            }
            self.pos += 1;
        }
    }

    /// Whether the current token can only start a declaration. Seeing one among statements
    /// means that a closing brace is missing.
    pub(crate) fn at_declaration(&self) -> bool {
        use Token::*;
        let after_dot = self
            .pos
            .checked_sub(1)
            .is_some_and(|i| matches!(self.tokens[i].token, Dot | QuestionDot));
        if after_dot {
            return false; // a member named like a keyword
        }
        if self.peek_at(1) == Some(&Colon) {
            return false; // `open: Bool`, a keyword as a name
        }
        match self.peek() {
            Some(
                Public | Private | Open | Override | Abstract | Static | Native | Class | Interface
                | Enum | Fun | Async | Init | Import | Package,
            ) => true,
            Some(Mut | Move) => matches!(self.peek_at(1), Some(Fun | Async)),
            _ => false,
        }
    }

    /// Guesses whether the current token was meant to be inside the block that opens at
    /// `open`, or if that block is missing its closing brace. Relies on the indentation.
    pub(crate) fn is_inside(&self, open: usize) -> bool {
        let line_and_indent = |offset: usize| {
            let line = self.source[..offset].rfind('\n').map_or(0, |i| i + 1);
            let text = &self.source[line..];
            (line, text.len() - text.trim_start().len())
        };
        let (open_line, open_indent) = line_and_indent(open);
        let (line, indent) = line_and_indent(self.span().start);
        line == open_line || indent > open_indent
    }

    /// Whether the current token is on a later line than the previous one.
    pub(crate) fn at_line_start(&self) -> bool {
        let previous = self.span_from(0).end;
        self.source[previous..self.span().start.max(previous)].contains('\n')
    }
}

/// Merges lexical and syntax errors in source order. Drops the syntax errors that are
/// probably caused by a lexical one: those on the same line, and everything after a string
/// or a comment that is never closed.
pub(crate) fn merge_errors(
    source: &str,
    lexical: Vec<LexError>,
    syntax: Vec<ParseError>,
) -> Vec<ParseError> {
    let caused_by = |error: &ParseError, cause: &LexError| {
        let unclosed = matches!(
            cause.kind,
            LexErrorKind::UnterminatedString
                | LexErrorKind::UnterminatedInterpolation
                | LexErrorKind::UnterminatedComment
        );
        let start = cause.span.start.min(error.span.start);
        let end = cause.span.start.max(error.span.start);
        unclosed && error.span.start >= cause.span.start || !source[start..end].contains('\n')
    };
    let mut errors: Vec<ParseError> = syntax
        .into_iter()
        .filter(|error| !lexical.iter().any(|cause| caused_by(error, cause)))
        .collect();
    errors.extend(lexical.into_iter().map(|error| ParseError {
        kind: ParseErrorKind::Lex(error.kind),
        span: error.span,
    }));
    errors.sort_by_key(|error| error.span.start);
    errors
}
