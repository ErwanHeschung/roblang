//! Runs the lexer on the reference programs and on the code in the documentation.

use std::fs;
use std::path::{Path, PathBuf};

use rob_lexer::{tokenize, Spanned, StrPart, Token};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn reference_programs() -> Vec<(String, String)> {
    let mut programs: Vec<_> = fs::read_dir(root().join("examples"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rob"))
        .map(|path| {
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            (name, fs::read_to_string(&path).unwrap())
        })
        .collect();
    programs.sort();
    assert_eq!(programs.len(), 20);
    programs
}

/// Renders the tokens grouped by source line.
fn render(source: &str, tokens: &[Spanned]) -> String {
    let mut out = String::new();
    let mut current = 0;
    for t in tokens {
        let line = source[..t.span.start].matches('\n').count() + 1;
        if line != current {
            if current != 0 {
                out.push('\n');
            }
            out.push_str(&format!("{line}:"));
            current = line;
        }
        out.push(' ');
        out.push_str(&show(&t.token));
    }
    out
}

fn show(token: &Token) -> String {
    let Token::Str(parts) = token else {
        return format!("{token:?}");
    };
    let parts: Vec<String> = parts
        .iter()
        .map(|part| match part {
            StrPart::Text(text) => format!("{text:?}"),
            StrPart::Interpolation { tokens, .. } => {
                let tokens: Vec<String> = tokens.iter().map(|t| show(&t.token)).collect();
                format!("${{{}}}", tokens.join(" "))
            }
        })
        .collect();
    format!("Str[{}]", parts.join(", "))
}

#[test]
fn reference_program_tokens() {
    for (name, source) in reference_programs() {
        let lexed = tokenize(&source);
        assert_eq!(lexed.errors, [], "{name}");
        insta::assert_snapshot!(name, render(&source, &lexed.tokens));
    }
}

/// Everything between two tokens must be whitespace or a comment.
#[test]
fn spans_cover_the_source() {
    for (name, source) in reference_programs() {
        let mut end = 0;
        for t in tokenize(&source).tokens {
            assert!(t.span.start >= end && t.span.end > t.span.start, "{name}");
            let gap = &source[end..t.span.start];
            assert_eq!(tokenize(gap).tokens, [], "{name}: skipped {gap:?}");
            end = t.span.end;
        }
        assert_eq!(tokenize(&source[end..]).tokens, [], "{name}");
    }
}

/// An unfinished file, as seen by an editor, must never cause a panic.
#[test]
fn truncated_programs_do_not_panic() {
    for (_, source) in reference_programs() {
        for (end, _) in source.char_indices() {
            tokenize(&source[..end]);
        }
    }
}

#[test]
fn documentation_snippets_have_no_lexical_errors() {
    let files = [
        "README.md",
        "docs/grammar.md",
        "docs/type-system.md",
        "docs/memory-model.md",
        "docs/adr/0001-error-handling.md",
        "docs/adr/0002-parameter-modes-and-views.md",
        "skills/rob/SKILL.md",
    ];
    let mut count = 0;
    for file in files {
        let text = fs::read_to_string(root().join(file)).unwrap();
        for block in text.split("```rob\n").skip(1) {
            let code = block.split("```").next().unwrap();
            assert_eq!(tokenize(code).errors, [], "{file}:\n{code}");
            count += 1;
        }
    }
    assert!(count > 20, "only {count} snippets found");
}

#[test]
fn grammar_keywords_are_reserved() {
    let grammar = fs::read_to_string(root().join("docs/grammar.md")).unwrap();
    let section = grammar.split("### 2.1 Reserved keywords").nth(1).unwrap();
    let block = section.split("```").nth(1).unwrap();
    let words: Vec<&str> = block
        .lines()
        .flat_map(|line| line.split("/*").next().unwrap().split_whitespace())
        .collect();
    assert!(words.len() > 40);
    for word in words {
        let token = &tokenize(word).tokens[0].token;
        assert!(!matches!(token, Token::Ident(_)), "{word} is not reserved");
    }
}
