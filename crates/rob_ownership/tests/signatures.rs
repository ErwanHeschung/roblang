//! Views in signatures.

mod common;

use common::{accept, reject};
use rob_diagnostics::Code::*;

#[test]
fn clear_sources() {
    accept(&[
        "fun f(a: Text): view Text { return a; }",
        // Only one parameter can lend something: an 'Int' is copied.
        "fun f(l: List<Text>, i: Int, p: Point): view Text { return l.get(i); }",
        "fun f(l: List<Text>, move t: Text): view Text { return l.get(0); }",
        "fun f(): view String { return \"a\"; }",
        "all: List<Text> = List.empty(); fun f(): view Text { return all.get(0); }",
        "all: List<Text> = List.empty(); fun f(a: Text): view Text { return all.get(0); }",
        "fun f(a: Text, b: Text): view(a, b) Text { if (a.value == 1) { return a; } return b; }",
        "fun f(a: Text, b: Text): view(a, b) Text { return a; }",
        "fun f(a: Text, b: Text): view(a) Text { read(b); x: view Text = a; return x; }",
        "fun f(a: Text, b: Text): view(a) Text { mut x: view Text = b; read(x); x = a; return x; }",
        "fun f(mut l: List<Text>, t: Text): mut view(l) Text { return l.getMut(0); }",
        "class C { a: Text = Text(1); fun f(b: Text): view Text { return a; } }",
        "class C { a: Text = Text(1); fun f(b: Text): view(this, b) Text { return if (a == b) { a } else { b }; } }",
        "class C { a: Text = Text(1); fun f(b: Text): view(b) Text { return b; } }",
        "class C { static fun f(b: Text): view Text { return b; } }",
        "fun f(o: Text?, other: Text): view(o, other) Text { return o ?: other; }",
        "fun f<T>(a: T, i: Int): view T { return a; }",
        "interface I { fun f(a: Text): view Text; }",
        "fun f(code: (Text) -> view Text, t: Text): view(code, t) Text { return code(t); }",
    ]);
}

#[test]
fn missing_or_wrong_sources() {
    reject(&[
        (
            "fun f(a: Text, b: Text): view Text { return a; }",
            WrongSource,
            "view Text",
        ),
        (
            "fun f<T>(a: T, b: T): view T { return a; }",
            WrongSource,
            "view T",
        ),
        (
            "fun f(a: shared Text, b: Text): view Text { return b; }",
            WrongSource,
            "view Text",
        ),
        (
            "class C { static fun f(a: Text, b: Text): view Text { return a; } }",
            WrongSource,
            "view Text",
        ),
    ]);
    reject(&[
        ("interface I { fun f(move a: Text): view(a) Text; }", WrongSource, "a"),
        ("interface I { move fun f(): view(this) Text; }", WrongSource, "this"),
        ("fun f(a: Text, b: Text): view(a) Text { return b; }", WrongSource, "b"),
        ("fun f(a: Text, b: Text): view(a) Text { return b; }", WrongSource, "b"),
        ("fun f(a: Text, b: User): view(a) Text { return b.name; }", WrongSource, "b.name"),
        ("fun f(a: Text, b: Text): view(a) Text { return if (a == b) { a } else { b }; }",
            WrongSource, "if (a == b) { a } else { b }"),
        ("fun f(a: Text, b: Text): view(a) Text { x: view Text = b; return x; }", WrongSource, "b"),
        ("fun f(a: Text, b: Text): view(a) Text { mut x: view Text = a; if (a == b) { x = b; } return x; }",
            WrongSource, "b"),
        ("fun f(a: List<Text>, b: List<Text>): view(a) Text { for (x: Text in b) { return x; } return a.get(0); }",
            WrongSource, "b"),
        ("fun f(a: Text, b: Text?): view(a) Text { return match (b) { Some(x) -> x, None -> a }; }",
            WrongSource, "b"),
        ("fun f(a: Text, b: Text): view(a) Text? { return Some(b); }", WrongSource, "Some(b)"),
        ("class C { a: Text = Text(1); fun f(b: Text): view Text { return b; } }", WrongSource, "b"),
        ("class C { a: Text = Text(1); fun f(b: Text): view(b) Text { return a; } }",
            WrongSource, "a"),
        ("fun f(code: (Text) -> view Text, t: Text): view(t) Text { return code(t); }",
            WrongSource, "code(t)"),
    ]);
}

#[test]
fn only_the_signature_matters_for_a_call() {
    let pick = "fun first(a: Text, b: Text): view(a, b) Text { return a; } \
        fun only(a: Text, b: Text): view(a) Text { return a; } \
        class C { mut a: Text = Text(1); mut fun clear(): Unit { } \
            fun or(b: Text): view(this, b) Text { return a; } } ";
    let with = |code: &str| format!("{pick}{code}");
    accept(&[
        &with("fun f(a: Text, mut b: Text): Unit { x: view Text = only(a, b); change(mut b); read(x); }"),
        &with("fun f(mut c: C, b: Text): Unit { x: view Text = c.or(b); read(x); c.clear(); }"),
        "fun f(mut l: List<Text>, i: Int): Unit { x: view Text = g(l, i); read(x); l.clear(); } \
         fun g(l: List<Text>, i: Int): view Text { return l.get(i); }",
    ]);
    reject(&[
        (&with("fun f(a: Text, mut b: Text): Unit { x: view Text = first(a, b); change(mut b); read(x); }"),
            BrokenView, "b"),
        (&with("fun f(mut c: C, b: Text): Unit { x: view Text = c.or(b); c.clear(); read(x); }"),
            BrokenView, "c"),
        (&with("fun f(c: C, mut b: Text): Unit { x: view Text = c.or(b); change(mut b); read(x); }"),
            BrokenView, "b"),
        ("fun f(mut l: List<Text>): Unit { code: () -> view Text = () -> l.get(0); x: view Text = code(); \
            l.clear(); read(x); }", BrokenView, "l"),
        ("fun f(move code: () -> view Text): Unit { x: view Text = code(); keep(move code); read(x); } \
          fun keep(move c: () -> view Text): Unit { }", BrokenView, "code"),
    ]);
}

#[test]
fn stored_views() {
    accept(&[
        "fun f(l: List<Text>): Unit { x: view Text = l.get(0); y: view Text? = None; }",
        "fun f(code: (Text) -> view Text): Unit { }",
    ]);
    reject(&[
        ("data class C(a: view Text);", StoredView, "view Text"),
        (
            "class C { mut a: view Text? = None; }",
            StoredView,
            "view Text",
        ),
        (
            "class C { mut a: List<view Text> = List.empty(); }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(): Unit { l: List<view Text> = List.empty(); }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(): Unit { l: List<view Text?> = List.empty(); }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(l: List<Text>): List<view Text> { return List.empty(); }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(p: (view Text, Int)): Unit { }",
            StoredView,
            "view Text",
        ),
        ("enum E { A(t: view Text) }", StoredView, "view Text"),
        ("fun f(a: view Text): Unit { }", StoredView, "view Text"),
        (
            "fun f(a: mut view Text): Unit { }",
            StoredView,
            "mut view Text",
        ),
        (
            "fun f(code: (view Text) -> Unit): Unit { }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(l: List<Text>): Unit { for (x: view Text in l) { } }",
            StoredView,
            "view Text",
        ),
        (
            "fun f(l: List<Text>): Unit { l.map((x: view Text) -> x.value); }",
            StoredView,
            "view Text",
        ),
    ]);
    // Even if nobody writes the type.
    reject(&[
        (
            "fun f(l: List<Text>): Unit { x: List<Text> = List.of(l.get(0)); }",
            NotOwned,
            "l.get(0)",
        ),
        (
            "fun f(l: List<Text>): Unit { x: (Text, Int) = (l.get(0), 1); }",
            NotOwned,
            "l.get(0)",
        ),
    ]);
}
