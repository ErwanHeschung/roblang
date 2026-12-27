//! The functions, the types and the constants of a header.

use std::collections::HashMap;
use std::path::Path;

use crate::token::{line, tokens, Line, Token};
use crate::value::{Integer, Known};

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Void,
    Bool,
    /// With its number of bits.
    Integer {
        bits: u32,
        is_unsigned: bool,
    },
    /// `char`, which has a sign or not, depending on the processor.
    Char,
    Float,
    Double,
    Pointer {
        to: Box<Type>,
        /// Whether C only reads what is there.
        is_const: bool,
    },
    /// In a parameter, it is an address.
    Array(Box<Type>),
    Function(Box<Function>),
    /// What Rob cannot have, and how to name it in an error.
    Other(&'static str),
}

const INT: Type = Type::Integer {
    bits: 32,
    is_unsigned: false,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub result: Type,
    pub params: Vec<(Option<String>, Type)>,
    /// It ends with `...`.
    pub is_variadic: bool,
    /// Whether the library has it with another name.
    pub is_renamed: bool,
}

#[derive(Debug, PartialEq)]
pub enum Item {
    Function(Function),
    /// Its value is in `Header::known`.
    Constant,
}

pub struct Header {
    /// In the order of the files, with whether each one is in the header itself.
    pub items: Vec<(String, Item, bool)>,
    pub known: Known,
}

impl Header {
    pub fn read(code: &str, name: &str) -> Self {
        let mut reader = Reader::default();
        let mut is_own = false;
        for text in code.lines() {
            if !text.starts_with('#') {
                reader.add(tokens(text), is_own);
                continue;
            }
            match line(text) {
                Line::From(file) => is_own = is_file(file, name),
                Line::Define(name, value) => {
                    reader.known.define(name, value);
                    reader.constant(name, is_own);
                }
                Line::Forget(name) => {
                    reader.known.macros.remove(name);
                }
                Line::Other => {}
            }
        }
        Self {
            items: reader.items,
            known: reader.known,
        }
    }
}

/// Whether the compiler found the header there.
fn is_file(file: &str, header: &str) -> bool {
    let header = Path::new(header);
    let same = |header: &Path| Path::new(file) == header;
    match header.is_file() {
        true => std::path::absolute(header).is_ok_and(|header| same(&header)),
        false => Path::new(file).ends_with(header) && !file.starts_with('<'),
    }
}

#[derive(Default)]
struct Reader {
    known: Known,
    types: HashMap<String, Type>,
    items: Vec<(String, Item, bool)>,
    /// A declaration whose end is not there yet.
    pending: Vec<Token>,
    depth: usize,
}

impl Reader {
    fn add(&mut self, tokens: Vec<Token>, is_own: bool) {
        for token in tokens {
            let is_open = matches!(token, Token::Sign('(' | '[' | '{'));
            let is_close = matches!(token, Token::Sign(')' | ']' | '}'));
            self.depth = (self.depth + usize::from(is_open)).saturating_sub(is_close.into());
            let is_end = self.depth == 0 && token.is(';');
            // After the code of a function, there is no `;`.
            let is_code = self.depth == 0 && token.is('}') && self.has_code();
            if !is_end {
                self.pending.push(token);
            }
            if is_end || is_code {
                let tokens = std::mem::take(&mut self.pending);
                if !is_code {
                    self.declaration(&tokens, is_own);
                }
            }
        }
    }

    /// Whether the braces that end here are the code of a function, not the fields of a type.
    fn has_code(&self) -> bool {
        let start = self.pending.iter().position(|token| token.is('{'));
        let before = start.and_then(|start| self.pending[..start].last());
        before.is_some_and(|token| token.is(')'))
    }

    fn constant(&mut self, name: &str, is_own: bool) {
        let is_there =
            |(known, item, _): &(String, Item, bool)| known == name && *item == Item::Constant;
        if !(is_own && self.items.iter().rev().any(is_there)) {
            self.items.push((name.to_owned(), Item::Constant, is_own));
        }
    }

    fn declaration(&mut self, tokens: &[Token], is_own: bool) {
        let mut cursor = Cursor {
            reader: self,
            tokens,
            at: 0,
            variants: Vec::new(),
            is_renamed: false,
        };
        let found = cursor.declarations();
        for (name, value) in cursor.variants {
            if let Some(value) = value {
                self.known.variants.insert(name.clone(), value);
            }
            self.constant(&name, is_own);
        }
        let Some((is_typedef, is_static, found)) = found else {
            return;
        };
        for (name, ty) in found {
            if is_typedef {
                self.types.insert(name, ty);
            } else if let (Type::Function(function), false) = (ty, is_static) {
                self.items.push((name, Item::Function(*function), is_own));
            }
        }
    }
}

struct Cursor<'a> {
    reader: &'a Reader,
    tokens: &'a [Token],
    at: usize,
    /// Those of the enums, which can be inside another declaration.
    variants: Vec<(String, Option<Integer>)>,
    /// The last name that was read has another one in the library, after `__asm__`.
    is_renamed: bool,
}

/// What comes before the name of what is declared.
struct Start {
    ty: Type,
    is_const: bool,
    is_typedef: bool,
    is_static: bool,
}

/// Whether it is a `typedef`, whether it is `static`, and each name with its type.
type Found = (bool, bool, Vec<(String, Type)>);

/// Each one returns `None` if it cannot read what is there.
impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.at)
    }

    fn eat(&mut self, sign: char) -> bool {
        let is_there = self.peek().is_some_and(|token| token.is(sign));
        self.at += usize::from(is_there);
        is_there
    }

    /// What is between the parentheses, brackets or braces that open here.
    fn group(&mut self) -> Option<&'a [Token]> {
        let start = self.at;
        let mut depth = 0usize;
        while let Some(token) = self.peek() {
            self.at += 1;
            match token {
                Token::Sign('(' | '[' | '{') => depth += 1,
                Token::Sign(')' | ']' | '}') => depth = depth.checked_sub(1)?,
                _ => {}
            }
            if depth == 0 {
                return self.tokens.get(start + 1..self.at - 1);
            }
        }
        None
    }

    /// What the compilers add to C. False if it changes the type.
    fn attributes(&mut self) -> Option<bool> {
        let mut is_simple = true;
        while let Some(word) = self.peek().and_then(Token::word) {
            match word {
                "__attribute__" | "__attribute" | "__asm__" | "__asm" | "asm" => {
                    self.at += 1;
                    self.is_renamed |= word.contains("asm");
                    let changes = ["mode", "__mode__", "vector_size", "__vector_size__"];
                    let mut words = self.group()?.iter().filter_map(Token::word);
                    is_simple &= !words.any(|word| changes.contains(&word));
                }
                "__extension__" | "_Noreturn" | "restrict" | "__restrict" | "__restrict__"
                | "volatile" | "__volatile__" | "inline" | "__inline" | "__inline__"
                | "register" => self.at += 1,
                _ => break,
            }
        }
        Some(is_simple)
    }

    fn declarations(&mut self) -> Option<Found> {
        let start = self.start()?;
        let mut found = Vec::new();
        while self.peek().is_some() {
            self.is_renamed = false;
            let (name, mut ty) = self.declared(start.ty.clone(), start.is_const)?;
            if let Type::Function(function) = &mut ty {
                function.is_renamed = self.is_renamed;
            }
            found.push((name?, ty));
            if !self.eat(',') && self.peek().is_some() {
                return None;
            }
        }
        Some((start.is_typedef, start.is_static, found))
    }

    fn start(&mut self) -> Option<Start> {
        let mut start = Start {
            ty: INT,
            is_const: false,
            is_typedef: false,
            is_static: false,
        };
        // Those of `unsigned long int`, in any order.
        let mut words: Vec<&str> = Vec::new();
        let mut found = None;
        let mut is_simple = true;
        loop {
            is_simple &= self.attributes()?;
            let Some(word) = self.peek().and_then(Token::word) else {
                break;
            };
            match word {
                "typedef" => start.is_typedef = true,
                "static" => start.is_static = true,
                "extern" | "_Thread_local" | "__thread" => {}
                "const" | "__const" | "__const__" => start.is_const = true,
                "struct" | "union" | "enum" => {
                    self.at += 1;
                    found = Some(self.composed(word)?);
                    continue;
                }
                "signed" | "__signed__" | "__signed" | "unsigned" | "short" | "long" | "int"
                | "char" | "float" | "double" | "void" | "_Bool" | "_Complex" | "__complex__" => {
                    words.push(word);
                }
                _ if found.is_some() || !words.is_empty() => break,
                _ => {
                    let known = self.reader.types.get(word).cloned();
                    found = Some(known.or_else(|| standard(word))?);
                }
            }
            self.at += 1;
        }
        start.ty = match found {
            Some(ty) => ty,
            None if words.is_empty() => return None,
            None => simple(&words),
        };
        if !is_simple {
            start.ty = Type::Other("a type that only this compiler knows");
        }
        Some(start)
    }

    /// A `struct`, a `union` or an `enum`, with or without its name and its content.
    fn composed(&mut self, word: &str) -> Option<Type> {
        self.attributes()?;
        if self.peek().and_then(Token::word).is_some() {
            self.at += 1;
        }
        let content = match self.peek() {
            Some(token) if token.is('{') => self.group()?,
            _ => &[],
        };
        if word != "enum" {
            return Some(Type::Other("a 'struct' or a 'union'"));
        }
        self.enumeration(content);
        Some(INT)
    }

    fn enumeration(&mut self, content: &[Token]) {
        let mut next = Some(Integer::int(0));
        let mut depth = 0;
        let is_comma = |token: &Token| {
            depth += i32::from(token.is('(')) - i32::from(token.is(')'));
            depth == 0 && token.is(',')
        };
        for variant in content.split(is_comma) {
            let Some(name) = variant.first().and_then(Token::word) else {
                continue;
            };
            if let Some(start) = variant.iter().position(|token| token.is('=')) {
                next = self.integer(&variant[start + 1..]);
            }
            self.variants.push((name.to_owned(), next));
            next = next.map(|value| Integer::int(value.value + 1));
        }
    }

    /// The value of a variant, which can use those before it.
    fn integer(&self, tokens: &[Token]) -> Option<Integer> {
        let replace = |token: &Token| {
            let name = token.word();
            let mut own = self.variants.iter().rev();
            let found = own.find(|(known, _)| Some(&known[..]) == name);
            match found {
                Some((_, value)) => {
                    let value = value.map_or(String::new(), |value| value.value.to_string());
                    crate::token::tokens(&format!("({value})"))
                }
                None => vec![token.clone()],
            }
        };
        let tokens: Vec<Token> = tokens.iter().flat_map(replace).collect();
        self.reader.known.integer(&tokens)
    }

    /// `*name(...)`: a name with what changes its type around it.
    fn declared(&mut self, mut ty: Type, mut is_const: bool) -> Option<(Option<String>, Type)> {
        let mut is_simple = self.attributes()?;
        while self.eat('*') {
            ty = Type::Pointer {
                to: Box::new(ty),
                is_const,
            };
            is_const = false;
            loop {
                is_simple &= self.attributes()?;
                let word = self.peek().and_then(Token::word);
                if !matches!(word, Some("const" | "__const" | "__const__")) {
                    break;
                }
                is_const = true;
                self.at += 1;
            }
        }
        let mut name = None;
        let mut inside = None;
        if self.opens_inside() {
            inside = Some(self.group()?);
        } else if let Some(word) = self.peek().and_then(Token::word) {
            name = Some(word.to_owned());
            self.at += 1;
        }
        ty = self.after_name(ty)?;
        is_simple &= self.attributes()?;
        if !is_simple {
            ty = Type::Other("a type that only this compiler knows");
        }
        // `(*name)(int)`: what is inside applies to the type that is outside.
        if let Some(tokens) = inside {
            let mut cursor = Cursor {
                reader: self.reader,
                tokens,
                at: 0,
                variants: Vec::new(),
                is_renamed: false,
            };
            let found = cursor.declared(ty, false)?;
            return cursor.peek().is_none().then_some(found);
        }
        Some((name, ty))
    }

    /// Whether the parenthesis that is here is around the name, not around parameters.
    fn opens_inside(&self) -> bool {
        if !self.peek().is_some_and(|token| token.is('(')) {
            return false;
        }
        match self.tokens.get(self.at + 1) {
            Some(Token::Word(word)) => {
                let is_attribute = word.starts_with("__attribute");
                is_attribute || !self.is_type(word)
            }
            Some(token) => token.is('*') || token.is('('),
            None => false,
        }
    }

    fn is_type(&self, word: &str) -> bool {
        const WORDS: [&str; 18] = [
            "const", "struct", "union", "enum", "signed", "unsigned", "short", "long", "int",
            "char", "float", "double", "void", "_Bool", "volatile", "register", "__const",
            "_Complex",
        ];
        let is_known = self.reader.types.contains_key(word);
        WORDS.contains(&word) || is_known || standard(word).is_some()
    }

    fn after_name(&mut self, ty: Type) -> Option<Type> {
        match self.peek() {
            Some(Token::Sign('[')) => {
                self.group()?;
                Some(Type::Array(Box::new(self.after_name(ty)?)))
            }
            Some(Token::Sign('(')) => {
                let tokens = self.group()?;
                let mut cursor = Cursor {
                    reader: self.reader,
                    tokens,
                    at: 0,
                    variants: Vec::new(),
                    is_renamed: false,
                };
                let (params, is_variadic) = cursor.params()?;
                Some(Type::Function(Box::new(Function {
                    result: ty,
                    params,
                    is_variadic,
                    is_renamed: false,
                })))
            }
            _ => Some(ty),
        }
    }

    #[allow(clippy::type_complexity)]
    fn params(&mut self) -> Option<(Vec<(Option<String>, Type)>, bool)> {
        let mut params = Vec::new();
        while let Some(token) = self.peek() {
            if token.is('.') {
                return Some((params, true));
            }
            let start = self.start()?;
            let param = self.declared(start.ty, start.is_const)?;
            params.push(param);
            if !self.eat(',') && self.peek().is_some() {
                return None;
            }
        }
        if let [(None, Type::Void)] = &params[..] {
            params.clear();
        }
        Some((params, false))
    }
}

/// The types that the compiler knows without a declaration.
fn standard(word: &str) -> Option<Type> {
    match word {
        "__builtin_va_list" => Some(Type::Other("a 'va_list'")),
        "__int128" | "__int128_t" | "__uint128_t" => Some(Type::Other("a number of 128 bits")),
        _ if word.starts_with("_Float") || word == "__float128" => {
            Some(Type::Other("a type of number that Rob does not have"))
        }
        _ => None,
    }
}

fn simple(words: &[&str]) -> Type {
    let count = |word| words.iter().filter(|other| **other == word).count();
    let has = |word| count(word) > 0;
    let is_unsigned = has("unsigned");
    let bits = match () {
        () if has("_Complex") || has("__complex__") => return Type::Other("a complex number"),
        () if has("void") => return Type::Void,
        () if has("_Bool") => return Type::Bool,
        () if has("float") => return Type::Float,
        () if has("double") && has("long") => return Type::Other("a 'long double'"),
        () if has("double") => return Type::Double,
        () if has("char") => {
            let has_sign = is_unsigned || words.iter().any(|word| word.contains("signed"));
            if !has_sign {
                return Type::Char;
            }
            8
        }
        () if has("short") => 16,
        // Only Windows has a small `long`.
        () if count("long") == 1 && cfg!(windows) => 32,
        () if has("long") => 64,
        () => 32,
    };
    Type::Integer { bits, is_unsigned }
}
