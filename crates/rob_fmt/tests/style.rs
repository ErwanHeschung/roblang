//! The rules of `docs/format.md`, on one file.

use std::path::Path;

use rob_fmt::{format, Error};

#[test]
fn style() {
    let text = format(include_str!("style.rob")).unwrap();
    insta::assert_snapshot!(text);
}

#[test]
fn an_error_in_the_file() {
    let result = format("fun f( { }");
    assert!(matches!(result, Err(Error::Syntax(_))));
}

#[test]
fn an_empty_file() {
    assert_eq!(format("\n\n").unwrap(), "");
    assert_eq!(format("\n// only this").unwrap(), "// only this\n");
}

/// The code of the repository is an example of the style.
#[test]
fn the_repository_has_the_style() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut folders = vec![
        root.join("examples"),
        root.join("std"),
        root.join("benchmarks"),
    ];
    let mut count = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|end| end == "rob") {
                let source = std::fs::read_to_string(&path).unwrap();
                let is_same = format(&source).unwrap() == source;
                assert!(is_same, "run 'rob fmt {}'", path.display());
                count += 1;
            }
        }
    }
    assert!(count > 20, "only {count} files");
}
