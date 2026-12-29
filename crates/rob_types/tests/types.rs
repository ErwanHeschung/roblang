use std::fmt::Write;
use std::fs;
use std::path::Path;

use rob_diagnostics::Code;
use rob_parser::parse_file;
use rob_resolve::resolve;
use rob_span::Files;
use rob_types::{check, Checked, Dispatch};

fn checked(source: &str) -> Checked {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    check(source, &parsed.file, &resolved)
}

/// The error codes, with the text they point to.
fn errors(source: &str) -> Vec<(Code, &str)> {
    let errors = checked(source).errors;
    let show = |e: &rob_diagnostics::Diagnostic| (e.code, &source[e.span.start..e.span.end]);
    errors.iter().map(show).collect()
}

const PARAMS: &str =
    "fun f(i: Int, l: Long, x: Double, b: Bool, s: String, c: Char, o: Int?): Unit";

fn accept(statements: &[&str]) {
    for statement in statements {
        let source = format!("{PARAMS} {{ {statement} }}");
        assert_eq!(errors(&source), [], "{statement}");
    }
}

/// Each statement must give one error, with this code and this position.
fn reject(statements: &[(&str, Code, &str)]) {
    for (statement, code, text) in statements {
        let source = format!("{PARAMS} {{ {statement} }}");
        assert_eq!(errors(&source), [(*code, *text)], "{statement}");
    }
}

/// It used to never end.
#[test]
fn type_parameters_that_limit_each_other() {
    for (params, bounds) in [("T : T", &["T"][..]), ("T : U, U : T", &["U", "T"])] {
        let source = format!("fun f<{params}>(x: T): Unit {{ y: Int = x; }}");
        let bounds = bounds.iter().map(|bound| (Code::UnsatisfiedBound, *bound));
        let expected: Vec<_> = bounds.chain([(Code::TypeMismatch, "x")]).collect();
        assert_eq!(errors(&source), expected, "{params}");
    }
}

#[test]
fn reference_programs() {
    for dir in ["../../examples", "../../std"] {
        for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "rob") {
                let source = fs::read_to_string(&path).unwrap();
                let mut errors = checked(&source).errors;
                if dir.ends_with("std") {
                    // Only signatures until M5, without those of the interfaces.
                    let expected = [Code::InvalidBody, Code::MissingMethod];
                    errors.retain(|error| !expected.contains(&error.code));
                }
                assert_eq!(errors, [], "{}", path.display());
            }
        }
    }
}

#[test]
fn types_of_expressions() {
    let source = include_str!("../../../examples/02_fibonacci.rob");
    let mut out = String::new();
    for (span, ty) in checked(source).types {
        let _ = writeln!(out, "{}: {ty}", &source[span.start..span.end]);
    }
    insta::assert_snapshot!(out);
}

#[test]
fn messages() {
    let source = include_str!("wrong.rob");
    let mut out = String::new();
    for error in checked(source).errors {
        let _ = writeln!(
            out,
            "{}",
            rob_diagnostics::to_text(&Files::one("wrong.rob"), source, &error)
        );
    }
    insta::assert_snapshot!(out);
}

/// Names of other languages.
#[test]
fn foreign_members() {
    let source = include_str!("foreign.rob");
    let mut out = String::new();
    for error in checked(source).errors {
        let fixes = error.fixes.iter().map(|fix| &fix.title);
        let advice: Vec<&String> = error.help.iter().chain(fixes).collect();
        let _ = writeln!(out, "{}\n    {advice:?}", error.message);
    }
    insta::assert_snapshot!(out);
}

#[test]
fn literals() {
    accept(&[
        "a: Byte = 127; d: Byte = -128; e: Short = -32768;",
        "a: Long = 9223372036854775807; d: Long = -9223372036854775808;",
        "a: Int = 1 + 2 * 3; d: Double = 1; e: Float = 1.5; g: Float = 1 + 0.5;",
        "a: Int? = 1; d: Int? = None; e: Int?? = Some(None); g: Int?? = 1;",
        "a: (Byte, Double) = (1, 2); d: Char = 'x'; e: Bool = true; g: Unit = ();",
        "x + 1; l + 1; 1 + i; -i; i * (2 + 3); i == 0; o == 0; 1 < x;",
    ]);
    use Code::{InvalidOperands, LiteralOutOfRange, TypeMismatch};
    reject(&[
        ("a: Byte = 128;", LiteralOutOfRange, "128"),
        ("a: Byte = -129;", LiteralOutOfRange, "-129"),
        ("a: Int = 2147483648;", LiteralOutOfRange, "2147483648"),
        (
            "9223372036854775808;",
            LiteralOutOfRange,
            "9223372036854775808",
        ),
        ("a: Float = 16777217;", LiteralOutOfRange, "16777217"),
        ("i + 3000000000;", LiteralOutOfRange, "3000000000"),
        ("a: Int = 1.0;", TypeMismatch, "1.0"),
        ("a: Int = 'x';", TypeMismatch, "'x'"),
        ("a: Bool = 1;", TypeMismatch, "1"),
        ("a: Int = None;", TypeMismatch, "None"),
        ("a: (Int, Int) = (1, \"x\");", TypeMismatch, "(1, \"x\")"),
        ("i + 1.5;", InvalidOperands, "i + 1.5"),
    ]);
}

#[test]
fn operators() {
    accept(&[
        "i + i; l % l; x / x; s + s; i < i; c < c; s < s; b && !b || b; b == b;",
        "o == None; None != o; o == i; (1, s) == (l, s); a: Int = o ?: 0;",
        "for (n: Int in 0..i) { }",
        "i & i | i ^ ~i; l << i >> 3 >>> i; i & 1 == 0; a: Byte = 1 << 3 & 5; m: Int = 1 << 3 & i;",
        "a: Int = 0xFFFFFFFF; m: Long = 0xFFFFFFFFFFFFFFFF; mut n: Long = 1; n <<= i; n &= 0xF;",
    ]);
    use Code::{InvalidCast, InvalidOperands, NoSuchElement, NotOptional, TypeMismatch};
    reject(&[
        ("i + l;", InvalidOperands, "i + l"),
        ("i < l;", InvalidOperands, "i < l"),
        ("i == l;", InvalidOperands, "i == l"),
        ("i == None;", InvalidOperands, "i == None"),
        ("s == i;", InvalidOperands, "s == i"),
        ("s + i;", InvalidOperands, "s + i"),
        ("s - s;", InvalidOperands, "s - s"),
        ("b < b;", InvalidOperands, "b < b"),
        ("o + 1;", InvalidOperands, "o + 1"),
        ("-s;", InvalidOperands, "-s"),
        ("!i;", TypeMismatch, "i"),
        ("b & b;", InvalidOperands, "b & b"),
        ("x | x;", InvalidOperands, "x | x"),
        ("i ^ l;", InvalidOperands, "i ^ l"),
        ("i << l;", InvalidOperands, "i << l"),
        ("x << 1;", InvalidOperands, "x << 1"),
        ("~b;", InvalidOperands, "~b"),
        ("i << 32;", Code::LiteralOutOfRange, "32"),
        ("i >>> -1;", Code::LiteralOutOfRange, "-1"),
        (
            "a: Int = 0x1FFFFFFFF;",
            Code::LiteralOutOfRange,
            "0x1FFFFFFFF",
        ),
        (
            "a: Int = -0xFFFFFFFF;",
            Code::LiteralOutOfRange,
            "-0xFFFFFFFF",
        ),
        ("a: Byte = 0xFF;", Code::LiteralOutOfRange, "0xFF"),
        ("b && i;", TypeMismatch, "i"),
        ("0..l;", TypeMismatch, "l"),
        ("i ?: 1;", NotOptional, "i"),
        ("o ?: s;", TypeMismatch, "s"),
        ("i as Long;", InvalidCast, "i as Long"),
        ("(i, l).2;", NoSuchElement, "(i, l).2"),
        ("i.0;", NoSuchElement, "i.0"),
    ]);
}

#[test]
fn control_flow() {
    accept(&[
        "a: Int = if (b) { 1 } else { return; };",
        "a: Int = match (i) { 0 -> 1, n if n > 2 -> n, _ -> panic(\"no\") };",
        "a: Int? = if (b) { 1 } else { None };",
        "if (b) { 1 } else { \"x\" }; match (i) { 0 -> 1, _ -> \"x\" };",
        "match ((i, o)) { (0, None) -> 1, (_, Some(n)) -> n, _ -> 2 };",
    ]);
    use Code::{TypeMismatch, WrongArguments};
    reject(&[
        ("if (i) { }", TypeMismatch, "i"),
        ("while (s) { }", TypeMismatch, "s"),
        ("a: Int = if (b) { 1 } else { s };", TypeMismatch, "s"),
        ("a: Int = if (b) { 1 } else { };", TypeMismatch, "}"),
        ("a: Int = match (i) { 0 -> s, _ -> 1 };", TypeMismatch, "s"),
        (
            "match ((i, s)) { (x, \"a\") | (_, x) -> 1 };",
            TypeMismatch,
            "x",
        ),
        ("(if (b) { i } else { s }) == i;", TypeMismatch, "{ s }"),
        ("match (i) { \"x\" -> 1, _ -> 2 };", TypeMismatch, "\"x\""),
        (
            "match (i) { Some(n) -> n, _ -> 2 };",
            TypeMismatch,
            "Some(n)",
        ),
        ("match (o) { 1 -> 1, _ -> 2 };", TypeMismatch, "1"),
        (
            "match (o) { Some(n, m) -> 1, _ -> 2 };",
            WrongArguments,
            "Some(n, m)",
        ),
        ("match (i) { (a, d) -> 1, _ -> 2 };", TypeMismatch, "(a, d)"),
        ("for (n: Long in 0..3) { }", TypeMismatch, "0..3"),
        ("for (n: Int in i) { }", TypeMismatch, "i"),
        ("return 1;", TypeMismatch, "1"),
    ]);
}

#[test]
fn missing_return() {
    for body in [
        "return 1;",
        "if (b) { return 1; } else { return 2; }",
        "if (b) { return 1; } return 2;",
        "while (true) { }",
        "while (true) { while (b) { break; } }",
        "panic(\"no\");",
        "try { file: File = try File.open(\"a\"); return 1; } catch (e: Error) { return 2; }",
        "match (b) { true -> return 1, _ -> return 2 };",
        "return if (b) { 1 } else { 2 };",
    ] {
        let source = format!("fun f(b: Bool): Int {{ {body} }}");
        assert_eq!(errors(&source), [], "{body}");
    }
    for body in [
        "",
        "if (b) { return 1; }",
        "while (b) { return 1; }",
        "while (true) { if (b) { break; } }",
        "try { return 1; } catch (e: Error) { }",
        "1;",
    ] {
        let source = format!("fun f(b: Bool): Int {{ {body} }}");
        assert_eq!(errors(&source), [(Code::MissingReturn, "f")], "{body}");
    }
    let nested = "fun f(b: Bool): Int { if (b) { return 1; } else { b; } }";
    assert_eq!(errors(nested), [(Code::TypeMismatch, "}")]);
    assert_eq!(
        errors("fun f(): Int { return; }"),
        [(Code::TypeMismatch, "return")]
    );
}

#[test]
fn calls() {
    let with = |call: &str| {
        format!("fun g(a: Int, z: Long = 0): Int {{ return a; }} fun f(): Unit {{ {call} }}")
    };
    for call in [
        "g(1);",
        "g(1, 2);",
        "g(z = 2, a = 1);",
        "n: Int = g(1);",
        "k: (Int) -> Int = (y: Int) -> y; k(1);",
        "k: (Int) -> Unit = (y: Int) -> y;",
        "assert(true); assert(true, \"x\");",
    ] {
        assert_eq!(errors(&with(call)), [], "{call}");
    }
    use Code::{NotCallable, TypeMismatch, WrongArguments};
    for (call, code, text) in [
        ("g();", WrongArguments, "g"),
        ("g(1, 2, 3);", WrongArguments, "g"),
        ("g(1, a = 2);", WrongArguments, "g"),
        ("g(b = 1);", WrongArguments, "g"),
        ("g(\"x\");", TypeMismatch, "\"x\""),
        ("n: String = g(1);", TypeMismatch, "g(1)"),
        ("n: Int = 1; n(2);", NotCallable, "n"),
        (
            "k: (Int) -> Int = (y: Int) -> y; k(1, 2);",
            WrongArguments,
            "k",
        ),
        (
            "k: (Int) -> Int = (y: Int) -> \"x\";",
            TypeMismatch,
            "\"x\"",
        ),
        (
            "k: (Int) -> Int = (y: Long) -> 1;",
            TypeMismatch,
            "(y: Long) -> 1",
        ),
    ] {
        assert_eq!(errors(&with(call)), [(code, text)], "{call}");
    }
}

#[test]
fn overloads() {
    let with = |call: &str| {
        format!(
            "fun g(a: Int): Int {{ return a; }} fun g(a: Int?): String {{ return \"\"; }} \
             fun g(a: String, b: Int): Bool {{ return true; }} \
             fun h(a: Int): Unit {{ }} fun h(a: Long): Unit {{ }} \
             fun f(i: Int, o: Int?): Unit {{ {call} }}"
        )
    };
    for call in [
        "r: Int = g(i);",
        "r: Int = g(1);",
        "r: String = g(o);",
        "r: String = g(None);",
        "r: Bool = g(\"x\", 1);",
        "h(i); h(i.toLong()); h(3000000000);",
    ] {
        assert_eq!(errors(&with(call)), [], "{call}");
    }
    assert_eq!(errors(&with("h(1);")), [(Code::AmbiguousCall, "h")]);
    assert_eq!(errors(&with("g(true);")), [(Code::NoOverload, "g")]);
    assert_eq!(
        errors(&with("r: String = g(i);")),
        [(Code::TypeMismatch, "g(i)")]
    );
}

#[test]
fn optional_values() {
    accept(&[
        "if (o != None) { a: Int = o; }",
        "if (o == None) { return; } a: Int = o;",
        "if (o == None) { } else { a: Int = o; }",
        "if (o != None && o > 1) { a: Int = o; }",
        "if (o == None || o > 1) { return; } a: Int = o;",
        "mut p: Int? = o; while (p != None) { a: Int = p; p = None; }",
    ]);
    reject(&[
        ("a: Int = o;", Code::TypeMismatch, "o"),
        ("if (o != None) { } a: Int = o;", Code::TypeMismatch, "o"),
        (
            "if (o != None || b) { a: Int = o; }",
            Code::TypeMismatch,
            "o",
        ),
        (
            "mut p: Int? = o; if (p != None) { p = None; if (p != None) { } a: Int = p; }",
            Code::TypeMismatch,
            "p",
        ),
    ]);
}

#[test]
fn assignments() {
    accept(&[
        "mut a: Int = 1; a = 2; a += 1;",
        "a: Int; if (b) { a = 1; } else { a = 2; }",
    ]);
    reject(&[
        ("a: Int = 1; a = 2;", Code::NotMutable, "a"),
        ("i = 2;", Code::NotMutable, "i"),
        ("for (n: Int in 0..3) { n += 1; }", Code::NotMutable, "n"),
        ("mut a: Int = 1; a = s;", Code::TypeMismatch, "s"),
        ("mut a: Int = 1; a += l;", Code::InvalidOperands, "a += l"),
    ]);
    assert_eq!(
        errors("class A { mut n: Int = 0; fun f(): Unit { n = 1; } }"),
        []
    );
    assert_eq!(errors("class A { n: Int; A() { n = 1; } }"), []);
    let field = "class A { n: Int = 0; fun f(): Unit { n = 1; } }";
    assert_eq!(errors(field), [(Code::NotMutable, "n")]);
}

#[test]
fn named_types() {
    let with = |statement: &str| {
        format!(
            "interface I {{ }} open class A : I; class B : A; data class C<T>(x: T); \
             enum E {{ X(n: Int), Y }} fun f(a: A, b: B, i: I, s: shared A): Unit {{ {statement} }}"
        )
    };
    for statement in [
        "x: A = b; y: I = b; z: I = a; w: Any = 1; v: A = A();",
        "x: E = E.X(1); y: E = E.Y; match (x) { E.X(n) -> n + 1, E.Y -> 0 };",
        "x: Comparable = 1; y: C<Int> = C(1); z: shared A = s; w: A = s;",
    ] {
        assert_eq!(errors(&with(statement)), [], "{statement}");
    }
    use Code::{InvalidOperands, TypeMismatch, WrongArguments};
    for (statement, code, text) in [
        ("x: B = a;", TypeMismatch, "a"),
        ("x: A = i;", TypeMismatch, "i"),
        ("x: Int = A();", TypeMismatch, "A()"),
        ("x: shared A = a;", TypeMismatch, "a"),
        ("x: C<Int> = a;", TypeMismatch, "a"),
        ("a + a;", InvalidOperands, "a + a"),
        ("E.X(\"x\");", TypeMismatch, "\"x\""),
        ("E.X();", WrongArguments, "X"),
        ("match (a) { E.Y -> 1, _ -> 2 };", TypeMismatch, "E.Y"),
        ("x: Hashable = b;", TypeMismatch, "b"),
    ] {
        assert_eq!(errors(&with(statement)), [(code, text)], "{statement}");
    }
}

const CLASSES: &str = r#"
    class User {
    name: String;
    mut age: Int;
    private secret: Int;
        static mut count: Int = 0;

    User(name: String, age: Int, secret: Int = 0) {
        this.name = name;
        this.age = age;
        this.secret = secret;
    }

    static fun create(name: String): User { return User(name, count); }
        fun greet(): String { return "hi ${name} ${secret}"; }
        fun greet(other: User): String { return other.name + this.greet(); }
        private fun hidden(): Int { return secret; }
        fun peek(other: User): Int { return other.hidden() + other.secret; }
        mut fun rename(n: Int): Unit { age = n; this.age = n; }
    }
    open class Base<T> { value: T; Base(value: T) { this.value = value; } fun get(): T { return value; } fun own(): Int { return 1; } }
    class Child : Base<Int> { n: Int; Child(n: Int) { super(n); this.n = n; } fun twice(): Int { return get() + this.get() + super.own(); } }
    class Words : Iterable<String> { override fun each(): yields view String { yield "a"; } fun sizes(): yields Int { yield 1; } }
    data class Node<T>(value: T, next: shared Node<T>?);
    fun f(mut u: User, o: User?, c: Child, b: Base<String>, n: shared Node<Int>, w: Words, i: Int): Unit {
"#;

fn in_classes(statement: &str) -> String {
    format!("{CLASSES} {statement} }}")
}

#[test]
fn members() {
    for statement in [
        "a: String = u.name; u.age = 3; u.age += 1;",
        "a: String = u.greet(); d: String = u.greet(u); e: String = u.toString();",
        "a: User = User.create(\"x\"); User.count = 3;",
        "a: Int = c.get(); d: String = b.get(); e: Int = c.twice(); g: Int = c.n;",
        "a: String? = o?.name; d: String = o?.greet() ?: \"\"; if (o != None) { o.greet(); }",
        "a: Int = n.value; d: shared Node<Int>? = n.next;",
        "a: Long = i.toLong(); d: Int = \"x\".length(); e: Int = \"a,b\".split(\",\").size();",
        "a: List<Int> = List.of(1); d: List<Int> = a.map((x: Int) -> { if (x > 1) { return 0; } return x; });",
        "a: List<Int?> = List.of(None, Some(1)); d: List<List<Int>?> = List.of(None, Some(List.empty()));",
        "a: List<Int> = List.of(1, 2); d: Int = a.get(0); mut e: List<Long> = List.empty(); e.add(1);",
        "a: Map<String, Int> = Map.empty(); d: Int = a.get(\"x\") ?: 0;",
        "for (s: String in w) { } for (n: Int in w.sizes()) { }",
        "for (s: String in w) { } a: Map<String, Int> = Map.empty(); for (e: (String, Int) in a.entries()) { }",
        "a: List<Int> = List.of(1); d: List<String> = a.map((x: Int) -> \"${x}\");",
        "a: Int = i.compareTo(3); d: Bool = \"a\" == \"b\";",
    ] {
        assert_eq!(errors(&in_classes(statement)), [], "{statement}");
    }
    use Code::{
        InvalidOperands, NotCallable, NotMutable, NotOptional, PrivateMember, StaticAccess,
        TypeMismatch, UnknownMember, WrongArguments,
    };
    for (statement, code, text) in [
        ("u.nmae;", UnknownMember, "nmae"),
        ("u.gret();", UnknownMember, "gret"),
        ("u.greet;", UnknownMember, "greet"),
        ("u.name();", NotCallable, "name"),
        ("o.name;", UnknownMember, "name"),
        ("u?.name;", NotOptional, "u"),
        ("a: Int = u.name;", TypeMismatch, "u.name"),
        ("a: Int = b.get();", TypeMismatch, "b.get()"),
        ("u.rename(\"x\");", TypeMismatch, "\"x\""),
        ("u.rename();", WrongArguments, "rename"),
        ("u.name = \"x\";", NotMutable, "name"),
        ("u.age = \"x\";", TypeMismatch, "\"x\""),
        ("u.secret;", PrivateMember, "secret"),
        ("u.hidden();", PrivateMember, "hidden"),
        ("u.create(\"x\");", StaticAccess, "create"),
        ("User.greet();", StaticAccess, "greet"),
        ("User.missing();", UnknownMember, "missing"),
        ("i.length();", UnknownMember, "length"),
        ("i.toLong() + i;", InvalidOperands, "i.toLong() + i"),
        (
            "mut a: List<Int> = List.empty(); a.add(\"x\");",
            TypeMismatch,
            "\"x\"",
        ),
        ("a: List<Int> = List.of(1, \"x\");", TypeMismatch, "\"x\""),
        ("for (s: Int in w) { }", TypeMismatch, "w"),
        ("for (s: Int in u) { }", TypeMismatch, "u"),
    ] {
        assert_eq!(
            errors(&in_classes(statement)),
            [(code, text)],
            "{statement}"
        );
    }
}

#[test]
fn constructors() {
    for statement in [
        "a: User = User(\"x\", 1); d: User = User(age = 1, name = \"x\", secret = 2);",
        "a: Base<Long> = Base(1); d: Base<Int> = Base<Int>(1); e: Base<Int> = c;",
        "a: shared Node<Int>? = shared Node(1, None); d: Cell<Int?> = Cell(None);",
    ] {
        assert_eq!(errors(&in_classes(statement)), [], "{statement}");
    }
    use Code::{NotCallable, TypeMismatch, WrongArguments};
    for (statement, code, text) in [
        ("User(\"x\");", WrongArguments, "User"),
        ("User(1, 1);", TypeMismatch, "1"),
        ("Base<Int>(\"x\");", TypeMismatch, "\"x\""),
        ("Base<Int, Int>(1);", WrongArguments, "Base"),
        ("a: Base<Int> = Base(\"x\");", TypeMismatch, "\"x\""),
        ("a: Base<Int> = b;", TypeMismatch, "b"),
        ("List();", NotCallable, "List"),
        ("Iterable();", NotCallable, "Iterable"),
    ] {
        assert_eq!(
            errors(&in_classes(statement)),
            [(code, text)],
            "{statement}"
        );
    }
    let base = |code: &str| {
        format!("open class A {{ n: Int; A(n: Int) {{ this.n = n; }} }} interface I {{ }} {code}")
    };
    assert_eq!(
        errors(&base(
            "class B : A, I { m: Int; B(m: Int) { super(m); this.m = m; } }"
        )),
        []
    );
    assert_eq!(
        errors(&base("class B : A { B() { super(\"x\"); } }")),
        [(Code::TypeMismatch, "\"x\"")]
    );
    assert_eq!(errors(&base("class B : A;")), [(Code::WrongArguments, "A")]);
    assert_eq!(
        errors(&base("class B : I { B() { super(); } }")),
        [(Code::NotCallable, "super")]
    );
}

#[test]
fn inside_a_class() {
    let class = |body: &str| {
        format!(
            "class A {{ x: Int; mut y: Int = 0; z: Int; \
             static s: Int = 1; A(x: Int) {{ this.x = x; this.z = this.x; }} fun g(n: Int): Int {{ return n; }} \
             static fun h(): Int {{ return s; }} {body} }}"
        )
    };
    for body in [
        "fun f(): A { return this; }",
        "fun f(): Int { return g(x) + this.g(y) + h(); }",
        "static fun f(): Int { return s + h(); }",
        "fun f(): String { return toString(); }",
    ] {
        assert_eq!(errors(&class(body)), [], "{body}");
    }
    for (body, code, text) in [
        ("fun f(): Unit { g(\"x\"); }", Code::TypeMismatch, "\"x\""),
        ("fun f(): Int { return this; }", Code::TypeMismatch, "this"),
        ("fun f(): Unit { this.z = 1; }", Code::NotMutable, "z"),
        ("static fun f(): Unit { y; }", Code::StaticAccess, "y"),
        ("static fun f(): Unit { g(1); }", Code::StaticAccess, "g"),
        ("static fun f(): Unit { this; }", Code::StaticAccess, "this"),
    ] {
        assert_eq!(errors(&class(body)), [(code, text)], "{body}");
    }
}

#[test]
fn supertypes() {
    for source in [
        "open class A; interface I { } interface J : I { } class B : A, J, I; enum E : I { X }",
        "abstract class A { abstract fun f(): Unit; } class B : A { override fun f(): Unit { } }",
    ] {
        assert_eq!(errors(source), [], "{source}");
    }
    for (source, text) in [
        ("class A; class B : A;", "A"),
        ("open class A; open class C; class B : A, C;", "C"),
        ("open class A; open class C : A; class B : C;", "C"),
        ("open class A; interface I : A { }", "A"),
        ("open class A; enum E : A { X }", "A"),
        ("enum E { X } class B : E;", "E"),
        ("class B : String;", "String"),
        ("class B : (Int, Int);", "(Int, Int)"),
        ("open class A : A;", "A"),
        ("class B<T> : T;", "T"),
    ] {
        let expected = [(Code::InvalidSupertype, text)];
        assert_eq!(errors(source), expected, "{source}");
    }
    let cycle = "interface I : J { } interface J : I { }";
    let expected = [(Code::InvalidSupertype, "J"), (Code::InvalidSupertype, "I")];
    let bound = "class A<T: I>; x: List<A<shared I>> = List.empty(); y: List<A<I>> = List.empty();";
    assert_eq!(errors(&format!("{cycle} {bound}")), expected);
    assert_eq!(errors(cycle), expected);
}

#[test]
fn missing_methods() {
    let shape = "interface Shape { fun area(): Int; fun name(): String { return \"\"; } } \
                 interface Named { fun name(): String { return \"x\"; } } \
                 interface Box<T> { fun get(): T; }";
    let with = |code: &str| format!("{shape} {code}");
    for code in [
        "class A : Shape { override fun area(): Int { return 1; } }",
        "enum A : Shape { X; override fun area(): Int { return 1; } }",
        "abstract class A : Shape;",
        "abstract class A : Shape; class B : A { override fun area(): Int { return 1; } }",
        "open class A : Shape { override fun area(): Int { return 1; } } class B : A;",
        "open class A { fun area(): Int { return 1; } } class B : A, Shape;",
        "interface Small : Shape { override fun area(): Int { return 1; } } class B : Small, Shape;",
        "class A : Shape, Named { override fun area(): Int { return 1; } override fun name(): String { return \"\"; } }",
        "class A : Box<Int> { override fun get(): Int { return 1; } }",
        // A field implements a method without parameters.
        "data class A(area: Int) : Shape; data class E(message: String) : Error;",
        // Written by the compiler.
        "data class A(n: Int) : Clonable, Hashable; data class D(n: Int) : Copy;",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    for code in [
        "class A : Shape;",
        "enum A : Shape { X }",
        "class A : Shape { fun area(n: Int): Int { return n; } }",
        "class A : Shape { static fun area(): Int { return 1; } }",
        "data class A(area: String) : Shape;",
        "class A : Comparable;",
        "class A : Comparable { fun compareTo(other: Int): Int { return 0; } }",
        "class A : Error;",
        "class A : Shape, Named { override fun area(): Int { return 1; } }",
    ] {
        assert_eq!(errors(&with(code)), [(Code::MissingMethod, "A")], "{code}");
    }
}

#[test]
fn redefined_methods() {
    let types = "open class A { open fun f(n: Int): A? { return None; } fun g(): Unit { } \
                 private fun h(): Unit { } } \
                 interface I { mut fun m(mut n: Int): Unit; fun t(): Unit throws E; } \
                 open class E : Error { message: String; E(message: String) { this.message = message; } } class E2 : E { m: String; E2(m: String) { super(m); this.m = m; } }";
    let with = |code: &str| format!("{types} {code}");
    for code in [
        "class B : A { override fun f(n: Int): A? { return super.f(n); } }",
        "class B : A { override fun f(n: Int): B { return this; } }",
        "class B : A { fun f(n: String): Unit { } fun h(): Unit { } }",
        "class B : I { override mut fun m(mut n: Int): Unit { } override fun t(): Unit { } }",
        "class B : I { override mut fun m(mut n: Int): Unit { } override fun t(): Unit throws E2 { } }",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    for (code, text) in [
        ("class B : A { fun f(n: Int): A? { return None; } }", "f"),
        ("class B : A { override fun g(): Unit { } }", "g"),
        (
            "class B : A { override fun f(n: Int): Int { return 1; } }",
            "f",
        ),
        (
            "class B : A { private override fun f(n: Int): A? { return None; } }",
            "f",
        ),
        ("class B : A { override fun f(): Unit { } }", "override"),
        ("class B { override fun f(): Unit { } }", "override"),
        (
            "class B : I { override fun m(mut n: Int): Unit { } override fun t(): Unit { } }",
            "m",
        ),
        (
            "class B : I { override mut fun m(n: Int): Unit { } override fun t(): Unit { } }",
            "m",
        ),
        (
            "class B : I { override mut fun m(mut n: Int): Unit { } override fun t(): Unit throws Error { } }",
            "t",
        ),
        (
            "class B : Error { override fun message(): String throws E { return \"\"; } }",
            "message",
        ),
    ] {
        let expected = [(Code::InvalidOverride, text)];
        assert_eq!(errors(&with(code)), expected, "{code}");
    }
}

#[test]
fn bodies() {
    assert_eq!(errors("interface I { fun f(): Unit; fun g(): Unit; }"), []);
    for source in [
        "fun f(): Unit;",
        "class A { fun f(): Unit; }",
        "class A { abstract fun f(): Unit; }",
        "abstract class A { abstract fun f(): Unit { } }",
    ] {
        assert_eq!(errors(source), [(Code::InvalidBody, "f")], "{source}");
    }
    let source = "abstract class A; fun f(): Unit { A(); }";
    assert_eq!(errors(source), [(Code::NotCallable, "A")]);
}

#[test]
fn dispatch() {
    let types = "interface I { fun i(): Unit { } } \
                 open class A : I { open fun o(): Unit { } fun c(): Unit { } fun own(): Unit { o(); } } \
                 class B : A { override fun o(): Unit { super.o(); } fun mine(): Unit { o(); } } \
                 class C : I;";
    let calls = |source: &str| -> Vec<(String, Dispatch)> {
        let result = checked(source);
        assert_eq!(result.errors, [], "{source}");
        let calls = result.dispatch.into_iter();
        calls
            .map(|(span, d)| (source[span.start..span.end].to_owned(), d))
            .collect()
    };
    use Dispatch::{Static, Virtual};
    // `o()` in A, `super.o()` then `o()` in B.
    let own: Vec<_> = calls(types)
        .into_iter()
        .map(|(_, dispatch)| dispatch)
        .collect();
    assert_eq!(own, [Virtual, Static, Static]);
    for (call, expected) in [
        ("i.i()", Virtual),
        ("a.o()", Virtual),
        ("a.c()", Static),
        ("a.i()", Virtual),
        ("b.o()", Static),
        ("b.i()", Static),
        ("c.i()", Static),
        ("\"x\".length()", Static),
    ] {
        let source = format!("{types} fun f(i: I, a: A, b: B, c: C): Unit {{ {call}; }}");
        assert_eq!(calls(&source).last().unwrap().1, expected, "{call}");
    }
}

const GENERICS: &str = r#"
    class Plain; class Money : Comparable, Clonable {
    cents: Int;

    Money(cents: Int) {
        this.cents = cents;
    }

    override fun compareTo(other: Money): Int { return cents - other.cents; }
    }
    interface Animal { } class Dog : Animal; class Cat : Animal;
    class Box<T> {
    value: T;

    Box(value: T) {
        this.value = value;
    }

    fun get(): T { return value; }
        static fun create(value: T): Box<T> { return Box(value); }
        fun swap<R>(other: R): Box<R> { return Box(other); } }
    data class Sorted<T: Comparable>(first: T);
    enum Tree<T> { Leaf(value: T), Fork(left: shared Tree<T>, right: shared Tree<T>), Empty }
    fun same<T>(x: T): T { return x; }
    fun first<T>(items: List<T>): T { return items.get(0); }
    fun largest<T: Comparable>(a: T, b: T): T { return if (a > b) { a } else { b }; }
    fun repeat<T>(seed: T, step: (T) -> T): T { return step(seed); }
    fun apply<A, B>(x: A, f: (A) -> B): B { return f(x); }
    fun make<T>(): List<T> { return List.empty(); }
    fun over(x: Int): Int { return x; } fun over<T>(x: T): String { return ""; }
    fun f(i: Int, s: String, o: Int?, li: List<Int>, ls: List<String>, m: Money, p: Plain,
          d: Dog, c: Cat, b: Bool, t: Tree<Int>, lp: List<Plain>): Unit {
"#;

#[test]
fn generic_calls() {
    let with = |statement: &str| format!("{GENERICS} {statement} }}");
    for statement in [
        "a: Int = same(i); e: String = same(s); g: Int = same(1); h: Int? = same(1);",
        "a: Int = first(li); e: Int? = first(li); g: Long = largest(1, 2); h: Int = largest(i, 2);",
        "a: Money = largest(m, m); e: Int? = same(o); g: Animal = same(d);",
        "a: Int = repeat(1, (x: Int) -> x + 1); e: Long = repeat(1, (x: Long) -> x + 1);",
        "a: String = apply(i, (x: Int) -> \"${x}\"); e: Int = apply(s, (x: String) -> x.length());",
        "a: Int = apply(i, (x: Int) -> { if (x > 1) { return 1; } return x; });",
        "a: Int = apply(i, (x: Int) -> 0); apply(i, (x: Int) -> { println(s); });",
        "a: Box<Int> = Box(1); e: Box<Long> = Box.create(1); g: Box<String> = a.swap(s);",
        "a: Box<Box<Int>> = Box(Box(1)); e: List<List<Int>> = List.of(List.of(1), List.empty());",
        "a: List<Animal> = List.of(d, c); e: Box<Animal> = Box(d); g: Box<Int?> = Box(None);",
        "a: Sorted<Int> = Sorted(1); e: Sorted<Money> = Sorted(m);",
        "a: List<Int> = make(); make<Int>(); same<Int>(1); e: Int = i.toLong().toInt();",
        "a: Int = over(i); e: String = over(s);",
        "a: Tree<Int> = Tree.Empty; e: Tree<Int> = Tree.Leaf(1); g: shared Tree<Int> = shared Tree.Fork(shared a, shared Tree.Leaf(2));",
        "match (t) { Tree.Leaf(v) -> { a: Int = v; }, Tree.Fork(l, r) -> { a: Tree<Int> = l; }, Tree.Empty -> {} }",
        "a: List<String> = li.map((x: Int) -> \"${x}\"); e: Int = li.sum(); g: Int = li.reduce(0, (x: Int, y: Int) -> x + y);",
        "a: Double = List.of(1, 2.5).sum(); e: List<Double> = List.of(1, 2);",
        "a: List<Money> = List.of(m).filter((x: Money) -> true).sortedBy((x: Money) -> x);",
        "a: Map<(Int, String), Int> = Map.empty(); a.entries().clone();",
        "a: Cell<Int?> = Cell(None); e: shared Cell<Int> = shared Cell(1); g: Int = e.get();",
        "a: Iterable<Int> = List.of(1);",
        "a: List<Int> = if (b) { List.empty() } else { li }; e: List<Int>? = List.empty();",
    ] {
        assert_eq!(errors(&with(statement)), [], "{statement}");
    }
    use Code::{TypeMismatch, UnknownTypeArgument, UnsatisfiedBound, WrongArguments};
    for (statement, code, text) in [
        ("a: String = same(i);", TypeMismatch, "same(i)"),
        ("a: Int = first(ls);", TypeMismatch, "first(ls)"),
        ("largest(i, s);", TypeMismatch, "s"),
        ("largest(p, p);", UnsatisfiedBound, "largest"),
        ("a: Plain = largest(p, p);", UnsatisfiedBound, "largest"),
        ("largest(o, o);", UnsatisfiedBound, "largest"),
        ("largest<Plain>(p, p);", UnsatisfiedBound, "largest"),
        ("a: Sorted<Plain> = Sorted(p);", UnsatisfiedBound, "Plain"),
        ("Sorted(p);", UnsatisfiedBound, "Sorted"),
        ("ls.sum();", UnsatisfiedBound, "sum"),
        ("lp.filter((x: Plain) -> true);", UnsatisfiedBound, "filter"),
        (
            "a: Map<Plain, Int> = Map.empty();",
            UnsatisfiedBound,
            "Plain",
        ),
        ("repeat(s, (x: Int) -> x);", TypeMismatch, "s"),
        (
            "li.map((x: String) -> x);",
            TypeMismatch,
            "(x: String) -> x",
        ),
        (
            "li.reduce(0, (x: Int, y: String) -> x);",
            TypeMismatch,
            "(x: Int, y: String) -> x",
        ),
        (
            "a: List<Int> = li.map((x: Int) -> \"\");",
            TypeMismatch,
            "\"\"",
        ),
        ("make();", UnknownTypeArgument, "make"),
        ("List.empty();", UnknownTypeArgument, "empty"),
        ("Box(None);", UnknownTypeArgument, "Box"),
        ("Box<Int, Int>(1);", WrongArguments, "Box"),
        ("same<Int, Int>(1);", WrongArguments, "same"),
        ("over(i).length();", Code::UnknownMember, "length"),
        ("same<Int>(s);", TypeMismatch, "s"),
        ("a: Box = Box(1);", WrongArguments, "Box"),
        ("a: Int<Int> = 1;", WrongArguments, "Int"),
        ("a: Tree<Int> = Tree.Leaf(s);", TypeMismatch, "s"),
        (
            "match (t) { Tree.Leaf(v) -> { a: String = v; }, _ -> {} }",
            TypeMismatch,
            "v",
        ),
        ("a: List<Animal> = li;", TypeMismatch, "li"),
    ] {
        assert_eq!(errors(&with(statement)), [(code, text)], "{statement}");
    }
}

#[test]
fn collections() {
    let with = |code: &str| {
        format!(
            "class Plain; fun copy<T: Clonable>(x: T): T {{ return x.clone(); }} \
             fun key<T: Hashable>(x: T): Unit {{ }} fun f(mut list: List<Int>, mut map: Map<String, List<Int>>, \
             mut set: Set<Int>, mut queue: Queue<String>, plain: List<Plain>, \
             cell: Cell<List<Int>>, handles: List<shared Plain>, n: Int, s: String): Unit {{ {code} }}"
        )
    };
    for code in [
        "a: List<Int> = copy(list); b: Map<String, List<Int>> = copy(map); copy(set); copy(queue);",
        "a: List<Int> = cell.get(); copy(handles); key(list); copy((list, n));",
        "m: Map<List<Int>, Int> = Map.empty();",
        "map.getOrPut(s.clone(), () -> List.empty()).add(1); old: List<Int>? = map.remove(s);",
        "old: Int = list.set(0, 5); list.swap(0, 1); list.insert(0, list.removeAt(1)); list.contains(3);",
        "for (entry: (String, List<Int>) in map) { a: String = entry.0.clone(); }",
        "for (i: Int in set) { set.contains(i); } x: String = queue.removeFirst() ?: s.clone();",
        "for (mut i: Int in list) { i += 1; }",
        "for (k: String in map.keys()) { map.getMut(k)?.add(1); }",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    use Code::{NotMutable, TypeMismatch, UnsatisfiedBound};
    for (code, expected, text) in [
        ("copy(plain);", UnsatisfiedBound, "copy"),
        ("copy((plain, n));", UnsatisfiedBound, "copy"),
        ("key(map);", UnsatisfiedBound, "key"),
        ("s2: Set<Plain> = Set.empty();", UnsatisfiedBound, "Plain"),
        ("for (e: String in map) { }", TypeMismatch, "map"),
        ("for (mut i: Int in 0..n) { }", NotMutable, "0..n"),
        ("for (mut i: Int in set) { }", NotMutable, "set"),
    ] {
        let found = with(code);
        assert_eq!(errors(&found), [(expected, text)], "{code}");
    }
}

#[test]
fn inside_generic_code() {
    let types = "interface Shape { fun area(): Int; } interface Named { fun name(): String; } \
                 class Box<T> { value: T; Box(value: T) { this.value = value; } fun get(): T { return value; } }";
    let with = |code: &str| format!("{types} {code}");
    for code in [
        "fun f<T: Shape + Named>(x: T): String { s: Shape = x; return \"${x.area()}\" + x.name(); }",
        "fun f<T>(x: T): String { return x.toString(); }",
        "fun f<T: Numeric>(a: T, b: T): T { return -(a + b * 2); }",
        "fun f<T: Comparable>(a: T, b: T): Bool { return a < b || a.compareTo(b) == 0; }",
        "fun f<T: Clonable>(items: List<T>): List<T> { a: T = items.get(0).clone(); return items.clone(); }",
        "fun f<T: Iterable<Int>>(items: T): Unit { for (i: Int in items) { } }",
        "class A<T> { x: T; A(x: T) { this.x = x; } fun f(): Int where T: Shape { return x.area(); } }",
        "class A<T: Shape> { x: T; A(x: T) { this.x = x; } fun f(): Int { return x.area(); } fun g<R: Named>(r: R): String { return r.name(); } }",
        "open class A<T> { x: T; A(x: T) { this.x = x; } } class B : A<Int> { B() { super(1); } fun f(): Int { return x + 1; } }",
        "open class A { open fun f<T>(x: T): T { return x; } } class B : A { override fun f<R>(x: R): R { return x; } }",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    use Code::{InvalidOperands, TypeMismatch, UnknownMember, UnsatisfiedBound};
    for (code, expected, text) in [
        ("fun f<T>(x: T): Unit { x.area(); }", UnknownMember, "area"),
        (
            "fun f<T: Shape>(x: T): Unit { x.name(); }",
            UnknownMember,
            "name",
        ),
        ("fun f<T>(x: T): Unit { s: Shape = x; }", TypeMismatch, "x"),
        (
            "fun f<T>(a: T, b: T): Unit { a < b; }",
            InvalidOperands,
            "a < b",
        ),
        (
            "fun f<T: Comparable>(a: T, b: T): Unit { a + b; }",
            InvalidOperands,
            "a + b",
        ),
        (
            "fun f<T>(x: List<T>): Unit { x.clone(); }",
            UnsatisfiedBound,
            "clone",
        ),
        (
            "class A<T: Shape>; data class B<T>(a: A<T>);",
            UnsatisfiedBound,
            "T",
        ),
        ("fun f<T: Box>(x: T): Unit { }", Code::WrongArguments, "Box"),
        ("fun f<T>(x: T): Int { return x; }", TypeMismatch, "x"),
    ] {
        assert_eq!(errors(&with(code)), [(expected, text)], "{code}");
    }
}

fn instances(source: &str) -> Vec<String> {
    let result = checked(source);
    assert_eq!(result.errors, [], "{source}");
    let mut names: Vec<_> = result.instances.iter().map(|i| i.to_string()).collect();
    names.sort();
    names
}

#[test]
fn versions() {
    let example = |name: &str| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        instances(&fs::read_to_string(dir.join(name)).unwrap())
    };
    assert_eq!(example("09_generic_stack.rob"), ["List<Int>", "Stack<Int>"]);
    insta::assert_snapshot!(example("07_quicksort.rob").join("\n"));

    let box_type = "class Box<T> { value: T; Box(value: T) { this.value = value; } fun get(): T { return value; } \
                    fun pair<R>(other: R): (T, R) { return (value, other); } }";
    let with = |code: &str| instances(&format!("{box_type} {code}"));
    // Generic code that is not used has no version.
    assert_eq!(with("fun f<T>(x: Box<T>): Unit { }"), [""; 0]);
    assert_eq!(with("data class A(b: Box<Int>);"), ["Box<Int>"]);
    assert_eq!(
        with("fun g<T>(x: T): Box<T> { return Box(x); } fun f(): Unit { g(1); g(2); g(\"\"); }"),
        ["Box<Long>", "Box<String>", "g<Long>", "g<String>"]
    );
    // A static function is compiled with its class.
    assert_eq!(
        with(
            "class S<T> { x: T; S(x: T) { this.x = x; } static fun of(x: T): S<T> { return S(x); } } fun f(): Unit { S.of(1); }"
        ),
        ["S<Long>"]
    );
    assert_eq!(
        with("fun f(b: Box<Int>): Unit { b.pair(\"\"); b.pair(b); }"),
        ["Box<Int>", "pair<Int, Box<Int>>", "pair<Int, String>"]
    );
    // It can call itself with the same type.
    assert_eq!(
        with("fun g<T>(x: T, n: Int): T { return if (n == 0) { x } else { g(x, n - 1) }; } fun f(): Unit { g(1, 2); }"),
        ["g<Long>"]
    );
}

#[test]
fn infinite_versions() {
    let types = "data class Box<T>(value: T);";
    for (code, text) in [
        (
            "fun g<T>(x: T): Unit { g(Box(x)); } fun f(): Unit { g(1); }",
            "Box",
        ),
        (
            "fun g<T>(x: T): Unit { g((x, x)); } fun f(): Unit { g(1); }",
            "g",
        ),
        (
            "fun g<T>(x: T): Unit { g(Box(x)); g(List.of(x)); } fun f(): Unit { g(1); }",
            "g",
        ),
    ] {
        let source = format!("{types} {code}");
        let found = errors(&source);
        assert_eq!(found.len(), 1, "{code}");
        assert_eq!(found[0].0, Code::InfiniteVersions, "{code} {text}");
    }
    // Without a first version, nothing is generated.
    assert_eq!(errors("fun g<T>(x: T): Unit { g((x, x)); }"), []);
}

#[test]
fn generic_methods_of_interfaces() {
    let types = "interface V { fun visit<T>(x: T): T; } \
                 class A : V { override fun visit<T>(x: T): T { return x; } } \
                 class B<E> : V { e: E; B(e: E) { this.e = e; } override fun visit<T>(x: T): T { return x; } }";
    let with = |code: &str| format!("{types} {code}");
    let expected = [(Code::GenericDispatch, "visit")];
    assert_eq!(errors(&with("fun f(v: V): Unit { v.visit(1); }")), expected);
    assert_eq!(
        instances(&with("fun f(a: A): Unit { a.visit(1); }")),
        ["visit<Long>"]
    );
    // Each version of `g` calls the method of its own class.
    let source = with(
        "fun g<T: V>(v: T): Unit { v.visit(1); } fun f(a: A, b: B<Int>): Unit { g(a); g(b); }",
    );
    let found = instances(&source);
    let names = [
        "B<Int>",
        "g<A>",
        "g<B<Int>>",
        "visit<Int, Long>",
        "visit<Long>",
    ];
    assert_eq!(found, names);
}

#[test]
fn fields_that_allow_the_interfaces() {
    let source = r#"
        class Plain;
        class Handle : Clonable {
    plain: Plain;

    Handle(plain: Plain) {
        this.plain = plain;
    }

    override fun clone(): Handle { return Handle(Plain()); }
        }
        data class Tree(children: List<shared Tree>, parent: weak Tree?, pair: (Int, String)?) : Clonable;
        data class Box<T: Clonable>(value: T) : Clonable;
        class Counter : Copy {
    id: Int;
            static name: String = "counter";

    Counter(id: Int) {
        this.id = id;
    }
}
        open class Base : Clonable {
    plain: Plain;

    Base(plain: Plain) {
        this.plain = plain;
    }

    override open fun clone(): Base { return Base(Plain()); }
        }
        class Child : Base { n: Int; Child(n: Int) { super(Plain()); this.n = n; } }
        enum Color : Copy, Hashable { Red, Rgb(r: Int, g: Int, b: Int) }
        class Key : Hashable {
    plain: Plain;
    id: Int;

    Key(plain: Plain, id: Int) {
        this.plain = plain;
        this.id = id;
    }

    override fun equals(other: Key): Bool { return id == other.id; }
            override fun hash(): Long { return id.toLong(); }
        }
    "#;
    assert_eq!(errors(source), []);
}

#[test]
fn this_in_a_class() {
    // No other class extends it, so `This` is the class.
    let source =
        "class Age { years: Int; Age(years: Int) { this.years = years; } fun same(other: This): Bool { return other.year == 1; } }";
    assert_eq!(errors(source), [(Code::UnknownMember, "year")]);
    let source =
        "class Age { years: Int; Age(years: Int) { this.years = years; } fun same(other: This): Bool { return other.years == 1; } }";
    assert_eq!(errors(source), []);
}

#[test]
fn changed_values_have_the_exact_type() {
    let program = |code: &str| {
        let types = "interface Shape { mut fun grow(): Unit { } }
            data class Circle(mut size: Int) : Shape; data class Square(mut size: Int) : Shape;
            fun any(mut x: Int?): Unit { x = None; }
            fun both(mut x: (Shape, Int)): Unit { x = (Square(1), 1); }
            fun set<T>(mut place: T, move value: T): Unit { place = value; }
            fun grow(mut shape: Shape): Unit { shape.grow(); }
            fun setAny(mut shape: Shape?): Unit { shape = Some(Square(1)); }";
        format!("{types} fun test(mut n: Int, mut c: Circle, move s: Shape): Unit {{ {code} }}")
    };
    for (code, place) in [
        ("any(mut n);", "n"),
        ("mut t: (Circle, Int) = (Circle(1), 1); both(mut t);", "t"),
        ("set<Shape>(mut c, s);", "c"),
        (
            "mut cs: List<Circle> = List.of(c); for (mut x: Shape in cs) { }",
            "cs",
        ),
        (
            "f: (mut Shape) -> Unit = (mut x: Shape) -> { x = Square(1); }; f(mut c);",
            "c",
        ),
    ] {
        assert_eq!(
            errors(&program(code)),
            [(Code::TypeMismatch, place)],
            "{code}"
        );
    }
    for code in [
        "grow(mut c); c.grow();",
        "mut x: Shape = s; grow(mut x); set<Shape>(mut x, Square(1)); x = Circle(1);",
        "mut x: Shape? = Some(s); setAny(mut x); if (x != None) { grow(mut x); setAny(mut x); }",
        "mut x: Int? = Some(1); if (x != None) { any(mut x); }",
        "mut xs: List<Shape> = List.of(s); for (mut x: Shape in xs) { x = Square(1); }",
    ] {
        assert_eq!(errors(&program(code)), [], "{code}");
    }
}

#[test]
fn objects_of_an_unknown_class() {
    let source = "interface Value : Copy { } class Five : Value;
        fun max<T: Comparable>(a: T, b: T): T { return a; }
        fun order(a: Comparable, b: Comparable): Bool { return a < b; }
        fun same(a: Hashable, b: Hashable): Bool { return a == b; }
        fun test(a: Comparable): Unit { max(a, a); }
        fun copy<T: Copy>(a: T): T { return a; }
        fun give(v: Value): Unit { copy(v); }
        open class Point : Copy { x: Int; Point(x: Int) { this.x = x; } }";
    let expected = [
        (Code::InvalidOperands, "a < b"),
        (Code::UnsatisfiedBound, "max"),
        (Code::UnsatisfiedBound, "copy"),
        (Code::InvalidSupertype, "Copy"),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn types_written_in_a_lambda() {
    let program = |code: &str| {
        format!(
            "fun map<T, U>(o: T?, f: (T) -> U): U? {{ return None; }}
            fun test(long: Long?): Unit {{ {code} }}"
        )
    };
    // `3` takes the type of `x`.
    assert_eq!(
        errors(&program("a: Int? = map(Some(3), (x: Int) -> x + 1);")),
        []
    );
    let source = program("map(long, (x: Int) -> x + 1);");
    assert_eq!(errors(&source), [(Code::TypeMismatch, "long")]);
}

#[test]
fn shared_objects_in_generic_code() {
    let program = |code: &str| {
        let types = "interface Counter { fun value(): Int; mut fun tick(): Unit; }
            interface Closer { move fun close(): Unit; }
            interface Reader { fun value(): Int; }
            class Small : Counter, Closer, Reader, Clonable {
    mut n: Int;

    Small(n: Int) {
        this.n = n;
    }

    override fun value(): Int { return n; }
                override mut fun tick(): Unit { n += 1; }
                override move fun close(): Unit { }
                fun twin(): This { return this.clone(); }
            }
            fun tick<T: Counter>(mut c: T): Unit { c.tick(); }
            fun close<T: Closer>(move c: T): Unit { c.close(); }
            fun read<T: Reader>(c: T): Int { return c.value(); }";
        format!("{types} fun test(mut s: shared Small): Unit {{ {code} }}")
    };
    // They cannot change, nor be emptied.
    let source = program("tick(mut s); close(s);");
    let expected = [
        (Code::UnsatisfiedBound, "tick"),
        (Code::UnsatisfiedBound, "close"),
    ];
    assert_eq!(errors(&source), expected);
    // `This` is the object, and not its handle.
    assert_eq!(
        errors(&program(
            "read(s); a: Small = s.twin(); b: Small = s.clone();"
        )),
        []
    );
}

#[test]
fn types_that_contain_themselves() {
    // Each one contains the other.
    let source = "data class Left(right: Right); data class Right(left: Cell<Left>);";
    let expected = [
        (Code::EndlessType, "Right"),
        (Code::EndlessType, "Cell<Left>"),
    ];
    assert_eq!(errors(source), expected);
    // It is in both variants, through another type.
    let source = "data class In(e: Two); enum Two { A(x: In), B(x: In) }";
    let expected = [
        (Code::EndlessType, "Two"),
        (Code::EndlessType, "In"),
        (Code::EndlessType, "In"),
    ];
    assert_eq!(errors(source), expected);

    let source = "
        data class Tree(children: List<Tree>, parent: weak Tree?, make: () -> Tree);
        data class Box<T>(value: T);
        data class Left(right: Right?);
        data class Right(left: Cell<Left>, box: Box<Right?>, all: Array<Right?, 2>);
        enum Expr { Number(n: Int), Not(e: Expr), Pair(both: (Expr, Holder)) }
        data class Holder(e: Expr);
        data class Pair<A, B>(a: A, other: Pair<B, A>?);
        class Twice { box: Box<Box<Int>>; static one: Twice = Twice(Box(Box(1))); Twice(box: Box<Box<Int>>) { this.box = box; } }
    ";
    assert_eq!(errors(source), []);
}

#[test]
fn default_after_another_class() {
    // The static function of the first class says nothing about the second one.
    let program = "class A { static fun f(): Int { return 1; } }
        data class B(a: Int, b: Int = this.a + 1);";
    assert_eq!(errors(program), []);
}

#[test]
fn weak_handles() {
    let program = |code: &str| {
        let types = "
            class Dog { name: String; Dog(name: String) { this.name = name; } fun noise(): String { return name.clone(); } }
            data class Puppy(name: String);";
        format!(
            "{types} fun test(d: Dog, s: shared Dog, w: weak Dog, o: weak Dog?): Unit {{ {code} }}"
        )
    };
    for code in [
        "a: shared Dog? = w.get(); b: shared Dog? = o?.get(); c: String? = w.get()?.noise();",
        "a: weak Dog = weak(s); b: weak Dog = a; c: String = w.toString();",
    ] {
        assert_eq!(errors(&program(code)), [], "{code}");
    }
    for (code, error, text) in [
        ("w.noise();", Code::UnknownMember, "noise"),
        ("o?.name;", Code::UnknownMember, "name"),
        ("w.clone();", Code::UnknownMember, "clone"),
        ("w.bark();", Code::UnknownMember, "bark"),
        ("w.get().name;", Code::UnknownMember, "name"),
        ("a: shared Dog = w.get();", Code::TypeMismatch, "w.get()"),
        ("a: shared Puppy? = w.get();", Code::TypeMismatch, "w.get()"),
        ("weak(d);", Code::TypeMismatch, "d"),
        ("weak(3);", Code::TypeMismatch, "3"),
    ] {
        assert_eq!(errors(&program(code)), [(error, text)], "{code}");
    }
    // The object can be destroyed, so its members need `get()`.
    let source = program("w.noise();");
    let error = &checked(&source).errors[0];
    let edit = &error.fixes[0].edits[0];
    assert_eq!(
        (edit.span.start, &edit.text[..]),
        (source.find("noise();").unwrap(), "get()?.")
    );
}

#[test]
fn arrays() {
    let program = |code: &str| {
        let types = "
            data class Box<T>(item: T);
            fun total<N: Size>(a: Array<Int, N>): Int { return a.sum(); }
            fun other<T>(): Unit {}";
        format!("{types} fun test(a: Array<Int, 3>, mut m: Array<Int, 3>): Unit {{ {code} }}")
    };
    for code in [
        "b: Array<Int, 3> = Array.of(1, 2, 3); c: Array<Long, 2> = Array.of(1, 2);",
        "b: Array<Array<Int, 2>, 5> = Array.filled(Array.filled(0));",
        "n: Int = total(a) + total<3>(a) + a.get(2); m.set(0, n);",
        "b: Array<Bool, 3> = a.map((x: Int) -> x > 1); c: List<Int> = a.toList();",
        "k: Map<Array<Int, 3>, Int> = Map.empty(); same: Bool = a == m;",
    ] {
        assert_eq!(errors(&program(code)), [], "{code}");
    }
    for (code, error, text) in [
        (
            "b: Array<Int, 3> = Array.of(1, 2);",
            Code::TypeMismatch,
            "Array.of(1, 2)",
        ),
        (
            "b: Array<Int, 4> = a.clone();",
            Code::TypeMismatch,
            "a.clone()",
        ),
        ("a.get(3);", Code::LiteralOutOfRange, "3"),
        ("a.get(-1);", Code::LiteralOutOfRange, "-1"),
        ("m.swap(0, 7);", Code::LiteralOutOfRange, "7"),
        ("a.add(3);", Code::UnknownMember, "add"),
        ("b: List<8> = List.empty();", Code::WrongArguments, "8"),
        ("other<8>();", Code::WrongArguments, "8"),
        (
            "b: Array<Int, String>? = None;",
            Code::UnsatisfiedBound,
            "String",
        ),
        (
            "b: Array<Int, 3000000000>? = None;",
            Code::LiteralOutOfRange,
            "3000000000",
        ),
    ] {
        assert_eq!(errors(&program(code)), [(error, text)], "{code}");
    }
    for (source, error, text) in [
        ("fun f<N: Size>(x: N): Unit {}", Code::WrongArguments, "N"),
        (
            "class A<T> { static fun of<U>(x: T): Unit {} } fun f(): Unit { A.of<8>(1); }",
            Code::WrongArguments,
            "8",
        ),
        (
            "fun f<N>(x: Array<Int, N>): Unit {}",
            Code::UnsatisfiedBound,
            "N",
        ),
        (
            "data class Node(next: Array<Node, 2>);",
            Code::EndlessType,
            "Array<Node, 2>",
        ),
    ] {
        assert_eq!(errors(source), [(error, text)], "{source}");
    }
}

#[test]
fn errors_of_generic_code() {
    let program = |code: &str| {
        format!(
            "fun none<E: Error>(f: () -> Int throws E): Int {{
                try {{ return try f(); }} catch (e: Error) {{ return 1; }}
            }}
            fun wider<E: Error>(f: () -> Int throws E): Int throws Error {{ return try f(); }}
            class G<E: Error> {{
    f: () -> Int throws E;

    G(f: () -> Int throws E) {{
        this.f = f;
    }}

    fun wider(): Int throws Error {{ return try f(); }}
                fun other(): Int {{ {code} }}
            }}"
        )
    };
    assert_eq!(errors(&program("return 1;")), []);
    let lost = program("return try f();");
    assert_eq!(errors(&lost), [(Code::UncaughtError, "f()")]);
}

#[test]
fn a_task_without_its_types() {
    let source = "async fun f(t: Task): Unit { await t; }";
    assert_eq!(errors(source), [(Code::WrongArguments, "Task")]);
}
