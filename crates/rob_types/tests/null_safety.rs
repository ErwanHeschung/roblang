//! What can be done with a value that can be absent, and where the compiler knows it exists.

use rob_diagnostics::Code::{self, *};
use rob_parser::parse_file;
use rob_resolve::resolve;
use rob_types::check;

const TYPES: &str = r#"
    class User(name: String, mut age: Int?, boss: User2?) {
        static mut last: Int? = null;
        fun id(): Int { return 1; }
        mut fun reset(): Unit { age = null; }
        fun own(): Int { return if (age != null) { age } else { 0 }; }
        fun other(): Int { if (this.age != null) { return age; } return 0; }
        mut fun calls() { if (age != null) { id(); use(age); } }
    }
    class User2(name: String?);
    interface Shape { } class Circle(r: Int) : Shape;
    fun use(n: Int) { } fun change(mut n: Int?) { } fun find(): Int? { return 1; }
    fun text(s: String) { } fun swap(mut u: User) { } fun later(f: () -> Int) { }
"#;
const PARAMS: &str = "o: Int?, mut m: Int?, u: User, mut w: User, ou: User?, b: Bool, \
                      list: List<Int>?, s: Shape, sh: shared User, n: Int, nested: String??";

fn errors(source: &str) -> Vec<(Code, String)> {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    let errors = check(source, &parsed.file, &resolved).errors;
    let text = |e: &rob_diagnostics::Diagnostic| source[e.span.start..e.span.end].to_owned();
    errors.iter().map(|e| (e.code, text(e))).collect()
}

fn check_all(accepted: &[&str], rejected: &[(&str, Code, &str)]) {
    let with = |statement: &str| format!("{TYPES} fun f({PARAMS}) {{ {statement} }}");
    for statement in accepted {
        assert_eq!(errors(&with(statement)), [], "{statement}");
    }
    for (statement, code, text) in rejected {
        let expected = [(*code, (*text).to_owned())];
        assert_eq!(errors(&with(statement)), expected, "{statement}");
    }
}

#[test]
fn optional_values() {
    check_all(
        &[
            "x: Int? = 1; y: Int? = null; z: Int? = None; a: Int? = Some(1);",
            "x: Int = o ?: 0; y: Int = o!!; z: String? = ou?.name; a: Int = ou?.age ?: 0;",
            "x: Int? = ou?.age; y: Int? = ou?.boss?.name?.length();",
            "match (o) { Some(x) -> use(x), None -> {} }",
            "match (nested) { None -> {}, Some(None) -> {}, Some(Some(v)) -> text(v) }",
            "o == 1; o == null; o != None; println(\"${o}\");",
        ],
        &[
            ("x: Int = null;", TypeMismatch, "null"),
            ("x: Int = None;", TypeMismatch, "None"),
            ("x: Int = o;", TypeMismatch, "o"),
            ("x: String? = nested;", TypeMismatch, "nested"),
            ("use(o);", TypeMismatch, "o"),
            ("use(null);", TypeMismatch, "null"),
            ("use(find());", TypeMismatch, "find()"),
            ("use(ou?.id());", TypeMismatch, "ou?.id()"),
            ("x: List<Int> = List.of(1, null);", TypeMismatch, "null"),
            ("x: Int = o ?: null;", TypeMismatch, "o ?: null"),
            ("x: Int = if (b) { 1 } else { null };", TypeMismatch, "null"),
            ("o + 1;", InvalidOperands, "o + 1"),
            ("o < 1;", InvalidOperands, "o < 1"),
            ("-o;", InvalidOperands, "-o"),
            ("if (o) { }", TypeMismatch, "o"),
            ("ou.name;", UnknownMember, "name"),
            ("ou.id();", UnknownMember, "id"),
            ("ou?.boss?.nme;", UnknownMember, "nme"),
            ("ou.age = 1;", UnknownMember, "age"),
            ("ou?.name.length();", UnknownMember, "length"),
            ("o.toString();", UnknownMember, "toString"),
            ("for (x: Int in list) { }", TypeMismatch, "list"),
            ("n!!;", NotOptional, "n!!"),
            ("n ?: 1;", NotOptional, "n"),
            ("u?.name;", NotOptional, "u"),
            ("n == null;", InvalidOperands, "n == null"),
            ("match (n) { null -> {}, _ -> {} }", TypeMismatch, "null"),
            (
                "match (n) { Some(x) -> {}, _ -> {} }",
                TypeMismatch,
                "Some(x)",
            ),
            (
                "match (o) { Some(x) -> x.length(), None -> 0 };",
                UnknownMember,
                "length",
            ),
            ("w.boss = null;", NotMutable, "boss"),
            ("w.age = \"x\";", TypeMismatch, "\"x\""),
        ],
    );
}

#[test]
fn conditions() {
    check_all(
        &[
            "if (o != null) { use(o); }",
            "if (null != o) { use(o); }",
            "if (o != None) { use(o); }",
            "if (o == null) { } else { use(o); }",
            "if (!(o == null)) { use(o); }",
            "if (o != null && m != null) { use(o + m); }",
            "if (o != null && o > 3) { }",
            "if (o == null || o > 3) { }",
            "if (o == null || m == null) { return; } use(o + m);",
            "if (o == null) { return; } use(o);",
            "x: Int = if (o != null) { o } else { 0 };",
            "x: Int = o ?: return; use(o);",
            "o!!; use(o);",
            "while (m != null) { use(m); m = null; }",
            "while (o == null) { } use(o);",
            "if (s is Circle) { use(s.r); }",
            "if (o is Int) { use(o); }",
            "if (!(s is Circle)) { return; } use(s.r);",
            "if (nested != null) { x: String? = nested; }",
        ],
        &[
            ("if (o == null) { use(o); }", TypeMismatch, "o"),
            ("if (o != null) { } use(o);", TypeMismatch, "o"),
            ("if (o != null || b) { use(o); }", TypeMismatch, "o"),
            ("if (o == null && b) { return; } use(o);", TypeMismatch, "o"),
            ("if (o != null) { } else { use(o); }", TypeMismatch, "o"),
            ("if (o > 3 && o != null) { }", InvalidOperands, "o > 3"),
            (
                "if (o == null) { if (b) { return; } } use(o);",
                TypeMismatch,
                "o",
            ),
            (
                "while (o == null) { if (b) { break; } } use(o);",
                TypeMismatch,
                "o",
            ),
            ("ou?.id() == o!!; use(o); b && o!! > 1;", NotOptional, "o!!"),
            ("b && o!! > 1; use(o);", TypeMismatch, "o"),
            ("x: Int = m ?: o!!; use(o);", TypeMismatch, "o"),
            ("s.r;", UnknownMember, "r"),
            ("if (s is Circle) { } s.r;", UnknownMember, "r"),
            (
                "if (nested != null) { text(nested); }",
                TypeMismatch,
                "nested",
            ),
        ],
    );
}

#[test]
fn assignments() {
    check_all(
        &[
            "m = 3; use(m);",
            "if (m == null) { m = 3; } use(m);",
            "if (b) { m = 1; } else { m = 2; } use(m);",
            "match (n) { 1 -> { m = 1; }, _ -> { m = 2; } } use(m);",
            "match (n) { 1 -> { m = 1; }, _ -> { return; } } use(m);",
            "if (m != null) { m += 1; use(m); }",
            "mut x: Int? = null; x = 1; use(x);",
            "try { m = 1; } finally { } use(m);",
            "try { use(1); } catch (e: IoError) { return; } if (o != null) { use(o); }",
        ],
        &[
            ("if (m != null) { m = null; use(m); }", TypeMismatch, "m"),
            ("if (m != null) { m = o; use(m); }", TypeMismatch, "m"),
            (
                "if (m != null) { if (b) { m = null; } use(m); }",
                TypeMismatch,
                "m",
            ),
            ("if (b) { m = 1; } use(m);", TypeMismatch, "m"),
            (
                "match (n) { 1 -> { m = 1; }, _ -> { } } use(m);",
                TypeMismatch,
                "m",
            ),
            ("m += 1;", InvalidOperands, "m += 1"),
            (
                "if (m != null) { change(mut m); use(m); }",
                TypeMismatch,
                "m",
            ),
            // The body runs again after the change.
            (
                "if (m != null) { while (b) { use(m); m = null; } }",
                TypeMismatch,
                "m",
            ),
            (
                "if (m != null) { for (i: Int in 0..3) { use(m); m = null; } }",
                TypeMismatch,
                "m",
            ),
            (
                "if (m != null) { while (b) { m = null; } use(m); }",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { m = null; m = 2; } catch (e: IoError) { use(m); }",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { m = null; } finally { } use(m);",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { } finally { m = null; } use(m);",
                TypeMismatch,
                "m",
            ),
        ],
    );
}

#[test]
fn lambdas() {
    check_all(
        &[
            "if (o != null) { later(() -> o); }",
            "later(() -> { if (m != null) { return m; } return 0; });",
        ],
        &[
            // It can run after `m` changes.
            ("if (m != null) { later(() -> m); }", TypeMismatch, "m"),
            (
                "m = 1; g: () -> Unit = () -> { m = null; }; use(m);",
                TypeMismatch,
                "m",
            ),
            ("g: () -> Unit = () -> { o!!; }; use(o);", TypeMismatch, "o"),
        ],
    );
}

#[test]
fn fields() {
    check_all(
        &[
            "if (u.age != null) { use(u.age); }",
            "if (w.age != null) { use(w.age); w.id(); use(w.age); }",
            "w.age = 1; use(w.age);",
            "if (sh.age != null) { use(sh.age); }",
            "if (u.boss != null) { x: String? = u.boss.name; }",
            "if (u.boss != null && u.boss.name != null) { text(u.boss.name); }",
            "if (w.age != null) { w.age += 1; }",
        ],
        &[
            ("if (u.age != null) { use(w.age); }", TypeMismatch, "w.age"),
            (
                "if (w.age != null) { w.age = null; use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != null) { w = u; use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != null) { w.reset(); use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != null) { swap(mut w); use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != null) { while (b) { use(w.age); w.reset(); } }",
                TypeMismatch,
                "w.age",
            ),
            // Any function can change it.
            (
                "if (User.last != null) { use(User.last); }",
                TypeMismatch,
                "User.last",
            ),
        ],
    );
    let class = |body: &str| format!("{TYPES} class A(mut x: Int?, y: Int?) {{ {body} }}");
    for body in [
        "fun f() { if (x != null) { use(this.x); later(() -> x); } }",
        "mut fun f() { if (y != null) { g(); } } mut fun g() { x = 1; use(x); }",
    ] {
        assert_eq!(errors(&class(body)), [], "{body}");
    }
    for body in [
        "mut fun f() { if (x != null) { g(); use(x); } } mut fun g() { }",
        "mut fun f() { if (x != null) { this.g(); use(x); } } mut fun g() { }",
        "mut fun f() { if (this.x != null) { x = null; use(x); } }",
        "mut fun f() { if (x != null) { later(() -> x); } }",
    ] {
        assert_eq!(
            errors(&class(body)),
            [(TypeMismatch, "x".to_owned())],
            "{body}"
        );
    }
}
