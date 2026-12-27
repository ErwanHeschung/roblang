//! Writes a program in the only style of the language: see `docs/format.md`.
//!
//! The tree says where the text can be cut, and each word comes from the source, where `tidy`
//! chose between the spellings that mean the same. So the names and the texts cannot change, and the comments stay between the same words.

mod builder;
mod decl;
mod doc;
mod expr;
mod gaps;
mod stmt;
mod tidy;

use rob_ast::File;
use rob_lexer::tokenize;
use rob_parser::{parse_file, ParseError};

use builder::Builder;

const MAX_MOVES: usize = 5;

/// Why a file has no new text.
#[derive(Debug)]
pub enum Error {
    /// It cannot be read.
    Syntax(Vec<ParseError>),
    /// The new text would not be the same program. This is a bug of this crate.
    Changed,
}

/// The new text of a file.
pub fn format(source: &str) -> Result<String, Error> {
    let mut parsed = parse_file(source);
    if !parsed.errors.is_empty() {
        return Err(Error::Syntax(parsed.errors));
    }
    let tidy = tidy::tidy(source);
    let source = tidy.as_deref().unwrap_or(source);
    if tidy.is_some() {
        parsed = parse_file(source);
        if !parsed.errors.is_empty() {
            return Err(Error::Changed);
        }
    }
    let mut text = write(source, &parsed.file);
    // A comment in a strange place can move more than once.
    for _ in 0..MAX_MOVES {
        let new = parse_file(&text);
        let is_same = new.errors.is_empty()
            && parsed.file.to_sexpr() == new.file.to_sexpr()
            && comments(source) == comments(&text);
        if !is_same {
            return Err(Error::Changed);
        }
        let next = write(&text, &new.file);
        if next == text {
            break;
        }
        text = next;
    }
    Ok(text)
}

fn write(source: &str, file: &File) -> String {
    let tokens = tokenize(source).tokens;
    let mut builder = Builder::new(source, &tokens);
    builder.file(file);
    doc::print(&builder.finish())
}

/// The characters of all the comments, sorted: some can change places.
fn comments(source: &str) -> Vec<char> {
    let tokens = tokenize(source).tokens;
    let gaps = gaps::gaps(source, &tokens);
    let texts = gaps.iter().flat_map(|gap| {
        let leading = gap.leading.iter().map(|comment| comment.text);
        gap.trailing.iter().copied().chain(leading)
    });
    let letters = texts.flat_map(str::chars).filter(|c| !c.is_whitespace());
    let mut letters: Vec<char> = letters.collect();
    letters.sort_unstable();
    letters
}
