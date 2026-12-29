use rob_parser::{parse_block, parse_expr, parse_file, ParseErrorKind};

/// The expression as an S-expression on one line.
fn expr(source: &str) -> String {
    match parse_expr(source) {
        Ok(expr) => expr.to_sexpr().to_string(),
        Err(error) => panic!("{source:?}: {} at {:?}", error.kind, error.span),
    }
}

fn block(source: &str) -> String {
    match parse_block(source) {
        Ok(block) => block.to_sexpr().to_string(),
        Err(error) => panic!("{source:?}: {} at {:?}", error.kind, error.span),
    }
}

/// The message of the error, and the text it points to.
fn error(source: &str) -> (String, &str) {
    let result = if source.starts_with('{') {
        parse_block(source).map(|_| ())
    } else {
        parse_expr(source).map(|_| ())
    };
    let error = result.expect_err(source);
    (
        error.kind.to_string(),
        &source[error.span.start..error.span.end],
    )
}

#[test]
fn precedence() {
    insta::assert_snapshot!(expr("1 + 2 * 3 - 4"));
}

#[test]
fn precedence_levels() {
    assert_eq!(expr("(1 + 2) * 3"), "(* (+ 1 2) 3)");
    assert_eq!(expr("a - b - c"), "(- (- a b) c)");
    assert_eq!(
        expr("a < b && b <= 10 || !c"),
        "(|| (&& (< a b) (<= b 10)) (! c))"
    );
    assert_eq!(expr("a == b != c"), "(!= (== a b) c)");
    assert_eq!(expr("a ?: b || c"), "(?: a (|| b c))");
    assert_eq!(expr("0..n + 1"), "(.. 0 (+ n 1))");
    assert_eq!(expr("x is Int && y"), "(&& (is x Int) y)");
    assert_eq!(expr("x is a.B && y"), "(&& (is x a.B) y)");
    let question = "x is A.B(_, 1) | Some(C.D) && !(y is C.D)";
    insta::assert_snapshot!(expr(question));
    assert_eq!(expr("a % 2 == 0"), "(== (% a 2) 0)");
}

#[test]
fn unary_operators() {
    assert_eq!(expr("-e.1"), "(- (. e 1))");
    assert_eq!(expr("!!done"), "(! (! done))");
    assert_eq!(expr("try await task"), "(try (await task))");
    assert_eq!(
        expr("try a.eval() + try b.eval()"),
        "(+ (try (call (. a eval))) (try (call (. b eval))))"
    );
    assert_eq!(expr("shared Node(1, None)"), "(shared (call Node 1 None))");
}

#[test]
fn operators_on_bits() {
    assert_eq!(expr("a & b == c"), "(== (& a b) c)");
    assert_eq!(
        expr("a | b ^ c & d << e + f"),
        "(| a (^ b (& c (<< d (+ e f)))))"
    );
    assert_eq!(expr("a >> b >>> c << d"), "(<< (>>> (>> a b) c) d)");
    assert_eq!(expr("~a & -b"), "(& (~ a) (- b))");
    assert_eq!(expr("0..a | b"), "(.. 0 (| a b))");
    for op in ["&", "|", "^", "<<", ">>", ">>>"] {
        assert_eq!(expr(&format!("a {op}= b")), format!("({op}= a b)"));
    }
    // `>>` also closes types, and the comparison of a call keeps its meaning.
    assert_eq!(
        expr("f<List<Int>>(a >> b)"),
        "(call f (types (List Int)) (>> a b))"
    );
    assert_eq!(expr("a < b >> c"), "(< a (>> b c))");
}

#[test]
fn postfix_operators() {
    assert_eq!(
        expr("a.b?.c().d.get(0).1"),
        "(. (call (. (. (call (?. (. a b) c)) d) get) 0) 1)"
    );
    assert_eq!(expr("weak(this)"), "(weak this)");
    // Keywords are plain names after a dot.
    assert_eq!(
        expr("File.open(p)?.match"),
        "(?. (call (. File open) p) match)"
    );
}

#[test]
fn calls() {
    assert_eq!(
        expr("f(a, mut b, move c, name = d, other = move e)"),
        "(call f a (mut b) (move c) (= name d) (= other (move e)))"
    );
    assert_eq!(
        expr("Box<List<Int>>(42)"),
        "(call Box (types (List Int)) 42)"
    );
    assert_eq!(expr("a < b"), "(< a b)");
    assert_eq!(expr("a < b > c"), "(> (< a b) c)");
}

#[test]
fn lambdas() {
    assert_eq!(expr("(x: Int) -> x + 1"), "(lambda ((: x Int)) (+ x 1))");
    assert_eq!(expr("() -> {}"), "(lambda () (block))");
    assert_eq!(
        expr("spawn(move () -> f(move x))"),
        "(call spawn (move-lambda () (call f (move x))))"
    );
    assert_eq!(expr("f(move (x))"), "(call f (move x))");
    assert_eq!(
        expr("(move a: A, mut b: B) -> a"),
        "(lambda ((move (: a A)) (mut (: b B))) a)"
    );
}

#[test]
fn literals() {
    assert_eq!(
        expr("(1, 'a', true, None, ())"),
        "(tuple 1 'a' true None ())"
    );
    assert_eq!(expr("36.0"), "36.0");
    assert_eq!(expr(r#""""#), r#""""#);
    assert_eq!(
        expr(r#""sum = ${f("x") + 1}, ${y}""#),
        r#"(str "sum = " (+ (call f "x") 1) ", " y)"#
    );
}

#[test]
fn types() {
    let ty = |ty: &str| {
        let text = expr(&format!("x is {ty}"));
        text["(is x ".len()..text.len() - 1].to_owned()
    };
    assert_eq!(ty("std.Map<K, V>?"), "(? (std.Map K V))");
    assert_eq!(ty("shared T?"), "(? (shared T))");
    assert_eq!(ty("T??"), "(? (? T))");
    assert_eq!(ty("view T?"), "(? (view T))");
    assert_eq!(ty("view(users) User?"), "(? (view-of users User))");
    assert_eq!(ty("view (A, B)"), "(view (tuple A B))");
    assert_eq!(ty("view (T)"), "(view T)");
    assert_eq!(ty("view(a, b) T"), "(view-of a b T)");
    assert_eq!(ty("view(a, b) (A, B)"), "(view-of a b (tuple A B))");
    assert_eq!(ty("mut view T?"), "(? (mut (view T)))");
    assert_eq!(ty("mut view(a) T"), "(mut (view-of a T))");
    assert_eq!(
        ty("(mut T, mut view U) -> mut view V"),
        "(-> ((mut T) (mut (view U))) (mut (view V)))"
    );
    assert_eq!(ty("(move A, B) -> C"), "(-> ((move A) B) C)");
    assert_eq!(ty("() -> (A) -> B"), "(-> () (-> (A) B))");
    assert_eq!(ty("((A) -> B)?"), "(? (-> (A) B))");
}

#[test]
fn if_and_match_values() {
    assert_eq!(
        expr("if (a) { 1 } else if (b) { 2 } else { 3 }"),
        "(if a (block (value 1)) (if b (block (value 2)) (block (value 3))))"
    );
    assert_eq!(
        expr("match (p) { (Json.Null, 0) -> 1, Some(x = v) if v > 2 -> { v }, _ -> return, }"),
        "(match p (-> (tuple (Json.Null) 0) 1) \
         (-> (Some (= x v)) (if (> v 2)) (block (value v))) (-> _ (return)))"
    );
    assert_eq!(
        expr(r#"maybe() ?: return "no""#),
        r#"(?: (call maybe) (return "no"))"#
    );
}

#[test]
fn statements() {
    let source = r#"{
        mut total: Int = 0;
        result: Int;
        ;
        for (i: Int in 0..n) {
            if (i % 2 == 0) { total += i; } else if (i == 7) { continue; }
            total = total + 1;
        }
        for (move task: Task<Int> in tasks) { total += try await task; }
        for (mut (name: String, age: Int) in ages) { age += 1; }
        (_, mut last: Task<Int>) = tasks.last;
        while (total > 100) { total -= 10; break; }
        match (n) { 0 -> { result = 0; }, _ -> { result = total; } };
        { inner(); }
        try { try save(); } catch (e: IoError) { report(e); } finally { close(); }
        grid.cells.1 = 3;
        return result;
    }"#;
    insta::assert_snapshot!(parse_block(source).unwrap().to_sexpr().pretty());
}

#[test]
fn block_values() {
    assert_eq!(block("{ a; b }"), "(block a (value b))");
    assert_eq!(block("{ a; b; }"), "(block a b)");
    assert_eq!(
        block("{ if (a) { 1 } else { 2 } }"),
        "(block (value (if a (block (value 1)) (block (value 2)))))"
    );
}

#[test]
fn errors_point_to_the_problem() {
    let expected = |expected: &str, found: &str| format!("expected {expected}, found '{found}'");
    let end = |expected: &str| format!("expected {expected}, found the end of the input");

    assert_eq!(error(""), (end("an expression"), ""));
    assert_eq!(error("1 2"), (expected("the end of the input", "2"), "2"));
    assert_eq!(error("(1, 2"), (end("',' or ')'"), ""));
    assert_eq!(error("a.(b)"), (expected("a member name", "("), "("));
    assert_eq!(error(r#""a ${} b""#), (expected("an expression", "}"), "}"));
    assert_eq!(error("x = 'ab'").1, "'ab'");

    // A missing semicolon is reported where it belongs, not on the next line.
    let source = "{ a: Int = 1\n  b(); }";
    let found = parse_block(source).unwrap_err();
    assert_eq!(found.kind.to_string(), expected("';'", "b"));
    assert_eq!(found.span.start, source.find('\n').unwrap());
}

#[test]
fn invalid_constructs() {
    let kind = |source: &str| match source.starts_with('{') {
        true => parse_block(source).unwrap_err().kind,
        false => parse_expr(source).unwrap_err().kind,
    };
    assert_eq!(kind("(a + b) = 1"), ParseErrorKind::InvalidAssignmentTarget);
    assert_eq!(kind("a?.b = 1"), ParseErrorKind::InvalidAssignmentTarget);
    assert_eq!(kind("a..b..c"), ParseErrorKind::NotChainable(".."));
    assert_eq!(kind("a is B as C"), ParseErrorKind::NotChainable("as"));
    assert_eq!(kind("1 + if (a) { 2 }"), ParseErrorKind::MissingElse);
    assert_eq!(kind("{ try { f(); } }"), ParseErrorKind::TryWithoutHandler);
    assert_eq!(kind("x = try { 1 }"), ParseErrorKind::TryBlockAsValue);
    assert_eq!(
        kind(r#"match (a) { "${b}" -> 1 }"#),
        ParseErrorKind::InterpolatedPattern
    );
    for range in ["9..=0", "-1..=-2", "0..=-0.5", "'b'..='a'", "1..=0.5"] {
        let source = format!("match (a) {{ {range} -> 1 }}");
        assert_eq!(kind(&source), ParseErrorKind::EmptyRange, "{range}");
    }
    for source in [
        "match (a) {}",
        "x is ()",
        "x is (move A)",
        "f(a,)",
        "(x) -> x",
        "a +",
        "a..=b",
        "match (a) { 0..9 -> 1 }",
        "match (a) { 0..= -> 1 }",
        "match (a) { - -> 1 }",
        "match (a) { -'a' -> 1 }",
        "match (a) { --1 -> 1 }",
        "match (a) { 0..=\"a\" -> 1 }",
        "match (a) { \"a\"..=\"b\" -> 1 }",
    ] {
        assert!(parse_expr(source).is_err(), "{source}");
    }
}

/// Runs on a stack of 8 MiB, like the main thread on Linux: unoptimized builds need up to
/// 4 MiB at the depth limit, and test threads only have 2.
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let check = || {
        let n = 50_000;
        let sources = [
            "(".repeat(n),
            "-".repeat(n),
            "!!".repeat(n),
            "x is ".to_owned() + &"(".repeat(n),
            "a = ".repeat(n),
            "f(".repeat(n),
            "() -> ".repeat(n),
            "() -> { ".repeat(n),
            "if (a) {} else ".repeat(n),
            "if (a) { ".repeat(n),
            "match (a) { b -> ".repeat(n),
            format!("match (a) {{ {}", "(".repeat(n)),
            "{".repeat(n),
        ];
        for source in &sources {
            let kind = if source.starts_with('{') {
                parse_block(source).unwrap_err().kind
            } else {
                parse_expr(source).unwrap_err().kind
            };
            assert_eq!(kind, ParseErrorKind::TooDeep, "{}", &source[..12]);
        }
    };
    let thread = std::thread::Builder::new().stack_size(8 << 20);
    thread.spawn(check).unwrap().join().unwrap();
}

/// One error each, at the keyword.
#[test]
fn keywords_as_names() {
    for (source, word, expected) in [
        ("data class Door(open: Bool);", "open", "a parameter name"),
        ("data class Door(mut in: Bool);", "in", "a parameter name"),
        ("class Door { open: Bool; a: Int; }", "open", "a field name"),
        ("open: Int = 3;", "open", "a field name"),
        (
            "fun f(a: Int, move: Int): Unit { }",
            "move",
            "a parameter name",
        ),
        (
            "fun f(): Unit { weak: Int = 2; g(); }",
            "weak",
            "a variable name",
        ),
        (
            "fun f(): Unit { open: Int = 2; g(); }",
            "open",
            "a variable name",
        ),
        (
            "fun f(): Unit { for (is: Int in 0..3) { } }",
            "is",
            "a variable name",
        ),
        ("fun match(): Unit { }", "match", "a function name"),
        ("class native { a: Int; }", "native", "a class name"),
        ("enum in { A }", "in", "an enum name"),
    ] {
        let errors = parse_file(source).errors;
        let word = word.to_owned();
        let kind = ParseErrorKind::KeywordAsName { word, expected };
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert_eq!(errors[0].kind, kind, "{source}");
    }
}
