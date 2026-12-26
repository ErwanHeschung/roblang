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
        assert_eq!(text(output.stdout), format!("{name}: no errors found\n"));
        assert_eq!(text(output.stderr), "");
    }
}

#[test]
fn memory_programs() {
    let dir = crates().join("../examples/memory");
    let names = rob_files(&dir);
    assert_eq!(names.len(), 7);
    for name in names {
        let output = rob(&dir, &["check", "--json", &name]);
        let json = text(output.stdout);
        let errors = json.lines().map(|line| {
            let error: serde_json::Value = serde_json::from_str(line).unwrap();
            let line = error["span"]["line"].as_u64().unwrap();
            (error["code"].as_str().unwrap().to_owned(), line)
        });
        let expected: &[(&str, u64)] = match &name[..] {
            "1_parser.rob" => &[("E0411", 8), ("E0408", 37), ("E0409", 57)],
            "2_pick.rob" => &[("E0410", 32), ("E0409", 38)],
            "3_iterator.rob" => &[("E0408", 9), ("E0408", 23), ("E0407", 49)],
            "4_cache.rob" => &[("E0408", 32)],
            "5_self_reference.rob" => &[("E0411", 7)],
            "6_update_elements.rob" => {
                &[("E0408", 23), ("E0312", 29), ("E0312", 34), ("E0407", 61)]
            }
            "7_shared_objects.rob" => &[
                ("E0412", 32),
                ("E0413", 77),
                ("E0413", 81),
                ("E0413", 84),
                ("E0413", 95),
                ("E0413", 101),
                ("E0413", 122),
            ],
            _ => &[],
        };
        let expected: Vec<_> = expected.iter().map(|(c, l)| (c.to_string(), *l)).collect();
        assert_eq!(errors.collect::<Vec<_>>(), expected, "{name}");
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
fn json_output() {
    let dir = crates().join("rob_parser/tests/malformed");
    for name in rob_files(&dir) {
        let output = rob(&dir, &["check", "--json", &name]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert_eq!(text(output.stderr), "");
        let json = text(output.stdout);
        let source = fs::read_to_string(dir.join(&name)).unwrap();
        for line in json.lines() {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["schema"], 1);
            assert_eq!(value["file"], name);
            let end = value["span"]["end"].as_u64().unwrap() as usize;
            assert!(source.is_char_boundary(end));
        }
        if name == "other_languages.rob" {
            insta::assert_snapshot!("json", json);
        }
    }
    let output = rob(
        &crates().join("../examples"),
        &["check", "--json", "12_json.rob"],
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(text(output.stdout), "");
}

#[test]
fn unknown_names_are_rejected() {
    let dir = crates().join("rob_resolve/tests");
    let output = rob(&dir, &["check", "unknown.rob"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(output.stderr).contains("error[E0201]: unknown name 'cuont'"));
}

#[test]
fn wrong_types_are_rejected() {
    let dir = crates().join("rob_types/tests");
    let output = rob(&dir, &["check", "wrong.rob"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(output.stderr).contains("error[E0301]: expected 'Int', found 'String'"));
}

#[test]
fn command_errors() {
    let dir = crates();
    for args in [
        &[][..],
        &["explain"],
        &["run", "-o", "a", "a.rob"],
        &["test", "--release"],
        &["other", "a.rob"],
        &["build", "-o"],
        &["check", "--json", "--json"],
        &["check", "a.rob", "b.rob"],
    ] {
        let output = rob(&dir, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(text(output.stderr).starts_with("Usage: rob new"));
    }
    let output = rob(&dir, &["check", "missing.rob"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(output.stderr).starts_with("error: cannot read missing.rob: "));

    let output = rob(&dir, &["--version"]);
    let version = concat!("rob ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), version);

    let output = rob(&dir, &["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(output.stdout).starts_with("Usage: rob new"));
}

#[test]
fn mir_command() {
    let dir = crates().join("../examples");
    let output = rob(&dir, &["mir", "01_hello_world.rob"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(text(output.stderr), "");
    assert!(text(output.stdout).starts_with("fun main(): Unit\n"));

    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mir");
    fs::create_dir_all(&folder).unwrap();
    let source = "\nfun f(a: List<Int>): Int { return a[0]; }";
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["mir", "a.rob"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        text(output.stderr),
        "a.rob:2: cannot compile a type that is not known yet\na.rob:2: cannot compile '[]' yet\n"
    );

    let dir = crates().join("../examples/memory");
    let output = rob(&dir, &["mir", "5_self_reference.rob"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(output.stderr).contains("E0411"));
}

/// The help has the real parameters of the function, so it can be copied.
#[test]
fn function_used_as_a_value() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let source = "fun up(text: String): String { return text.toUpperCase(); }
fun two(a: Int, move b: String): String { return b; }
fun same<T>(move value: T): T { return value; }
fun main(): Unit {
    a: (String) -> String = up;
    b: (Int, String) -> String = two;
    c: (String) -> Unit = println;
    d: (Int) -> Int = same;
}
";
    fs::write(dir.join("value.rob"), source).unwrap();
    let output = rob(dir, &["check", "value.rob"]);
    let errors = text(output.stdout) + &text(output.stderr);
    let lambdas = [
        "'(text: String) -> up(text)'",
        "'(a: Int, move b: String) -> two(a, move b)'",
        "'(text: String) -> println(text)'",
        "'(...) -> same(...)'",
    ];
    for lambda in lambdas {
        assert!(errors.contains(lambda), "{lambda}: {errors}");
    }
}
