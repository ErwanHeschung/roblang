use std::fmt::Write;
use std::fs;
use std::path::Path;

use rob_diagnostics::Code;
use rob_parser::parse_file;
use rob_resolve::resolve;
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

const PARAMS: &str = "fun f(i: Int, l: Long, x: Double, b: Bool, s: String, c: Char, o: Int?)";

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
            rob_diagnostics::to_text("wrong.rob", source, &error)
        );
    }
    insta::assert_snapshot!(out);
}

#[test]
fn literals() {
    accept(&[
        "a: Byte = 127; d: Byte = -128; e: Short = -32768;",
        "a: Long = 9223372036854775807; d: Long = -9223372036854775808;",
        "a: Int = 1 + 2 * 3; d: Double = 1; e: Float = 1.5; g: Float = 1 + 0.5;",
        "a: Int? = 1; d: Int? = null; e: Int?? = Some(null); g: Int?? = 1;",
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
        ("a: Int = null;", TypeMismatch, "null"),
        ("a: (Int, Int) = (1, \"x\");", TypeMismatch, "(1, \"x\")"),
        ("i + 1.5;", InvalidOperands, "i + 1.5"),
    ]);
}

#[test]
fn operators() {
    accept(&[
        "i + i; l % l; x / x; s + s; i < i; c < c; s < s; b && !b || b; b == b;",
        "o == null; null != o; o == i; (1, s) == (l, s); a: Int = o ?: 0; o!! + 1;",
        "for (n: Int in 0..i) { }",
    ]);
    use Code::{InvalidCast, InvalidOperands, NoSuchElement, NotOptional, TypeMismatch};
    reject(&[
        ("i + l;", InvalidOperands, "i + l"),
        ("i < l;", InvalidOperands, "i < l"),
        ("i == l;", InvalidOperands, "i == l"),
        ("i == null;", InvalidOperands, "i == null"),
        ("s == i;", InvalidOperands, "s == i"),
        ("s + i;", InvalidOperands, "s + i"),
        ("s - s;", InvalidOperands, "s - s"),
        ("b < b;", InvalidOperands, "b < b"),
        ("o + 1;", InvalidOperands, "o + 1"),
        ("-s;", InvalidOperands, "-s"),
        ("!i;", TypeMismatch, "i"),
        ("b && i;", TypeMismatch, "i"),
        ("0..l;", TypeMismatch, "l"),
        ("i ?: 1;", NotOptional, "i"),
        ("i!!;", NotOptional, "i!!"),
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
        "a: Int? = if (b) { 1 } else { null };",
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
        "try { return 1; } catch (e: Error) { return 2; }",
        "match (b) { true -> return 1, _ -> return 2 };",
        "if (b) { 1 } else { 2 }",
        "1",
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
        format!("fun g(a: Int, z: Long = 0): Int {{ return a; }} fun f() {{ {call} }}")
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
             fun h(a: Int) {{ }} fun h(a: Long) {{ }} \
             fun f(i: Int, o: Int?) {{ {call} }}"
        )
    };
    for call in [
        "r: Int = g(i);",
        "r: Int = g(1);",
        "r: String = g(o);",
        "r: String = g(null);",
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
        "if (o != null) { a: Int = o; }",
        "if (o == null) { return; } a: Int = o;",
        "if (o == null) { } else { a: Int = o; }",
        "if (o != null && o > 1) { a: Int = o; }",
        "if (o == null || o > 1) { return; } a: Int = o;",
        "mut p: Int? = o; while (p != null) { a: Int = p; p = null; }",
    ]);
    reject(&[
        ("a: Int = o;", Code::TypeMismatch, "o"),
        ("if (o != null) { } a: Int = o;", Code::TypeMismatch, "o"),
        (
            "if (o != null || b) { a: Int = o; }",
            Code::TypeMismatch,
            "o",
        ),
        (
            "mut p: Int? = o; if (p != null) { p = null; if (p != null) { } a: Int = p; }",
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
    assert_eq!(errors("class A { mut n: Int = 0; fun f() { n = 1; } }"), []);
    assert_eq!(errors("class A { n: Int; init { n = 1; } }"), []);
    let field = "class A { n: Int = 0; fun f() { n = 1; } }";
    assert_eq!(errors(field), [(Code::NotMutable, "n")]);
}

#[test]
fn named_types() {
    let with = |statement: &str| {
        format!(
            "interface I {{ }} open class A : I; class B : A; class C<T>(x: T); \
             enum E {{ X(n: Int), Y }} fun f(a: A, b: B, i: I, s: shared A) {{ {statement} }}"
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
    class User(name: String, mut age: Int, private secret: Int = 0) {
        static mut count: Int = 0;
        static fun create(name: String): User { return User(name, count); }
        fun greet(): String { return "hi ${name} ${secret}"; }
        fun greet(other: User): String { return other.name + this.greet(); }
        private fun hidden(): Int { return secret; }
        fun peek(other: User): Int { return other.hidden() + other.secret; }
        mut fun rename(n: Int): Unit { age = n; this.age = n; }
    }
    open class Base<T>(value: T) { fun get(): T { return value; } fun own(): Int { return 1; } }
    class Child(n: Int) : Base<Int>(n) { fun twice(): Int { return get() + this.get() + super.own(); } }
    class Words : Iterable<String>;
    class Node<T>(value: T, next: shared Node<T>?);
    fun f(mut u: User, o: User?, c: Child, b: Base<String>, n: shared Node<Int>, w: Words, i: Int) {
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
        "a: String? = o?.name; d: String = o?.greet() ?: \"\"; if (o != null) { o.greet(); }",
        "a: Int = n.value; d: shared Node<Int>? = n.next;",
        "a: Long = i.toLong(); d: Int = \"x\".length(); e: Int = \"a,b\".split(\",\").size();",
        "a: List<Int> = List.of(1, 2); d: Int = a.get(0); mut e: List<Long> = List.empty(); e.add(1);",
        "a: Map<String, Int> = Map.empty(); d: Int = a.get(\"x\") ?: 0;",
        "for (s: String in w) { } for (e: (String, Int) in Map.empty().entries()) { }",
        "a: List<Int> = List.of(1); d: List<String> = a.map((x: Int) -> \"${x}\");",
        "a: Int = i.compareTo(3); d: Bool = \"a\".equals(\"b\");",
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
        "a: shared Node<Int>? = shared Node(1, null); d: Cell<Int?> = Cell(null);",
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
    let base = |code: &str| format!("open class A(n: Int); interface I {{ }} {code}");
    assert_eq!(errors(&base("class B(m: Int) : A(m), I;")), []);
    assert_eq!(
        errors(&base("class B : A(\"x\");")),
        [(Code::TypeMismatch, "\"x\"")]
    );
    assert_eq!(errors(&base("class B : A;")), [(Code::WrongArguments, "A")]);
    assert_eq!(errors(&base("class B : I();")), [(Code::NotCallable, "I")]);
}

#[test]
fn inside_a_class() {
    let class = |body: &str| {
        format!(
            "class A(x: Int) {{ mut y: Int = 0; z: Int; init {{ this.z = x; }} \
             static s: Int = 1; fun g(n: Int): Int {{ return n; }} \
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
        ("fun f() { g(\"x\"); }", Code::TypeMismatch, "\"x\""),
        ("fun f(): Int { return this; }", Code::TypeMismatch, "this"),
        ("fun f() { this.z = 1; }", Code::NotMutable, "z"),
        ("static fun f() { y; }", Code::StaticAccess, "y"),
        ("static fun f() { g(1); }", Code::StaticAccess, "g"),
        ("static fun f() { this; }", Code::StaticAccess, "this"),
    ] {
        assert_eq!(errors(&class(body)), [(code, text)], "{body}");
    }
    // The members of an imported type are not known.
    let imported = "import a.B; class A : B { fun f(b: B) { b.x; this.y(); this.toString(); } }";
    assert_eq!(errors(imported), []);
}

#[test]
fn supertypes() {
    for source in [
        "open class A; interface I { } interface J : I { } class B : A, J, I; enum E : I { X }",
        "abstract class A { abstract fun f(); } class B : A { override fun f() { } }",
        "import a.B; class A : B { override fun f() { } }",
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
    assert_eq!(errors(cycle), expected);
}

#[test]
fn missing_methods() {
    let shape = "interface Shape { fun area(): Int; fun name(): String { return \"\"; } } \
                 interface Named { fun name(): String { return \"x\"; } } \
                 interface Box<T> { fun get(): T; }";
    let with = |code: &str| format!("{shape} {code}");
    for code in [
        "class A : Shape { fun area(): Int { return 1; } }",
        "enum A : Shape { X; fun area(): Int { return 1; } }",
        "abstract class A : Shape;",
        "abstract class A : Shape; class B : A { fun area(): Int { return 1; } }",
        "open class A : Shape { fun area(): Int { return 1; } } class B : A;",
        "open class A { fun area(): Int { return 1; } } class B : A, Shape;",
        "interface Small : Shape { fun area(): Int { return 1; } } class B : Small, Shape;",
        "class A : Shape, Named { fun area(): Int { return 1; } fun name(): String { return \"\"; } }",
        "class A : Box<Int> { fun get(): Int { return 1; } }",
        // A field implements a method without parameters.
        "class A(area: Int) : Shape; class E(message: String) : Error;",
        // Written by the compiler.
        "class A(n: Int) : Clonable, Hashable; data class D(n: Int) : Copy;",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    for code in [
        "class A : Shape;",
        "enum A : Shape { X }",
        "class A : Shape { fun area(n: Int): Int { return n; } }",
        "class A : Shape { static fun area(): Int { return 1; } }",
        "class A(area: String) : Shape;",
        "class A : Comparable;",
        "class A : Comparable { fun compareTo(other: Int): Int { return 0; } }",
        "class A : Error;",
        "class A : Shape, Named { fun area(): Int { return 1; } }",
    ] {
        assert_eq!(errors(&with(code)), [(Code::MissingMethod, "A")], "{code}");
    }
}

#[test]
fn redefined_methods() {
    let types = "open class A { open fun f(n: Int): A? { return null; } fun g() { } \
                 private fun h() { } } \
                 interface I { mut fun m(mut n: Int); fun t() throws E; } \
                 open class E(message: String) : Error; class E2(m: String) : E(m);";
    let with = |code: &str| format!("{types} {code}");
    for code in [
        "class B : A { override fun f(n: Int): A? { return super.f(n); } }",
        "class B : A { public override fun f(n: Int): B { return this; } }",
        "class B : A { fun f(n: String) { } fun h() { } }",
        "class B : I { mut fun m(mut n: Int) { } fun t() { } }",
        "class B : I { override mut fun m(mut n: Int) { } fun t() throws E2 { } }",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    for (code, text) in [
        ("class B : A { fun f(n: Int): A? { return null; } }", "f"),
        ("class B : A { override fun g() { } }", "g"),
        (
            "class B : A { override fun f(n: Int): Int { return 1; } }",
            "f",
        ),
        (
            "class B : A { private override fun f(n: Int): A? { return null; } }",
            "f",
        ),
        ("class B : A { override fun f() { } }", "override"),
        ("class B { override fun f() { } }", "override"),
        ("class B : I { fun m(mut n: Int) { } fun t() { } }", "m"),
        ("class B : I { mut fun m(n: Int) { } fun t() { } }", "m"),
        (
            "class B : I { mut fun m(mut n: Int) { } fun t() throws Error { } }",
            "t",
        ),
        (
            "class B : Error { fun message(): String throws E { return \"\"; } }",
            "message",
        ),
    ] {
        let expected = [(Code::InvalidOverride, text)];
        assert_eq!(errors(&with(code)), expected, "{code}");
    }
}

#[test]
fn bodies() {
    assert_eq!(errors("interface I { fun f(); abstract fun g(); }"), []);
    for source in [
        "fun f();",
        "class A { fun f(); }",
        "class A { abstract fun f(); }",
        "abstract class A { abstract fun f() { } }",
    ] {
        assert_eq!(errors(source), [(Code::InvalidBody, "f")], "{source}");
    }
    let source = "abstract class A; fun f() { A(); }";
    assert_eq!(errors(source), [(Code::NotCallable, "A")]);
}

#[test]
fn dispatch() {
    let types = "interface I { fun i() { } } \
                 open class A : I { open fun o() { } fun c() { } fun own() { o(); } } \
                 class B : A { override fun o() { super.o(); } fun mine() { o(); } } \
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
        let source = format!("{types} fun f(i: I, a: A, b: B, c: C) {{ {call}; }}");
        assert_eq!(calls(&source).last().unwrap().1, expected, "{call}");
    }
}
