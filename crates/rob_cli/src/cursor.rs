//! What is around the place where a person types. The code there is rarely complete.

use rob_lexer::{tokenize, Spanned, StrPart, Token};
use rob_span::Span;

pub struct Cursor {
    /// The part of a name already written. It can be empty.
    pub word: Span,
    /// In a comment, a number or the text of a string, there are no names.
    pub is_text: bool,
    /// The brackets of the instruction that are still open, closed.
    pub closing: String,
    /// The call that has the cursor between its parentheses.
    pub argument: Option<Argument>,
}

pub struct Argument {
    pub span: Span,
    /// How many are before.
    pub index: usize,
    /// `width` in `width = 3`
    pub name: Option<String>,
    /// The names already given to the others.
    pub given: Vec<String>,
}

pub fn cursor(text: &str, offset: usize) -> Cursor {
    let tokens = tokenize(text).tokens;
    let (tokens, is_text) = around(text, &tokens, offset, 0);
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let (before, after) = text.split_at(offset);
    let start = before.trim_end_matches(is_part).len();
    let end = text.len() - after.trim_start_matches(is_part).len();
    let is_number = text[start..end].starts_with(|c: char| c.is_ascii_digit());
    let word = Span::new(start, end);

    let count = tokens
        .iter()
        .take_while(|token| token.span.end <= start)
        .count();
    let mut opened: Vec<usize> = Vec::new();
    for (index, token) in tokens[..count].iter().enumerate() {
        match token.token {
            Token::LParen | Token::LBracket | Token::LBrace => opened.push(index),
            // `List<Int`, and not a comparison.
            Token::Less if index > 0 && is_type(&tokens[index - 1].token) => opened.push(index),
            Token::Greater => {
                opened.pop_if(|open| tokens[*open].token == Token::Less);
            }
            Token::Semi => opened.retain(|open| tokens[*open].token != Token::Less),
            Token::RParen | Token::RBracket | Token::RBrace => {
                while opened
                    .pop_if(|open| tokens[*open].token == Token::Less)
                    .is_some()
                {}
                opened.pop();
            }
            _ => {}
        }
    }
    let inner = opened.iter().rev().map(|index| &tokens[*index].token);
    let inner = inner.map_while(|token| match token {
        Token::LParen => Some(')'),
        Token::LBracket => Some(']'),
        Token::Less => Some('>'),
        _ => None,
    });
    Cursor {
        word,
        is_text: is_text || is_number,
        closing: inner.collect(),
        argument: argument(text, tokens, &opened, count),
    }
}

fn is_type(token: &Token) -> bool {
    matches!(token, Token::Ident(name) if name.starts_with(char::is_uppercase))
}

/// The tokens of the innermost `${...}` that has the cursor, or those of the file. Then whether
/// the cursor is in a text.
fn around<'t>(
    text: &str,
    tokens: &'t [Spanned],
    offset: usize,
    start: usize,
) -> (&'t [Spanned], bool) {
    for token in tokens {
        if !(token.span.start < offset && offset < token.span.end) {
            continue;
        }
        match &token.token {
            Token::Str(parts) => {
                let inside = parts.iter().find_map(|part| match part {
                    StrPart::Interpolation { tokens, span }
                        if span.start < offset && offset <= span.end =>
                    {
                        Some(around(text, tokens, offset, span.start))
                    }
                    _ => None,
                });
                return inside.unwrap_or((tokens, true));
            }
            Token::Char(_) => return (tokens, true),
            _ => {}
        }
    }
    let before = tokens.iter().take_while(|token| token.span.end <= offset);
    let start = before.last().map_or(start, |token| token.span.end);
    // Only spaces and comments are between two tokens.
    let gap = text.get(start..offset).unwrap_or_default();
    let line = gap.rsplit('\n').next().unwrap_or_default();
    let is_comment = line.contains("//") || gap.rfind("/*") > gap.rfind("*/");
    (tokens, is_comment)
}

/// `count` is the number of tokens before the cursor, and `opened` has the brackets among them that
/// are not closed.
fn argument(text: &str, tokens: &[Spanned], opened: &[usize], count: usize) -> Option<Argument> {
    let open = *opened.last()?;
    let is_call = tokens[open].token == Token::LParen
        && match open.checked_sub(1).map(|index| &tokens[index].token) {
            Some(Token::Ident(_)) => {
                // `fun name(` is a declaration.
                let before = open.checked_sub(2).map(|index| &tokens[index].token);
                before != Some(&Token::Fun)
            }
            // `List.of<Int>(`
            Some(Token::Greater) => true,
            _ => false,
        };
    if !is_call {
        return None;
    }
    // The other arguments, and the end of this one.
    let mut depth = 0;
    let mut starts = vec![open + 1];
    let mut index = 0;
    let mut end = None;
    for (at, token) in tokens.iter().enumerate().skip(open + 1) {
        match token.token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace if depth > 0 => depth -= 1,
            Token::RParen | Token::RBracket | Token::RBrace | Token::Semi => {
                end = end.or(Some(token.span.start));
                break;
            }
            Token::Comma if depth == 0 => {
                if at < count {
                    index += 1;
                } else {
                    end = end.or(Some(token.span.start));
                }
                starts.push(at + 1);
            }
            _ => {}
        }
    }
    let name = |start: usize| match (tokens.get(start), tokens.get(start + 1)) {
        (Some(name), Some(sign)) if sign.token == Token::Eq => match &name.token {
            Token::Ident(name) => Some(name.clone()),
            _ => None,
        },
        _ => None,
    };
    let start = tokens[starts[index] - 1].span.end;
    let others = starts.iter().enumerate().filter(|(at, _)| *at != index);
    Some(Argument {
        span: Span::new(start, end.unwrap_or(text.len()).max(start)),
        index,
        name: name(starts[index]),
        given: others.filter_map(|(_, start)| name(*start)).collect(),
    })
}
