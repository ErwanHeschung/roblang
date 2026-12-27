//! `rob run`, `rob test` and `rob explain`, on a project and on a file.

use std::ffi::OsStr;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use rob_diagnostics::Code;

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
    assert!(folder.join("target/release/hello").is_file());

    fs::remove_file(folder.join("target/debug/hello")).unwrap();
    assert_eq!(rob(&folder, &["build"]), (0, String::new(), String::new()));
    let program = Command::new(folder.join("target/debug/hello")).output();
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
    let source = r#"class Bad(n: Int) : Error { public fun message(): String { return "bad ${n}"; } }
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
    check("public test \"a\" { }", "error[E0101]");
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
        // Its second character is not UTF-8.
        let value = OsStr::from_bytes(b"x\xFFy");
        command.env("ROB_A", value).env("ROB_EMPTY", "");
        let output = command.output().unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    let variables = "x\u{FFFD}y\n\nNone\nNone\nNone\nNone\n";
    let wrong = OsStr::from_bytes(b"\xFF");
    let args = ["--", "a", "--release", "b c", "--", "", "\u{e9}"].map(OsStr::new);
    let result = run(&[&args[..], &[wrong]].concat());
    let expected = format!("[a, --release, b c, --, , \u{e9}, \u{FFFD}] 7\n{variables}");
    assert_eq!(result, (Some(0), expected));
    assert_eq!(run(&[]), (Some(0), format!("[] 0\n{variables}")));
    // Without `--`, this is the name of a file.
    let result = run(&["src/main.rob", "a"].map(OsStr::new));
    assert_eq!(result, (Some(2), String::new()));
    assert_eq!(rob(&folder, &["test"]).0, 0);
}

/// A C library, and a program that uses all the types that both languages have.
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
        fs::write(folder.join("code.c"), code).unwrap();
        let mut compiler = Command::new("cc");
        compiler.args(["-O2", "-c", "code.c"]).current_dir(&folder);
        assert!(compiler.status().unwrap().success());
        let mut archive = Command::new("ar");
        archive.args(["rcs", &format!("lib{name}.a"), "code.o"]);
        assert!(archive.current_dir(&folder).status().unwrap().success());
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

/// The example with a real library, which must be installed.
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
    let _ = fs::remove_file(folder.join("tasks.jsonl"));

    let (code, text, errors) = rob(&folder, &["test"]);
    assert_eq!((code, &errors[..]), (0, ""), "{text}");
    assert_eq!(rob(&folder, &["fmt", "--check"]).0, 0);
    assert_eq!(rob(&folder, &["build"]).0, 0);
    let program = folder.join("target/debug/tasks");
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
            .output();
        let _ = server.kill();
        let _ = server.wait();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    insta::assert_snapshot!(answers("sh requests.sh $1"));
    let text = answers("curl -s $1/reports/csv");
    assert!(text.contains("1,ada,Write the JSON parser,doing"), "{text}");

    fs::write(folder.join("tasks.jsonl"), "{}\n").unwrap();
    let output = Command::new(folder.join("target/debug/tasks"))
        .current_dir(&folder)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let expected = "cannot start: line 1 of 'tasks.jsonl' is not a task\n";
    assert_eq!((output.status.code(), &text[..]), (Some(1), expected));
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
public class Box(text: String) { public fun name(): String { const t: String = text.clone(); return t; } }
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
