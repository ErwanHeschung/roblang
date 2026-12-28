//! Values that change, and values that are used at the same time.

mod common;

use common::{accept, accept_in_body, body, diagnostics, errors, reject, reject_in_body, TYPES};
use rob_diagnostics::Code::*;

/// `Log` has a method of each kind.
const LOG: &str = "class Log { \
        mut lines: List<Text> = List.empty(); fixed: List<Text> = List.empty(); mut count: Int = 0; \
        mut fun add(n: Int): Unit { count += n; } \
        mut fun addText(t: Text): Unit { } \
        fun size(): Int { return lines.size(); } \
        fun last(): view Text { return lines.get(0); } \
        mut fun lastMut(): mut view Text { return lines.getMut(0); } \
        mut fun each(code: () -> Unit): Unit { } \
        fun readEach(code: () -> Unit): Unit { } \
        fun with(mut t: Text): Unit { } \
    } \
    fun useLog(log: Log, code: () -> Unit): Unit { } \
    fun addOne(mut log: Log): Int { return 1; } \
    fun three(a: Text, b: Int, c: Text): Unit { } ";

fn log(statements: &str) -> String {
    format!(
        "{LOG} fun f(mut log: Log, mut other: Log, lent: Log, move mine: Log, node: shared Log, \
         mut logs: List<Log>, mut n: Int, b: Bool): Unit {{ {statements} }}"
    )
}

fn accept_log(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(&log(code)), [], "{code}");
    }
}

fn reject_log(programs: &[(&str, rob_diagnostics::Code, &str)]) {
    for (code, expected, text) in programs {
        assert_eq!(
            errors(&log(code)),
            [(*expected, text.to_string())],
            "{code}"
        );
    }
}

#[test]
fn values_that_can_change() {
    accept_in_body(&[
        "change(mut other);",
        "mut x: Text = t; change(mut x); change(mut x);",
        "change(make());",
    ]);
    accept_log(&[
        "log.add(1); log.add(2);",
        "log.count += 1;",
        "log.lines.clear();",
        "log.lastMut().value;",
        "change(log.lastMut());",
        "change(mut log.lines.getMut(0));",
        "v: mut view Log = logs.getMut(0); v.add(1); v.count = 2;",
        "for (mut l: Log in mut logs) { l.add(1); l.count = 3; }",
        "for (mut l: Log in List.of(Log())) { l.add(1); }",
        "mut l: Log = mine; l.add(1);",
        "Log().add(1);",
        "addOne(Log());",
        "n += 1;",
        "log.each(() -> println(\"\"));",
        "run(() -> { log.add(1); n += 1; });",
        "mut p: (Log, Int) = (Log(), 1); p.0.add(1);",
        "m: mut view Log = if (b) { logs.getMut(0) } else { logs.getMut(1) }; m.add(1);",
        "cell: Cell<Log> = Cell(Log()); cell.getMut().add(1);",
        "cell: shared Cell<Log> = shared Cell(Log()); cell.getMut().add(1);",
    ]);
    accept(&[
        "class C { mut a: Text = Text(1); mut fun f(): Unit { change(mut a); change(mut this.a); g(); } mut fun g(): Unit { } }",
        "class C { mut a: Text = Text(1); move fun f(): Unit { change(mut a); } }",
        "class C { a: List<Text>; C() { a = List.empty(); a.add(make()); this.a.add(make()); } }",
        "open class A { mut fun g(): Unit { } } class C : A { mut fun f(): Unit { super.g(); } }",
        "fun f(mut o: Text?): Unit { if (o != None) { change(mut o); } }",
        "class C { static mut n: Int = 0; fun f(): Unit { C.n = 1; n += 1; } }",
        "class C { mut a: Text = Text(1); mut fun f(): mut view Text { return a; } }",
        "fun f(mut u: User): mut view Text { return u.mail; }",
    ]);
}

#[test]
fn values_that_cannot_change() {
    reject_in_body(&[
        ("change(mut lent);", NotMutable, "lent"),
        ("change(lent);", NotMutable, "lent"),
        ("change(mut t);", NotMutable, "t"),
        ("x: Text = make(); change(mut x);", NotMutable, "x"),
        (
            "mut u: User = user; change(mut u.name);",
            NotMutable,
            "u.name",
        ),
        ("change(mut user.mail);", NotMutable, "user.mail"),
        ("change(mut node.mail);", NotMutable, "node.mail"),
        ("user.mail = make();", NotMutable, "user.mail"),
        ("node.mail = make();", NotMutable, "node.mail"),
        ("change(list.get(0));", NotMutable, "list.get(0)"),
        ("v: view Text = other; change(mut v);", NotMutable, "v"),
        ("mut v: view Text = other; change(mut v);", NotMutable, "v"),
        ("v: mut view Text = lent; ", NotMutable, "lent"),
        ("for (mut x: Text in mut list) { }", NotMutable, "list"),
        (
            "match (o) { Some(x) -> change(mut x), None -> { } };",
            NotMutable,
            "x",
        ),
    ]);
    reject_log(&[
        ("lent.add(1);", NotMutable, "lent"),
        ("lent.count = 1;", NotMutable, "lent.count"),
        ("lent.count += 1;", NotMutable, "lent.count"),
        ("lent.lines.clear();", NotMutable, "lent.lines"),
        ("log.fixed.clear();", NotMutable, "log.fixed"),
        ("node.add(1);", NotMutable, "node"),
        ("logs.get(0).add(1);", NotMutable, "logs.get(0)"),
        ("logs.get(0).count = 1;", NotMutable, "logs.get(0).count"),
        ("for (l: Log in logs) { l.add(1); }", NotMutable, "l"),
        (
            "for (move l: Log in List.of(Log())) { l.add(1); }",
            NotMutable,
            "l",
        ),
        ("run(() -> lent.add(1));", NotMutable, "lent"),
        ("change(log.last());", NotMutable, "log.last()"),
        ("p: (Log, Int) = (Log(), 1); p.0.add(1);", NotMutable, "p.0"),
    ]);
    reject(&[
        (
            "class C { mut n: Int = 0; fun f(): Unit { n = 1; } }",
            NotMutable,
            "n",
        ),
        (
            "class C { mut n: Int = 0; fun f(): Unit { n += 1; } }",
            NotMutable,
            "n",
        ),
        (
            "class C { mut n: Int = 0; fun f(): Unit { this.n = 1; } }",
            NotMutable,
            "this.n",
        ),
        (
            "class C { mut n: Int = 0; fun f(): Unit { run(() -> n = 1); } }",
            NotMutable,
            "n",
        ),
        (
            "class C { mut a: Text = Text(1); fun f(): Unit { change(mut a); } }",
            NotMutable,
            "a",
        ),
        (
            "class C { mut fun g(): Unit { } fun f(): Unit { g(); } }",
            NotMutable,
            "g",
        ),
        (
            "class C { mut fun g(): Unit { } fun f(): Unit { this.g(); } }",
            NotMutable,
            "this",
        ),
        (
            "open class A { mut fun g(): Unit { } } class C : A { fun f(): Unit { super.g(); } }",
            NotMutable,
            "super",
        ),
        (
            "class C { a: List<Text>; C(a: List<Text>) { this.a = a; } mut fun f(): Unit { a.clear(); } }",
            NotMutable,
            "a",
        ),
        (
            "all: List<Text> = List.empty(); fun f(): Unit { all.clear(); }",
            NotMutable,
            "all",
        ),
        (
            "class C { mut a: Text = Text(1); fun f(): mut view Text { return a; } }",
            NotMutable,
            "a",
        ),
        (
            "fun f(u: User): mut view Text { return u.mail; }",
            NotMutable,
            "u.mail",
        ),
        (
            "fun f(u: User): mut view Text { return u.mail; }",
            NotMutable,
            "u.mail",
        ),
        (
            "fun f(items: List<Text>): mut view Text? { return Some(items.get(0)); }",
            NotMutable,
            "Some(items.get(0))",
        ),
        (
            "interface I { mut fun g(): Unit; } fun f(i: I): Unit { i.g(); }",
            NotMutable,
            "i",
        ),
        (
            "interface I { mut fun g(): Unit; } fun f<T: I>(i: T): Unit { i.g(); }",
            NotMutable,
            "i",
        ),
        (
            "fun f(mut o: shared Text): Unit { change(mut o); }",
            NotMutable,
            "o",
        ),
        (
            "fun f(list: shared List<Text>): Unit { for (mut x: Text in mut list) { } }",
            NotMutable,
            "list",
        ),
    ]);
}

#[test]
fn markers() {
    accept_in_body(&[
        "change(mut other);",
        "read(other);",
        "set(mut other, lent);",
    ]);
    reject_in_body(&[
        ("change(other);", WrongMut, "other"),
        ("read(mut other);", WrongMut, "mut"),
        (
            "mut l: List<Text> = list; for (mut x: Text in l) { }",
            WrongMut,
            "l",
        ),
        (
            "mut l: List<Text> = list; for (x: Text in mut l) { }",
            WrongMut,
            "mut",
        ),
    ]);
    reject(&[
        (
            "fun take(move n: Int): Unit { } fun f(mut n: Int): Unit { take(mut n); }",
            WrongMut,
            "mut",
        ),
        (
            "fun f(move g: (mut Text) -> Unit, mut t: Text): Unit { g(t); }",
            WrongMut,
            "t",
        ),
        (
            "fun up(mut n: Int): Unit { } fun f(mut n: Int): Unit { up(n); }",
            WrongMut,
            "n",
        ),
    ]);
}

#[test]
fn separate_values() {
    accept_in_body(&[
        "pair(mut other, make());",
        "mut u: User = user; mut x: Text = t; pair(mut u.mail, mut x);",
        "set(mut other, other.clone());",
    ]);
    accept_log(&[
        "log.add(log.size());",
        "log.add(log.count);",
        "log.add(addOne(mut log));",
        "log.lines.add(log.last().clone());",
        "mut p: (Log, Log) = (Log(), Log()); p.0.addText(p.1.last());",
        "x: Int = addOne(mut log) + addOne(mut log);",
        "same: Bool = log.last() == log.last();",
        "same: Bool = log.last() == other.last();",
        "three(log.last(), log.size(), log.last());",
        "three(log.last(), other.size(), log.last());",
        "three(log.last().clone(), addOne(mut log), other.last());",
        "other.addText(log.last());",
        "log.readEach(() -> println(\"${log.count}\"));",
        "useLog(log, () -> other.add(1));",
        "log.each(() -> other.add(1));",
        "useLog(log, () -> { inner: Log = Log(); println(\"${inner.count}\"); });",
        "change(log.lastMut()); change(log.lastMut());",
    ]);
    accept(&[
        "class C { mut a: Text = Text(1); mut b: Text = Text(2); mut fun f(): Unit { pair(mut a, mut b); } }",
        "class C { mut a: List<Text> = List.empty(); b: Text = Text(2); \
            mut fun f(): Unit { a.add(b.clone()); set(mut a.getMut(0), b); } }",
        "class C { cell: Cell<List<Int>> = Cell(List.empty()); fun next(): Int { return 1; } \
            fun f(): Unit { cell.getMut().add(next()); } }",
    ]);
}

#[test]
fn uses_at_the_same_time() {
    reject_in_body(&[
        ("pair(mut other, mut other);", Conflict, "other"),
        ("set(mut other, other);", Conflict, "other"),
        (
            "mut u: User = user; set(mut u.mail, u.mail);",
            Conflict,
            "u.mail",
        ),
    ]);
    reject_log(&[
        ("log.addText(log.last());", Conflict, "log.last()"),
        (
            "log.addText(log.lines.get(0));",
            Conflict,
            "log.lines.get(0)",
        ),
        (
            "three(log.last(), addOne(mut log), other.last());",
            Conflict,
            "addOne(mut log)",
        ),
        (
            "change(log.lastMut()); set(log.lastMut(), log.last());",
            Conflict,
            "log.last()",
        ),
        (
            "pair(log.lastMut(), log.lastMut());",
            Conflict,
            "log.lastMut()",
        ),
        (
            "same: Bool = log.last() == log.lastMut();",
            Conflict,
            "log.lastMut()",
        ),
        ("log.each(() -> log.add(1));", Conflict, "() -> log.add(1)"),
        (
            "log.each(() -> println(\"${log.count}\"));",
            Conflict,
            "() -> println(\"${log.count}\")",
        ),
        (
            "useLog(log, () -> log.add(1));",
            Conflict,
            "() -> log.add(1)",
        ),
        (
            "useLog(log, () -> run(() -> log.add(1)));",
            Conflict,
            "() -> run(() -> log.add(1))",
        ),
        (
            "log.with(mut log.lines.getMut(0));",
            Conflict,
            "log.lines.getMut(0)",
        ),
        (
            "log.lines.getMut(0) == log.lines.get(0);",
            Conflict,
            "log.lines.get(0)",
        ),
        (
            "logs.getMut(logs.size()).add(logs.size());",
            Conflict,
            "logs.size()",
        ),
        (
            "logs.getMut(0).addText(logs.get(1).last());",
            Conflict,
            "logs.get(1).last()",
        ),
    ]);
    reject(&[
        ("class C { mut a: Text = Text(1); mut fun g(t: Text): Unit { } mut fun f(): Unit { g(a); } }",
            Conflict, "a"),
        ("class C { mut a: Text = Text(1); fun g(mut t: Text): Unit { } mut fun f(): Unit { g(mut a); } }",
            Conflict, "a"),
        ("class N { fun go(mut other: shared N): Unit { } } fun f(mut n: shared N): Unit { n.go(mut n); }",
            Conflict, "n"),
        ("fun two2(a: shared Text, mut b: shared Text): Unit { } fun f(mut n: shared Text): Unit { two2(n, mut n); }",
            Conflict, "n"),
        ("fun longest(a: Text, b: Text): view(a, b) Text { return a; } \
          fun f(mut x: Text, y: Text): Unit { set(mut x, longest(y, x)); }", Conflict, "longest(y, x)"),
        ("fun find(items: List<Text>, key: Text): view(items) Text { return items.get(0); } \
          fun f(mut l: List<Text>, k: Text): Unit { set(mut l.getMut(0), find(l, k)); }",
            Conflict, "find(l, k)"),
    ]);
    accept(&[
        "fun find(items: List<Text>, key: Text): view(items) Text { return items.get(0); } \
        fun f(l: List<Text>, mut k: Text): Unit { set(mut k, find(l, k)); }",
    ]);
}

#[test]
fn fixes_and_messages() {
    let fixed = |code: &str| {
        let source = format!("{TYPES}{}", body(code));
        let errors = diagnostics(&source);
        let [error] = &errors[..] else {
            panic!("{code}: {errors:?}");
        };
        let mut result = source.clone();
        for edit in error.fixes[0].edits.iter().rev() {
            result.replace_range(edit.span.start..edit.span.end, &edit.text);
        }
        assert_eq!(diagnostics(&result), [], "{result}");
        let start = result.rfind("throws Failure {").unwrap();
        let text = &result[start + "throws Failure { ".len()..];
        text.trim_end_matches(" }").to_owned()
    };
    assert_eq!(fixed("change(other);"), "change(mut other);");
    assert_eq!(fixed("read(mut other);"), "read(other);");
    assert_eq!(
        fixed("x: Text = make(); change(mut x);"),
        "mut x: Text = make(); change(mut x);"
    );
    assert_eq!(fixed("change(mut lent);"), "change(mut lent);"); // 'mut lent' in the signature

    let message = |code: &str| {
        let errors = diagnostics(&format!("{TYPES}{}", log(code)));
        let messages = errors.into_iter().map(|error| error.message);
        messages.collect::<Vec<_>>().join("; ")
    };
    assert_eq!(
        message("lent.add(1);"),
        "'lent' cannot change: this parameter only reads it"
    );
    assert_eq!(
        message("log.addText(log.last());"),
        "'log' is changed and read at the same time"
    );
    assert_eq!(
        message("pair(log.lastMut(), log.lastMut());"),
        "'log' is changed twice at the same time"
    );
    assert_eq!(
        message("log.addText(log.lines.get(0));"),
        "'log' is changed while 'log.lines' is used"
    );
}

/// It used to offer to change the method that is written before.
#[test]
fn first_value_of_a_field() {
    let source = "class A { mut n: Int = 1; fun early(): Unit { } \
        mut fun add(): Int { n = 2; return 3; } m: Int = add(); }";
    let errors = diagnostics(source);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, NotMutable);
    assert_eq!(errors[0].fixes, []);
}
