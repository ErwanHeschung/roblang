use rob_parser::{parse_file, ParseErrorKind};

fn file(source: &str) -> String {
    match parse_file(source) {
        Ok(file) => file.to_sexpr().to_string(),
        Err(error) => panic!("{source:?}: {} at {:?}", error.kind, error.span),
    }
}

/// The message of the error, and the text it points to.
fn error(source: &str) -> (String, &str) {
    let error = parse_file(source).expect_err(source);
    (
        error.kind.to_string(),
        &source[error.span.start..error.span.end],
    )
}

#[test]
fn package_and_imports() {
    assert_eq!(file(""), "(file)");
    assert_eq!(
        file("package app.orders; import std.List; import std.io.*; import std.Console as Term;"),
        "(file (package app.orders) (import std.List) (import std.io.*) \
         (import std.Console (as Term)))"
    );
}

#[test]
fn constants() {
    assert_eq!(
        file("public static PI: Float = 3.5;"),
        "(file (field (modifiers public static) (= (: PI Float) 3.5)))"
    );
}

#[test]
fn functions() {
    assert_eq!(
        file("fun f() {} fun g(): Int;"),
        "(file (fun f () (block)) (fun g () (returns Int)))"
    );
    assert_eq!(
        file("public async fun f<T: A + B, U>(x: T, mut y: U, move z: Int = 1): view(x) T? throws E {}"),
        "(file (fun (modifiers public async) f (type-params (: T A B) U) \
         ((: x T) (mut (: y U)) (= (move (: z Int)) 1)) \
         (returns (? (view-of x T))) (throws E) (block)))"
    );
}

#[test]
fn classes() {
    assert_eq!(file("class A;"), "(file (class A))");
    assert_eq!(file("class A() {}"), "(file (class A (constructor)))");
    let source = r#"
        public open class Cache<K, V>(private mut size: Int = 8, name: String) : Base(name, mut size), Store<K, V> {
            private mut entries: Map<K, V> = Map.empty();
            static hits: Int = 0;
            limit: Int;
            init { limit = size; }
            public override mut fun clear(): Unit { entries.clear(); }
            move async fun close();
            static fun open(path: String): Cache<K, V>;
        }
    "#;
    insta::assert_snapshot!(parse_file(source).unwrap().to_sexpr().pretty());
}

#[test]
fn data_is_only_a_keyword_before_class() {
    assert_eq!(
        file("data class P(x: Int) : Copy;"),
        "(file (data-class P (constructor (: x Int)) (extends Copy)))"
    );
    assert_eq!(
        file("data: Int = 1; fun f(data: Int) { data; }"),
        "(file (field (= (: data Int) 1)) (fun f ((: data Int)) (block data)))"
    );
}

#[test]
fn interfaces_and_enums() {
    assert_eq!(
        file("interface I<T> : J { fun f(): T; fun g() {} }"),
        "(file (interface I (type-params T) (extends J) \
         (fun f () (returns T)) (fun g () (block))))"
    );
    let variants = "(variant A) (variant B (: x Int) (: y T))";
    let expected = format!("(file (enum E (type-params T) {variants}))");
    assert_eq!(file("enum E<T> { A, B(x: Int, y: T) }"), expected);
    assert_eq!(file("enum E<T> { A, B(x: Int, y: T), }"), expected);
    assert_eq!(
        file("enum E : I { A, B; fun f() {} }"),
        "(file (enum E (extends I) (variant A) (variant B) (fun f () (block))))"
    );
}

#[test]
fn invalid_declarations() {
    let expected = |expected: &str, found: &str| format!("expected {expected}, found '{found}'");
    assert_eq!(
        error("public private class A;"),
        (
            "'public' and 'private' cannot be used together".into(),
            "private"
        )
    );
    assert_eq!(
        error("open open class A;"),
        ("'open' is written twice".into(), "open")
    );
    assert_eq!(
        error("class A"),
        ("expected '{' or ';', found the end of the input".into(), "")
    );
    assert_eq!(
        error("data class A;"),
        (expected("'(' and the fields of the data class", ";"), ";")
    );
    assert_eq!(
        error("class A { class B; }"),
        (expected("a field, a method or '}'", "class"), "class")
    );
    assert_eq!(error("class A { public init {} }").1, "init");
    assert_eq!(error("enum E {}"), (expected("a variant name", "}"), "}"));
    assert_eq!(error("fun f(x) {}"), (expected("':' and a type", ")"), ")"));
    assert_eq!(
        error("fun if() {}"),
        (expected("a function name", "if"), "if")
    );
    assert_eq!(error("fun f() {} import a.b;").1, "import");
    assert_eq!(error("import a.* as b;").0, expected("';'", "as"));
    let kind = |source: &str| parse_file(source).unwrap_err().kind;
    assert_eq!(
        kind("mut fun f() {}"),
        ParseErrorKind::ReceiverModeOutsideType
    );
    assert_eq!(kind("LIMIT: Int;"), ParseErrorKind::ConstantWithoutValue);
}

/// An unfinished file, as seen by an editor, must never cause a panic.
#[test]
fn truncated_files_do_not_panic() {
    let source = include_str!("../../../examples/16_calculator.rob");
    for (end, _) in source.char_indices() {
        let _ = parse_file(&source[..end]);
    }
}
