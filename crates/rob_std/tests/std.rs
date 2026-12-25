use std::collections::HashSet;
use std::fs;
use std::path::Path;

use rob_lexer::{tokenize, Token};

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn every_file_is_included() {
    let entries = fs::read_dir(root().join("std")).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let found: HashSet<String> = names.filter(|name| name.ends_with(".rob")).collect();
    let included: HashSet<String> = rob_std::files().iter().map(|f| f.name.into()).collect();
    assert_eq!(found, included);
}

/// The methods called after a dot.
fn called(source: &str) -> HashSet<String> {
    let tokens = tokenize(source).tokens;
    let calls = tokens.windows(3).filter_map(|t| {
        let is_call = matches!(t[0].token, Token::Dot | Token::QuestionDot)
            && matches!(t[2].token, Token::LParen | Token::Less);
        is_call.then(|| source[t[1].span.start..t[1].span.end].to_owned())
    });
    calls.collect()
}

/// The names declared with `fun name`, and the variants `Name(`.
fn declared(source: &str) -> HashSet<String> {
    let tokens = tokenize(source).tokens;
    let names = tokens.windows(2).filter_map(|t| {
        let text = &source[t[1].span.start..t[1].span.end];
        let is_variant = text.starts_with(char::is_uppercase);
        (t[0].token == Token::Fun || is_variant).then(|| text.to_owned())
    });
    names.collect()
}

/// Until the type checker can tell, each method called by a reference program must exist
/// in the program or in the standard library.
#[test]
fn methods_of_the_reference_programs_exist() {
    let mut library = HashSet::new();
    for file in rob_std::files() {
        library.extend(declared(file.source));
    }
    let mut count = 0;
    for entry in fs::read_dir(root().join("examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "rob") {
            let source = fs::read_to_string(&path).unwrap();
            let own = declared(&source);
            for method in called(&source) {
                let exists = library.contains(&method) || own.contains(&method);
                assert!(exists, "{}: {method}", path.display());
                count += 1;
            }
        }
    }
    assert!(count > 50, "{count}");
}
