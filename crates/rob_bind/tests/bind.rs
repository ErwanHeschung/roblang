//! `tests/all.h`, with every kind of declaration.

use std::path::Path;

fn bind(names: &[&str]) -> Result<String, String> {
    let header = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/all.h");
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    rob_bind::bind(header.to_str().unwrap(), &names)
}

#[test]
fn whole_header() {
    let mut found = bind(&[]).unwrap();
    if cfg!(windows) {
        // There, a `long` has 32 bits.
        for name in ["with_names", "mixed_words"] {
            let small = format!("{name}(a: Int");
            assert!(found.contains(&small), "{found}");
            found = found.replace(&small, &format!("{name}(a: Long"));
        }
    }
    insta::assert_snapshot!(found);
}

#[test]
fn names() {
    let expected = "private OTHER: Int = 1;\nprivate RED: Int = 0;\n\n\
                    private native fun other(a: Int): Int;\nprivate native fun nothing(): Unit;\n";
    let found = bind(&["nothing", "OTHER", "other", "RED"]);
    assert_eq!(found.as_deref(), Ok(expected));
    let expected = "the header has no 'hidden'\n\
                    cannot write 'LOGIC': Rob cannot have its value\n\
                    cannot write 'GONE': Rob cannot have its value\n\
                    cannot write 'variadic': the number of its arguments changes";
    let found = bind(&["variadic", "GONE", "nothing", "LOGIC", "hidden"]);
    assert_eq!(found.unwrap_err(), expected);
}

#[test]
fn wrong_headers() {
    let bind = |name| rob_bind::bind(name, &[]).unwrap_err();
    let missing = bind("no_such_file.h");
    assert!(
        missing.starts_with("cannot read 'no_such_file.h': "),
        "{missing}"
    );
    for name in ["", "a>\n#include <stdio.h", "a\"b"] {
        assert_eq!(bind(name), format!("'{name}' is not the name of a header"));
    }
}
