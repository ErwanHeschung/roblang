//! Syntax from other languages gives the Rob equivalent.

use rob_diagnostics::{Applicability, Code};
use rob_lexer::tokenize;
use rob_parser::parse_file;

/// Applies every safe fix, and checks that the result is valid Rob.
fn fixed(source: &str) -> String {
    let mut edits = Vec::new();
    for error in parse_file(source).errors {
        let diagnostic = error.to_diagnostic(source);
        let fix = diagnostic.fixes.into_iter().next().unwrap_or_else(|| {
            panic!("no fix for `{}` in {source}", diagnostic.message);
        });
        assert_eq!(fix.applicability, Applicability::Safe, "{source}");
        edits.extend(fix.edits);
    }
    assert!(!edits.is_empty(), "{source} is valid");
    // At the same place, an insertion goes before a replacement.
    edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
    let mut out = source.to_owned();
    for edit in edits.iter().rev() {
        out.replace_range(edit.span.start..edit.span.end, &edit.text);
    }
    assert_eq!(parse_file(&out).errors, [], "{out}");
    out
}

fn fixed_statement(statement: &str) -> String {
    let out = fixed(&format!("fun f(): Unit {{ {statement} }}"));
    out["fun f(): Unit { ".len()..out.len() - 2].to_owned()
}

#[test]
fn statements_with_a_fix() {
    for (foreign, rob) in [
        ("x = (1, move name);", "x = (1, name);"),
        ("return move name.first;", "return name.first;"),
        (
            "x = a ? new B(1) : new C()?;",
            "x = if (a) { B(1) } else { try C() };",
        ),
        ("x = 1 + g()?;", "x = 1 + try g();"),
        ("final x: Int = 1;", "x: Int = 1;"),
        ("final x = 1;", "x = 1;"),
        ("for (final int i in a) {}", "for (i: Int in a) {}"),
        (
            "switch (f(x)) { 1 -> g(), _ -> {} }",
            "match (f(x)) { 1 -> g(), _ -> {} }",
        ),
        (
            "x = switch (y) { _ -> 1 } + 2;",
            "x = match (y) { _ -> 1 } + 2;",
        ),
        ("if (a instanceof A && b) {}", "if (a is A && b) {}"),
        ("x = try g()?;", "x = try g();"),
        ("var x: Int = 1;", "mut x: Int = 1;"),
        ("let x: Int = 1;", "x: Int = 1;"),
        ("let mut x: Int = 1;", "mut x: Int = 1;"),
        ("val x: Int = 1;", "x: Int = 1;"),
        ("String name;", "name: String;"),
        ("int x = 1;", "x: Int = 1;"),
        ("Map<String, int> m = g();", "m: Map<String, Int> = g();"),
        ("u: User = new User(1);", "u: User = User(1);"),
        ("i++;", "i += 1;"),
        ("x: Int? = null;", "x: Int? = None;"),
        ("if (x != null) {}", "if (x != None) {}"),
        ("match (x) { null -> {} }", "match (x) { None -> {} }"),
        ("a.count--;", "a.count -= 1;"),
        ("x = g()?;", "x = try g();"),
        ("x = a[0];", "x = a.get(0);"),
        (
            "x = a[i + 1][b[2]].name;",
            "x = a.get(i + 1).get(b.get(2)).name;",
        ),
        ("a[i] = b[j];", "a.set(i, b.get(j));"),
        ("a[i] = new A();", "a.set(i, A());"),
        ("a[i][j] = 1;", "a.getMut(i).set(j, 1);"),
        ("a[i].name = c;", "a.getMut(i).name = c;"),
        ("a[i] += 2;", "a.getMut(i) += 2;"),
        ("a[i]++;", "a.getMut(i) += 1;"),
        ("if (a[0] == 1) {}", "if (a.get(0) == 1) {}"),
        ("x = a > b ? a : b;", "x = if (a > b) { a } else { b };"),
        ("for (String s : list) {}", "for (s: String in list) {}"),
        (
            "match (x) { 0 => 1, _ => 2 };",
            "match (x) { 0 -> 1, _ -> 2 };",
        ),
        ("g((x: Int) => x);", "g((x: Int) -> x);"),
        (
            "try { g(); } catch (IoError e) {}",
            "try { g(); } catch (e: IoError) {}",
        ),
        ("s = \"costs $5\";", "s = \"costs \\$5\";"),
    ] {
        assert_eq!(fixed_statement(foreign), rob);
    }
}

#[test]
fn declarations_with_a_fix() {
    for (foreign, rob) in [
        ("fn f(x: Int) -> Int {}", "fun f(x: Int): Int {}"),
        ("fn f() {}", "fun f(): Unit {}"),
        ("def f(x: Int): Int;", "fun f(x: Int): Int;"),
        ("public void run() {}", "fun run(): Unit {}"),
        (
            "int add(int a, int b) {}",
            "fun add(a: Int, b: Int): Int {}",
        ),
        ("class A extends B {}", "class A : B;"),
        ("class A implements I, J {}", "class A : I, J;"),
        ("class A extends B implements I {}", "class A : B, I;"),
        ("interface A extends B {}", "interface A : B {}"),
        ("class A { String name; }", "class A { name: String; }"),
        (
            "class A { List<T> all() {} }",
            "class A { fun all(): List<T> {} }",
        ),
        ("open open class A;", "open class A;"),
        (
            "private final data class A(final int x);",
            "private data class A(x: Int);",
        ),
        (
            "class A { static final x: Int = 1; final fun f(): Unit {} }",
            "class A { static x: Int = 1; fun f(): Unit {} }",
        ),
        (
            "fun f(): Unit { x: Int = 1\n}",
            "fun f(): Unit { x: Int = 1;\n}",
        ),
        ("fun f(a: Int[]): Unit {}", "fun f(a: List<Int>): Unit {}"),
        (
            "fun f(a: Int[8]?): Unit {}",
            "fun f(a: Array<Int, 8>?): Unit {}",
        ),
        (
            "fun f(a: &Int[2][3]): Unit {}",
            "fun f(a: Array<Array<Int, 3>, 2>): Unit {}",
        ),
        (
            "fun f(): Unit { a: Int[][] = b; }",
            "fun f(): Unit { a: List<List<Int>> = b; }",
        ),
        ("fun f(s: &String): Unit {}", "fun f(s: String): Unit {}"),
        (
            "fun f(): Unit { g(&x, &mut y); }",
            "fun f(): Unit { g(x, mut y); }",
        ),
    ] {
        assert_eq!(fixed(foreign), rob);
    }
}

#[test]
fn advice_without_a_fix() {
    let help = |statement: &str| {
        let source = format!("fun f(): Unit {{ {statement} }}");
        let errors = parse_file(&source).errors;
        assert_eq!(errors.len(), 1, "{statement}: {errors:?}");
        let diagnostic = errors[0].to_diagnostic(&source);
        assert_eq!(diagnostic.fixes, []);
        (diagnostic.code, diagnostic.help.unwrap())
    };
    for (foreign, expected) in [
        ("var x = 1;", "write the type: 'mut x: Type = ...'"),
        ("val x = 1;", "write the type: 'x: Type = ...'"),
        ("x := 1;", "write the type: 'x: Type = ...'"),
        (
            "for (int i = 0; i < 3; i++) {}",
            "write 'for (i: Int in 0..n)', or use 'while'",
        ),
        (
            "switch (n) { case 1: f(); break; default: { g(); } }",
            "a case is 'pattern -> value', with ',' after it",
        ),
        ("list.map(n -> n + 1);", "write '(n: Type) -> ...'"),
        ("list.fold((a, b) => a + b);", "write '(x: Type) -> ...'"),
    ] {
        assert_eq!(help(foreign), (Code::ForeignSyntax, expected.to_owned()));
    }
    let source = "fun f(x: &mut Int): Unit {}";
    let errors = parse_file(source).errors;
    assert_eq!(errors.len(), 1, "{errors:?}");
    let expected = "a parameter that changes is 'mut x: Type'";
    let diagnostic = errors[0].to_diagnostic(source);
    assert_eq!(diagnostic.help.as_deref(), Some(expected));
}

#[test]
fn do_while() {
    let fix = |source: &str| {
        let errors = parse_file(source).errors;
        assert_eq!(errors.len(), 1, "{source}");
        let fix = errors[0].to_diagnostic(source).fixes.into_iter().next()?;
        assert_eq!(fix.applicability, Applicability::Suggestion);
        let mut out = source.to_owned();
        for edit in fix.edits.iter().rev() {
            out.replace_range(edit.span.start..edit.span.end, &edit.text);
        }
        assert_eq!(parse_file(&out).errors, [], "{out}");
        Some(out)
    };
    assert_eq!(
        fix("fun f(): Unit {\n    do {\n        g();\n    } while (a || b);\n}").as_deref(),
        Some("fun f(): Unit {\n    while (true) {\n        g();\n        if (!(a || b)) { break; }\n    }\n}")
    );
    assert_eq!(
        fix("fun f(): Unit { do { g(); } while (a) }").as_deref(),
        Some("fun f(): Unit { while (true) { g(); if (!(a)) { break; } } }")
    );
    // The condition would not be read after the `continue`.
    assert_eq!(fix("fun f(): Unit { do { continue; } while (a); }"), None);
    assert_eq!(fix("fun f(): Unit { do { g(); } g(); }"), None);
}

/// Whatever the mistakes, the fixes of a file must not touch the same text twice.
#[test]
fn fixes_do_not_overlap() {
    let foreign = include_str!("malformed/other_languages.rob");
    let calculator = include_str!("../../../examples/16_calculator.rob");
    let mut sources = vec![foreign.to_owned()];
    let do_while = "fun f(): Unit { do { var x = g()?; i++; } while (a != null ? b : c); a[i][0]++; a[0] = b[1] = g()?; }";
    for source in [foreign, calculator, do_while] {
        for t in tokenize(source).tokens {
            for text in ["", " ? ", " { ", " ) ", " = ", " new ", " String "] {
                let mut edited = source.to_owned();
                let end = if text.is_empty() {
                    t.span.end
                } else {
                    t.span.start
                };
                edited.replace_range(t.span.start..end, text);
                sources.push(edited);
            }
        }
    }
    for source in sources {
        let mut edits = Vec::new();
        for error in parse_file(&source).errors {
            let fix = error.to_diagnostic(&source).fixes;
            edits.extend(fix.into_iter().flat_map(|fix| fix.edits));
        }
        edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
        for pair in edits.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            assert!(a.span.end <= b.span.start, "{a:?} {b:?} in\n{source}");
        }
    }
}

/// Words from other languages are ordinary names in Rob.
#[test]
fn valid_code_is_not_foreign() {
    for source in [
        "fun f(): Unit { new(1); var = 2; let; def: Int = fn; extends(new); }",
        "fun f(): Unit { a < b; a < b > c; a - -b; x = a?.b; }",
        "fun f(): Unit { match (x) { y if ready -> 1, _ -> 2 }; }",
        "class A { new: Int; fun def(): Unit {} }",
        "class A { final: Int; } fun switch(final: Int): Unit { instanceof: Int = switch(final); }",
    ] {
        assert_eq!(parse_file(source).errors, [], "{source}");
    }
}
