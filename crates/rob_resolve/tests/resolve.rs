use std::fmt::Write;
use std::fs;
use std::path::Path;

use rob_ast::DeclKind;
use rob_diagnostics::Code;
use rob_parser::parse_file;
use rob_resolve::{resolve, Resolved, Target};
use rob_span::{Files, LineColumn};

fn resolved(source: &str) -> Resolved {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    resolve(source, &parsed.file)
}

/// Each name with its declaration, as `line:column name -> kind line:column`.
fn links(source: &str) -> String {
    let result = resolved(source);
    assert_eq!(result.errors, []);
    let at = |offset| {
        let LineColumn { line, column } = LineColumn::new(source, offset);
        format!("{line}:{column}")
    };
    let mut out = String::new();
    for (span, target) in result.targets {
        let kind = match target {
            Target::Std { file, .. } => format!("std/{}", rob_std::files()[file].name),
            _ => format!("{target:?}").split('(').next().unwrap().to_owned(),
        };
        let name = &source[span.start..span.end];
        let _ = write!(out, "{} {name} -> {kind}", at(span.start));
        if let Some(declaration) = target.declaration() {
            let _ = write!(out, " {}", at(declaration.start));
        }
        out.push('\n');
    }
    out
}

/// The error codes, with the text they point to.
fn errors(source: &str) -> Vec<(Code, &str)> {
    let errors = resolved(source).errors;
    let show = |e: &rob_diagnostics::Diagnostic| (e.code, &source[e.span.start..e.span.end]);
    errors.iter().map(show).collect()
}

/// What the last use of `name` refers to.
fn target(source: &str, name: &str) -> Target {
    let result = resolved(source);
    assert_eq!(result.errors, [], "{source}");
    let mut uses = result.targets.iter().rev();
    let found = uses.find(|(span, _)| &source[span.start..span.end] == name);
    *found.unwrap().1
}

fn assert_valid(source: &str) {
    assert_eq!(errors(source), [], "{source}");
}

#[test]
fn reference_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "rob") {
            let result = resolved(&fs::read_to_string(&path).unwrap());
            assert_eq!(result.errors, [], "{}", path.display());
            let external = result.targets.values().any(|t| *t == Target::External);
            assert!(!external, "{}", path.display());
            count += 1;
        }
    }
    assert_eq!(count, 21);
}

#[test]
fn standard_library() {
    let mut file_of = std::collections::HashMap::new();
    for std_file in rob_std::files() {
        let result = resolve(std_file.source, &std_file.file);
        assert_eq!(result.errors, [], "{}", std_file.name);
        for decl in &std_file.file.declarations {
            let name = match &decl.kind {
                DeclKind::Class(item) => &item.name.text,
                DeclKind::Interface(item) => &item.name.text,
                DeclKind::Enum(item) => &item.name.text,
                DeclKind::Function(item) => &item.name.text,
                _ => panic!("{}: unexpected declaration", std_file.name),
            };
            // Overloads must be in the same file.
            let first = file_of.insert(name, std_file.name);
            assert!(first.is_none_or(|first| first == std_file.name), "{name}");
        }
    }
    let long = [
        (Code::OtherSpelling, "Option.Some"),
        (Code::OtherSpelling, "Option.None"),
    ];
    let source = "fun f(x: Int?): Unit { match (x) { Option.Some(y) -> y, Option.None -> 0 }; }";
    assert_eq!(errors(source), long);
    assert_valid("class A : Hashable { fun f(): Bool { return equals(this); } }");
    let wrong = [(Code::UnknownVariant, "Som")];
    assert_eq!(errors("fun f(): Unit { Option.Som(1); }"), wrong);
}

#[test]
fn where_clauses() {
    assert_valid("class A<T> { fun f(): T where T: Numeric; }");
    let unknown = |name| vec![(Code::UnknownType, name)];
    assert_eq!(
        errors("class A<T> { fun f(): Unit where U: Copy; }"),
        unknown("U")
    );
    assert_eq!(
        errors("class A<T> { fun f(): Unit where Int: Copy; }"),
        unknown("Int")
    );
    assert_eq!(
        errors("class A<T> { fun f(): Unit where T: Missing; }"),
        unknown("Missing")
    );
}

#[test]
fn links_to_declarations() {
    insta::assert_snapshot!(links(include_str!("../../../examples/06_shapes.rob")));
}

#[test]
fn scopes_end_with_their_block() {
    assert_valid("fun f(): Unit { { a: Int = 1; } { a: Int = 2; } }");
    assert_valid("fun f(x: Int): Unit { for (i: Int in 0..x) { i; } for (i: Int in 0..x) { i; } }");
    assert_valid("fun f(x: Int?): Unit { match (x) { Some(a) -> a, None -> 0 }; a: Int = 1; }");
    let unknown = |name| vec![(Code::UnknownName, name)];
    assert_eq!(errors("fun f(): Unit { { a: Int = 1; } a; }"), unknown("a"));
    assert_eq!(errors("fun f(): Unit { a; a: Int = 1; }"), unknown("a"));
    assert_eq!(errors("fun f(): Unit { a: Int = a; }"), unknown("a"));
    assert_eq!(
        errors("fun f(): Unit { g: (Int) -> Int = (x: Int) -> x; x; }"),
        unknown("x")
    );
    assert_eq!(
        errors("fun f(): Unit { try { } catch (e: Error) { } e; }"),
        unknown("e")
    );
    assert_eq!(
        errors("fun f(): Unit { s: String = \"${a}\"; }"),
        unknown("a")
    );
}

#[test]
fn a_local_can_hide_one_of_an_outer_scope() {
    for source in [
        "fun f(x: Int): Unit { x: Int = x; }",
        "fun f(): Unit { x: Int = 1; { x: Int = 2; } }",
        "fun f(x: Int): Unit { for (x: Int in 0..x) { } }",
        "fun f(x: Int): Unit { g: (Int) -> Int = (x: Int) -> x; }",
        "fun f(x: Int?): Unit { match (x) { Some(x) -> x, None -> 0 }; }",
        "fun f(x: Int): Unit { try { } catch (x: Error) { } }",
    ] {
        assert_valid(source);
    }
    let declaration = |source| target(source, "x").declaration().unwrap().start;
    let hidden = "fun f(x: Int): Unit { { x: Int = 1; x; } }";
    assert_eq!(declaration(hidden), hidden.find("x: Int =").unwrap());
    // The outer local is visible again after the block.
    let after = "fun f(x: Int): Unit { { x: Int = 1; } x; }";
    assert_eq!(declaration(after), after.find("x: Int)").unwrap());
    // A value is read before its variable exists.
    let value = "fun f(x: Int): Unit { x: Int = x; }";
    assert_eq!(declaration(value), value.find("x: Int)").unwrap());
}

#[test]
fn a_scope_declares_a_local_once() {
    for source in [
        "fun f(x: Int, x: Int): Unit { }",
        "fun f(): Unit { x: Int = 1; { } x: Int = 2; }",
        "fun f(): Unit { g: (Int, Int) -> Int = (x: Int, x: Int) -> x; }",
        "fun f(a: (Int, Int)): Unit { match (a) { (x, x) -> x }; }",
    ] {
        assert_eq!(errors(source), [(Code::DuplicateName, "x")], "{source}");
    }
}

#[test]
fn overloads() {
    for source in [
        "fun f(): Unit { } fun f(x: Int): Unit { } fun f(x: String): Unit { }",
        "fun f(x: Int): Unit { } fun f(x: Int?): Unit { }",
        "fun f(x: List<Int>): Unit { } fun f(x: List<Long>): Unit { }",
        "class A { fun f(x: Int): Unit { } fun f(x: Int, y: Int): Unit { } }",
    ] {
        assert_valid(source);
    }
    for source in [
        "fun f(x: Int): Unit { } fun f(y: Int): Unit { }",
        "fun f(x: Int): Unit { } fun f(x: Int): Int { return x; }",
        "fun f(x: Int): Unit { } fun f(mut x: Int): Unit { }",
        "fun f<T>(x: List<T>): Unit { } fun f<U>(x: List<U>): Unit { }",
        "class A { fun f(x: Int): Unit { } fun f(x: Int): Unit { } }",
        "f: Int = 1; fun f(x: Int): Unit { }",
    ] {
        assert_eq!(errors(source), [(Code::DuplicateName, "f")], "{source}");
    }
}

#[test]
fn a_local_can_hide_a_member_or_a_top_level_name() {
    let source = "class A { x: Int; A(x: Int) { this.x = x; } fun f(x: Int): Int { return x; } }";
    assert!(matches!(target(source, "x"), Target::Local(_)));
    let source = "class A { x: Int; A(x: Int) { this.x = x; } fun f(): Int { return x; } }";
    assert!(matches!(target(source, "x"), Target::Field(_)));
    let source = "x: Int = 1; fun f(): Int { x: Int = 2; return x; }";
    assert!(matches!(target(source, "x"), Target::Local(_)));
}

#[test]
fn members() {
    let source = "class A { size: Int; A(size: Int) { this.size = size; } fun size(): Int { return size; } }";
    assert!(matches!(target(source, "size"), Target::Field(_)));
    let source = "class A { size: Int; A(size: Int) { this.size = size; } fun size(): Int { return size(); } }";
    assert!(matches!(target(source, "size"), Target::Method(_)));
    // Inside a constructor, its parameter comes first.
    let source = "class A { n: Int; A(n: Int) { this.n = n; } }";
    let parameter = source.find("n: Int)").unwrap();
    assert_eq!(target(source, "n").declaration().unwrap().start, parameter);
    let source = "class A { n: Int; A(n: Int) { this.n = n; } fun f(): Int { return n; } }";
    let field = source.find("n: Int;").unwrap();
    assert_eq!(target(source, "n").declaration().unwrap().start, field);

    assert_valid("open class A { x: Int = 1; } class B : A { fun f(): Int { return x; } }");
    assert_valid("class A { fun f(): String { return toString(); } }");
    assert_valid("class E : Error { fun f(): Unit { println(message()); } }");
    assert_valid("class A : B { n: Int; A(n: Int) { super(n); this.n = n; } } open class B { m: Int; B(m: Int) { this.m = m; } }");
    // Nothing is known about a wrong import, so only the import is an error.
    let wrong = "import a.B; class A : B { fun f(): Unit { inherited(); } }";
    assert_eq!(errors(wrong), [(Code::WrongImport, "a")]);
    assert_valid("class A : A { fun f(): Unit { } }"); // for the type checker
    assert_eq!(
        errors("class A { fun f(): Unit { missing(); } }"),
        [(Code::UnknownName, "missing")]
    );
}

#[test]
fn top_level_order_does_not_matter() {
    assert_valid("fun f(): A { return g(); } fun g(): A { return A(); } class A;");
}

#[test]
fn types() {
    assert_valid("class A<T: Comparable> { x: T; A(x: T) { this.x = x; } fun f<U>(y: U): (T, U) { return (x, y); } }");
    assert_valid("class A<T: B<U>, U>; interface B<T> { }");
    assert_valid("data class A(next: This?) : Comparable<This>;");
    assert_valid("interface I { fun f(other: This): Int; }");
    let wrong = "import a.b.*; fun f(x: Something): Unit { other(x); }";
    assert_eq!(errors(wrong), [(Code::WrongImport, "a.b")]);
    assert_valid("import std.List as Items; fun f(x: Items<Int>): Unit { Items.of(1); }");
    assert_valid("import std.*; import std.List; fun f(x: std.List<Int>): List<Int> { return x; }");
    let unknown = |name| vec![(Code::UnknownType, name)];
    assert_eq!(errors("fun f(x: T): Unit { }"), unknown("T"));
    assert_eq!(errors("class A<T>; fun f(x: T): Unit { }"), unknown("T"));
    assert_eq!(
        errors("fun f(x: List<Missing>?): Unit { }"),
        unknown("Missing")
    );
    assert_eq!(
        errors("fun g(): Unit { } fun f(x: g): Unit { }"),
        unknown("g")
    );
    assert_eq!(
        errors("fun f(x: std.io.Console): Unit { }"),
        unknown("std.io.Console")
    );
    let outside = "fun f(x: This): Unit { this; }";
    let expected = [(Code::OutsideType, "This"), (Code::OutsideType, "this")];
    assert_eq!(errors(outside), expected);
}

#[test]
fn views_name_a_parameter() {
    assert_valid("fun f(a: String, b: String): view(a) String { return a; }");
    assert_valid("fun f(a: String, b: String): view(a, b) String { return a; }");
    assert_eq!(
        errors("fun f(a: String): view(a, b) String { return a; }"),
        [(Code::UnknownViewSource, "b")]
    );
    assert_eq!(
        errors("fun f(a: String): view(b) String { return a; }"),
        [(Code::UnknownViewSource, "b")]
    );
}

#[test]
fn duplicates() {
    let duplicate = |name| vec![(Code::DuplicateName, name)];
    assert_eq!(errors("class A; enum A { B }"), duplicate("A"));
    let import = "import std.List; class List; fun f(): Unit { }";
    assert_eq!(errors(import), duplicate("List"));
    assert_eq!(
        errors("class A { fun f(): Unit { } fun f(): Unit { } }"),
        duplicate("f")
    );
    assert_eq!(
        errors("class A { x: Int = 1; x: Int = 2; }"),
        duplicate("x")
    );
    assert_eq!(errors("data class A(x: Int, x: Int);"), duplicate("x"));
    assert_eq!(errors("enum A { B, B }"), duplicate("B"));
    assert_eq!(errors("enum A { B(x: Int, x: Int) }"), duplicate("x"));
    assert_eq!(errors("fun f<T, T>(): Unit { }"), duplicate("T"));
    assert_eq!(
        errors("class A<T> { fun f<T>(): Unit { } }"),
        duplicate("T")
    );
    assert_valid("interface Comparable { }"); // hides the standard one
}

#[test]
fn variants() {
    let shape = "enum Shape { Circle(r: Int), Empty; fun f(): Int { return match (this) \
                 { Shape.Circle(r) -> r, Shape.Empty -> 0 }; } }";
    assert_valid(shape);
    let with = |code: &str| format!("{shape} fun g(s: Shape): Int {{ {code} }}");
    assert_valid(&with(
        "return match (s) { Shape.Circle(r) -> r, Shape.Empty -> 0 };",
    ));
    assert_valid(&with("return match (s) { other -> 1 };"));
    let unknown = |name| vec![(Code::UnknownVariant, name)];
    let source = with("return match (s) { Circle(r) -> r, _ -> 0 };");
    assert_eq!(errors(&source), unknown("Circle"));
    // Would otherwise be a variable that matches everything.
    let source = with("return match (s) { Empty -> 0, _ -> 1 };");
    assert_eq!(errors(&source), unknown("Empty"));
    assert_eq!(errors(&with("Shape.Square; return 0;")), unknown("Square"));
    let source = with("return match (s) { Shape.Square -> 0, _ -> 1 };");
    assert_eq!(errors(&source), unknown("Square"));
}

#[test]
fn advice() {
    let source = include_str!("unknown.rob");
    let mut out = String::new();
    for error in resolved(source).errors {
        let _ = writeln!(
            out,
            "{}",
            rob_diagnostics::to_text(&Files::one("unknown.rob"), source, &error)
        );
    }
    insta::assert_snapshot!(out);
}
