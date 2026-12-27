//! The words of a C file that the preprocessor has read.

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Word(String),
    /// A number or a character, as it is written.
    Number(String),
    /// What is between the quotes, as it is written.
    Text(String),
    /// Any other character. The operators with several ones are several tokens.
    Sign(char),
}

impl Token {
    pub fn is(&self, sign: char) -> bool {
        *self == Token::Sign(sign)
    }

    pub fn word(&self) -> Option<&str> {
        match self {
            Token::Word(word) => Some(word),
            _ => None,
        }
    }
}

/// A line that starts with `#`.
#[derive(Debug, PartialEq)]
pub enum Line<'a> {
    /// The next lines come from this file.
    From(&'a str),
    /// `#define NAME value`, without parameters.
    Define(&'a str, &'a str),
    /// The macro does not exist anymore, or has parameters.
    Forget(&'a str),
    Other,
}

pub fn line(line: &str) -> Line<'_> {
    let rest = line.trim_start_matches('#').trim_start();
    let name = |text: &'_ str| text.find(|c: char| !is_letter(c)).unwrap_or(text.len());
    if let Some(rest) = rest.strip_prefix("define ") {
        let (name, value) = rest.split_at(name(rest));
        return match value.starts_with('(') {
            true => Line::Forget(name),
            false => Line::Define(name, value.trim()),
        };
    }
    if let Some(rest) = rest.strip_prefix("undef ") {
        return Line::Forget(rest.trim());
    }
    // `# 12 "file.h" 1 3`
    let quote = rest.find('"').zip(rest.rfind('"'));
    match quote {
        Some((start, end)) if rest.starts_with(|c: char| c.is_ascii_digit()) && start < end => {
            Line::From(&rest[start + 1..end])
        }
        _ => Line::Other,
    }
}

fn is_letter(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let (token, size) = if first.is_ascii_digit() || is_real(rest) {
            let size = number_size(rest);
            (Token::Number(rest[..size].to_owned()), size)
        } else if is_letter(first) {
            let size = rest.find(|c| !is_letter(c)).unwrap_or(rest.len());
            (Token::Word(rest[..size].to_owned()), size)
        } else if first == '"' || first == '\'' {
            let end = quoted_size(rest, first);
            let token = match first {
                '"' => Token::Text(rest[1..end].to_owned()),
                _ => Token::Number(rest[..end].to_owned()),
            };
            (token, (end + 1).min(rest.len()))
        } else {
            (Token::Sign(first), first.len_utf8())
        };
        tokens.push(token);
        rest = rest[size..].trim_start();
    }
    tokens
}

/// `.5`
fn is_real(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next() == Some('.') && chars.next().is_some_and(|c| c.is_ascii_digit())
}

fn number_size(text: &str) -> usize {
    let mut before = ' ';
    let is_hexadecimal = text.starts_with("0x") || text.starts_with("0X");
    let end = text.find(|c: char| {
        let is_exponent = match is_hexadecimal {
            true => matches!(before, 'p' | 'P'),
            false => matches!(before, 'e' | 'E'),
        };
        before = c;
        !(is_letter(c) || c == '.' || matches!(c, '+' | '-') && is_exponent)
    });
    end.unwrap_or(text.len())
}

/// Where the last quote is.
fn quoted_size(text: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (index, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if c == quote => return index,
            _ => {}
        }
    }
    text.len()
}
