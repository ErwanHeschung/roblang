//! Programs turned into MIR, and the checks on the result.

#[path = "../../rob_ownership/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::PathBuf;

use common::TYPES;
use rob_mir::{lower, to_text, verify, Program, StatementKind, Unsupported};
use rob_parser::parse_file;
use rob_resolve::resolve;

fn translate(source: &str) -> Result<Program, Vec<Unsupported>> {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    let checked = rob_types::check(source, &parsed.file, &resolved);
    assert_eq!(checked.errors, [], "{source}");
    let ownership = rob_ownership::check(source, &parsed.file, &resolved, &checked);
    assert_eq!(ownership.errors, [], "{source}");
    lower(source, &parsed.file, &resolved, &checked, &ownership.drops)
}

fn mir(source: &str) -> Program {
    let program = translate(source).unwrap_or_else(|missing| panic!("{missing:?}\n{source}"));
    let problems = verify(&program);
    assert!(problems.is_empty(), "{problems:#?}\n{}", to_text(&program));
    program
}

/// The name and the text of each reference program.
fn examples() -> Vec<(String, String)> {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let files = fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path());
    let mut files: Vec<PathBuf> = files
        .filter(|path| path.extension().is_some_and(|e| e == "rob"))
        .collect();
    files.sort();
    let read = |path: &PathBuf| {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        (name, fs::read_to_string(path).unwrap())
    };
    files.iter().map(read).collect()
}

const FEATURES: &str = include_str!("programs/features.rob");

#[test]
fn reference_programs() {
    let mut count = 0;
    for (name, source) in examples() {
        count += 1;
        insta::assert_snapshot!(name, to_text(&mir(&source)));
    }
    assert_eq!(count, 21);
}

#[test]
fn other_features() {
    insta::assert_snapshot!(to_text(&mir(FEATURES)));
}

#[test]
fn missing_parts() {
    let source =
        "fun g(): Int { return 2; } fun f(a: Int = g()): Int { return a; } fun h(): Unit { f(); }";
    let missing = translate(source).unwrap_err();
    let missing: Vec<&str> = missing.iter().map(|item| &item.what[..]).collect();
    assert_eq!(missing, ["a default value that is not a constant"]);
}

#[test]
fn constants_are_in_order() {
    let source = "
        class Config { static size: Int = double(); static start: Int = 2; }
        fun double(): Int { return Config.start * step; }
        last: Int = Config.size; step: Int = 3;
    ";
    let names = mir(source).globals.into_iter().map(|global| global.name);
    let names: Vec<String> = names.collect();
    assert_eq!(names, ["Config.start", "step", "Config.size", "last"]);

    let source = "a: Int = next(); b: Int = a; fun next(): Int { return b; }";
    let missing = translate(source).unwrap_err();
    assert_eq!(missing[0].what, "a constant whose value needs itself");
}

#[test]
fn methods_of_objects() {
    let source = "
        interface Shape { fun area(): Double; fun copy(): Shape; fun name(): String { return \"\"; } }
        class Circle : Shape { r: Double; Circle(r: Double) { this.r = r; } override fun area(): Double { return r; } override fun copy(): Circle { return Circle(r); } }
        open class Animal { fun walk(): Unit { } open fun talk(): Unit { } }
        class Dog : Animal { override fun talk(): Unit { } }
        fun show(s: Shape, a: Animal): Double { a.walk(); a.talk(); s.copy(); return s.area(); }
        fun main(): Unit { show(Circle(1.0), Dog()); }
    ";
    let program = mir(source);
    let names = program.virtuals.iter().map(|method| &method.name[..]);
    let names: Vec<&str> = names.collect();
    // `walk` cannot be redefined, and nothing calls `name`.
    assert_eq!(names, ["Animal.talk", "Shape.copy", "Shape.area"]);
    let methods = |ty: &str| {
        let object = program.objects.iter().find(|o| o.ty.to_string() == ty);
        let methods = object.expect("it is used as another type").methods.iter();
        methods
            .map(|(_, function)| function.clone())
            .collect::<Vec<_>>()
    };
    // The caller expects a `Shape`, so another function changes the type of the result.
    assert_eq!(methods("Circle"), ["Circle.copy as &Shape", "Circle.area"]);
    assert_eq!(methods("Dog"), ["Dog.talk"]);
}

/// The programs that test the memory rules, with the ends of their values.
#[test]
fn memory_programs() {
    let order = include_str!("../../rob_ownership/tests/drops/order.rob");
    let mut count = 0;
    for program in order.split("//// ").skip(1) {
        let (_, code) = program.split_once('\n').unwrap();
        mir(&format!("{code}\n{TYPES}"));
        count += 1;
    }
    for file in [
        include_str!("../../rob_cli/tests/memory/use_after_move.rob"),
        include_str!("../../rob_cli/tests/memory/double_drop.rob"),
        include_str!("../../rob_cli/tests/memory/dangling.rob"),
        include_str!("../../rob_cli/tests/memory/aliasing.rob"),
    ] {
        let (common, programs) = file.split_once("//// ").unwrap();
        for program in programs.split("//// ") {
            let (title, code) = program.split_once('\n').unwrap();
            if title.starts_with("ok") {
                mir(&format!("{code}{common}"));
                count += 1;
            }
        }
    }
    assert!(count > 60, "{count}");
}

const EARLY_RETURN: &str = r#"
        fun answer(names: List<String>, name: String, text: String): String {
            return match (name) {
                "a" -> first(text.split(",").get(0)),
                "b" -> {
                    if (names.isEmpty()) { return "none"; }
                    "some"
                },
                _ -> "other"
            };
        }
        fun first(t: String): String { return t.clone(); }
        fun main(): Unit { println(answer(List.empty(), "b", "x")); }
"#;

/// A value that is never there needs no `drop`, and no local that says so.
#[test]
fn no_useless_drop() {
    let program = mir(EARLY_RETURN);
    let answer = program.functions.iter().find(|f| f.name == "answer");
    let blocks = &answer.unwrap().blocks;
    let returned = blocks.iter().find(|block| {
        let mut statements = block.statements.iter();
        statements.any(|s| format!("{:?}", s.kind).contains("\"none\""))
    });
    let mut statements = returned.unwrap().statements.iter();
    assert!(
        !statements.any(|s| matches!(s.kind, StatementKind::Drop(_))),
        "{}",
        to_text(&program)
    );
}

/// Each `drop` matters: without it, or with a second one, the program is refused.
#[test]
fn a_wrong_drop_is_found() {
    let sources = examples().into_iter().map(|(_, source)| source);
    let mut count = 0;
    for source in sources.chain([FEATURES, EARLY_RETURN].map(str::to_owned)) {
        for function in mir(&source).functions {
            for (b, block) in function.blocks.iter().enumerate() {
                for (s, statement) in block.statements.iter().enumerate() {
                    if !matches!(statement.kind, StatementKind::Drop(_)) {
                        continue;
                    }
                    let mut without = function.clone();
                    without.blocks[b].statements.remove(s);
                    let mut twice = function.clone();
                    twice.blocks[b].statements.insert(s, statement.clone());
                    for function in [without, twice] {
                        let program = Program {
                            virtuals: Vec::new(),
                            objects: Vec::new(),
                            types: Vec::new(),
                            globals: Vec::new(),
                            functions: vec![function],
                        };
                        let problems = verify(&program);
                        let is_found = problems.iter().any(|text| text.contains("destroyed"));
                        assert!(is_found, "b{b}, {statement:?}\n{}", to_text(&program));
                        count += 1;
                    }
                }
            }
        }
    }
    assert!(count > 200, "{count}");
}
