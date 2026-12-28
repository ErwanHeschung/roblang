//! How long views last inside a function.

mod common;

use common::{accept, errors, reject};
use rob_diagnostics::Code::{self, *};

fn list(statements: &str) -> String {
    format!(
        "class Pack {{ mut items: List<Text> = List.empty(); mut one: Text = Text(1); \
            fun first(): view Text {{ return items.get(0); }} \
            fun maybe(): view Text? {{ return Some(one); }} \
            mut fun each(code: () -> Unit): Unit {{ }} \
            mut fun firstMut(): mut view Text {{ return items.getMut(0); }} \
            mut fun clear(): Unit {{ items.clear(); }} }} \
         fun same(a: Text): view Text {{ return a; }} \
         fun either(a: Text, b: Text): view(a, b) Text {{ return a; }} \
         fun f(mut l: List<Text>, mut l2: List<Text>, mut p: Pack, mut n: Int, b: Bool) \
        : Unit throws Failure {{ {statements} }}"
    )
}

fn accept_list(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(&list(code)), [], "{code}");
    }
}

fn reject_list(programs: &[(&str, Code, &str)]) {
    for (code, expected, text) in programs {
        assert_eq!(
            errors(&list(code)),
            [(*expected, text.to_string())],
            "{code}"
        );
    }
}

#[test]
fn views_that_are_no_longer_used() {
    accept_list(&[
        "x: view Text = l.get(0); read(x); l.clear();",
        "x: view Text = l.get(0); l2.clear(); read(x);",
        "x: view Text = l.get(0); read(x); l.clear(); y: view Text = l.get(0); read(y);",
        "x: view Text = p.one; p.items.clear(); read(x);",
        "x: view Text = l.get(0); l.add(x.clone());",
        "x: mut view Text = l.getMut(0); l.add(x.clone());",
        "x: view Text = l.get(0); read(l.get(1)); read(x);",
        "x: Text = l.get(0).clone(); l.clear(); read(x);",
        "x: Int = l.get(0).value; l.clear(); n = x;",
        "x: view Text = l.get(0); if (b) { l.clear(); } else { read(x); }",
        "x: view Text = l.get(0); if (b) { l.clear(); return; } read(x);",
        "mut x: view Text = l.get(0); l.clear(); x = l2.get(0); read(x);",
        "mut x: view Text = l.get(0); while (b) { read(x); l.clear(); x = l.get(0); }",
        "while (b) { x: view Text = l.get(0); read(x); l.clear(); }",
        "x: mut view Text = l.getMut(0); change(mut x); l.clear();",
        "x: mut view Text = l.getMut(0); y: view Text = x; read(y); change(mut x); l.clear();",
        "x: view Text = l.get(0); y: view Text = x; read(x); read(y); l.clear();",
    ]);
}

#[test]
fn views_that_are_still_used() {
    reject_list(&[
        ("x: view Text = l.get(0); l.clear(); read(x);", BrokenView, "l"),
        ("x: view Text = p.first(); p.clear(); read(x);", BrokenView, "p"),
        ("x: view Text = p.first(); p.items.clear(); read(x);", BrokenView, "p.items"),
        ("x: view Text = p.one; p.clear(); read(x);", BrokenView, "p"),
        ("x: view Text = p.one; p.one = make(); read(x);", BrokenView, "p.one"),
        ("x: view Text = p.one; p = Pack(); read(x);", BrokenView, "p"),
        ("x: view Text = l.get(0); set(mut l.getMut(0), Text(x.value));", BrokenView, "l"),
        ("x: view Text = p.first(); set(mut p.one, x);", BrokenView, "p.one"),
        ("x: view Text = p.first(); p.each(() -> read(x));", BrokenView, "p"),
        ("x: view Text = same(l.get(0)); l.clear(); read(x);", BrokenView, "l"),
        ("x: view Text = either(p.one, l.get(0)); l.clear(); read(x);", BrokenView, "l"),
        ("x: view Text = if (b) { l.get(0) } else { p.one }; l.clear(); read(x);", BrokenView, "l"),
        ("x: view Text = l.get(0); y: view Text = x; l.clear(); read(y);", BrokenView, "l"),
        ("x: view Text? = p.maybe(); p.clear(); if (x != None) { read(x); }", BrokenView, "p"),
        ("mut x: view Text = l2.get(0); if (b) { x = l.get(0); } l.clear(); read(x);",
            BrokenView, "l"),
        ("mut x: view Text = l.get(0); while (b) { read(x); l.clear(); }", BrokenView, "l"),
        ("mut x: view Text = l2.get(0); while (b) { l.clear(); read(x); x = l.get(0); }",
            BrokenView, "l"),
        ("x: mut view Text = l.getMut(0); read(l.get(1)); change(mut x);", BrokenView, "l"),
        ("x: mut view Text = l.getMut(0); y: view Text = x; change(mut x); read(y);",
            BrokenView, "x"),
        ("x: view Text = l.get(0); try { try risky(); l.clear(); } catch (e: Failure) { } read(x);",
            BrokenView, "l"),
        ("x: view Text = l.get(0); try { l.clear(); try risky(); } catch (e: Failure) { read(x); }",
            BrokenView, "l"),
        ("x: view Text = l.get(0); try { l.clear(); } finally { read(x); }", BrokenView, "l"),
        ("a: Text = make(); x: view Text = a; send(move a); read(x);", BrokenView, "a"),
        ("x: view Text = l.get(0); run(() -> l.clear()); read(x);", BrokenView, "() -> l.clear()"),
        ("x: view Text = l.get(0); l.clear(); run(() -> read(x));", BrokenView, "l"),
    ]);
}

#[test]
fn loops() {
    accept_list(&[
        "for (x: Text in l) { l2.add(x.clone()); }",
        "for (x: Text in l) { read(l.get(0)); }",
        "for (x: Text in l) { l.clear(); break; }",
        "for (x: Text in l) { if (b) { l.clear(); return; } }",
        "for (x: Text in l) { read(x); } l.clear();",
        "for (x: Text in l.clone()) { l.add(x.clone()); }",
        "for (i: Int in 0..l.size()) { l.add(make()); }",
        "for (mut x: Text in mut l) { change(mut x); }",
        "for (move x: Text in l.clone()) { l.add(move x); }",
        "mut last: view Text? = None; for (x: Text in l) { last = x; } if (last != None) { read(last); } l.clear();",
    ]);
    reject_list(&[
        ("for (x: Text in l) { l.add(make()); }", BrokenView, "l"),
        (
            "for (x: Text in l) { l.clear(); read(x); break; }",
            BrokenView,
            "l",
        ),
        ("for (x: Text in p.items) { p.clear(); }", BrokenView, "p"),
        (
            "for (mut x: Text in mut l) { read(l.get(0)); }",
            BrokenView,
            "l",
        ),
        (
            "for (x: Text in l) { for (y: Text in l2) { l.clear(); } }",
            BrokenView,
            "l",
        ),
        (
            "for (x: Text in l) { if (b) { l.clear(); continue; } }",
            BrokenView,
            "l",
        ),
        (
            "mut last: view Text? = None; for (x: Text in l) { last = x; } l.clear(); \
          if (last != None) { read(last); }",
            BrokenView,
            "l",
        ),
        (
            "mut last: view Text? = None; for (move x: Text in l.clone()) { last = x; } \
          if (last != None) { read(last); }",
            ViewTooLong,
            "x",
        ),
    ]);
}

#[test]
fn matches() {
    accept_list(&[
        "match (p.maybe()) { Some(x) -> read(x), None -> p.clear() };",
        "match (p.maybe()) { Some(x) -> { read(x); p.clear(); }, None -> { } };",
        "m: Text = match (p.maybe()) { Some(x) -> x.clone(), None -> make() }; p.clear();",
    ]);
    reject_list(&[
        ("match (p.maybe()) { Some(x) -> { p.clear(); read(x); }, None -> { } };", BrokenView, "p"),
        ("x: view Text = match (p.maybe()) { Some(x) -> x, None -> p.one }; p.clear(); read(x);",
            BrokenView, "p"),
        ("mut x: view Text = l.get(0); match (Some(make())) { Some(y) -> { x = y; }, None -> { } }; read(x);",
            ViewTooLong, "y"),
        ("x: view Text = match (Some(make())) { Some(y) -> y, None -> l.get(0) }; read(x);",
            ViewTooLong, "y"),
    ]);
}

#[test]
fn values_that_end() {
    accept_list(&[
        "x: view Text = make(); read(x);",
        "x: view Text = if (b) { make() } else { l.get(0) }; read(x);",
        "read(if (b) { make() } else { l.get(0) });",
        "read(match (p.maybe()) { Some(x) -> make(), None -> l.get(0) });",
        "a: Text = make(); x: view Text = a; read(x);",
        "mut x: view Text = l.get(0); if (b) { a: Text = make(); x = a; read(x); } x = l.get(1); read(x);",
        "x: view Text = if (b) { a: view Text = l.get(0); a } else { l.get(1) }; read(x);",
        "read(if (b) { a: view Text = l.get(0); a } else { l.get(1) });",
    ]);
    reject_list(&[
        ("mut x: view Text = l.get(0); if (b) { a: Text = make(); x = a; } read(x);", ViewTooLong, "a"),
        ("mut x: view Text = l.get(0); if (b) { x = if (b) { make() } else { l.get(0) }; } read(x);",
            ViewTooLong, "if (b) { make() } else { l.get(0) }"),
        ("mut x: view Text = l.get(0); if (b) { x = make(); } read(x);", ViewTooLong, "make()"),
        ("mut x: view Text = l.get(0); while (b) { read(x); a: Text = make(); x = a; }",
            ViewTooLong, "a"),
        ("mut x: view Text = l.get(0); while (true) { a: Text = make(); x = a; break; } read(x);",
            ViewTooLong, "a"),
        ("read(if (b) { a: Text = make(); same(a) } else { l.get(1) });", ViewTooLong, "same(a)"),
        ("x: view Text = if (b) { a: Text = make(); same(a) } else { l.get(1) }; read(x);", ViewTooLong, "same(a)"),
    ]);
}

#[test]
fn returned_views() {
    accept(&[
        "fun f(a: List<Text>): view Text { x: view Text = a.get(0); return x; }",
        "fun f(a: List<Text>): view Text { for (x: Text in a) { return x; } return a.get(0); }",
        "fun f(a: List<Text>): view Text { x: view Text = a.get(0); return x; }",
        "fun f(a: Text?): view Text? { return match (a) { Some(x) -> Some(x), None -> None }; }",
        "fun f(a: List<Text>): view Text { local: Text = make(); read(local); return a.get(0); }",
        "class C { a: Text = Text(1); fun f(): view Text { return a; } }",
        "fun f(a: String): view String { return \"none\"; }",
    ]);
    reject(&[
        (
            "fun f(a: Text): view Text { local: Text = make(); return local; }",
            ViewTooLong,
            "local",
        ),
        (
            "fun f(a: Text): view Text { local: Text = make(); return local; }",
            ViewTooLong,
            "local",
        ),
        (
            "fun f(a: Text): view Text { return make(); }",
            ViewTooLong,
            "make()",
        ),
        (
            "fun f(a: Text): view Text { local: Text = make(); x: view Text = local; return x; }",
            ViewTooLong,
            "local",
        ),
        (
            "fun f(move a: Text): view Text { return a; }",
            ViewTooLong,
            "a",
        ),
        (
            "fun f(a: Text): view Text? { local: Text = make(); return Some(local); }",
            ViewTooLong,
            "Some(local)",
        ),
        (
            "fun f(a: String): view String { return \"${a}!\"; }",
            ViewTooLong,
            "\"${a}!\"",
        ),
        (
            "class C { a: Text = Text(1); move fun f(): view Text { return a; } }",
            ViewTooLong,
            "a",
        ),
    ]);
}

#[test]
fn lambdas() {
    accept_list(&[
        "code: () -> Unit = () -> l.clear(); code(); l.clear();",
        "code: () -> Unit = () -> read(l.get(0)); read(l.get(0)); code();",
        "code: () -> Unit = () -> println(\"\"); keep(move code);",
        "match ((() -> read(p.one), make())) { (code, x) -> { send(move x); code(); p.clear(); } };",
        "mut code: () -> Unit = () -> { }; run(() -> { code = () -> println(\"\"); }); code();",
    ]);
    reject_list(&[
        ("code: () -> Unit = () -> read(l.get(0)); l.clear(); code();", BrokenView, "l"),
        ("code: () -> Unit = () -> l.clear(); read(l.get(0)); code();", BrokenView, "l"),
        ("code: () -> Unit = () -> { n += 1; }; n = 2; code();", BrokenView, "n"),
        ("code: () -> Unit = () -> read(l.get(0)); other: () -> Unit = code; l.clear(); other();",
            BrokenView, "l"),
        ("code: () -> Unit = () -> read(l.get(0)); keep(move code);", LambdaWithoutMove, "code"),
        ("code: () -> Unit = if (b) { a: Text = make(); () -> read(a) } else { () -> read(l.get(0)) }; code();",
            ViewTooLong, "() -> read(a)"),
        ("code: () -> Unit = (() -> read(p.one), 1).0; p.clear(); code();", BrokenView, "p"),
        ("code: () -> Unit = (() -> read(p.one)) as () -> Unit; p.clear(); code();", BrokenView, "p"),
        ("match ((() -> read(p.one), 1)) { (code, _) -> { p.clear(); code(); } };", BrokenView, "p"),
        ("both: (() -> Unit, Int) = (() -> read(p.one), 1); \
          match (move both) { (code, _) -> { p.clear(); code(); } };", BrokenView, "p"),
        ("mut code: () -> Unit = () -> { }; run(() -> { code = () -> read(p.one); }); code();",
            LambdaWithoutMove, "() -> read(p.one)"),
        ("mut x: view Text = l.get(0); run(() -> { a: Text = make(); x = a; }); read(x);",
            ViewTooLong, "a"),
    ]);
    reject(&[(
        "fun f(l: List<Text>): () -> Unit { code: () -> Unit = () -> read(l.get(0)); return code; }",
        LambdaWithoutMove, "code",
    ), (
        "fun f(mut code: () -> Unit, t: Text): Unit { code = () -> read(t); }",
        LambdaWithoutMove, "() -> read(t)",
    )]);
}

#[test]
fn elements_that_a_function_yields() {
    let with = |code: &str| {
        list(code)
            + " class Team { mut one: Text = Text(1); mut n: Int = 0;
                fun each(): yields view Text { yield one; }
                mut fun change(): yields mut view Text { yield one; }
                fun fresh(): yields Text { yield Text(2); } }"
    };
    for code in [
        "mut t: Team = Team(); for (x: Text in t.each()) { read(x); } t.n = 1;",
        "mut t: Team = Team(); for (x: Text in t.each()) { t.n = 1; break; }",
        "mut t: Team = Team(); for (mut x: Text in t.change()) { change(mut x); }",
        "t: Team = Team(); for (x: Text in t.fresh()) { l.add(move x); }",
        "t: Team = Team(); mut k: view Text = l.get(0); for (x: Text in t.each()) { k = x; } read(k);",
    ] {
        assert_eq!(errors(&with(code)), [], "{code}");
    }
    for (code, expected, text) in [
        ("mut t: Team = Team(); for (x: Text in t.each()) { t.n = 1; }", BrokenView, "t.n"),
        ("mut t: Team = Team(); for (x: Text in t.change()) { n = t.n; }", BrokenView, "t.n"),
        ("t: Team = Team(); for (x: Text in t.each()) { l.add(move x); }", NotOwned, "x"),
        ("mut t: Team = Team(); mut k: view Text = l.get(0); for (x: Text in t.each()) { k = x; } t.n = 1; read(k);", BrokenView, "t.n"),
    ] {
        assert_eq!(errors(&with(code)), [(expected, text.to_string())], "{code}");
    }
}
