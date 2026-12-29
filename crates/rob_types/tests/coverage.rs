//! A `match` covers every case, and a variable has a value before it is read.

use rob_diagnostics::{Code, Diagnostic};
use rob_parser::parse_file;
use rob_resolve::resolve;
use rob_types::check;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    check(source, &parsed.file, &resolved).errors
}

fn errors(source: &str) -> Vec<(Code, String)> {
    let text = |e: Diagnostic| (e.code, source[e.span.start..e.span.end].to_owned());
    diagnostics(source).into_iter().map(text).collect()
}

const TYPES: &str = "enum Color { Red, Green, Blue } \
    enum Shape { Circle(r: Int), Rect(w: Int, h: Int), Empty } \
    enum Tree { Leaf, Node(left: shared Tree, right: shared Tree) } \
    fun use(n: Int): Unit { } fun change(mut n: Int): Unit { }";

/// The message for an incomplete `match`, or `None`.
fn missing(params: &str, code: &str) -> Option<String> {
    let source = format!("{TYPES} fun f({params}): Unit {{ {code}; }}");
    let errors = diagnostics(&source);
    assert!(errors.len() <= 1, "{code}: {errors:?}");
    let error = errors.into_iter().next()?;
    assert_eq!(error.code, Code::IncompleteMatch, "{code}");
    Some(error.message)
}

#[test]
fn complete_matches() {
    for (params, code) in [
        ("c: Color", "match (c) { Color.Red -> 1, Color.Green -> 2, Color.Blue -> 3 }"),
        ("c: Color", "match (c) { Color.Red -> 1, _ -> 2 }"),
        ("c: Color", "match (c) { Color.Red -> 1, other -> 2 }"),
        ("s: Shape", "match (s) { Shape.Circle(r) -> 1, Shape.Rect(w, _) -> 2, Shape.Empty -> 3 }"),
        ("s: Shape", "match (s) { Shape.Rect(0, _) -> 1, Shape.Rect(_, h) -> 2, Shape.Circle(_) -> 3, Shape.Empty -> 4 }"),
        ("s: shared Shape", "match (s) { Shape.Circle(r) -> 1, _ -> 2 }"),
        ("o: Int?", "match (o) { Some(x) -> x, None -> 0 }"),
        ("o: Int??", "match (o) { None -> 0, Some(None) -> 1, Some(Some(x)) -> 2 }"),
        ("o: Bool?", "match (o) { Some(true) -> 0, Some(false) -> 1, None -> 2 }"),
        ("b: Bool", "match (b) { true -> 1, false -> 0 }"),
        ("a: Bool, b: Bool", "match ((a, b)) { (true, _) -> 1, (_, true) -> 2, (false, false) -> 3 }"),
        ("n: Int", "match (n) { 0 -> 1, x if (x > 0) -> 2, _ -> 3 }"),
        ("n: Int", "match (n) { x -> x }"),
        ("t: Tree", "match (t) { Tree.Leaf -> 0, Tree.Node(l, r) -> 1 }"),
    ] {
        assert_eq!(missing(params, code), None, "{code}");
    }
}

#[test]
fn incomplete_matches() {
    for (params, code, cases) in [
        (
            "c: Color",
            "match (c) { Color.Red -> 1 }",
            "Color.Green', 'Color.Blue",
        ),
        (
            "c: Color",
            "match (c) { Color.Red -> 1, x if (true) -> 2 }",
            "Color.Green', 'Color.Blue",
        ),
        (
            "s: Shape",
            "match (s) { Shape.Empty -> 1 }",
            "Shape.Circle(_)', 'Shape.Rect(_, _)",
        ),
        (
            "s: Shape",
            "match (s) { Shape.Circle(1) -> 1, Shape.Rect(_, _) -> 2, Shape.Empty -> 3 }",
            "Shape.Circle(_)",
        ),
        ("o: Int?", "match (o) { Some(x) -> x }", "None"),
        (
            "o: Int?",
            "match (o) { Some(1) -> 1, None -> 0 }",
            "Some(_)",
        ),
        (
            "o: Int??",
            "match (o) { None -> 0, Some(Some(x)) -> 2 }",
            "Some(None)",
        ),
        (
            "o: Color?",
            "match (o) { None -> 0, Some(Color.Red) -> 2 }",
            "Some(Color.Green)', 'Some(Color.Blue)",
        ),
        ("b: Bool", "match (b) { true -> 1 }", "false"),
        ("n: Int", "match (n) { 0 -> 1, 1 -> 2 }", "_"),
        ("n: Int", "match (n) { 0..=2147483647 -> 1 }", "_"),
        ("s: String", "match (s) { \"a\" -> 1 }", "_"),
        (
            "a: Bool, b: Bool",
            "match ((a, b)) { (true, _) -> 1, (_, true) -> 2 }",
            "(false, false)",
        ),
        (
            "a: Int, b: Bool",
            "match ((a, b)) { (0, _) -> 1, (_, true) -> 2 }",
            "(_, false)",
        ),
        // The values of the arms are not repeated.
        (
            "a: Int, o: Int?",
            "match ((a, o)) { (1, Some(_)) -> 1, (2..=5, _) -> 2, (_, Some(_)) -> 3 }",
            "(_, None)",
        ),
        (
            "t: Tree",
            "match (t) { Tree.Leaf -> 0, Tree.Node(Tree.Leaf, _) -> 1 }",
            "Tree.Node(Tree.Node(_, _), _)",
        ),
    ] {
        let expected = format!("this 'match' does not cover '{cases}'");
        assert_eq!(missing(params, code), Some(expected), "{code}");
    }
    // Inside its enum, a variant has a short name.
    let source = "enum E { A, B; fun f(): Int { return match (this) { E.A -> 1 }; } }";
    assert_eq!(
        diagnostics(source)[0].message,
        "this 'match' does not cover 'E.B'"
    );
    // A wrong pattern is reported alone.
    let source = "fun f(b: Bool): Unit { match (b) { 1 -> 1 }; }";
    assert_eq!(errors(source), [(Code::TypeMismatch, "1".to_owned())]);
}

fn in_function(code: &str) -> String {
    format!("{TYPES} fun f(b: Bool, n: Int, o: Int?): Unit {{ {code} }}")
}

#[test]
fn variables_with_a_value() {
    for code in [
        "x: Int; x = 1; use(x);",
        "x: Int; if (b) { x = 1; } else { x = 2; } use(x);",
        "x: Int; if (b) { x = 1; } else { return; } use(x);",
        "x: Int; match (n) { 0 -> { x = 1; }, _ -> { x = 2; } } use(x);",
        "x: Int; while (true) { x = 1; break; } use(x);",
        "x: Int; while (true) { if (b) { x = 1; break; } } use(x);",
        "x: Int; try { x = 1; } finally { } use(x);",
        "x: Int; try { } finally { x = 1; } use(x);",
        "x: Int; try { opened: File = try File.open(\"a\"); } catch (e: IoError) { return; } x = 1; use(x);",
        "while (b) { x: Int; x = 1; use(x); }",
        "mut x: Int; x = 1; x = 2; x += 1; use(x);",
        "mut x: Int; while (b) { x = 1; use(x); }",
        "x: Int?; x = None; use(x ?: 1);",
        "x: Int; x = n; g: () -> Int = () -> x;",
        "x: Int; while (b) { if (n > 1) { x = 1; return; } } x = 2; use(x);",
        // It is never read.
        "x: Int; if (b) { x = 1; }",
        "x: Int; y: Int = o ?: return; x = y; use(x);",
    ] {
        assert_eq!(errors(&in_function(code)), [], "{code}");
    }
}

#[test]
fn variables_without_a_value() {
    use Code::{MissingValue, NotMutable};
    for (code, expected, text) in [
        ("x: Int; use(x);", MissingValue, "x"),
        ("x: Int; if (b) { x = 1; } use(x);", MissingValue, "x"),
        (
            "x: Int; if (b) { x = 1; } else { } use(x); use(x);",
            MissingValue,
            "x",
        ),
        (
            "x: Int; match (n) { 0 -> { x = 1; }, _ -> { } } use(x);",
            MissingValue,
            "x",
        ),
        (
            "mut x: Int; while (b) { x = 1; } use(x);",
            MissingValue,
            "x",
        ),
        (
            "mut x: Int; for (i: Int in 0..n) { x = i; } use(x);",
            MissingValue,
            "x",
        ),
        (
            "x: Int; while (true) { if (b) { break; } x = 1; break; } use(x);",
            MissingValue,
            "x",
        ),
        (
            "x: Int; try { x = 1; } catch (e: IoError) { } use(x);",
            MissingValue,
            "x",
        ),
        (
            "x: Int; b && (if (b) { x = 1; true } else { true }); use(x);",
            MissingValue,
            "x",
        ),
        ("mut x: Int; x += 1;", MissingValue, "x"),
        ("mut x: Int; change(mut x);", MissingValue, "x"),
        ("x: Int; g: () -> Int = () -> x;", MissingValue, "x"),
        (
            "mut x: Int; g: () -> Unit = () -> { x = 1; }; use(x);",
            MissingValue,
            "x",
        ),
        ("x: Int?; use(x ?: 1);", MissingValue, "x"),
        // Without `mut`, it receives one value.
        ("x: Int; x = 1; x = 2;", NotMutable, "x"),
        ("x: Int; if (b) { x = 1; } x = 2;", NotMutable, "x"),
        ("x: Int; while (b) { x = 1; }", NotMutable, "x"),
        (
            "x: Int; while (b) { x = 1; if (n > 1) { continue; } break; }",
            NotMutable,
            "x",
        ),
        (
            "x: Int; while (b) { if (n > 1) { x = 1; break; } } x = 2;",
            NotMutable,
            "x",
        ),
        ("x: Int; g: () -> Unit = () -> { x = 1; };", NotMutable, "x"),
        (
            "x: Int; try { x = 1; } catch (e: IoError) { x = 2; }",
            NotMutable,
            "x",
        ),
    ] {
        let found = errors(&in_function(code));
        assert_eq!(found, [(expected, text.to_owned())], "{code}");
    }
}

#[test]
fn fields() {
    let class = |body: &str| format!("class A {{ b: Bool; x: Int; {body} }}");
    for body in [
        "A(b: Bool) { this.b = b; x = 1; }",
        "A(b: Bool) { this.b = b; this.x = 1; }",
        "A(b: Bool) { this.b = b; if (b) { x = 1; } else { x = 2; } }",
        "A(b: Bool) { this.b = b; if (b) { x = 1; return; } x = 2; }",
        "A(b: Bool) { this(b, 1); } A(b: Bool, x: Int) { this.b = b; this.x = x; }",
    ] {
        assert_eq!(errors(&class(body)), [], "{body}");
    }
    for body in [
        "A(b: Bool) { this.b = b; }",
        "A(b: Bool) { this.b = b; if (b) { x = 1; } }",
        "A(b: Bool) { this.b = b; if (b) { return; } x = 2; }",
    ] {
        let expected = [(Code::MissingValue, "A".to_owned())];
        assert_eq!(errors(&class(body)), expected, "{body}");
    }
    let without = "class A { b: Bool = true; x: Int; fun f(): Unit { } }";
    assert_eq!(errors(without), [(Code::MissingValue, "x".to_owned())]);
    // Each one reads the object, or a field, before it has its value.
    for (body, text) in [
        ("A() { b = this.x == 1; x = 1; }", "x"),
        ("A() { x = 1; f(); b = true; } fun f(): Unit { }", "f"),
        (
            "A() { x = 1; g(this); b = true; } static fun g(a: A): Unit { }",
            "this",
        ),
    ] {
        let expected = [(Code::MissingValue, text.to_owned())];
        assert_eq!(errors(&class(body)), expected, "{body}");
    }
}
