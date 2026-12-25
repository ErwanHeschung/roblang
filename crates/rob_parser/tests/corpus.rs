//! Parses the body of every function in the reference programs and the documentation.

use std::fs;
use std::path::Path;

use rob_lexer::{tokenize, Token};
use rob_parser::parse_block;

/// The source of each function body, braces included, with the function name.
fn function_bodies(source: &str) -> Vec<(String, &str)> {
    let tokens = tokenize(source).tokens;
    let mut bodies = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let (Token::Fun, Some(Token::Ident(name))) =
            (&t.token, tokens.get(i + 1).map(|t| &t.token))
        else {
            continue;
        };
        let mut depth = 0;
        let mut start = None;
        for t in &tokens[i..] {
            match t.token {
                Token::Semi if depth == 0 => break, // abstract method
                Token::LBrace => {
                    start.get_or_insert(t.span.start);
                    depth += 1;
                }
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        bodies.push((name.clone(), &source[start.unwrap()..t.span.end]));
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    bodies
}

#[test]
fn reference_function_bodies() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut paths: Vec<_> = fs::read_dir(examples)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rob"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 20);

    let mut failures = Vec::new();
    for path in paths {
        let file = path.file_stem().unwrap().to_str().unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let mut out = String::new();
        for (name, body) in function_bodies(&source) {
            match parse_block(body) {
                Ok(block) => {
                    let tree = block.to_sexpr().pretty();
                    out.push_str(&format!("{name}:\n{tree}\n\n"));
                }
                Err(e) => {
                    let line = body[..e.span.start].lines().last().unwrap_or("").trim();
                    failures.push(format!("{file} {name}: {} after `{line}`", e.kind));
                }
            }
        }
        insta::assert_snapshot!(file, out);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn documentation_function_bodies() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = [
        "README.md",
        "docs/grammar.md",
        "docs/type-system.md",
        "docs/memory-model.md",
        "docs/adr/0001-error-handling.md",
        "skills/rob/SKILL.md",
    ];
    let mut count = 0;
    let mut failures = Vec::new();
    for file in files {
        let text = fs::read_to_string(root.join(file)).unwrap();
        for snippet in text.split("```rob\n").skip(1) {
            let code = snippet.split("```").next().unwrap();
            for (name, body) in function_bodies(code) {
                count += 1;
                if let Err(e) = parse_block(body) {
                    failures.push(format!("{file} {name}: {}\n{body}", e.kind));
                }
            }
        }
    }
    assert!(count > 30, "only {count} functions found");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
