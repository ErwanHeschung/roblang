//! Chooses one spelling where the language has several: the order of the modifiers, the letters of
//! the numbers, and no parentheses around what is already alone.
//!
//! It works on the text, before the tree gives the spaces and the new lines.

use rob_lexer::{tokenize, Spanned, Token};
use rob_parser::parse_file;

/// `None` if there is nothing to change.
pub fn tidy(source: &str) -> Option<String> {
    let tokens = tokenize(source).tokens;
    let mut edits = modifiers(source, &tokens);
    edits.extend(numbers(source, &tokens));
    let has_words = !edits.is_empty();
    let text = apply(source, edits);
    let tokens = tokenize(&text).tokens;
    let pairs = useless_pairs(&tokens);
    match pairs.is_empty() {
        true => has_words.then_some(text),
        false => Some(without_pairs(text, &tokens, &pairs)),
    }
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

fn apply(source: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|edit| edit.start);
    let mut out = String::with_capacity(source.len());
    let mut last = 0;
    for edit in edits {
        out.push_str(&source[last..edit.start]);
        out.push_str(&edit.text);
        last = edit.end;
    }
    out + &source[last..]
}

fn replace(token: &Spanned, text: String) -> Edit {
    let (start, end) = (token.span.start, token.span.end);
    Edit { start, end, text }
}

/// The place of a modifier, as in `private static native` or `override open`.
fn rank(token: &Token) -> Option<usize> {
    Some(match token {
        Token::Public | Token::Private => 0,
        Token::Static => 1,
        Token::Override => 2,
        Token::Open | Token::Abstract => 3,
        Token::Native => 4,
        _ => return None,
    })
}

/// The words change places, and the comments between them stay where they are.
fn modifiers(source: &str, tokens: &[Spanned]) -> Vec<Edit> {
    let mut edits = Vec::new();
    for run in tokens.chunk_by(|a, b| rank(&a.token).is_some() && rank(&b.token).is_some()) {
        let mut sorted: Vec<_> = run.iter().collect();
        sorted.sort_by_key(|token| rank(&token.token));
        for (old, new) in run.iter().zip(sorted) {
            if old.span != new.span {
                edits.push(replace(
                    old,
                    source[new.span.start..new.span.end].to_owned(),
                ));
            }
        }
    }
    edits
}

/// `0xFF` and `1e3`: small letters, except for the digits of a hexadecimal number.
fn numbers(source: &str, tokens: &[Spanned]) -> Vec<Edit> {
    let is_number = |token: &&Spanned| matches!(token.token, Token::Int(_) | Token::Float(_));
    let edit = |token: &Spanned| {
        let old = &source[token.span.start..token.span.end];
        let new = match old.strip_prefix("0x") {
            Some(digits) => format!("0x{}", digits.to_ascii_uppercase()),
            None => old.to_ascii_lowercase(),
        };
        (new != old).then(|| replace(token, new))
    };
    tokens.iter().filter(is_number).filter_map(edit).collect()
}

/// The parentheses around a whole value, as in `((a == 1))` or `= (1);`, and around a name. Those
/// inside an operation can make it clearer, so they stay.
fn useless_pairs(tokens: &[Spanned]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    // Where each bracket opens, and whether it has a comma of its own.
    let mut open: Vec<(usize, bool)> = Vec::new();
    for (index, Spanned { token, .. }) in tokens.iter().enumerate() {
        match token {
            Token::LParen | Token::LBracket | Token::LBrace => open.push((index, false)),
            Token::Comma => {
                if let Some((_, has_comma)) = open.last_mut() {
                    *has_comma = true;
                }
            }
            Token::RParen | Token::RBracket | Token::RBrace => {
                let Some((start, has_comma)) = open.pop() else {
                    continue;
                };
                let is_pair = tokens[start].token == Token::LParen && *token == Token::RParen;
                let is_tuple = has_comma || start + 1 == index;
                if is_pair && !is_tuple && is_useless(tokens, start, index) {
                    pairs.push((start, index));
                }
            }
            _ => {}
        }
    }
    pairs
}

fn is_useless(tokens: &[Spanned], start: usize, end: usize) -> bool {
    let Some(before) = start.checked_sub(1).map(|index| &tokens[index].token) else {
        return false;
    };
    let after = tokens.get(end + 1).map(|token| &token.token);
    let starts_value = matches!(
        before,
        Token::LParen
            | Token::Comma
            | Token::Colon
            | Token::Eq
            | Token::Arrow
            | Token::Return
            | Token::Throw
            | Token::In
    );
    let ends_value = matches!(
        after,
        Some(Token::RParen | Token::Comma | Token::Semi | Token::RBrace | Token::Eq)
    );
    let is_name = end == start + 2 && matches!(tokens[start + 1].token, Token::Ident(_));
    let is_operand = matches!(
        before,
        Token::Plus
            | Token::Minus
            | Token::Star
            | Token::Slash
            | Token::Percent
            | Token::EqEq
            | Token::NotEq
            | Token::AndAnd
            | Token::OrOr
            | Token::Bang
    );
    let is_params = after == Some(&Token::Arrow);
    starts_value && ends_value || is_name && !is_params && (starts_value || is_operand)
}

/// Leaves out the pairs that do not change the program.
fn without_pairs(text: String, tokens: &[Spanned], pairs: &[(usize, usize)]) -> String {
    let tree = |text: &str| {
        let parsed = parse_file(text);
        parsed.errors.is_empty().then(|| parsed.file.to_sexpr())
    };
    let old = tree(&text);
    let remove = |pairs: &[(usize, usize)]| {
        let ends = pairs.iter().flat_map(|(start, end)| [*start, *end]);
        // A space, because `return(a)` has none.
        let edits = ends.map(|index| replace(&tokens[index], " ".to_owned()));
        apply(&text, edits.collect())
    };
    let all = remove(pairs);
    if tree(&all) == old {
        return all;
    }
    let is_same = |pair: &&(usize, usize)| tree(&remove(&[**pair])) == old;
    let kept: Vec<_> = pairs.iter().filter(is_same).copied().collect();
    let some = remove(&kept);
    match tree(&some) == old {
        true => some,
        false => text,
    }
}
