//! The value of a constant of C.

use std::collections::HashMap;

use crate::token::{tokens, Token};

/// A macro can use others, but not itself.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Integer(Integer),
    Real(f64),
    /// As it is written in C.
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Integer {
    pub value: i128,
    pub is_long: bool,
    is_unsigned: bool,
}

impl Integer {
    /// Keeps the part of the value that its type can have.
    fn new(value: i128, is_long: bool, is_unsigned: bool) -> Self {
        let bits = if is_long { 64 } else { 32 };
        let value = value & ((1 << bits) - 1);
        let is_negative = !is_unsigned && value >> (bits - 1) == 1;
        let value = if is_negative {
            value - (1 << bits)
        } else {
            value
        };
        Self {
            value,
            is_long,
            is_unsigned,
        }
    }

    pub fn int(value: i128) -> Self {
        let is_long = i32::try_from(value).is_err();
        Self::new(value, is_long, false)
    }

    /// The same bits in the type of Rob, which always has a sign.
    pub fn signed(self) -> i128 {
        Self::new(self.value, self.is_long, false).value
    }
}

/// The names that a constant can use.
#[derive(Default)]
pub struct Known {
    pub macros: HashMap<String, Vec<Token>>,
    pub variants: HashMap<String, Integer>,
}

impl Known {
    pub fn define(&mut self, name: &str, text: &str) {
        self.macros.insert(name.to_owned(), tokens(text));
    }

    /// `None` if it is something else than a constant.
    pub fn value(&self, tokens: &[Token]) -> Option<Value> {
        self.value_in(tokens, 0)
    }

    fn value_in(&self, tokens: &[Token], depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        match tokens {
            [] => None,
            [Token::Text(text)] => Some(Value::Text(text.clone())),
            [Token::Word(name)] if !self.variants.contains_key(name) => {
                self.value_in(self.macros.get(name)?, depth + 1)
            }
            [Token::Sign('('), inner @ .., Token::Sign(')')] if is_whole(inner) => {
                self.value_in(inner, depth + 1)
            }
            [Token::Sign('-'), Token::Number(text)] if real(text).is_some() => {
                real(text).map(|value| Value::Real(-value))
            }
            [Token::Number(text)] if real(text).is_some() => real(text).map(Value::Real),
            _ => {
                let mut reader = Reader {
                    known: self,
                    tokens,
                    depth,
                };
                let value = reader.binary(0)?;
                reader.tokens.is_empty().then_some(Value::Integer(value))
            }
        }
    }

    pub fn integer(&self, tokens: &[Token]) -> Option<Integer> {
        match self.value(tokens)? {
            Value::Integer(value) => Some(value),
            _ => None,
        }
    }
}

/// Whether each parenthesis of these tokens closes one of them.
fn is_whole(tokens: &[Token]) -> bool {
    let mut depth = 0;
    tokens.iter().all(|token| {
        depth += i32::from(token.is('(')) - i32::from(token.is(')'));
        depth >= 0
    })
}

fn real(text: &str) -> Option<f64> {
    let is_hexadecimal = text.starts_with("0x") || text.starts_with("0X");
    if is_hexadecimal || text.starts_with('\'') || !text.contains(['.', 'e', 'E']) {
        return None;
    }
    // A `long double` has more digits than Rob can keep.
    let value: f64 = text.trim_end_matches(['f', 'F']).parse().ok()?;
    value.is_finite().then_some(value)
}

fn integer(text: &str) -> Option<Integer> {
    if let Some(text) = text.strip_prefix('\'') {
        return character(text).map(Integer::int);
    }
    let lower = text.to_ascii_lowercase();
    let digits = lower.trim_end_matches(['u', 'l']);
    let suffix = &lower[digits.len()..];
    let (digits, radix) = match digits.as_bytes() {
        [b'0', b'x', ..] => (&digits[2..], 16),
        [b'0', b'b', ..] => (&digits[2..], 2),
        [b'0', _, ..] => (&digits[1..], 8),
        _ => (digits, 10),
    };
    let value = u64::from_str_radix(digits, radix).ok()?;
    let has_u = suffix.contains('u');
    let has_l = suffix.contains('l');
    // C takes the first type that can have the value.
    let types = [(false, false), (false, true), (true, false), (true, true)];
    let mut types = types.iter().filter(|(is_long, is_unsigned)| {
        let can_be_unsigned = has_u || radix != 10;
        (*is_long || !has_l) && (*is_unsigned || !has_u) && (!is_unsigned || can_be_unsigned)
    });
    types.find_map(|(is_long, is_unsigned)| {
        let found = Integer::new(value.into(), *is_long, *is_unsigned);
        (found.value == value.into()).then_some(found)
    })
}

/// What follows the first quote.
fn character(text: &str) -> Option<i128> {
    let mut chars = text.chars();
    let value = match (chars.next()?, chars.as_str()) {
        ('\\', "n") => '\n',
        ('\\', "t") => '\t',
        ('\\', "r") => '\r',
        ('\\', "0") => '\0',
        ('\\', "\\") => '\\',
        ('\\', "'") => '\'',
        (c, "") if c.is_ascii() => c,
        _ => return None,
    };
    Some(u32::from(value).into())
}

struct Reader<'a> {
    known: &'a Known,
    tokens: &'a [Token],
    depth: usize,
}

/// The operators, from the one that waits for all the others.
const LEVELS: [&[&str]; 6] = [
    &["|"],
    &["^"],
    &["&"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

impl Reader<'_> {
    fn operator(&mut self, level: usize) -> Option<&'static str> {
        let found = LEVELS[level].iter().find(|operator| {
            let signs = operator.chars().map(Token::Sign);
            let size = operator.len();
            // Not the start of `||` or `&&`.
            let is_longer = size == 1 && self.tokens.get(1) == self.tokens.first();
            let is_logic = is_longer && matches!(**operator, "|" | "&");
            !is_logic && self.tokens.len() >= size && signs.eq(self.tokens[..size].iter().cloned())
        })?;
        self.tokens = &self.tokens[found.len()..];
        Some(found)
    }

    fn binary(&mut self, level: usize) -> Option<Integer> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        while let Some(operator) = self.operator(level) {
            let right = self.binary(level + 1)?;
            let (a, b) = (left.value, right.value);
            if matches!(operator, "<<" | ">>") {
                // The result has the type of the left side.
                let count = u32::try_from(b).ok().filter(|count| *count < 64)?;
                let value = if operator == "<<" {
                    a << count
                } else {
                    a >> count
                };
                left = Integer::new(value, left.is_long, left.is_unsigned);
                continue;
            }
            let is_long = left.is_long || right.is_long;
            let is_unsigned = [left, right]
                .iter()
                .any(|side| side.is_unsigned && side.is_long == is_long);
            // Both sides first have the type of the result.
            let same = |value| Integer::new(value, is_long, is_unsigned).value;
            let (a, b) = (same(a), same(b));
            let value = match operator {
                "|" => a | b,
                "^" => a ^ b,
                "&" => a & b,
                "+" => a + b,
                "-" => a - b,
                "*" => a.checked_mul(b)?,
                "/" => a.checked_div(b)?,
                _ => a.checked_rem(b)?,
            };
            left = Integer::new(value, is_long, is_unsigned);
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<Integer> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        match first {
            Token::Number(text) => integer(text),
            Token::Word(name) => match self.known.variants.get(name) {
                Some(value) => Some(*value),
                None => {
                    let tokens = self.known.macros.get(name)?;
                    match self.known.value_in(tokens, self.depth + 1)? {
                        Value::Integer(value) => Some(value),
                        _ => None,
                    }
                }
            },
            Token::Sign('(') => {
                let value = self.binary(0)?;
                let (end, rest) = self.tokens.split_first()?;
                self.tokens = rest;
                end.is(')').then_some(value)
            }
            Token::Sign('+') => self.unary(),
            Token::Sign(sign @ ('-' | '~')) => {
                let of = self.unary()?;
                let value = if *sign == '-' { -of.value } else { !of.value };
                Some(Integer::new(value, of.is_long, of.is_unsigned))
            }
            _ => None,
        }
    }
}
