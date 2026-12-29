use rob_parser::{parse_file, ParseErrorKind};

fn file(source: &str) -> String {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    parsed.file.to_sexpr().to_string()
}

/// The message of the only error, and the text it points to.
fn error(source: &str) -> (String, &str) {
    let errors = parse_file(source).errors;
    let [error] = &errors[..] else {
        panic!("{source:?}: {errors:?}");
    };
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
        file("PI: Float = 3.5;"),
        "(file (field (= (: PI Float) 3.5)))"
    );
}

#[test]
fn short_names_of_types() {
    assert_eq!(
        file("private type Handler<S> = (mut S, Int) -> Unit; type: Int = 1;"),
        "(file (type (modifiers private) Handler (type-params S) (-> ((mut S) Int) Unit)) \
         (field (= (: type Int) 1)))"
    );
    assert_eq!(
        error("type A;"),
        ("expected '=', found ';'".to_owned(), ";")
    );
    assert_eq!(error("class A { type B = Int; }").1, "B");
}

#[test]
fn functions() {
    assert_eq!(
        file("fun f(): Unit {} fun g(): Int;"),
        "(file (fun f () (returns Unit) (block)) (fun g () (returns Int)))"
    );
    assert_eq!(
        file("async fun f<T: A + B, U>(x: T, mut y: U, move z: Int = 1): view(x) T? throws E {}"),
        "(file (fun (modifiers async) f (type-params (: T A B) U) \
         ((: x T) (mut (: y U)) (= (move (: z Int)) 1)) \
         (returns (? (view-of x T))) (throws E) (block)))"
    );
    assert_eq!(
        file("fun f(): yields mut view T { yield a; yield each b; }"),
        "(file (fun f () (yields (mut (view T))) (block (yield a) (yield-each b))))"
    );
}

#[test]
fn where_clauses() {
    assert_eq!(
        file("fun f(): T throws E where T: A + B, U: C;"),
        "(file (fun f () (returns T) (throws E) (where (: T A B) (: U C))))"
    );
    // An ordinary name elsewhere.
    assert_eq!(
        file("fun where(): Unit;"),
        "(file (fun where () (returns Unit)))"
    );
}

#[test]
fn classes() {
    assert_eq!(file("class A;"), "(file (class A))");
    let source = r#"
        open class Cache<K, V> : Base, Store<K, V> {
    private mut size: Int;
    name: String;
            private mut entries: Map<K, V> = Map.empty();
            static hits: Int = 0;
            limit: Int;

    Cache(size: Int = 8, name: String) {
        super(name, mut size);
        this.size = size;
        this.name = name;
        limit = this.size;
    }

    override mut fun clear(): Unit { entries.clear(); }
            move async fun close(): Unit;
            static fun open(path: String): Cache<K, V>;
        }
    "#;
    insta::assert_snapshot!(parse_file(source).file.to_sexpr().pretty());
}

#[test]
fn data_is_only_a_keyword_before_class() {
    assert_eq!(
        file("data class P(x: Int) : Copy;"),
        "(file (data-class P (header (: x Int)) (extends Copy)))"
    );
    assert_eq!(
        file("data: Int = 1; fun f(data: Int): Unit { data; }"),
        "(file (field (= (: data Int) 1)) (fun f ((: data Int)) (returns Unit) (block data)))"
    );
}

#[test]
fn interfaces_and_enums() {
    assert_eq!(
        file("interface I<T> : J { fun f(): T; fun g(): Unit {} }"),
        "(file (interface I (type-params T) (extends J) \
         (fun f () (returns T)) (fun g () (returns Unit) (block))))"
    );
    let variants = "(variant A) (variant B (: x Int) (: y T))";
    let expected = format!("(file (enum E (type-params T) {variants}))");
    assert_eq!(file("enum E<T> { A, B(x: Int, y: T) }"), expected);
    assert_eq!(file("enum E<T> { A, B(x: Int, y: T), }"), expected);
    assert_eq!(
        file("enum E : I { A, B; override fun f(): Unit {} }"),
        "(file (enum E (extends I) (variant A) (variant B) (fun (modifiers override) f () (returns Unit) (block))))"
    );
}

#[test]
fn invalid_declarations() {
    let expected = |expected: &str, found: &str| format!("expected {expected}, found '{found}'");
    assert_eq!(
        error("private private class A;"),
        ("'private' is written twice".into(), "private")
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
        (
            "types cannot be nested; move this one to the top level".into(),
            "class"
        )
    );
    assert_eq!(
        error("class A { while; }"),
        (expected("a field, a method or '}'", "while"), "while")
    );
    assert_eq!(error("class A { init(x: Int) {} }").1, "(");
    assert_eq!(error("enum E {}"), (expected("a variant name", "}"), "}"));
    assert_eq!(
        error("fun f(x): Unit {}"),
        (expected("':' and a type", ")"), ")")
    );
    assert_eq!(
        error("fun if(): Unit {}"),
        (
            "'if' is a keyword, so it cannot be a function name".into(),
            "if"
        )
    );
    assert_eq!(error("fun f(): Unit {} import a.b;").1, "import");
    assert_eq!(error("import a.* as b;").0, expected("';'", "as"));
    let kind = |source: &str| parse_file(source).errors[0].kind.clone();
    assert_eq!(
        kind("mut fun f(): Unit {}"),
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
