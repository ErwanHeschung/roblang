//! Writes what a header has in Rob.

use std::collections::HashSet;
use std::fmt::Write as _;

use rob_lexer::Token;

use crate::declaration::{Function, Header, Item, Type};
use crate::value::Value;

/// How many problems an error shows.
const MAX_PROBLEMS: usize = 20;

pub fn write(header: &Header, names: &[String]) -> Result<String, String> {
    let mut seen = HashSet::new();
    let (mut constants, mut functions) = (String::new(), String::new());
    let mut skipped: Vec<(&str, String)> = Vec::new();
    // A function can also be a macro, which only changes how C calls it.
    let is_function = |item: &&(String, Item, bool)| matches!(item.1, Item::Function(_));
    let known: HashSet<&str> = header
        .items
        .iter()
        .filter(is_function)
        .map(|item| &item.0[..])
        .collect();
    for (name, item, is_own) in &header.items {
        let is_wanted = match names {
            // The others are for the header itself.
            [] => *is_own && !name.starts_with('_'),
            names => names.contains(name),
        };
        let is_hidden = *item == Item::Constant && known.contains(&name[..]);
        if !is_wanted || is_hidden || !seen.insert(&name[..]) {
            continue;
        }
        match item {
            Item::Function(function) => match self::function(name, function) {
                Ok(text) => functions += &text,
                Err(reason) => skipped.push((name, reason)),
            },
            Item::Constant => match constant(header, name) {
                Some(text) => constants += &text,
                // Most of them are not values.
                None if names.is_empty() => {}
                None => skipped.push((name, "Rob cannot have its value".to_owned())),
            },
        }
    }
    if !names.is_empty() {
        let missing = names.iter().filter(|name| !seen.contains(&name[..]));
        let missing = missing.map(|name| format!("the header has no '{name}'"));
        let skipped = skipped
            .iter()
            .map(|(name, why)| format!("cannot write '{name}': {why}"));
        let problems: Vec<String> = missing.chain(skipped).take(MAX_PROBLEMS).collect();
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
    } else if constants.is_empty() && functions.is_empty() {
        return Err(
            "the header has nothing that Rob can use itself: give the names of the functions \
                    that you want, which can be in the files that it includes"
                .to_owned(),
        );
    }
    let mut parts = vec![constants, functions];
    if !skipped.is_empty() {
        let mut text = "// Rob cannot call these yet:\n".to_owned();
        for (name, reason) in &skipped {
            writeln!(text, "// - {name}: {reason}").expect("a string can grow");
        }
        parts.push(text);
    }
    parts.retain(|part| !part.is_empty());
    let text = parts.join("\n");
    rob_fmt::format(&text)
        .map_err(|_| format!("this text is not valid Rob, which is a bug:\n{text}"))
}

/// Whether Rob can have this name.
fn is_name(name: &str) -> bool {
    let lexed = rob_lexer::tokenize(name);
    lexed.errors.is_empty()
        && matches!(&lexed.tokens[..], [token] if matches!(token.token, Token::Ident(_)))
}

fn function(name: &str, function: &Function) -> Result<String, String> {
    if !is_name(name) || !name.is_ascii() || name == "main" || name.starts_with("rob_") {
        return Err("Rob cannot have this name".to_owned());
    }
    if function.is_variadic {
        return Err("the number of its arguments changes".to_owned());
    }
    if function.is_renamed {
        return Err("the library has it with another name".to_owned());
    }
    let mut params: Vec<String> = Vec::new();
    let mut names: HashSet<String> = HashSet::new();
    for (index, (name, ty)) in function.params.iter().enumerate() {
        let default = format!("p{}", index + 1);
        let name = name.as_deref().unwrap_or(&default);
        let mut name = name.trim_start_matches('_').to_owned();
        if !is_name(&name) {
            name.push('_');
        }
        if !is_name(&name) || names.contains(&name) {
            name = default;
        }
        let (is_changed, ty) = param(ty).map_err(|what| format!("'{name}' is {what}"))?;
        let mode = if is_changed { "mut " } else { "" };
        params.push(format!("{mode}{name}: {ty}"));
        names.insert(name);
    }
    let params = params.join(", ");
    let result = result(&function.result).map_err(|what| format!("its result is {what}"))?;
    Ok(format!("private native fun {name}({params}): {result};\n"))
}

/// Whether C writes there, and its type.
fn param(ty: &Type) -> Result<(bool, String), &'static str> {
    let called = match ty {
        Type::Pointer { to, .. } => to,
        ty => ty,
    };
    if let Type::Function(function) = called {
        let ty = lambda(function).unwrap_or_else(|| "Pointer?".to_owned());
        return Ok((false, ty));
    }
    let ty = match ty {
        Type::Pointer { to, is_const } => match &**to {
            // In Rob, only `mut` says that C writes at this address.
            Type::Char | Type::Integer { bits: 8, .. } if *is_const => "String?",
            Type::Pointer { .. } if !is_const => return Ok((true, "Pointer?".to_owned())),
            Type::Bool | Type::Float | Type::Double if !is_const => {
                return Ok((true, number(to)?.to_owned()));
            }
            // Several bytes, that only have a meaning together.
            Type::Integer { bits, .. } if !is_const && *bits > 8 => {
                return Ok((true, number(to)?.to_owned()));
            }
            _ => "Pointer?",
        },
        Type::Array(_) | Type::Function(_) => "Pointer?",
        // The caller makes them an `int`. An `Int` can also have those without a sign.
        Type::Char => "Int",
        Type::Integer {
            bits: 8 | 16,
            is_unsigned: true,
        } => "Int",
        ty => number(ty)?,
    };
    Ok((false, ty.to_owned()))
}

/// The type of a lambda that C calls. `None` if it can only be an address.
fn lambda(function: &Function) -> Option<String> {
    let is_address = |ty: &Type| {
        matches!(
            ty,
            Type::Pointer { .. } | Type::Array(_) | Type::Function(_)
        )
    };
    // C nearly always keeps this one, to free something later.
    let is_end =
        matches!(&function.params[..], [(_, Type::Pointer { to, .. })] if **to == Type::Void);
    if function.is_variadic || (is_end && function.result == Type::Void) {
        return None;
    }
    let params = function.params.iter().map(|(_, ty)| match ty {
        ty if is_text(ty) => Some("String?"),
        ty if is_address(ty) => Some("Pointer?"),
        ty => number(ty).ok(),
    });
    let params: Option<Vec<&str>> = params.collect();
    let result = match &function.result {
        Type::Void => "Unit",
        ty if is_address(ty) => "Pointer?",
        ty => number(ty).ok()?,
    };
    Some(format!("(({}) -> {result})?", params?.join(", ")))
}

fn is_text(ty: &Type) -> bool {
    matches!(ty, Type::Pointer { to, is_const: true }
        if matches!(**to, Type::Char | Type::Integer { bits: 8, .. }))
}

fn result(ty: &Type) -> Result<&'static str, &'static str> {
    match ty {
        Type::Void => Ok("Unit"),
        ty if is_text(ty) => Ok("String?"),
        Type::Pointer { .. } => Ok("Pointer?"),
        ty => number(ty),
    }
}

/// The type of Rob with the same bits.
fn number(ty: &Type) -> Result<&'static str, &'static str> {
    Ok(match ty {
        Type::Bool => "Bool",
        Type::Char | Type::Integer { bits: 8, .. } => "Byte",
        Type::Integer { bits: 16, .. } => "Short",
        Type::Integer { bits: 32, .. } => "Int",
        Type::Integer { .. } => "Long",
        Type::Float => "Float",
        Type::Double => "Double",
        Type::Other(what) => return Err(what),
        Type::Void | Type::Pointer { .. } | Type::Array(_) | Type::Function(_) => {
            return Err("a type that C does not allow here");
        }
    })
}

/// `None` if it has no value that Rob can have.
fn constant(header: &Header, name: &str) -> Option<String> {
    if !is_name(name) {
        return None;
    }
    let value = match header.known.variants.get(name) {
        Some(value) => Value::Integer(*value),
        None => header.known.value(header.known.macros.get(name)?)?,
    };
    let (ty, value) = match value {
        Value::Integer(value) => {
            let ty = if value.is_long { "Long" } else { "Int" };
            (ty, value.signed().to_string())
        }
        Value::Real(value) => ("Double", format!("{value:?}")),
        Value::Text(text) if text.contains('\\') || text.contains(char::is_control) => return None,
        Value::Text(text) => ("String", format!("\"{}\"", text.replace('$', "\\$"))),
    };
    Some(format!("private {name}: {ty} = {value};\n"))
}
