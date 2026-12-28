//! `rob run`, `rob test` and `rob explain`, on a project and on a file.

use std::env::consts::EXE_SUFFIX;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use rob_diagnostics::Code;

/// These two bytes are not UTF-8.
#[cfg(unix)]
fn not_utf8() -> (OsString, OsString) {
    let text = |bytes| OsStr::from_bytes(bytes).to_owned();
    (text(b"x\xFFy"), text(b"\xFF"))
}

/// The texts of Windows have 16 bits for each character: the half of one means nothing.
#[cfg(windows)]
fn not_utf8() -> (OsString, OsString) {
    let half = 0xD800;
    let text = |units: &[u16]| OsString::from_wide(units);
    (text(&[b'x'.into(), half, b'y'.into()]), text(&[half]))
}

fn rob(folder: &Path, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command.current_dir(folder).args(args).output().unwrap();
    let Output {
        status,
        stdout,
        stderr,
    } = output;
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (status.code().unwrap(), text(stdout), text(stderr))
}

/// A new project, with a folder inside its sources.
fn project(name: &str, manifest: &str, source: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("project")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(folder.join("src/inside")).unwrap();
    fs::write(folder.join("rob.toml"), manifest).unwrap();
    fs::write(folder.join("src/main.rob"), source).unwrap();
    folder
}

const HELLO: &str = "name = \"hello\"\nversion = \"0.1.0\"\n";

#[test]
fn commands_of_a_project() {
    let source =
        "fun main(): Int { println(\"hello\"); return 7; }\ntest \"one\" { assert(1 == 1); }";
    let folder = project("commands", HELLO, source);
    let hello = (7, "hello\n".to_owned(), String::new());
    assert_eq!(rob(&folder, &["run"]), hello);
    assert_eq!(rob(&folder.join("src/inside"), &["run"]), hello);
    assert!(!folder.join("target/release").exists());
    assert_eq!(rob(&folder, &["run", "--release"]), hello);
    assert!(folder
        .join(format!("target/release/hello{EXE_SUFFIX}"))
        .is_file());

    fs::remove_file(folder.join(format!("target/debug/hello{EXE_SUFFIX}"))).unwrap();
    assert_eq!(rob(&folder, &["build"]), (0, String::new(), String::new()));
    let program = Command::new(folder.join(format!("target/debug/hello{EXE_SUFFIX}"))).output();
    assert_eq!(program.unwrap().status.code(), Some(7));

    let (code, text, _) = rob(&folder, &["test"]);
    assert_eq!(
        (code, &text[..]),
        (0, "test \"one\" ... ok\n\n1 passed, 0 failed\n")
    );
    let (code, text, _) = rob(&folder, &["check"]);
    assert_eq!((code, &text[..]), (0, "src/main.rob: no errors found\n"));
    let (code, text, _) = rob(&folder, &["mir"]);
    assert_eq!((code, text.contains("main")), (0, true));
}

#[test]
fn run_a_file() {
    let source = "fun main(): Unit { println(\"${readLine()}\"); panic(\"stop\"); }";
    let folder = project("file", HELLO, source);
    let result = rob(&folder, &["run", "src/main.rob"]);
    assert_eq!(result.0, 101);
    assert_eq!(result.2, "panic in 'main': stop\n");
    assert!(!folder.join("target").exists());

    fs::write(folder.join("src/main.rob"), "fun main(): Unit { x; }").unwrap();
    let (code, text, errors) = rob(&folder, &["run", "src/main.rob"]);
    assert_eq!((code, &text[..]), (1, ""));
    assert!(errors.contains("error[E0201]"), "{errors}");
}

#[test]
fn tests_that_fail() {
    // There is no `main`, and each test starts again with the first value of `count`.
    let source = r#"class Counter { static mut count: Int = 0; }
fun next(): Int { Counter.count += 1; return Counter.count; }
test "first" { assert(next() == 1); }
test "second" { assert(next() == 1); }
test "two  lines" {
    println("before");
    assert(next()
        == 5);
}
test "said" { assert(false, "wrong ${next()}"); }
test "stops" { panic("end"); }
test "last" { test: Int = 2; assert(test == 2); }
"#;
    let folder = project("fail", HELLO, source);
    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (1, ""));
    let expected = r#"test "first" ... ok
test "second" ... ok
test "two lines" ... FAILED
    before
    panic in 'test "two lines"': 'next() == 5' is false, on line 7
test "said" ... FAILED
    panic in 'test "said"': wrong 1
test "stops" ... FAILED
    panic in 'test "stops"': end
test "last" ... ok

3 passed, 3 failed
"#;
    assert_eq!(text, expected);
}

/// An error that nobody catches makes the test fail.
#[test]
fn a_test_can_throw() {
    let source = r#"class Bad : Error { n: Int; Bad(n: Int) { this.n = n; } override fun message(): String { return "bad ${n}"; } }
fun check(n: Int): Int throws Bad { if (n > 1) { throw Bad(n); } return n; }
fun wide(n: Int): Int throws Error { return try check(n); }
async fun late(n: Int): Int throws Bad { return try check(n); }
test "loop" {
    kept: String = "a".toUpperCase();
    for (n: Int in 0..3) { println("${kept} ${try check(n)}"); }
}
test "right" { assert(try wide(1) == 1); }
test "interface" { println("${try wide(5)}"); }
test "throw" { throw Bad(9); }
test "finally" { try { println("${try check(7)}"); } finally { println("end"); } }
test "wait" { println("${try await late(3)}"); }
test "file" { file: File = try File.open("/nothing/a.txt"); }
"#;
    let folder = project("throw", HELLO, source);
    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (1, ""));
    let expected = r#"test "loop" ... FAILED
    A 0
    A 1
    panic in 'test "loop"': bad 2
test "right" ... ok
test "interface" ... FAILED
    panic in 'test "interface"': bad 5
test "throw" ... FAILED
    panic in 'test "throw"': bad 9
test "finally" ... FAILED
    end
    panic in 'test "finally"': bad 7
test "wait" ... FAILED
    panic in 'test "wait"': bad 3
test "file" ... FAILED
    panic in 'test "file"': cannot open '/nothing/a.txt': No such file or directory

1 passed, 6 failed
"#;
    assert_eq!(text, expected);
}

#[test]
fn many_tests_keep_their_order() {
    let tests = (0..60).map(|n| format!("test \"{n}\" {{ assert({n} != 41); }}\n"));
    let folder = project("order", HELLO, &tests.collect::<String>());
    let (code, text, _) = rob(&folder, &["test"]);
    assert_eq!(code, 1);
    let results = text.lines().filter(|line| line.starts_with("test"));
    let expected = (0..60).map(|n| {
        let result = if n == 41 { "FAILED" } else { "ok" };
        format!("test \"{n}\" ... {result}")
    });
    assert!(results.eq(expected), "{text}");
    assert!(text.ends_with("59 passed, 1 failed\n"), "{text}");
}

#[test]
fn a_test_can_wait() {
    let source = "async fun size(text: String): Int { return text.length(); }
        test \"waits\" { assert((await size(\"a\")) == 1); assert(spawn(() -> size(\"b\")).join() == 1); }";
    let folder = project("wait", HELLO, source);
    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (0, ""), "{text}");
}

#[test]
fn refused_tests() {
    let check = |source: &str, message: &str| {
        let folder = project("refused", HELLO, source);
        let (code, _, errors) = rob(&folder, &["test"]);
        assert_eq!(code, 1);
        assert!(errors.contains(message), "{errors}");
    };
    check(
        "test \"a\" { }\ntest \"a\" { }",
        "line 1 has the same name; give another one to this test",
    );
    check("test \"a ${1}\" { }", "expected a name without '${...}'");
    check("test \"\" { }", "expected the name of the test");
    check("test \"  \" { }", "expected the name of the test");
    check("private test \"a\" { }", "error[E0101]");
    check("test \"a\" { return 1; }", "expected 'Unit'");

    let folder = project("no_tests", HELLO, "fun main(): Unit { }");
    let (code, text, _) = rob(&folder, &["test"]);
    assert_eq!(code, 0);
    assert!(text.ends_with("main.rob: no tests found\n"), "{text}");
}

#[test]
fn refused_projects() {
    let check = |manifest: &str, message: &str| {
        let folder = project("manifest", manifest, "fun main(): Unit { }");
        let (code, text, errors) = rob(&folder, &["run"]);
        assert_eq!((code, &text[..]), (2, ""), "{manifest}");
        assert!(errors.starts_with("error: rob.toml is not valid\n"));
        assert!(errors.contains(message), "{errors}");
    };
    check("name = \"../other\"", "the name '../other' can only have");
    check("name = \"\"", "the name '' can only have");
    check("name = \"-a\"", "must start with a letter or a digit");
    check("nam = \"a\"", "unknown field `nam`");
    check("version = \"1\"", "missing field `name`");
    let library = |name| format!("name = \"a\"\n[native]\nlibraries = [\"{name}\"]");
    for name in ["", "-static", "a b", "../a", "a,-z"] {
        let message = format!("'{name}' is not the name of a library");
        check(&library(name), &message);
    }

    // No folder above this one is a project.
    let folder = std::env::temp_dir();
    let (code, _, errors) = rob(&folder, &["run"]);
    assert_eq!(code, 2);
    assert!(errors.contains("there is no 'rob.toml' here"), "{errors}");
}

/// The two programs of each section of `docs/errors.md` are checked by the real command.
#[test]
fn explained_errors() {
    let folder = project("explain", HELLO, "");
    for code in Code::ALL {
        let name = code.as_str();
        let (exit, text, _) = rob(&folder, &["explain", name]);
        assert_eq!(exit, 0, "{name}");
        let title = format!("{name}: {}\n\n", code.title());
        assert!(text.starts_with(&title), "{text}");
        assert_eq!(rob(&folder, &["explain", &name.to_lowercase()]).1, text);

        let (_, programs) = text.split_once("\nRefused:\n").unwrap();
        let (refused, accepted) = programs.split_once("\nAccepted:\n").unwrap();
        let check = |source: &str| {
            fs::write(folder.join("a.rob"), source).unwrap();
            rob(&folder, &["check", "--json", "a.rob"]).1
        };
        assert_eq!(check(accepted), "", "{name}");
        // These two need hundreds of levels.
        if !matches!(code, Code::InterpolationTooDeep | Code::TooDeep) {
            let errors = check(refused);
            assert!(!errors.is_empty(), "{name}");
            for error in errors.lines() {
                let error: serde_json::Value = serde_json::from_str(error).unwrap();
                assert_eq!(error["code"], name, "{error}");
            }
        }
    }
    let (exit, _, errors) = rob(&folder, &["explain", "E9999"]);
    assert_eq!(
        (exit, &errors[..]),
        (2, "error: no error has the code 'E9999'\n")
    );
}

/// `mut` does not exist in a pattern, so it is not the advice.
#[test]
fn name_of_a_pattern_that_changes() {
    let source = "fun f(a: Int?): Unit { match (a) { Some(n) -> { n += 1; }, None -> { } }; }";
    let folder = project("pattern", HELLO, source);
    let (_, text, _) = rob(&folder, &["check", "--json"]);
    let error: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(error["code"], "E0312");
    assert_eq!(error["fixes"], serde_json::json!([]));
    let help = "a pattern only names a value: put it in a 'mut' variable first";
    assert_eq!(error["help"], help);
}

/// A copy of a folder, without what a program writes there.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        if path.is_file() {
            fs::copy(&path, to.join(name)).unwrap();
        } else if name != "target" {
            copy(&path, &to.join(name));
        }
    }
}

/// What follows `--` is for the program, with its environment. A test has no arguments.
#[test]
fn arguments() {
    let source = r#"
args: List<String> = System.arguments();

fun main(): Unit {
    println("${args} ${args.size()}");
    for (name: String in List.of("ROB_A", "ROB_EMPTY", "ROB_NOT", "", "ROB_A=1", "ROB_A\u{0}")) {
        println(System.env(name) ?: "None");
    }
}

test "none" { assert(System.arguments().isEmpty()); }
"#;
    let folder = project("arguments", "name = \"args\"\n", source);
    let run = |args: &[&OsStr]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        let command = command.current_dir(&folder).arg("run").args(args);
        command.env("ROB_A", not_utf8().0).env("ROB_EMPTY", "");
        let output = command.output().unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    let variables = "x\u{FFFD}y\n\nNone\nNone\nNone\nNone\n";
    let wrong = not_utf8().1;
    let args = ["--", "a", "--release", "b c", "--", "", "\u{e9}"].map(OsStr::new);
    let result = run(&[&args[..], &[&wrong]].concat());
    let expected = format!("[a, --release, b c, --, , \u{e9}, \u{FFFD}] 7\n{variables}");
    assert_eq!(result, (Some(0), expected));
    assert_eq!(run(&[]), (Some(0), format!("[] 0\n{variables}")));
    // Without `--`, this is the name of a file.
    let result = run(&["src/main.rob", "a"].map(OsStr::new));
    assert_eq!(result, (Some(2), String::new()));
    assert_eq!(rob(&folder, &["test"]).0, 0);
}

/// A C library, and a program that uses all the types that both languages have.
fn c_library(folder: &Path, name: &str, code: &str) {
    fs::write(folder.join("code.c"), code).unwrap();
    let mut compiler = Command::new(if cfg!(windows) { "gcc" } else { "cc" });
    compiler.args(["-O2", "-c", "code.c"]).current_dir(folder);
    assert!(compiler.status().unwrap().success());
    let mut archive = Command::new("ar");
    archive.args(["rcs", &format!("lib{name}.a"), "code.o"]);
    assert!(archive.current_dir(folder).status().unwrap().success());
}

/// C calls lambdas of Rob.
#[test]
fn native_lambdas() {
    let source = r#"
data class Problem(message: String) : Error;
private native fun mix(f: (Byte, Short, Int, Long, Float, Double, Bool) -> Double): Double;
private native fun small(a: (Byte) -> Byte, b: (Short) -> Short, c: (Bool) -> Bool): Int;
private native fun texts(f: (String?, Pointer?) -> Unit): Unit;
private native fun address(f: (Pointer?) -> Pointer?): Pointer?;
private native fun each(count: Int, f: ((Int) -> Int)?): Int;
private native fun late(): Int;
private native fun again(f: () -> Unit): Unit;
private native fun in_thread(f: () -> Unit): Unit;

fun twice(f: (Int) -> Int): Int { return each(2, f) + each(1, f); }

fun find(wanted: Int): Int throws Problem {
    mut found: Problem? = None;
    total: Int = each(10, (x: Int) -> {
        if (x == wanted) {
            found = Problem("found ${x}");
            return -1; // stops C
        }
        return x;
    });
    if (found != None) { throw found; }
    return total;
}

fun main(): Unit {
    mode: String = System.arguments().get(0).clone();
    if (mode == "late") {
        println("${each(1, (x: Int) -> x)}");
        late();
    }
    if (mode == "again") { again(() -> println("once")); }
    if (mode == "thread") { in_thread(() -> println("never")); }
    nothing: List<Int> = List.empty();
    if (mode == "panic") { each(1, (x: Int) -> nothing.get(x + 5)); }

    println("${mix((a: Byte, b: Short, c: Int, d: Long, e: Float, f: Double, g: Bool) -> {
        println("${a} ${b} ${c} ${d} ${e} ${f} ${g}");
        return f * 2.0;
    })}");
    println("${small((x: Byte) -> x - 1, (x: Short) -> x - 1, (x: Bool) -> !x)}");

    mut all: List<String> = List.empty();
    texts((text: String?, end: Pointer?) -> all.add("${text} ${end == None}"));
    println("${all}");
    println("${address((x: Pointer?) -> x) == None} ${address((x: Pointer?) -> None) == None}");

    // The lambda is not there, is in a variable, or comes from elsewhere.
    mut calls: Int = 0;
    count: (Int) -> Int = (x: Int) -> { calls += 1; return x; };
    println("${each(3, None)} ${each(3, count)} ${twice(count)}");
    println("${calls}");
    text: String = "kept ${calls}";
    kept: ((Int) -> Int)? = move (x: Int) -> x + text.length();
    println("${each(2, kept)}");

    // A call in a call, in the same place.
    println("${nested(3)}");
    numbers: List<Int> = List.of(4, 20);
    for (wanted: Int in numbers) {
        try { println("${try find(wanted)}"); } catch (e: Problem) { println(e.message); }
    }
}

fun nested(depth: Int): Int {
    return each(2, (x: Int) -> {
        if (depth == 0) { return 1; }
        return nested(depth - 1) + x;
    });
}
"#;
    let code = r#"
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
double mix(double (*f)(int8_t, int16_t, int32_t, int64_t, float, double, bool)) {
    return f(-1, -300, 7, INT64_MIN, 0.5f, 2.25, true);
}
int small(int8_t (*a)(int8_t), int16_t (*b)(int16_t), bool (*c)(bool)) {
    return a(-5) * 1000 + b(-5) * 10 + c(true) + c(false);
}
void texts(void (*f)(const char *, void *)) {
    char text[] = "first";
    f(text, text);
    strcpy(text, "\xc3\xa9");
    f(text, NULL);
    f(NULL, NULL);
}
static int place;
void *address(void *(*f)(void *)) { return f(&place); }
static int (*last)(int);
int each(int count, int (*f)(int)) {
    int total = 0;
    last = f;
    for (int i = 0; f != NULL && i < count; i++) {
        int value = f(i);
        if (value < 0) { break; }
        total += value;
    }
    return f == NULL ? -1 : total;
}
int late(void) { return last(1); }
static void (*now)(void);
void again(void (*f)(void)) { now = f; f(); }
void once_more(void) { now(); }
static void *run(void *f) { now(); return f; }
void in_thread(void (*f)(void)) {
    pthread_t thread;
    now = f;
    pthread_create(&thread, NULL, run, NULL);
    pthread_join(thread, NULL);
}
"#;
    let source = source.replace("println(\"once\")", "{ println(\"once\"); once_more(); }");
    let source = format!("private native fun once_more(): Unit;\n{source}");
    let manifest = format!("{HELLO}[native]\nlibraries = [\"lambdas\"]\n");
    let folder = project("native_lambdas", &manifest, &source);
    c_library(&folder, "lambdas", code);
    let expected = "-1 -300 7 -9223372036854775808 0.5 2.25 true\n4.5\n-6059\n\
                    [Some(first) false, Some(é) true, None true]\nfalse true\n-1 3 1\n6\n13\n\
                    23\nfound 4\n45\n";
    let late = "panic in 'main': C called a lambda after the end of the call that gave it, in \
                another thread, or while it was running\n";
    let index = "panic in 'main.lambda4': there is no element 5 in a list of 0 elements\n";
    let modes = [
        ("", 0, expected, ""),
        ("late", 101, "0\n", late),
        ("again", 101, "once\n", late),
        ("thread", 101, "", late),
        ("panic", 101, "", index),
    ];
    for build in [&["build"][..], &["build", "--release"]] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        command.args(build).current_dir(&folder);
        let output = command.env("LIBRARY_PATH", &folder).output().unwrap();
        let errors = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{errors}");
        let name = if build.len() == 1 { "debug" } else { "release" };
        let program = folder.join("target").join(name).join("hello");
        for (mode, exit, out, errors) in modes {
            let output = Command::new(&program).arg(mode).output().unwrap();
            let text = |bytes| String::from_utf8(bytes).unwrap();
            assert_eq!(
                (&text(output.stdout)[..], &text(output.stderr)[..]),
                (out, errors)
            );
            assert_eq!(output.status.code(), Some(exit));
        }
    }
}

#[test]
fn native_functions() {
    let source = r#"
private native fun next_byte(value: Byte): Byte;
private native fun next_short(value: Short): Short;
private native fun next_long(value: Long): Long;
private native fun not(value: Bool): Bool;
private native fun mix(a: Byte, b: Short, c: Int, d: Long, e: Float, f: Double, g: Bool): Double;
private native fun fill(mut a: Byte, mut b: Long, mut c: Float, mut d: Bool, mut e: Pointer?): Unit;
private native fun size(text: String?): Int;
private native fun bytes(): String?;
private native fun fixed(): Pointer?;
private native fun is_fixed(value: Pointer): Bool;
fun main(): Unit {
    println("${next_byte(-3)} ${next_byte(126)} ${next_short(-300)} ${next_long(-1)}");
    println("${not(true)} ${not(false)} ${mix(-1, -2, 3, 4, 0.5, 0.25, true)}");
    mut a: Byte = 1;
    mut b: Long = 1;
    mut c: Float = 1.0;
    mut d: Bool = false;
    mut e: Pointer? = None;
    fill(mut a, mut b, mut c, mut d, mut e);
    println("${a} ${b} ${c} ${d} ${e == fixed()} ${e != None && is_fixed(e)}");
    println("${size(None)} ${size("")} ${size("\u{e9}")} ${size("a\0b")} ${bytes()}");
}
"#;
    let code = r#"
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
int fixed_place;
int next_byte(int value) { return (int8_t)(value + 1); }
int next_short(int value) { return (int16_t)(value + 1); }
int64_t next_long(int64_t value) { return value + 1; }
bool not(bool value) { return !value; }
double mix(int8_t a, int16_t b, int32_t c, int64_t d, float e, double f, bool g) {
    return a + b + c + d + e + f + g;
}
void fill(int8_t *a, int64_t *b, float *c, bool *d, void **e) {
    *a = -7; *b = INT64_MIN; *c = 2.5f; *d = true; *e = &fixed_place;
}
int size(const char *text) { return text == NULL ? -1 : (int)strlen(text); }
const char *bytes(void) { return "a\xFF"; }
void *fixed(void) { return &fixed_place; }
bool is_fixed(void *value) { return value == &fixed_place; }
"#;
    let manifest = format!("{HELLO}[native]\nlibraries = [\"first\", \"types\"]\n");
    let folder = project("native", &manifest, source);
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        command.args(args).current_dir(&folder);
        let output = command.env("LIBRARY_PATH", &folder).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(output.stdout), text(output.stderr))
    };
    let (_, errors) = run(&["build"]);
    let message = "the C library 'first' of 'rob.toml' is not installed";
    assert!(errors.contains(message), "{errors}");

    for (name, code) in [("first", "int nothing;"), ("types", code)] {
        c_library(&folder, name, code);
    }
    let expected = "-2 127 -299 0\nfalse true 5.75\n-7 -9223372036854775808 2.5 true true true\n\
                    -1 0 2 1 Some(a\u{FFFD})\n";
    let expected = (expected.to_owned(), String::new());
    assert_eq!(run(&["run"]), expected);
    assert_eq!(run(&["run", "--release"]), expected);

    let source = "private native fun nowhere(): Unit;\nfun main(): Unit { nowhere(); }";
    fs::write(folder.join("src/main.rob"), source).unwrap();
    let (_, errors) = run(&["build"]);
    let message = "no C library has the 'native' function 'nowhere'";
    assert!(errors.contains(message), "{errors}");
    assert_eq!(errors.lines().count(), 1, "{errors}");
}

/// The example with a real library, which must be installed. The Windows of the tests has none.
#[cfg(not(windows))]
#[test]
fn sqlite() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sqlite");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project/sqlite");
    let _ = fs::remove_dir_all(&folder);
    copy(&source, &folder);
    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (0, ""), "{text}");
    assert_eq!(rob(&folder, &["fmt", "--check"]).0, 0);

    // The file starts with the command that wrote its declarations.
    let code = fs::read_to_string(folder.join("src/sqlite/database.rob")).unwrap();
    let (_, code) = code.split_once("// rob ").unwrap();
    let (command, code) = code.split_once("\nprivate").unwrap();
    let command = command.replace("\\\n//", "");
    let args: Vec<&str> = command.split_whitespace().collect();
    let (exit, text, errors) = rob(&folder, &args);
    assert_eq!((exit, &errors[..]), (0, ""));
    assert!(format!("private{code}").starts_with(&text), "{text}");
    let (exit, text, errors) = rob(&folder, &["bind", "sqlite3.h", "sqlite3_none"]);
    assert_eq!((exit, &text[..]), (2, ""));
    assert_eq!(errors, "error: the header has no 'sqlite3_none'\n");

    let expected = "Ada lives in an unknown city\nZoé lives in Paris\n\
                    error: near \"nothing\": syntax error\n";
    for args in [&["run"][..], &["run", "--release"]] {
        let result = rob(&folder, args);
        assert_eq!(result, (0, expected.to_owned(), String::new()));
    }
}

/// The largest program: its tests, then the answers to its requests, twice with the same file.
#[test]
fn dogfood() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dogfood");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project/dogfood");
    let _ = fs::remove_dir_all(&folder);
    copy(&source, &folder);
    let json = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project/json");
    let _ = fs::remove_dir_all(&json);
    copy(&source.join("../json"), &json);
    let _ = fs::remove_file(folder.join("tasks.jsonl"));

    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (0, ""), "{text}");
    assert_eq!(rob(&folder, &["fmt", "--check"]).0, 0);
    assert_eq!(rob(&folder, &["build"]).0, 0);
    let program = folder.join(format!("target/debug/tasks{EXE_SUFFIX}"));
    // The system gives a port that nobody uses.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let answers = |command: &str| {
        let mut server = Command::new(&program)
            .current_dir(&folder)
            .env("PORT", port.to_string())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut tries = 0;
        while TcpStream::connect(("127.0.0.1", port)).is_err() && tries < 1000 {
            tries += 1;
            thread::sleep(Duration::from_millis(10));
        }
        let output = Command::new("sh")
            .current_dir(&folder)
            .args(["-c", command, "sh", &format!("http://127.0.0.1:{port}")])
            .env("no_proxy", "*")
            .env("LC_ALL", "C.UTF-8")
            .output();
        let _ = server.kill();
        let _ = server.wait();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    insta::assert_snapshot!(answers("sh requests.sh $1"));
    let text = answers("curl -s $1/reports/csv");
    assert!(text.contains("1,ada,Write the JSON parser,doing"), "{text}");

    fs::write(folder.join("tasks.jsonl"), "{}\n").unwrap();
    let output = Command::new(folder.join(format!("target/debug/tasks{EXE_SUFFIX}")))
        .current_dir(&folder)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let expected = "cannot start: line 1 of 'tasks.jsonl' is not a task\n";
    assert_eq!((output.status.code(), &text[..]), (Some(1), expected));
}

/// `rob check --fix` writes the missing `mut` and `move`, from the change to each caller.
#[test]
fn missing_markers() {
    let fixed = r#"class Counter {
    mut n: Int;
    mut names: List<String>;
    mut total: Int = 0;

    Counter(n: Int, names: List<String>) {
        this.n = n;
        this.names = names;
    }

    mut fun add(name: String): Unit {
        n += 1;
        total += n;
        names.add(name.clone());
    }
}
fun fill(mut names: List<String>): Unit { names.add("a".trim()); }
fun rename(mut counters: List<Counter>): Unit {
    for (mut counter: Counter in mut counters) { counter.add("b"); }
}
fun main(): Unit {
    mut sum: Int = 0;
    for (i: Int in 0..4) { sum += i; }
    mut late: Int;
    late = 1;
    late = 2;
    mut names: List<String> = List.empty();
    fill(mut names);
    mut counter: Counter = Counter(sum, move names);
    counter.add("c");
    mut all: List<Counter> = List.of(move counter);
    rename(mut all);
    println("${all.get(0).n} ${all.get(0).names.size()} ${all.get(0).total} ${late}");
}
"#;
    let source = fixed.replace("mut ", "").replace("move ", "");
    let folder = project("markers", HELLO, &source);
    let (code, text, errors) = rob(&folder, &["check", "--fix"]);
    assert_eq!((code, &errors[..]), (0, ""));
    assert!(text.contains("main.rob: 16 fixes applied\n"), "{text}");
    let file = folder.join("src/main.rob");
    assert_eq!(fs::read_to_string(&file).unwrap(), fixed);
    assert_eq!(rob(&folder, &["run"]).1, "8 3 15 2\n");
}

/// The signature of an inherited method, a `static` field, and a number that is copied: `mut` would
/// change more than this code.
#[test]
fn markers_to_review() {
    let source = "interface Shape { fun grow(by: List<Int>): Unit; }
class Square : Shape {
    mut sides: List<Int>;

    Square(sides: List<Int>) {
        this.sides = sides;
    }

    override fun grow(by: List<Int>): Unit { sides.add(1); by.add(1); }
}
class Total { static all: List<Int> = List.empty(); }
fun next(mut n: Int): Unit { n += 1; }
fun twice(n: Int): Unit { next(mut n); }
fun main(): Unit { Total.all.add(1); }
";
    let numbers = "fun twice(n: Int): Int { n *= 2; return n; }
fun change(numbers: List<Int>): Unit { for (n: Int in numbers) { n = 0; } }
fun main(): Unit { println(\"${twice(2)}\"); }
";
    for (source, count) in [(source, 4), (numbers, 2)] {
        let folder = project("markers_to_review", HELLO, source);
        let (code, text, errors) = rob(&folder, &["check", "--fix"]);
        assert!(
            code == 1 && text.contains("main.rob: 0 fixes applied\n"),
            "{text}"
        );
        assert!(
            errors.ends_with(&format!("main.rob: {count} errors\n")),
            "{errors}"
        );
        assert_eq!(
            errors.matches("= fix: declare 'mut").count(),
            count,
            "{errors}"
        );
        let file = folder.join("src/main.rob");
        assert_eq!(fs::read_to_string(&file).unwrap(), source);
    }
}

/// `rob check --fix` changes the files, and only shows what remains.
#[test]
fn safe_fixes() {
    let source = r#"import inside.Box;
fun keep(move name: String): Box { return Box(name); }
fun main(): Unit {
    var a: String = "a"
    const b: String = "é";
    println(keep(b).name() + keep(a).name());
    x: Int = "z";
}
"#;
    let other = "package inside;
class Box { text: String; Box(text: String) { this.text = text; } fun name(): String { const t: String = text.clone(); return t; } }
";
    let folder = project("fix", HELLO, source);
    let files = [
        folder.join("src/main.rob"),
        folder.join("src/inside/box.rob"),
    ];
    fs::write(&files[1], other).unwrap();
    let read = || {
        files
            .each_ref()
            .map(|file| fs::read_to_string(file).unwrap())
    };

    let (code, text, _) = rob(&folder, &["check", "--json"]);
    assert_eq!((code, text.lines().count()), (1, 4), "{text}");
    assert_eq!(read(), [source, other]);

    let (code, text, errors) = rob(&folder, &["check", "--fix"]);
    assert_eq!(code, 1);
    assert!(text.ends_with("src: 4 fixes applied\n"), "{text}");
    assert!(errors.contains("main.rob:7:14: error[E0301]"), "{errors}");
    assert!(errors.ends_with("src: 1 error\n"), "{errors}");
    let fixed = source
        .replace("var a: String = \"a\"", "mut a: String = \"a\";")
        .replace("const b", "b");
    let other = other.replace("const t", "t");
    assert_eq!(read(), [&fixed[..], &other]);

    // The next stage finds others.
    let fixed = fixed.replace("    x: Int = \"z\";\n", "");
    fs::write(&files[0], &fixed).unwrap();
    let (code, text, errors) = rob(&folder, &["check", "--fix"]);
    assert_eq!((code, &errors[..]), (0, ""));
    assert!(text.contains("src: 3 fixes applied\n"), "{text}");
    let fixed = fixed.replace("return Box(name)", "return Box(move name)");
    let fixed = fixed.replace("keep(b)", "keep(move b)");
    let fixed = fixed.replace("keep(a)", "keep(move a)");
    assert_eq!(read(), [&fixed[..], &other]);
    let (code, text, _) = rob(&folder, &["check", "--fix"]);
    assert!(
        code == 0 && text.contains("src: 0 fixes applied\n"),
        "{text}"
    );
}
