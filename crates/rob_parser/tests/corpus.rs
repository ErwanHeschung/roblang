//! Parses the reference programs and the code in the documentation.

use std::fs;
use std::path::{Path, PathBuf};

use rob_parser::{parse_block, parse_file, ParseError};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The message, and the line of the source it points to.
fn describe(source: &str, error: &ParseError) -> String {
    let line = source[..error.span.start].matches('\n').count();
    let text = source.lines().nth(line).unwrap_or("").trim();
    format!("line {}: {}: {text}", line + 1, error.kind)
}

#[test]
fn reference_programs() {
    let mut paths: Vec<_> = fs::read_dir(root().join("examples"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rob"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 20);

    let mut failures = Vec::new();
    for path in paths {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let source = fs::read_to_string(&path).unwrap();
        let parsed = parse_file(&source);
        let errors = parsed.errors.iter();
        failures.extend(errors.map(|e| format!("{name}: {}", describe(&source, e))));
        insta::assert_snapshot!(name, parsed.file.to_sexpr().pretty());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A snippet is either a file or a list of statements.
#[test]
fn documentation_snippets() {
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
        let text = fs::read_to_string(root().join(file)).unwrap();
        for snippet in text.split("```rob\n").skip(1) {
            let code = snippet.split("```").next().unwrap();
            count += 1;
            let errors = parse_file(code).errors;
            let Some(as_file) = errors.first() else {
                continue;
            };
            let block = format!("{{\n{code}}}");
            let Err(as_block) = parse_block(&block) else {
                continue;
            };
            failures.push(format!(
                "{file}:\n  file: {}\n  block: {}",
                describe(code, as_file),
                describe(&block, &as_block)
            ));
        }
    }
    assert!(count > 20, "only {count} snippets found");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
