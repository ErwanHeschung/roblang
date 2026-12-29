//! What can be done with a value that can be absent, and where the compiler knows it exists.

use rob_diagnostics::Code::{self, *};
use rob_parser::parse_file;
use rob_resolve::resolve;
use rob_types::check;

const TYPES: &str = r#"
    class User {
    name: String;
    mut age: Int?;
    boss: User2?;
        static mut last: Int? = None;

    User(name: String, age: Int?, boss: User2?) {
        this.name = name;
        this.age = age;
        this.boss = boss;
    }

    fun id(): Int { return 1; }
        mut fun reset(): Unit { age = None; }
        fun own(): Int { return if (age != None) { age } else { 0 }; }
        fun other(): Int { if (this.age != None) { return age; } return 0; }
        mut fun calls(): Unit { if (age != None) { id(); use(age); } }
    }
    data class User2(name: String?);
    interface Shape { } data class Circle(r: Int) : Shape;
    fun use(n: Int): Unit { } fun change(mut n: Int?): Unit { } fun find(): Int? { return 1; }
    fun text(s: String): Unit { } fun swap(mut u: User): Unit { } fun later(f: () -> Int): Unit { }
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
    let with = |statement: &str| format!("{TYPES} fun f({PARAMS}): Unit {{ {statement} }}");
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
            "x: Int? = 1; y: Int? = None; a: Int? = Some(1);",
            "x: Int = o ?: 0; z: String? = ou?.name; a: Int = ou?.age ?: 0;",
            "x: Int? = ou?.age; y: Int? = ou?.boss?.name?.length();",
            "match (o) { Some(x) -> use(x), None -> {} }",
            "match (nested) { None -> {}, Some(None) -> {}, Some(Some(v)) -> text(v) }",
            "o == 1; o == None; println(\"${o}\");",
        ],
        &[
            ("x: Int = None;", TypeMismatch, "None"),
            ("x: Int = o;", TypeMismatch, "o"),
            ("x: String? = nested;", TypeMismatch, "nested"),
            ("use(o);", TypeMismatch, "o"),
            ("use(None);", TypeMismatch, "None"),
            ("use(find());", TypeMismatch, "find()"),
            ("use(ou?.id());", TypeMismatch, "ou?.id()"),
            ("x: List<Int> = List.of(1, None);", TypeMismatch, "None"),
            ("x: Int = o ?: None;", TypeMismatch, "o ?: None"),
            ("x: Int = if (b) { 1 } else { None };", TypeMismatch, "None"),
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
            ("n ?: 1;", NotOptional, "n"),
            ("u?.name;", NotOptional, "u"),
            ("n == None;", InvalidOperands, "n == None"),
            ("match (n) { None -> {}, _ -> {} }", TypeMismatch, "None"),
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
            ("w.boss = None;", NotMutable, "boss"),
            ("w.age = \"x\";", TypeMismatch, "\"x\""),
        ],
    );
}

#[test]
fn conditions() {
    check_all(
        &[
            "if (None != o) { use(o); }",
            "if (o != None) { use(o); }",
            "if (o == None) { } else { use(o); }",
            "if (!(o == None)) { use(o); }",
            "if (o != None && m != None) { use(o + m); }",
            "if (o != None && o > 3) { }",
            "if (o == None || o > 3) { }",
            "if (o == None || m == None) { return; } use(o + m);",
            "if (o == None) { return; } use(o);",
            "x: Int = if (o != None) { o } else { 0 };",
            "x: Int = o ?: return; use(o);",
            "o ?: panic(\"\"); use(o);",
            "while (m != None) { use(m); m = None; }",
            "while (o == None) { } use(o);",
            "if (s is Circle) { use(s.r); }",
            "if (o is Int) { use(o); }",
            "if (!(s is Circle)) { return; } use(s.r);",
            "if (nested != None) { x: String? = nested; }",
        ],
        &[
            ("if (o == None) { use(o); }", TypeMismatch, "o"),
            ("if (o != None) { } use(o);", TypeMismatch, "o"),
            ("if (o != None || b) { use(o); }", TypeMismatch, "o"),
            ("if (o == None && b) { return; } use(o);", TypeMismatch, "o"),
            ("if (o != None) { } else { use(o); }", TypeMismatch, "o"),
            ("if (o > 3 && o != None) { }", InvalidOperands, "o > 3"),
            (
                "if (o == None) { if (b) { return; } } use(o);",
                TypeMismatch,
                "o",
            ),
            (
                "while (o == None) { if (b) { break; } } use(o);",
                TypeMismatch,
                "o",
            ),
            (
                "ou?.id() == (o ?: return); use(o); b && (o ?: return) > 1;",
                NotOptional,
                "o",
            ),
            ("b && (o ?: return) > 1; use(o);", TypeMismatch, "o"),
            ("x: Int = m ?: o ?: return; use(o);", TypeMismatch, "o"),
            ("s.r;", UnknownMember, "r"),
            ("if (s is Circle) { } s.r;", UnknownMember, "r"),
            (
                "if (nested != None) { text(nested); }",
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
            "if (m == None) { m = 3; } use(m);",
            "if (b) { m = 1; } else { m = 2; } use(m);",
            "match (n) { 1 -> { m = 1; }, _ -> { m = 2; } } use(m);",
            "match (n) { 1 -> { m = 1; }, _ -> { return; } } use(m);",
            "if (m != None) { m += 1; use(m); }",
            "mut x: Int? = None; x = 1; use(x);",
            "try { m = 1; } finally { } use(m);",
            "try { opened: File = try File.open(\"a\"); } catch (e: IoError) { return; } if (o != None) { use(o); }",
        ],
        &[
            ("if (m != None) { m = None; use(m); }", TypeMismatch, "m"),
            ("if (m != None) { m = o; use(m); }", TypeMismatch, "m"),
            (
                "if (m != None) { if (b) { m = None; } use(m); }",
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
                "if (m != None) { change(mut m); use(m); }",
                TypeMismatch,
                "m",
            ),
            // The body runs again after the change.
            (
                "if (m != None) { while (b) { use(m); m = None; } }",
                TypeMismatch,
                "m",
            ),
            (
                "if (m != None) { for (i: Int in 0..3) { use(m); m = None; } }",
                TypeMismatch,
                "m",
            ),
            (
                "if (m != None) { while (b) { m = None; } use(m); }",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { m = None; m = 2; } catch (e: IoError) { use(m); }",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { m = None; } finally { } use(m);",
                TypeMismatch,
                "m",
            ),
            (
                "m = 1; try { } finally { m = None; } use(m);",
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
            "if (o != None) { later(() -> o); }",
            "later(() -> { if (m != None) { return m; } return 0; });",
        ],
        &[
            // It can run after `m` changes.
            ("if (m != None) { later(() -> m); }", TypeMismatch, "m"),
            (
                "m = 1; g: () -> Unit = () -> { m = None; }; use(m);",
                TypeMismatch,
                "m",
            ),
            (
                "g: () -> Unit = () -> { o ?: return; }; use(o);",
                TypeMismatch,
                "o",
            ),
        ],
    );
}

#[test]
fn fields() {
    check_all(
        &[
            "if (u.age != None) { use(u.age); }",
            "if (w.age != None) { use(w.age); w.id(); use(w.age); }",
            "w.age = 1; use(w.age);",
            "if (sh.age != None) { use(sh.age); }",
            "if (u.boss != None) { x: String? = u.boss.name; }",
            "if (u.boss != None && u.boss.name != None) { text(u.boss.name); }",
            "if (w.age != None) { w.age += 1; }",
        ],
        &[
            ("if (u.age != None) { use(w.age); }", TypeMismatch, "w.age"),
            (
                "if (w.age != None) { w.age = None; use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != None) { w = u; use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != None) { w.reset(); use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != None) { swap(mut w); use(w.age); }",
                TypeMismatch,
                "w.age",
            ),
            (
                "if (w.age != None) { while (b) { use(w.age); w.reset(); } }",
                TypeMismatch,
                "w.age",
            ),
            // Any function can change it.
            (
                "if (User.last != None) { use(User.last); }",
                TypeMismatch,
                "User.last",
            ),
        ],
    );
    let class = |body: &str| {
        format!("{TYPES} class A {{ mut x: Int?; y: Int?; A(x: Int?, y: Int?) {{ this.x = x; this.y = y; }} {body} }}")
    };
    for body in [
        "fun f(): Unit { if (x != None) { use(this.x); later(() -> x); } }",
        "mut fun f(): Unit { if (y != None) { g(); } } mut fun g(): Unit { x = 1; use(x); }",
    ] {
        assert_eq!(errors(&class(body)), [], "{body}");
    }
    for body in [
        "mut fun f(): Unit { if (x != None) { g(); use(x); } } mut fun g(): Unit { }",
        "mut fun f(): Unit { if (x != None) { this.g(); use(x); } } mut fun g(): Unit { }",
        "mut fun f(): Unit { if (this.x != None) { x = None; use(x); } }",
        "mut fun f(): Unit { if (x != None) { later(() -> x); } }",
    ] {
        assert_eq!(
            errors(&class(body)),
            [(TypeMismatch, "x".to_owned())],
            "{body}"
        );
    }
}
