//! Builds programs with the real `rob` binary, and runs them.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// An empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn rob(folder: &PathBuf, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    command.current_dir(folder).args(args).output().unwrap()
}

/// Checks that the command fails with this code and this message, and writes nothing else.
fn refuse(name: &str, source: &str, code: i32, message: &str) {
    let folder = folder(name);
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "a.rob"]);
    assert_eq!(String::from_utf8_lossy(&output.stderr), message, "{source}");
    assert_eq!(output.status.code(), Some(code), "{source}");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "{source}");
}

#[test]
fn exit_codes() {
    let folder = folder("exit_codes");
    for (source, code) in [
        ("fun main(): Int { return 42; }", 42),
        (
            "fun main(): Int { mut x: Int = 1; y: Int = 7; x = y; return x; }",
            7,
        ),
        ("fun main(): Unit { }", 0),
        (
            "fun main(): Unit { a: Double = 1.5; b: Char = 'é'; c: Bool = true; d: Long = 5; }",
            0,
        ),
    ] {
        fs::write(folder.join("a.rob"), source).unwrap();
        let output = rob(&folder, &["build", "a.rob"]);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{source}");
        assert_eq!(output.status.code(), Some(0), "{source}");
        let status = Command::new(folder.join("a")).status().unwrap();
        assert_eq!(status.code(), Some(code), "{source}");
    }
}

#[test]
fn name_of_the_program() {
    let folder = folder("name_of_the_program");
    let source = "fun main(): Int { return 3; }";
    fs::write(folder.join("a.rob"), source).unwrap();
    fs::write(folder.join("source"), source).unwrap();
    // The second one looks like an option of the linker.
    for name in ["other", "-lm"] {
        let output = rob(&folder, &["build", "-o", name, "a.rob"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let status = Command::new(folder.join(name)).status().unwrap();
        assert_eq!(status.code(), Some(3));
    }

    // The program must not take the place of its source.
    let output = rob(&folder, &["build", "source"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read_to_string(folder.join("source")).unwrap(), source);

    let output = rob(&folder, &["build", "-o", "missing/a", "a.rob"]);
    assert_eq!(output.status.code(), Some(2));
    let errors = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(errors.contains("cannot link the program"), "{errors}");
}

#[test]
fn refused_programs() {
    refuse(
        "no_main",
        "fun other(): Unit { }",
        1,
        "a.rob: the program does not start: it has no 'main' function\n",
    );
    refuse(
        "main_params",
        "fun main(n: Int): Unit { }",
        1,
        "a.rob: 'main' cannot have parameters\n",
    );
    refuse(
        "main_result",
        "fun main(): Long { return 1; }",
        1,
        "a.rob: 'main' must return 'Unit' or 'Int'\n",
    );
    refuse(
        "main_throws",
        "class E() : Error { public fun message(): String { return \"\"; } }
         fun main(): Unit throws E { throw E(); }",
        1,
        "a.rob: 'main' cannot throw: nothing would catch the error\n",
    );
    refuse(
        "operators",
        "fun main(): Int { return 1 + 1; } fun text(): String { return \"\"; }",
        2,
        "a.rob: cannot compile an operator yet, in 'main'\n\
         a.rob: cannot compile the type 'String' yet, in 'text'\n",
    );
}
