//! What a person can write at the cursor, and the parameters of the function that they call.
//!
//! The name at the cursor becomes `HOLE`, and the compiler reads this new program.

use std::collections::BTreeSet;

use rob_ast::DeclKind;
use rob_resolve::{Target, HOLE};
use rob_types::{Member, MemberKind, Shape};
use serde_json::{json, Value};

use crate::cursor::Cursor;
use crate::navigate::{symbol, Index};

const WORDS: [&str; 16] = [
    "None", "async", "await", "break", "continue", "else", "false", "for", "if", "match", "mut",
    "parallel", "return", "this", "true", "while",
];

/// Reads the program with `HOLE` instead of a part of the text. The code that follows can miss, so
/// this tries a few ends.
fn with_hole(
    text: &str,
    (start, end): (usize, usize),
    closing: &str,
    read: &dyn Fn(String) -> Option<Index>,
    is_found: impl Fn(&Index) -> bool,
) -> Option<Index> {
    let line = text[end..].find('\n').map_or(text.len(), |at| end + at);
    let closed = format!("{closing};");
    let block = format!("{closing} {{}}");
    let arm = format!("{closing},");
    // The first bracket can be the one of a loop, or of the parameters of a lambda.
    let looped = format!(" in 0{block}");
    let (first, others) = closing.split_at(closing.find(')').map_or(0, |at| at + 1));
    let lambda = format!("{first} -> 0{others};");
    let mut ends = vec![
        ("", end),
        (";", end),
        (" -> {}", end),
        (closing, end),
        (&closed, end),
        // What follows on the line can be what hides the rest.
        (&closed, line),
        (&block, line),
        (&arm, line),
        (&looped, line),
        (&lambda, line),
    ];
    let mut tried = BTreeSet::new();
    ends.retain(|end| tried.insert(*end));
    ends.into_iter().find_map(|(added, end)| {
        let text = format!("{}{HOLE}{added}{}", &text[..start], &text[end..]);
        read(text).filter(&is_found)
    })
}

/// The answer to `textDocument/completion`. The place of the name in the answer is `range`.
pub fn complete(
    text: &str,
    cursor: &Cursor,
    range: &Value,
    has_snippets: bool,
    read: &dyn Fn(String) -> Option<Index>,
) -> Value {
    let word = cursor.word;
    let before = text[..word.start].trim_end();
    let is_member = before.ends_with('.');
    let found = with_hole(
        text,
        (word.start, word.end),
        &cursor.closing,
        read,
        |index| {
            let hole = &index.hole;
            !index.names.is_empty() || !hole.members.is_empty() || !hole.calls.is_empty()
        },
    );
    let Some(index) = found else {
        return json!([]);
    };
    // A name that is already followed by its parentheses only needs to change.
    let is_called = text[word.end..].starts_with('(');
    let mut items = Vec::new();
    let mut add = |name: &str, kind: u64, rank: u64, detail: String, target: Option<Target>| {
        let mut item = json!({
            "label": name,
            "kind": kind,
            "detail": detail,
            "sortText": format!("{rank}{name}"),
            "textEdit": { "range": range, "newText": name },
        });
        let described = target.and_then(symbol);
        let described = described.and_then(|symbol| index.describe(symbol));
        if let Some((code, comments)) = described {
            if detail.is_empty() {
                item["detail"] = json!(code.lines().next());
            }
            if !comments.is_empty() {
                item["documentation"] = json!({ "kind": "markdown", "value": comments });
            }
        }
        items.push(item);
        items.len() - 1
    };
    let mut calls: Vec<(usize, bool)> = Vec::new();
    for Member { name, target, kind } in &index.hole.members {
        let (kind, detail) = match kind {
            MemberKind::Field(ty) => (5, ty.to_string()),
            MemberKind::Variant => (20, String::new()),
            MemberKind::Method(shapes) => {
                let has_params = shapes.iter().any(|shape| !shape.params.is_empty());
                let mut text = label(&shapes[0]).0;
                if shapes.len() > 1 {
                    text += &format!(" (+{})", shapes.len() - 1);
                }
                let rank = u64::from(is_common(*target));
                calls.push((add(name, 2, rank, text, Some(*target)), has_params));
                continue;
            }
        };
        add(name, kind, 0, detail, Some(*target));
    }
    if !is_member {
        if let Some(argument) = &cursor.argument {
            let mut names = BTreeSet::new();
            for shape in &index.hole.calls {
                // The first ones are given by their position.
                for (name, written) in shape.params.iter().skip(argument.index) {
                    if argument.name.is_none()
                        && !argument.given.contains(name)
                        && names.insert(name)
                    {
                        add(&format!("{name} ="), 5, 0, written.clone(), None);
                    }
                }
            }
        }
    }
    let known: BTreeSet<&String> = index
        .hole
        .members
        .iter()
        .map(|member| &member.name)
        .collect();
    for (name, target) in index.names.iter().filter(|(name, _)| !known.contains(name)) {
        let Some(target) = target else {
            add(name, 9, 2, "package".to_owned(), None);
            continue;
        };
        let is_type = name.starts_with(char::is_uppercase);
        let (kind, rank) = match target {
            Target::Local(_) => (6, 1),
            Target::Field(_) => (5, 1),
            Target::Method(_) => (2, 1),
            Target::Variant(_) => (20, 1),
            Target::Function(_) => (3, 2),
            Target::Constant(_) => (21, 2),
            Target::TypeParam(_) => (25, 2),
            Target::Std { .. } if is_type => (7, 3),
            Target::Std { .. } => (3, 3),
            Target::Type(_) | Target::Alias(_) => (7, 2),
            Target::SelfType | Target::External => continue,
        };
        let place = add(name, kind, rank, String::new(), Some(*target));
        if matches!(kind, 2 | 3) {
            let described = symbol(*target).and_then(|symbol| index.describe(symbol));
            let has_params = !described.is_some_and(|(code, _)| code.contains("()"));
            calls.push((place, has_params));
        }
    }
    let has_values = index.names.contains_key("println");
    if !is_member && has_values {
        for word in WORDS {
            add(word, 14, 4, String::new(), None);
        }
    }
    // An import only has the name of a function.
    let is_import = line_before(text, word.start)
        .trim_start()
        .starts_with("import ");
    for (item, has_params) in calls {
        if is_called || is_import {
            continue;
        }
        let item = &mut items[item];
        let name = item["label"].as_str().unwrap_or_default().to_owned();
        if !has_params {
            item["textEdit"]["newText"] = json!(format!("{name}()"));
        } else if has_snippets {
            item["textEdit"]["newText"] = json!(format!("{name}($0)"));
            item["insertTextFormat"] = json!(2);
            let command = "editor.action.triggerParameterHints";
            item["command"] = json!({ "title": "parameters", "command": command });
        }
    }
    Value::Array(items)
}

fn line_before(text: &str, at: usize) -> &str {
    text[..at].rsplit('\n').next().unwrap_or_default()
}

/// What a standard interface gives, such as `equals`, is rarely what a person looks for.
fn is_common(target: Target) -> bool {
    let Target::Std { file, span } = target else {
        return false;
    };
    let mut decls = rob_std::files()[file].file.declarations.iter();
    let owner = decls.find(|decl| decl.span.start <= span.start && span.end <= decl.span.end);
    owner.is_some_and(|decl| matches!(decl.kind, DeclKind::Interface(_)))
}

/// `name(a: Int, b: Int): Int`, and where each parameter is in it, in UTF-16.
fn label(shape: &Shape) -> (String, Vec<[usize; 2]>) {
    let mut text = format!("{}(", shape.name);
    let mut places = Vec::new();
    for (i, (_, param)) in shape.params.iter().enumerate() {
        if i > 0 {
            text += ", ";
        }
        let start = text.encode_utf16().count();
        text += param;
        places.push([start, text.encode_utf16().count()]);
    }
    text += &format!("): {}", shape.result);
    (text, places)
}

/// The answer to `textDocument/signatureHelp`.
pub fn parameters(text: &str, cursor: &Cursor, read: &dyn Fn(String) -> Option<Index>) -> Value {
    let Some(argument) = &cursor.argument else {
        return Value::Null;
    };
    let span = argument.span;
    let found = with_hole(
        text,
        (span.start, span.end),
        &cursor.closing,
        read,
        |index| !index.hole.calls.is_empty(),
    );
    let Some(index) = found else {
        return Value::Null;
    };
    let shapes = &index.hole.calls;
    let place = |shape: &Shape| match &argument.name {
        Some(name) => shape.params.iter().position(|(param, _)| param == name),
        None => Some(argument.index).filter(|index| *index < shape.params.len()),
    };
    let signatures = shapes.iter().map(|shape| {
        let (label, places) = label(shape);
        let params = places.iter().map(|place| json!({ "label": place }));
        let mut signature = json!({ "label": label, "parameters": params.collect::<Vec<_>>() });
        let described = symbol(shape.target).and_then(|symbol| index.describe(symbol));
        if let Some((_, comments)) = described.filter(|(_, comments)| !comments.is_empty()) {
            signature["documentation"] = json!({ "kind": "markdown", "value": comments });
        }
        // After the last one, nothing is active.
        signature["activeParameter"] = json!(place(shape).unwrap_or(shape.params.len()));
        signature
    });
    let active = shapes.iter().position(|shape| place(shape).is_some());
    let active = active.unwrap_or(0);
    let signatures: Vec<Value> = signatures.collect();
    let parameter = signatures[active]["activeParameter"].clone();
    json!({
        "signatures": signatures,
        "activeSignature": active,
        "activeParameter": parameter,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::{fs, thread};

    use rob_lexer::{tokenize, Token};

    use super::*;
    use crate::cursor::cursor;
    use crate::sources::Sources;

    /// Whether each name of a file is in the list at its place. The rest of the line is removed if
    /// `is_cut`. Returns how many are, and those that miss.
    fn find_all(text: &str, is_cut: bool) -> (usize, Vec<String>) {
        let path = Path::new("a.rob");
        let read = |text: String| {
            let sources = Sources::file(path, &|_| Ok(text.clone()));
            Some(Index::new(sources.unwrap()))
        };
        let index = read(text.to_owned()).unwrap();
        let (mut count, mut missing) = (0, Vec::new());
        for token in tokenize(text).tokens {
            let Token::Ident(name) = &token.token else {
                continue;
            };
            let (start, end) = (token.span.start, token.span.end);
            let is_use = index
                .at(path, start)
                .is_some_and(|(span, symbol)| index.definition(symbol) != Some(span));
            // The name of a constructor is a declaration.
            let is_first = line_before(text, start).trim().is_empty();
            let is_constructor = is_first && name.starts_with(char::is_uppercase);
            if !is_use || is_constructor {
                continue;
            }
            let line = text[end..].find('\n').map_or(text.len(), |at| end + at);
            let typed = match is_cut {
                true => format!("{}{}", &text[..start + 1], &text[line..]),
                false => text.to_owned(),
            };
            let items = complete(
                &typed,
                &cursor(&typed, start + 1),
                &Value::Null,
                false,
                &read,
            );
            let mut items = items.as_array().unwrap().iter();
            let is_it = |item: &Value| {
                let label = item["label"].as_str().unwrap();
                label == name || label.strip_suffix(" =") == Some(name)
            };
            match items.any(is_it) {
                true => count += 1,
                false => missing
                    .push(text[..line].rsplit('\n').next().unwrap().to_owned() + " // " + name),
            }
        }
        (count, missing)
    }

    #[test]
    fn every_name_of_the_examples_is_proposed() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let paths = fs::read_dir(folder).unwrap();
        let paths = paths.map(|entry| entry.unwrap().path());
        let paths = paths.filter(|path| path.extension().is_some_and(|name| name == "rob"));
        let threads = paths.map(|path| {
            thread::spawn(move || {
                let text = fs::read_to_string(path).unwrap();
                (find_all(&text, false), find_all(&text, true))
            })
        });
        let threads: Vec<_> = threads.collect();
        let mut counts = [0; 4];
        for thread in threads {
            let (whole, cut) = thread.join().unwrap();
            let found = [whole.0, whole.1.len(), cut.0, cut.1.len()];
            (0..4).for_each(|i| counts[i] += found[i]);
        }
        let [whole, whole_missing, cut, cut_missing] = counts;
        assert!(whole > 1000 && whole_missing < 5, "{counts:?}");
        // It is harder to understand a line that stops.
        assert!(cut > 1000 && cut_missing < 30, "{counts:?}");
    }
}
