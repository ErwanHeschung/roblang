//! The programs that the compiler written in Rob makes work.

use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::thread;

use super::COMPILER;

fn root() -> PathBuf {
    // Without `..`: Windows also reads these paths in the files that `gcc` gets.
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    crates.parent().unwrap().to_owned()
}

/// An empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("made")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Makes the program `a` of the folder from its file `a.rob`.
fn build(folder: &Path, mode: &str, libraries: &[&str]) -> Output {
    let mut command = Command::new(&*COMPILER);
    command.current_dir(folder).args(["build", mode]);
    command.arg(format!("a{EXE_SUFFIX}"));
    command.arg(root().join("crates/rob_codegen/runtime"));
    command.args(libraries);
    let std = root().join("std");
    command.args(rob_std::files().iter().map(|file| std.join(file.name)));
    command.args(["--", "a.rob"]).output().unwrap()
}

/// What a program writes, as `build.rs` keeps it.
fn run(name: &str, mode: &str, source: &str) -> String {
    let folder = folder(&format!("{mode}_{name}"));
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = build(&folder, mode, &[]);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{mode} {name}: {errors}");
    assert_eq!(errors, "", "{mode} {name}");
    let input = folder.join("input.txt");
    fs::write(&input, b"Ada\r\nb\xFFb\n\nend").unwrap();
    let mut command = Command::new(folder.join(format!("a{EXE_SUFFIX}")));
    command.current_dir(&folder);
    // No test reaches the network.
    command.env("http_proxy", "http://127.0.0.1:1");
    command.env("https_proxy", "http://127.0.0.1:1");
    let output = command.stdin(File::open(&input).unwrap()).output().unwrap();
    let mut text = String::from_utf8(output.stdout).unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    if !errors.is_empty() {
        write!(text, "--- errors\n{errors}").unwrap();
    }
    let code = output.status.code();
    writeln!(text, "--- code {}", code.unwrap_or(-1)).unwrap();
    text.replace("\r\n", "\n")
}

/// The programs of `tests/run`, and the examples, with the results of the compiler written in Rust.
#[test]
fn programs() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut programs = Vec::new();
    for folder in [tests.join("run"), root().join("examples")] {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let result = tests.join(format!("snapshots/build__{name}.snap"));
            // The two that have none are below.
            if path.extension().is_some_and(|end| end == "rob") && result.is_file() {
                let source = fs::read_to_string(&path).unwrap();
                let result = fs::read_to_string(&result).unwrap().replace("\r\n", "\n");
                // The head of the file is between two lines `---`.
                let result = result.splitn(3, "---\n").nth(2).unwrap().to_owned();
                programs.push((name, source, result));
            }
        }
    }
    assert!(programs.len() > 100);
    programs.sort();
    // One mode for each, because the runtime is compiled every time. `mir/llvm.rs` compares the code of
    // both modes.
    let mode = |(i, program): (usize, _)| {
        let (name, _, _): &(String, String, String) = program;
        // In release, it does not stop at a result that is too large.
        let is_debug = i % 2 == 0 || name == "numbers";
        (if is_debug { "debug" } else { "release" }, program)
    };
    let work: Vec<_> = programs.iter().enumerate().map(mode).collect();
    let next = AtomicUsize::new(0);
    let count = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    LazyLock::force(&COMPILER);
    let wrong = thread::scope(|scope| {
        let work = || {
            let mut wrong = Vec::new();
            while let Some((mode, program)) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (name, source, expected) = program;
                let mut result = run(name, mode, source);
                if cfg!(windows) {
                    // Windows already refuses to open a folder.
                    result = result.replace("cannot open '.': Is", "cannot read '.': Is");
                }
                if result.trim_end() != expected.trim_end() {
                    wrong.push(format!("{mode} {name}:\n{result}\nexpected:\n{expected}"));
                }
            }
            wrong
        };
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        let results = threads.into_iter().map(|thread| thread.join().unwrap());
        results.flatten().collect::<Vec<_>>()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// These programs need more from the system.
#[test]
fn network() {
    let example = include_str!("../../../../examples/20_async_fetch.rob");
    for mode in ["debug", "release"] {
        let result = run("web", mode, example);
        assert!(result.contains("failed to fetch https://"), "{result}");
    }
    let folder = folder("server");
    let example = include_str!("../../../../examples/21_http_server.rob");
    fs::write(folder.join("a.rob"), example).unwrap();
    let output = build(&folder, "debug", &[]);
    assert!(output.status.success(), "{output:?}");
}

/// What is wrong is said in the words of Rob, and no program is made.
#[test]
fn problems() {
    let native =
        "private native fun nothing(): Int;\nfun main(): Unit { println(\"${nothing()}\"); }";
    let cases: [(&str, &[&str], &str); 3] = [
        (
            native,
            &[],
            "no C library has the 'native' function 'nothing': add its library to 'rob.toml', with \
             'libraries = [\"...\"]' in '[native]'",
        ),
        (
            native,
            &["-lnot_there"],
            "the C library 'not_there' of 'rob.toml' is not installed, or not for developers",
        ),
        (
            "fun main(): Unit { x: Int = \"\"; }",
            &[],
            "the program has errors: 'rob check' shows them",
        ),
    ];
    let folder = folder("problems");
    for (source, libraries, message) in cases {
        fs::write(folder.join("a.rob"), source).unwrap();
        let output = build(&folder, "debug", libraries);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert_eq!(errors.trim_end(), message);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }
}
