//! `rob fmt`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const UGLY: &str = "fun main( ):Unit{println( \"a\" ) ;}";
const NICE: &str = "fun main(): Unit { println(\"a\"); }\n";

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("format")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(folder.join("src/app")).unwrap();
    fs::write(folder.join("rob.toml"), "name = \"style\"\n").unwrap();
    for (path, source) in files {
        fs::write(folder.join(path), source).unwrap();
    }
    folder
}

fn rob(folder: &Path, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command.current_dir(folder).args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

fn read(folder: &Path, path: &str) -> String {
    fs::read_to_string(folder.join(path)).unwrap()
}

#[test]
fn all_the_files_of_a_project() {
    let app = ("src/app/user.rob", "package app;\nclass User { }\n");
    let nice = ("src/other.rob", NICE);
    let folder = project("project", &[("src/main.rob", UGLY), app, nice]);
    let changed = "src/main.rob\nsrc/app/user.rob\n".to_owned();

    let check = rob(&folder, &["fmt", "--check"]);
    assert_eq!(check, (1, changed.clone(), String::new()));
    assert_eq!(read(&folder, "src/main.rob"), UGLY);

    assert_eq!(rob(&folder, &["fmt"]), (0, changed, String::new()));
    assert_eq!(read(&folder, "src/main.rob"), NICE);
    let app = read(&folder, "src/app/user.rob");
    assert_eq!(app, "package app;\n\nclass User {}\n");

    let nothing = (0, String::new(), String::new());
    assert_eq!(rob(&folder, &["fmt"]), nothing);
    assert_eq!(rob(&folder, &["fmt", "--check"]), nothing);
}

#[test]
fn an_error_in_one_file() {
    let wrong = ("src/other.rob", "fun f( { }\n");
    let folder = project("error", &[("src/main.rob", UGLY), wrong]);
    let (code, out, errors) = rob(&folder, &["fmt"]);
    assert_eq!((code, &out[..]), (1, ""));
    assert!(
        errors.starts_with("src/other.rob:1:8: error[E0101]"),
        "{errors}"
    );
    assert_eq!(read(&folder, "src/main.rob"), UGLY);
}

/// A file alone can have a wrong type or package: the style is not about them.
#[test]
fn one_file() {
    let source = ("src/app/a.rob", "package b;fun f():Int{return \"\";}");
    let folder = project("file", &[source]);
    let (code, _, errors) = rob(&folder, &["fmt", "src/app/a.rob"]);
    assert_eq!((code, &errors[..]), (0, ""));
    let new = read(&folder, "src/app/a.rob");
    assert_eq!(new, "package b;\n\nfun f(): Int { return \"\"; }\n");
}
