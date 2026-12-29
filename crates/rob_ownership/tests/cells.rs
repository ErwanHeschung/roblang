//! Programs that try to use the content of a `Cell` while it changes, or of a `Mutex`. The lines to refuse end with
//! `// error`.

use rob_parser::parse_file;
use rob_resolve::resolve;

fn check(source: &str) {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, []);
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, []);
    let checked = rob_types::check(source, &parsed.file, &resolved);
    assert_eq!(checked.errors, []);
    let errors = rob_ownership::check(source, &parsed.file, &resolved, &checked).errors;
    let line = |start: usize| source[..start].matches('\n').count() + 1;
    let found: Vec<usize> = errors.iter().map(|error| line(error.span.start)).collect();
    let lines = source.lines().enumerate();
    let expected = lines.filter(|(_, line)| line.ends_with("// error"));
    let expected: Vec<usize> = expected.map(|(i, _)| i + 1).collect();
    assert_eq!(found, expected, "{errors:#?}");
}

#[test]
fn statements() {
    check(include_str!("cells/statements.rob"));
}

#[test]
fn calls() {
    check(include_str!("cells/calls.rob"));
}

#[test]
fn locks() {
    check(include_str!("cells/locks.rob"));
}

#[test]
fn drops() {
    check(include_str!("cells/drops.rob"));
}

#[test]
fn implicit() {
    check(include_str!("cells/implicit.rob"));
}
