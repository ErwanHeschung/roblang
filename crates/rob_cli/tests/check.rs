//! Runs the real `rob` binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rob(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rob"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rob_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".rob"))
        .collect();
    names.sort();
    names
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn reference_programs_are_accepted() {
    let dir = crates().join("../examples");
    let names = rob_files(&dir);
    assert_eq!(names.len(), 20);
    for name in names {
        let output = rob(&dir, &["check", &name]);
        assert_eq!(output.status.code(), Some(0), "{name}");
        assert_eq!(text(output.stdout), format!("{name}: no syntax errors\n"));
        assert_eq!(text(output.stderr), "");
    }
}

#[test]
fn malformed_files_are_rejected() {
    let dir = crates().join("rob_parser/tests/malformed");
    let names = rob_files(&dir);
    assert!(!names.is_empty());
    for name in names {
        let output = rob(&dir, &["check", &name]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert_eq!(text(output.stdout), "");
        insta::assert_snapshot!(name.trim_end_matches(".rob"), text(output.stderr));
    }
}

#[test]
fn command_errors() {
    let dir = crates();
    for args in [
        &[][..],
        &["check"],
        &["build", "a.rob"],
        &["check", "--json"],
        &["check", "a.rob", "b.rob"],
    ] {
        let output = rob(&dir, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(text(output.stderr).starts_with("Usage: rob check"));
    }
    let output = rob(&dir, &["check", "missing.rob"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(output.stderr).starts_with("error: cannot read missing.rob: "));

    let output = rob(&dir, &["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(output.stdout).starts_with("Usage: rob check"));
}
