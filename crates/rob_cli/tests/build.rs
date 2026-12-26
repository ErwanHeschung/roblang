//! Builds programs with the real `rob` binary, and runs them.

use std::env;
use std::fmt::Write;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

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

/// Builds a program that also stops at a memory error, or at the end if it did not free all its
/// memory. Gives what it writes.
fn run(name: &str, source: &str) -> String {
    let folder = folder(&format!("run_{name}"));
    fs::write(folder.join("a.rob"), source).unwrap();
    // `rob` finds this script instead of the real linker.
    let linker = folder.join("cc");
    let path = env::var("PATH").unwrap();
    let script = format!(
        "#!/bin/sh\nPATH='{path}' exec cc -fsanitize=address,undefined -Wall -Werror \"$@\"\n"
    );
    fs::write(&linker, script).unwrap();
    fs::set_permissions(&linker, fs::Permissions::from_mode(0o755)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    command.current_dir(&folder).args(["build", "a.rob"]);
    let path = format!("{}:{path}", folder.display());
    let output = command.env("PATH", path).output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {errors}");

    // What the user types. It is not UTF-8 text.
    let input = folder.join("input.txt");
    fs::write(&input, b"Ada\r\nb\xFFb\n\nend").unwrap();
    let mut command = Command::new(folder.join("a"));
    // What is freed gets other values, so that a program that still reads it gives a wrong result.
    let fill = "max_free_fill_size=1000000:free_fill_byte=221";
    command
        .env("ASAN_OPTIONS", fill)
        .current_dir(&folder)
        .stdin(File::open(&input).unwrap());
    let output = command.output().unwrap();
    let mut text = String::from_utf8(output.stdout).unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    if !errors.is_empty() {
        write!(text, "--- errors\n{errors}").unwrap();
    }
    writeln!(text, "--- code {}", output.status.code().unwrap()).unwrap();
    text
}

/// The programs of `tests/run`, and the examples.
#[test]
fn programs() {
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths = Vec::new();
    for folder in ["tests/run", "../../examples"] {
        let files = fs::read_dir(crates.join(folder)).unwrap();
        paths.extend(files.map(|file| file.unwrap().path()));
    }
    // `async` does not compile yet.
    let is_program = |path: &PathBuf| path.extension().is_some_and(|end| end == "rob");
    paths.retain(|path| is_program(path) && !path.ends_with("20_async_fetch.rob"));
    paths.sort();
    let name = |path: &PathBuf| path.file_stem().unwrap().to_string_lossy().into_owned();

    // Several programs at the same time.
    let next = AtomicUsize::new(0);
    let work = || {
        let mut results = Vec::new();
        while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
            let source = fs::read_to_string(path).unwrap();
            results.push((path, run(&name(path), &source)));
        }
        results
    };
    let count = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let results = thread::scope(|scope| {
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        let results = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap());
        results.collect::<Vec<_>>()
    });
    assert_eq!(results.len(), paths.len());
    for (path, result) in results {
        insta::assert_snapshot!(name(path), result);
    }
}

/// Calculates with values that are only known when the program runs.
fn calculate(ty: &str, op: &str, a: &str, b: &str) -> String {
    let source = format!(
        "fun f(a: {ty}, b: {ty}): {ty} {{ return a {op} b; }}
         fun main(): Unit {{ println(\"${{f({a}, {b})}}\"); }}"
    );
    run("calculate", &source)
}

#[test]
fn results_that_do_not_fit() {
    for (ty, op, a, b) in [
        ("Byte", "+", "127", "1"),
        ("Short", "-", "-32768", "1"),
        ("Int", "*", "65536", "32768"),
        ("Long", "/", "-9223372036854775808", "-1"),
    ] {
        let expected = "--- errors\npanic in 'f': the result is too large\n--- code 101\n";
        assert_eq!(calculate(ty, op, a, b), expected, "{a} {op} {b}");
    }
    for op in ["/", "%"] {
        let expected = "--- errors\npanic in 'f': division by zero\n--- code 101\n";
        assert_eq!(calculate("Int", op, "1", "0"), expected);
    }
    // This one fits, but the processor refuses it.
    assert_eq!(
        calculate("Int", "%", "-2147483648", "-1"),
        "0\n--- code 0\n"
    );
}

/// Builds a program made for speed, and gives what it writes.
fn run_release(name: &str, source: &str) -> String {
    let folder = folder(&format!("release_{name}"));
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "--release", "-o", "fast", "a.rob"]);
    assert!(output.status.success(), "{name}: {output:?}");
    let output = Command::new(folder.join("fast")).output().unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    format!("{}{errors}", String::from_utf8(output.stdout).unwrap())
}

#[test]
fn release() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/run");
    for name in [
        "values",
        "objects",
        "shared",
        "lambdas_kept",
        "dispatch",
        "append",
        "fast",
        "filled",
        "handles",
        "walks",
        "bits",
        "arrays",
        "yields",
        "yields_exits",
        "yields_interfaces",
        "yields_trees",
        "yields_changes",
        "weak",
        "texts_fast",
        "targets",
        "threads",
        "threads_java",
    ] {
        let source = fs::read_to_string(folder.join(format!("{name}.rob"))).unwrap();
        let fast = run_release(name, &source);
        let slow = run(&format!("{name}_twin"), &source);
        assert_eq!(format!("{fast}--- code 0\n"), slow, "{name}");
    }
    // A result that does not fit wraps, but a division by zero still stops the program.
    let source =
        "fun f(a: Int, b: Int) { println(\"${a + b} ${a * b} ${-a} ${a / -b} ${a % -b}\"); }
        fun g(a: Int, b: Int) { println(\"${a / b}\"); }
        fun main() { f(-2147483648, 1); f(2147483647, 1); g(1, 0); }";
    let expected = "-2147483647 -2147483648 -2147483648 -2147483648 0
-2147483648 2147483647 -2147483647 -2147483647 0
panic in 'g': division by zero
";
    assert_eq!(run_release("numbers", source), expected);
}

/// Follows a program in a debugger.
#[test]
fn debugger() {
    let source = include_str!("debug/steps.rob");
    let folder = folder("debugger");
    fs::write(folder.join("a.rob"), source).unwrap();
    let output = rob(&folder, &["build", "a.rob"]);
    assert!(output.status.success(), "{output:?}");
    let line = |text: &str| {
        let found = source.lines().position(|line| line.contains(text));
        format!("break a.rob:{}", found.unwrap() + 1)
    };
    let first = [
        "set debuginfod enabled off".to_owned(),
        "set width 0".to_owned(),
        line("mut counter:"),
        "run".to_owned(),
    ];
    let steps = std::iter::repeat_n("next".to_owned(), 12);
    let rest = [
        "info locals counter".to_owned(),
        "info locals event".to_owned(),
        "info locals maybe".to_owned(),
        line("y: Int = x * counter"),
        line("total += double"),
        "continue".to_owned(),
        "backtrace 2".to_owned(),
        "print x".to_owned(),
        "print counter.count".to_owned(),
        "continue".to_owned(),
        "info locals".to_owned(),
        "info args".to_owned(),
        "break Counter.add".to_owned(),
        "break largest".to_owned(),
        "continue".to_owned(),
        "finish".to_owned(),
        "ptype counter".to_owned(),
        "delete".to_owned(),
        line("println(\"${half}"),
        "continue".to_owned(),
        "info locals".to_owned(),
        "print counter.count".to_owned(),
        "backtrace 3".to_owned(),
        "kill".to_owned(),
    ];
    let mut command = Command::new("gdb");
    command.args(["-nx", "-q", "-batch"]).current_dir(&folder);
    for line in first.into_iter().chain(steps).chain(rest) {
        command.args(["-ex", &line]);
    }
    let output = command.arg("./a").output().expect("this test needs 'gdb'");
    let text = String::from_utf8(output.stdout).unwrap();
    // The addresses and the number of the process change, and the thread library is not everywhere.
    let mut lines = Vec::new();
    let changes = |line: &&str| line.contains("thread") || line.contains("(process ");
    for line in text.lines().filter(|line| !changes(line)) {
        let words = line.split(' ').map(|word| match word.starts_with("0x") {
            true => "0x..",
            false => word,
        });
        lines.push(words.collect::<Vec<_>>().join(" "));
    }
    insta::assert_snapshot!(lines.join("\n"));
}

/// Rob and Rust agree on every character.
#[test]
fn characters() {
    let source = "fun show(n: Int) {
            c: Char = n.toChar(); text: String = c.toString();
            low: String = text.toLowerCase(); up: String = text.toUpperCase();
            if (low != text || up != text) {
                println(\"${n} ${low} ${up} ${c.toLowerCase()} ${c.toUpperCase()}\");
            }
            if (c.isLetter() != (n - 1).max(0).min(55295).toChar().isLetter() && n < 55296) {
                println(\"${n} ${c.isLetter()}\");
            }
            if (c.isWhitespace()) { println(\"${n} [${\"${text}.${text}\".trim()}]\"); }
        }
        fun main() {
            for (n: Int in 0..55296) { show(n); }
            for (n: Int in 57344..1114112) { show(n); }
        }";
    let mut expected = String::new();
    let only = |c: char, all: String| match all.chars().count() {
        1 => all,
        _ => c.to_string(),
    };
    for c in '\0'..=char::MAX {
        let n = u32::from(c);
        let low = c.to_lowercase().to_string();
        let up = c.to_uppercase().to_string();
        if low != c.to_string() || up != c.to_string() {
            let (a, b) = (only(c, low.clone()), only(c, up.clone()));
            writeln!(expected, "{n} {low} {up} {a} {b}").unwrap();
        }
        let before = char::from_u32(n.saturating_sub(1).min(55295)).unwrap();
        if c.is_alphabetic() != before.is_alphabetic() && n < 55296 {
            writeln!(expected, "{n} {}", c.is_alphabetic()).unwrap();
        }
        if c.is_whitespace() {
            writeln!(expected, "{n} [.]").unwrap();
        }
    }
    // Not `assert_eq`, which would write a megabyte.
    let found = run_release("characters", source);
    let differs = found.lines().zip(expected.lines()).find(|(a, b)| a != b);
    assert_eq!(differs, None);
    assert_eq!(found.len(), expected.len());
}

#[test]
fn methods_that_stop_the_program() {
    for (code, message) in [
        ("\"abc\".substring(2, 1)", "this part is not in the text"),
        ("\"abc\".substring(0, 4)", "this part is not in the text"),
        ("\"abc\".substring(-1, 2)", "this part is not in the text"),
        ("\"12a\".toInt()", "this text is not an 'Int'"),
        (
            "\"a\".repeat(-1)",
            "'repeat' needs a number that is not negative",
        ),
        (
            "1.5.format(-1)",
            "'format' needs a number that is not negative",
        ),
        ("small.abs()", "the result is too large"),
        ("xs.get(3)", "there is no element 3 in a list of 3 elements"),
        (
            "xs.get(-1)",
            "there is no element -1 in a list of 3 elements",
        ),
        (
            "xs.set(3, 1)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "xs.swap(0, 3)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "xs.insert(4, 1)",
            "there is no element 4 in a list of 3 elements",
        ),
        (
            "xs.removeAt(3)",
            "there is no element 3 in a list of 3 elements",
        ),
        (
            "one.removeLast()",
            "there is no element 0 in a list of 0 elements",
        ),
        ("one.drop(-1)", "'drop' needs a number that is not negative"),
        (
            "List.filled(small, 1).size()",
            "a list needs a size that is not negative",
        ),
        ("xs.sum()", "the result is too large"),
    ] {
        let source = format!(
            "fun main() {{ small: Int = -2147483648; mut xs: List<Int> = List.of(1, 2147483647, 3);
                mut one: List<Int> = List.of(1); one.clear(); println(\"${{{code}}}\"); }}"
        );
        let expected = format!("--- errors\npanic in 'main': {message}\n--- code 101\n");
        assert_eq!(run("stops", &source), expected, "{code}");
    }
}

#[test]
fn threads_that_stop_the_program() {
    // The other threads do not end, and the message is written once.
    let source = "class Wait { never: Mutex<Bool> = Mutex(false); }
        fun fail(n: Int): Int { return 1 / n; }
        fun main() {
            wait: shared Wait = shared Wait();
            mut tasks: List<Task<Int>> = List.empty();
            for (i: Int in 0..4) {
                tasks.add(spawn(move () -> { wait.never.getMutWhen((b: Bool) -> b); 1 }));
            }
            for (i: Int in 0..4) { tasks.add(spawn(move () -> fail(0))); }
            println(\"${tasks.removeAt(0).join()}\");
        }";
    let output = run_release("stopped_threads", source);
    assert_eq!(output, "panic in 'fail': division by zero\n");
    // Nobody else can change the content.
    let source = "fun main() {
            list: Mutex<List<Int>> = Mutex(List.empty());
            println(\"${list.waitFor(5, (l: List<Int>) -> l.size() > 0)}\");
            list.getMutWhen((l: List<Int>) -> l.size() > 0).clear();
        }";
    let expected = "false\n--- errors\npanic: this 'getMutWhen' waits without end: \
        no other thread can change the content\n--- code 101\n";
    assert_eq!(run("endless", source), expected);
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
        "missing_parts",
        "fun main(): Unit { a: Http? = None; }
         fun other(): Int { a: List<Http> = List.empty(); return 1; }",
        2,
        "a.rob: cannot compile the type 'Http' yet, in 'main'\n\
         a.rob: cannot compile the type 'Http' yet, in 'other'\n",
    );
}
