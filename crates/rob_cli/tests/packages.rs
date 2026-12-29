//! Projects that use the code of other projects.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A new folder with these files.
fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("packages")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    write(&folder, files);
    folder
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (path, source) in files {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
}

fn rob(folder: &Path, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command.current_dir(folder).args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

/// The errors of a project, without the lines of code.
fn errors(folder: &Path) -> String {
    let (code, _, errors) = rob(folder, &["check"]);
    assert_ne!(code, 0);
    let lines = errors.lines();
    let lines = lines.filter(|line| line.contains(": error[") || line.contains(" = "));
    lines
        .map(|line| line.trim_start().to_owned() + "\n")
        .collect()
}

/// `app` uses `shapes`, which uses `units`.
const FILES: [(&str, &str); 7] = [
    (
        "app/rob.toml",
        "name = \"app\"\n[dependencies]\nshapes = { path = \"../libs/shapes\" }\n",
    ),
    (
        "app/src/main.rob",
        "import shapes.Square;
import shapes.flat.*;

data class Meter(size: Int);

fun main(): Unit {
    println(\"${Square(Meter(3).size).area()} ${side()}\");
}
",
    ),
    (
        "libs/shapes/rob.toml",
        "name = \"shapes\"\n[dependencies]\nunits = { path = \"../units\" }\n",
    ),
    (
        "libs/shapes/src/shapes/square.rob",
        "package shapes;

import units.Meter;

class Square {
    side: Int;

    Square(side: Int) {
        this.side = side;
    }

    fun area(): Int { return Meter(side).size * secret(); }
}

private fun secret(): Int { return side(); }
fun side(): Int { return 2; }

test \"of the dependency\" { assert(false); }
",
    ),
    (
        "libs/shapes/src/shapes/flat/side.rob",
        "package shapes.flat;\n\nfun side(): Int { return 7; }\n",
    ),
    ("libs/units/rob.toml", "name = \"units\"\n"),
    (
        "libs/units/src/units/meter.rob",
        "package units;\n\ndata class Meter(size: Int);\n",
    ),
];

#[test]
fn a_dependency_and_its_own() {
    let folder = folder("own", &FILES);
    // Only `src/shapes` is shared: this would have the same name twice.
    write(
        &folder,
        &[
            ("libs/shapes/src/main.rob", "fun main(): Unit { wrong; }\n"),
            ("libs/shapes/src/app/a.rob", "package app; wrong"),
        ],
    );
    let app = folder.join("app");
    let result = rob(&app, &["run"]);
    assert_eq!(result, (0, "6 7\n".to_owned(), String::new()));
    let result = rob(&app, &["run", "--release"]);
    assert_eq!(result, (0, "6 7\n".to_owned(), String::new()));
    // From a folder inside.
    let result = rob(&app.join("src"), &["run"]);
    assert_eq!(result, (0, "6 7\n".to_owned(), String::new()));

    // The code of the dependency is always the current one.
    let (path, text) = FILES[4];
    fs::write(folder.join(path), text.replace('7', "8")).unwrap();
    assert_eq!(rob(&app, &["run"]).1, "6 8\n");
}

/// The tests, the style and the fixes of a dependency are for those who write it.
#[test]
fn the_files_of_a_dependency_do_not_change() {
    let folder = folder("change", &FILES);
    let app = folder.join("app");
    let (code, text, _) = rob(&app, &["test"]);
    assert_eq!((code, &text[..]), (0, "src/main.rob: no tests found\n"));

    // An import is missing in both files.
    let (path, text) = FILES[3];
    let text = text.replace("import units.Meter;\n", "");
    let path = folder.join(path);
    fs::write(&path, &text).unwrap();
    let main = app.join("src/main.rob");
    let source = "fun main(): Unit { println(\"${Square(3).area()}\"); }\n";
    fs::write(&main, source).unwrap();
    let (code, _, _) = rob(&app, &["fmt"]);
    assert_eq!(code, 0);
    assert_eq!(rob(&app, &["check", "--fix"]).0, 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    let fixed = fs::read_to_string(&main).unwrap();
    assert!(fixed.starts_with("import shapes.Square;\n"), "{fixed}");
    assert_eq!(
        errors(&app),
        "../libs/shapes/src/shapes/square.rob:11:30: error[E0201]: unknown name 'Meter'
= help: it is in the package 'units'
= fix: add 'import units.Meter;'
"
    );

    // Its own project can change it.
    let shapes = folder.join("libs/shapes");
    assert_eq!(rob(&shapes, &["check", "--fix"]).0, 0);
    assert_ne!(fs::read_to_string(&path).unwrap(), text);
    let (code, text, _) = rob(&shapes, &["test"]);
    assert_eq!(code, 1);
    assert!(text.contains("0 passed, 1 failed"), "{text}");
    let (code, _, errors) = rob(&shapes, &["build"]);
    assert_eq!(code, 1);
    assert!(errors.contains("it has no 'main' function"), "{errors}");
}

/// A file only sees its own project and the dependencies that this project names.
#[test]
fn what_a_file_can_use() {
    let folder = folder("see", &FILES);
    write(
        &folder,
        &[
            (
                "app/src/main.rob",
                "import units.Meter;
import units.*;
import shapes.secret;
import shapes.Cube;

fun main(): Unit { x: units.Meter = Meter(1); }
",
            ),
            (
                "app/src/tools/a.rob",
                "package tools;\n\ndata class Tool(size: Int);\n",
            ),
        ],
    );
    insta::assert_snapshot!(errors(&folder.join("app")));

    write(
        &folder,
        &[
            FILES[1],
            (
                "libs/units/src/units/meter.rob",
                "package units;

import tools.Tool;
import shapes.Square;

class Meter { size: Int; Meter(size: Int) { this.size = size; } fun tool(): Tool { return Tool(size); } }
",
            ),
        ],
    );
    insta::assert_snapshot!(errors(&folder.join("app")));
}

#[test]
fn refused_dependencies() {
    let folder = folder("refused", &FILES);
    let app = folder.join("app");
    let check = |files: &[(&str, &str)], message: &str| {
        write(&folder, files);
        let (code, text, errors) = rob(&app, &["check"]);
        assert_eq!((code, &text[..]), (2, ""), "{message}");
        assert!(errors.contains(message), "{errors}");
        write(&folder, &FILES);
    };
    let depends = |list: &str| format!("name = \"app\"\n[dependencies]\n{list}\n");
    let own = |list: &str, message: &str| check(&[("app/rob.toml", &depends(list))], message);
    own(
        "a-b = { path = \"../a\" }",
        "the dependency 'a-b' cannot be a package: rename it",
    );
    own(
        "std = { path = \"../a\" }",
        "the dependency 'std' cannot be a package: rename it",
    );
    own("shapes = \"1.0\"", "rob.toml is not valid");
    own(
        "shapes = { }",
        "the dependency 'shapes' needs a 'path', or a 'git' and a 'version'",
    );
    own(
        "none = { path = \"../none\" }",
        "cannot find the dependency 'none' of rob.toml: ../none: ",
    );
    own(
        "libs = { path = \"../libs\" }",
        "cannot read ../libs/rob.toml: ",
    );
    own(
        "forms = { path = \"../libs/shapes\" }",
        "the dependency 'forms' must have the name that its 'rob.toml' gives: 'shapes'",
    );
    own(
        "app = { path = \".\" }",
        "a project cannot depend on itself: app -> app",
    );
    check(
        &[(
            "libs/units/rob.toml",
            "name = \"units\"\n[dependencies]\nshapes = { path = \"../../libs/shapes\" }\n",
        )],
        "a project cannot depend on itself: shapes -> units -> shapes",
    );
    check(
        &[
            (
                "app/rob.toml",
                &depends("shapes = { path = \"../libs/shapes\" }\nunits = { path = \"../units\" }"),
            ),
            ("units/rob.toml", "name = \"units\"\n"),
        ],
        "two dependencies have the name 'units': ../libs/units and ../units",
    );
    check(
        &[
            ("app/rob.toml", &depends("empty = { path = \"../empty\" }")),
            ("empty/rob.toml", "name = \"empty\"\n"),
            ("empty/src/main.rob", "fun main(): Unit {}\n"),
        ],
        "the dependency 'empty' has no code to share: it goes in '../empty/src/empty'",
    );
    // Last, because the file stays. The names of the indirect ones count too.
    check(
        &[("app/src/units/a.rob", "package units;\n")],
        "the folder 'src/units' has the name of the dependency 'units': rename it",
    );
    // The style does not need the dependencies.
    write(
        &folder,
        &[("app/rob.toml", &depends("none = { path = \"../none\" }"))],
    );
    assert_eq!(rob(&app, &["fmt"]).0, 0);
}

/// The same project is used twice, and its C library is given once.
#[cfg(not(windows))]
#[test]
fn a_dependency_used_twice() {
    let both = "name = \"app\"\n[dependencies]\nshapes = { path = \"../libs/shapes\" }\n\
                units = { path = \"../libs/../libs/units\" }\n[native]\nlibraries = [\"m\"]\n";
    let units = "package units;

class Meter {
    size: Int;

    Meter(size: Int) {
        this.size = size;
    }

    fun root(): Double { return sqrt(size.toDouble()); }
}

private native fun sqrt(x: Double): Double;
";
    let folder = folder("twice", &FILES);
    write(
        &folder,
        &[
            ("app/rob.toml", both),
            (
                "libs/units/rob.toml",
                "name = \"units\"\n[native]\nlibraries = [\"m\"]\n",
            ),
            ("libs/units/src/units/meter.rob", units),
            (
                "app/src/main.rob",
                "import units.Meter;\n\nfun main(): Unit { println(\"${Meter(9).root()}\"); }\n",
            ),
        ],
    );
    let app = folder.join("app");
    let result = rob(&app, &["run"]);
    assert_eq!(result, (0, "3.0\n".to_owned(), String::new()));
}
