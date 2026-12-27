//! `rob new`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn empty_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("new")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn rob(folder: &Path, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command.current_dir(folder).args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

#[test]
fn a_new_project_runs() {
    let folder = empty_folder("runs");
    let (code, out, errors) = rob(&folder, &["new", "hello"]);
    let expected = "created 'hello'. To run it: cd hello && rob run\n";
    assert_eq!((code, &out[..], &errors[..]), (0, expected, ""));

    let project = folder.join("hello");
    let ok = |text: &str| (0, text.to_owned(), String::new());
    assert_eq!(rob(&project, &["run"]), ok("Hello, world!\n"));
    assert_eq!(rob(&project, &["fmt", "--check"]), ok(""));
    let tests = "test \"greeting\" ... ok\n\n1 passed, 0 failed\n";
    assert_eq!(rob(&project, &["test"]), ok(tests));
    let program = format!("target/debug/hello{}", std::env::consts::EXE_SUFFIX);
    assert!(project.join(program).is_file());
    let agents = fs::read_to_string(project.join("AGENTS.md")).unwrap();
    assert!(agents.contains("`rob guide`"), "{agents}");
}

#[test]
fn the_folder_can_be_in_another_one() {
    let folder = empty_folder("deep");
    assert_eq!(rob(&folder, &["new", "a/b-1/"]).0, 0);
    let manifest = fs::read_to_string(folder.join("a/b-1/rob.toml")).unwrap();
    assert_eq!(manifest, "name = \"b-1\"\nversion = \"0.1.0\"\n");
}

#[test]
fn nothing_is_replaced() {
    let folder = empty_folder("exists");
    fs::create_dir(folder.join("hello")).unwrap();
    let (code, out, errors) = rob(&folder, &["new", "hello"]);
    assert_eq!((code, &out[..]), (2, ""));
    assert!(
        errors.starts_with("error: 'hello' already exists"),
        "{errors}"
    );
    assert_eq!(fs::read_dir(folder.join("hello")).unwrap().count(), 0);
}

#[test]
fn wrong_names() {
    let folder = empty_folder("names");
    for name in ["été", "a b", "_a", "..", "x/a.b"] {
        let (code, out, errors) = rob(&folder, &["new", name]);
        assert_eq!((code, &out[..]), (2, ""), "{name}");
        assert!(errors.contains("name"), "{errors}");
    }
    for args in [&["new"][..], &["new", "a", "b"], &["new", "--x"]] {
        assert_eq!(rob(&folder, args).0, 2);
    }
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
}
