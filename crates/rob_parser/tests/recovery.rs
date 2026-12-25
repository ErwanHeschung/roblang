//! Several errors per file, without a cascade of useless ones.

use std::fs;
use std::path::Path;

use rob_lexer::tokenize;
use rob_parser::{parse_file, ParseErrorKind};

/// The errors as `line:column: message`.
fn errors(source: &str) -> String {
    let show = |e: rob_parser::ParseError| {
        let before = &source[..e.span.start];
        let line = before.matches('\n').count() + 1;
        let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
        format!("{line}:{column}: {}\n", e.kind)
    };
    parse_file(source).errors.into_iter().map(show).collect()
}

#[test]
fn malformed_files() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/malformed");
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let source = fs::read_to_string(&path).unwrap();
        let name = path.file_stem().unwrap().to_str().unwrap();
        let parsed = parse_file(&source);
        let tree = parsed.file.to_sexpr().pretty();
        insta::assert_snapshot!(name, format!("{}\n{tree}", errors(&source)));
        count += 1;
    }
    assert_eq!(count, 10);
}

/// Removes each token of a program in turn. The parser must finish, and one mistake must
/// not produce a flood of errors.
#[test]
fn one_missing_token_gives_few_errors() {
    let (mut total, mut broken, mut worst) = (0, 0, (0, String::new()));
    for source in [
        include_str!("../../../examples/05_bank_account.rob"),
        include_str!("../../../examples/12_json.rob"),
        include_str!("../../../examples/16_calculator.rob"),
    ] {
        for t in tokenize(source).tokens {
            let mut edited = source.to_owned();
            edited.replace_range(t.span.start..t.span.end, "");
            let found = parse_file(&edited).errors.len();
            if found > 0 {
                broken += 1;
                total += found;
            }
            if found > worst.0 {
                let removed = &source[t.span.start..t.span.end];
                let line = source[..t.span.start].matches('\n').count() + 1;
                worst = (
                    found,
                    format!("without `{removed}` line {line}:\n{}", errors(&edited)),
                );
            }
        }
    }
    let average = f64::from(total as u32) / f64::from(broken);
    println!("{broken} broken programs, {average:.2} errors on average");
    println!("worst: {}", worst.1);
    assert!(average < 1.5, "{average}");
    assert!(worst.0 <= 5, "{}", worst.1);
}

/// Inserts a stray token everywhere. The parser must finish, without a flood of errors.
#[test]
fn stray_tokens_do_not_block_the_parser() {
    let source = include_str!("../../../examples/16_calculator.rob");
    for t in tokenize(source).tokens {
        for stray in ["{", "}", "(", ")", "fun", "match", "import", "=", "->"] {
            let mut edited = source.to_owned();
            edited.insert_str(t.span.start, &format!(" {stray} "));
            let errors = parse_file(&edited).errors;
            let line = source[..t.span.start].matches('\n').count() + 1;
            let count = errors.len();
            assert!(count <= 8, "{count} errors for `{stray}` on line {line}");
        }
    }
}

#[test]
fn deep_nesting_is_reported_once() {
    let source = format!("fun f() {{ {} }} fun g( {{}}", "(".repeat(50_000));
    let parse = move || parse_file(&source).errors;
    let thread = std::thread::Builder::new().stack_size(8 << 20);
    let errors = thread.spawn(parse).unwrap().join().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].kind, ParseErrorKind::TooDeep);
}
