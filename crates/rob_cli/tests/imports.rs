//! Projects with several files.

use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAIN: &str = "src/main.rob";

/// A new project with these files.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("imports")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("rob.toml"), "name = \"several\"\n").unwrap();
    for (path, source) in files {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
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

/// The errors of a project, without the lines of code.
fn errors(name: &str, files: &[(&str, &str)]) -> String {
    let (_, _, errors) = rob(&project(name, files), &["check"]);
    let lines = errors.lines();
    let lines = lines.filter(|line| line.contains(": error[") || line.contains(" = "));
    lines
        .map(|line| line.trim_start().to_owned() + "\n")
        .collect()
}

const SHOP: (&str, &str) = (
    "src/shop/user.rob",
    "package shop;
class User {
    id: Int;
    static LIMIT: Int = 99;

    User(id: Int) {
        this.id = id;
    }

    fun next(): User { return User(id + 1); }
}
fun main(): Unit { }
",
);

const USER: (&str, &str) = (
    "src/app/user.rob",
    "package app;

import shop.User as Buyer;

LIMIT: Int = 7 * one();
private fun one(): Int { return 1; }

class User {
    name: String;

    User(name: String) {
        this.name = name;
    }

    static fun count(): Int { return 3; }
    fun greet(): String { return \"hi ${name} ${best(1, 2)} ${Buyer(4).next().id}\"; }
}
fun best(a: String, b: String): String { return a + b; }
private fun best(a: Bool): Bool { return !a; }

open class Base {
    k: Int;
    base: Int;

    Base(k: Int) {
        this.k = k;
        this.base = this.k * 10;
    }

    open fun id(): Int { return base; }
}
test \"same\" { assert(best(false)); }
test \"wrong\" {
    assert(best(1, 2) == 1);
}
",
);

const BEST: (&str, &str) = (
    "src/app/best.rob",
    "package app;\nfun best(a: Int, b: Int): Int { return if (a > b) { a } else { b }; }\n",
);

const SHAPE: (&str, &str) = (
    "src/app/shapes/shape.rob",
    "package app.shapes;
enum Shape { Circle(r: Int), Square(a: Int), Empty }
fun square(a: Int): Shape { return Shape.Square(a); }
",
);

#[test]
fn several_files() {
    let main = r#"import app.Base;
import app.LIMIT;
import app.User;
import app.best as biggest;
import app.shapes.*;
import shop.User as Buyer;
import std.List as Items;

class Sub : Base {
    n: Int;

    Sub(n: Int) {
        super(n);
        this.n = n;
    }

    override fun id(): Int { return n + base; }
}

fun area(shape: Shape): Int {
    return match (shape) {
        Shape.Circle(r) -> r * 3,
        app.shapes.Shape.Square(a) -> a * a,
        Shape.Empty -> 0
    };
}

fun main(): Int {
    user: User = User("ann");
    first: Buyer = Buyer(12);
    second: shop.User = first.next();
    println("${user.greet()} ${first.id} ${second.id}");
    println("${area(Shape.Circle(3))} ${area(square(4))} ${helper(1)}");
    println("${biggest(2, 9)} ${biggest("a", "b")} ${LIMIT}");
    mut items: Items<Int> = Items.of(1, 2);
    items.add(LIMIT);
    println("${items} ${User.count()} ${Buyer.LIMIT} ${Sub(4).id()}");
    return LIMIT;
}
test "same" { assert(helper(1) == 2); }
"#;
    let util = "fun helper(x: Int): Int { return hidden(x); }
private fun hidden(x: Int): Int { return x + 1; }
";
    let files = [
        (MAIN, main),
        ("src/util.rob", util),
        USER,
        BEST,
        SHAPE,
        SHOP,
        ("src/.hidden/a.rob", "not read"),
        ("src/app/notes.txt", "not read"),
    ];
    let folder = project("several", &files);
    let expected = "hi ann 2 5 12 13\n9 16 2\n9 ab 7\n[1, 2, 7] 3 99 44\n";
    for args in [&["run"][..], &["run", "--release"]] {
        let found = rob(&folder, args);
        assert_eq!(found, (7, expected.to_owned(), String::new()));
    }
    let found = rob(&folder.join("src/app"), &["check"]);
    let message = "../../src: no errors found\n".to_owned();
    assert_eq!(found, (0, message, String::new()));
    let (code, text, _) = rob(&folder, &["test"]);
    let expected = r#"test "same" ... ok
test "same" of 'app' ... ok
test "wrong" ... FAILED
    panic in 'test "wrong"': 'best(1, 2) == 1' is false, on line 34 of 'src/app/user.rob'

2 passed, 1 failed
"#;
    assert_eq!((code, &text[..]), (1, expected));
}

#[test]
fn a_debugger_finds_each_file() {
    let is_macos = cfg!(target_os = "macos");
    let debugger = if is_macos { "lldb" } else { "gdb" };
    if Command::new(debugger).arg("--version").output().is_err() {
        return;
    }
    let main = "import app.twice;\n\nfun main(): Unit {\n    println(\"${twice(4)}\");\n}\n";
    let twice = "package app;\n\nfun twice(x: Int): Int {\n    y: Int = x * 2;\n    return y;\n}\n";
    let folder = project("debugger", &[(MAIN, main), ("src/app/twice.rob", twice)]);
    assert_eq!(rob(&folder, &["build"]).0, 0);
    let mut command = Command::new(debugger);
    if is_macos {
        command.args([
            "-x",
            "-b",
            "-o",
            "breakpoint set -f twice.rob -l 5",
            "-o",
            "run",
        ]);
        command.args(["-o", "frame variable y", "-o", "bt"]);
    } else {
        // The `gdb` of Windows cuts an argument that has a space.
        let commands = "break twice.rob:5\nrun\nprint y\nbacktrace\n";
        fs::write(folder.join("commands"), commands).unwrap();
        command.args(["-nx", "-batch", "-x", "commands"]);
    }
    let output = command
        .current_dir(&folder)
        .arg(format!("target/debug/several{EXE_SUFFIX}"));
    let output = output.env("DEBUGINFOD_URLS", "").output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let (value, folder) = if is_macos {
        ("y = 8", "")
    } else {
        ("$1 = 8", "src/")
    };
    assert!(text.contains(value), "{text}");
    let file = if is_macos {
        "twice.rob:5"
    } else {
        "src/app/twice.rob:5"
    };
    assert!(text.contains(file), "{text}");
    assert!(text.contains(&format!("{folder}main.rob:4")), "{text}");
}

#[test]
fn names_of_other_files() {
    let hidden = "package app;\nprivate class Secret;\nclass Cart;\nclass User;\n";
    let main = "import app.*;
import shop.*;
fun main(): Unit {
    u: User;
    s: Secret;
    c: app.Crt;
    app.Cart();
}
";
    let other = "package shop;\nfun f(c: Cart, k: Local): Unit { twice(); }\n";
    let files = [
        (MAIN, main),
        ("src/a.rob", "class Local;\n"),
        ("src/app/a.rob", hidden),
        ("src/app/b.rob", "package app;\nfun twice(): Unit { }\n"),
        ("src/shop/b.rob", other),
        SHOP,
    ];
    insta::assert_snapshot!(errors("names", &files));
}

/// The names in a type are those of the file that declares its short name.
#[test]
fn short_names_of_types() {
    let types = "package app;
import shop.User as Buyer;
type Pick<T> = (T, Buyer) -> User;
private type Hidden = Int;
";
    let main = "import app.Pick as Choice;
import app.User;
import shop.*;

fun pick(choice: Choice<Int>): String { return choice(2, shop.make()).greet(); }
fun main(): Unit {
    println(pick((n: Int, buyer: app.Buyer2) -> User(\"${buyer.id + n}\")));
}
";
    let main = main.replace("shop.make()", "make()");
    let extra = "package app;\nimport shop.User as Shop;\ntype Buyer2 = Shop;\n";
    let shop = "package shop;\nfun make(): User { return User(40); }\n";
    let files = [
        (MAIN, &main[..]),
        ("src/app/types.rob", types),
        ("src/app/extra.rob", extra),
        ("src/shop/make.rob", shop),
        BEST,
        USER,
        SHOP,
    ];
    let folder = project("short_names", &files);
    let expected = "hi 42 2 5\n".to_owned();
    assert_eq!(rob(&folder, &["run"]), (0, expected, String::new()));
    let hidden = "import app.Hidden;\nfun main(): Unit { }\n";
    let files = [
        (MAIN, hidden),
        ("src/app/types.rob", types),
        USER,
        BEST,
        SHOP,
    ];
    assert!(errors("short_names_hidden", &files).contains("'app.Hidden' is private"));
}

#[test]
fn wrong_imports() {
    let main = "import app.Usr;
import app.Secret;
import ap.User;
import app;
import app.deep;
import Cart;
import java.util.ArrayList;
import std.collections.List;
import std.collections.*;
import std.Lst;
import app.dee.*;
fun main(): Unit { }
";
    let files = [
        (MAIN, main),
        (
            "src/app/a.rob",
            "package app;\nprivate class Secret;\nclass User;\n",
        ),
        ("src/app/deep/b.rob", "package app.deep;\n"),
    ];
    insta::assert_snapshot!(errors("wrong", &files));
}

#[test]
fn names_declared_twice() {
    let main =
        "import app.User;\nimport shop.User;\nfun f(x: Int): Unit { }\nfun main(): Unit { }\n";
    let files = [
        (MAIN, main),
        (
            "src/other.rob",
            "\nfun f(x: Int): Unit { }\nfun f(): Unit { }\n",
        ),
        (
            "src/app/a.rob",
            "package app;\nclass User;\ntest \"a\" { }\n",
        ),
        ("src/app/b.rob", "package app;\ntest \"a\" { }\n"),
        SHOP,
    ];
    insta::assert_snapshot!(errors("twice", &files));
}

#[test]
fn packages_are_folders() {
    let files = [
        (MAIN, "fun main(): Unit { }\n"),
        ("src/a.rob", "// A comment.\npackage app;\n\nclass A;\n"),
        ("src/app/b.rob", "class B;\n"),
        ("src/app/deep/c.rob", "package app.dep;\n"),
        ("src/my-app/d.rob", "package my;\n"),
    ];
    insta::assert_snapshot!(errors("packages", &files));

    // Every fix gives a correct project.
    let folder = project("fixed", &files[..4]);
    let (_, json, _) = rob(&folder, &["check", "--json"]);
    assert_eq!(json.lines().count(), 3, "{json}");
    apply_fixes(&folder, &json);
    assert_eq!(rob(&folder, &["check"]).0, 0);
}

/// Applies the first fix of each error.
fn apply_fixes(folder: &Path, json: &str) {
    // From the last one, so that the positions stay valid.
    for error in json.lines().rev() {
        let error: serde_json::Value = serde_json::from_str(error).unwrap();
        for edit in error["fixes"][0]["edits"].as_array().unwrap().iter().rev() {
            let file = folder.join(edit["file"].as_str().unwrap());
            let mut source = fs::read_to_string(&file).unwrap();
            let offset = |name: &str| edit[name].as_u64().unwrap() as usize;
            let text = edit["text"].as_str().unwrap();
            source.replace_range(offset("start")..offset("end"), text);
            fs::write(file, source).unwrap();
        }
    }
}

#[test]
fn missing_imports_are_added() {
    let class = "package app;\nclass User;\n";
    let uses = "fun f(user: app.User): User { return user.clone(); }\n";
    for start in ["", "import shop.User as Buyer;\n", "// A comment.\n\n"] {
        let shop = format!("package shop;\n\n{uses}");
        let files = [
            (MAIN, &format!("{start}{uses}fun main(): Unit {{ }}\n")[..]),
            ("src/app/a.rob", class),
            ("src/shop/a.rob", &shop),
        ];
        let files = match start.starts_with("import") {
            true => [files[0], files[1], SHOP],
            false => files,
        };
        let folder = project("added", &files);
        let (_, json, _) = rob(&folder, &["check", "--json"]);
        assert!(json.contains("add 'import app.User;'"), "{json}");
        apply_fixes(&folder, &json);
        let (code, _, errors) = rob(&folder, &["check"]);
        // `clone` is not for this class, but the names are correct.
        assert!(code == 0 || !errors.contains("error[E02"), "{errors}");
    }
}

/// The types of two files can use each other, and an error can be about another file.
#[test]
fn errors_across_files() {
    let main = "import app.*;
import shop.User as Buyer;
fun main(): Unit {
    b: Buyer = User(\"x\");
    best(true);
    a: Account = Account();
    println(\"${a.total}\");
}
";
    let account = "package app;\nclass Account { private total: Int = 0; }\n";
    let files = [(MAIN, main), USER, BEST, SHOP, ("src/app/c.rob", account)];
    insta::assert_snapshot!(errors("across", &files));
}

/// A package can have a type with a standard name. The text of an object has no package.
#[test]
fn standard_names_in_a_package() {
    let app = "package app;
data class List<T>(x: T) { fun size(): Int { return 77; } }
fun make(): List<Int> { return List(5); }
fun words(): Int { return \"a b c\".split(\" \").size(); }
";
    let main = "import app.List as Mine;
import app.make;
import app.words;
fun main(): Unit {
    items: List<Int> = List.of(1, 2);
    mine: Mine<Int> = make();
    println(\"${items} ${items.size()} ${mine} ${mine.size()} ${words()}\");
}
";
    let folder = project("standard", &[(MAIN, main), ("src/app/list.rob", app)]);
    let expected = "[1, 2] 2 List(5) 77 3\n".to_owned();
    assert_eq!(rob(&folder, &["run"]), (0, expected, String::new()));
}
