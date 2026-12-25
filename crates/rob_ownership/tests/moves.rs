//! Values that are moved.

use rob_diagnostics::Code::{self, *};
use rob_diagnostics::Diagnostic;
use rob_parser::parse_file;
use rob_resolve::resolve;

/// `Text` stands for any type that is not `Copy`.
const TYPES: &str = "class Text(value: Int) : Clonable, Equatable { } \
    class User(name: Text, mut mail: Text) { } \
    data class Point(x: Int, y: Int) : Copy; \
    enum Shape { Named(text: Text), Pair(a: Text, b: Text), Empty } \
    class Failure : Error { public fun message(): String { return \"\"; } } \
    class Box { \
        mut item: Text = Text(1); \
        move fun open(): Text { return item; } \
        fun look(): view Text { return item; } \
        fun check(other: Text): Bool { return true; } \
    } \
    fun read(t: Text) { } fun sendUser(move u: User) { } fun change(mut t: Text) { } fun send(move t: Text) { } \
    fun two(a: Text, move b: Text) { } \
    fun risky(): Unit throws Failure { } \
    fun riskySend(move t: Text): Unit throws Failure { } \
    fun keep(move run: () -> Unit) { } fun run(code: () -> Unit) { } \
    fun make(): Text { return Text(1); } \
    fun takes(move t: Text): Bool { return true; } \
    class Mouth { fun swallow(move t: Text): Bool { return true; } } \
    fun maybeBox(): Mouth? { return None; } ";

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    let checked = rob_types::check(source, &parsed.file, &resolved);
    assert_eq!(checked.errors, [], "{source}");
    rob_ownership::check(source, &parsed.file, &resolved, &checked)
}

/// The errors of declarations, with the text they point to.
fn errors(code: &str) -> Vec<(Code, String)> {
    let source = format!("{TYPES}{code}");
    let show = |e: Diagnostic| (e.code, source[e.span.start..e.span.end].to_owned());
    diagnostics(&source).into_iter().map(show).collect()
}

/// `t` is owned, `lent` is borrowed, and `other` can change.
fn body(statements: &str) -> String {
    format!(
        "fun f(move t: Text, lent: Text, mut other: Text, move user: User, move list: List<Text>, \
         b: Bool, node: shared User, move o: Text?) throws Failure {{ {statements} }}"
    )
}

fn accept(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(code), [], "{code}");
    }
}

fn accept_in_body(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(&body(code)), [], "{code}");
    }
}

fn reject(programs: &[(&str, Code, &str)]) {
    for (code, expected, text) in programs {
        assert_eq!(errors(code), [(*expected, text.to_string())], "{code}");
    }
}

fn reject_in_body(programs: &[(&str, Code, &str)]) {
    for (code, expected, text) in programs {
        let found = errors(&body(code));
        assert_eq!(found, [(*expected, text.to_string())], "{code}");
    }
}

#[test]
fn values_that_stay_usable() {
    accept_in_body(&[
        "read(t); read(t); send(move t);",
        "a: Text = t; read(a);",
        "p: Point = Point(1, 2); q: Point = p; r: Point = p;",
        "n: Int = 1; m: Int = n; x: Int = n;",
        "copy: Text = t.clone(); send(move t); read(copy);",
        "a: shared User = node; b2: shared User = node; read(node.name);",
        "v: view Text = t; read(v); send(move t);",
        "size: Int = t.value; send(move t);",
        "same: Bool = t == lent; send(move t);",
        "none: Text? = None; again: Text? = none;",
        "pair: (Int, Bool) = (1, b); p2: (Int, Bool) = pair; p3: (Int, Bool) = pair;",
        "println(\"${t.value}\"); send(move t);",
    ]);
}

#[test]
fn uses_after_a_move() {
    reject_in_body(&[
        ("a: Text = t; read(t);", UseAfterMove, "t"),
        ("send(move t); read(t);", UseAfterMove, "t"),
        ("send(move t); send(move t);", UseAfterMove, "t"),
        ("send(move t); a: Text = t;", UseAfterMove, "t"),
        ("send(move t); n: Int = t.value;", UseAfterMove, "t.value"),
        (
            "send(move t); println(\"${t.value}\");",
            UseAfterMove,
            "t.value",
        ),
        ("send(move t); c: Text = t.clone();", UseAfterMove, "t"),
        (
            "u: User = User(move t, make()); read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "s: Shape = Shape.Named(move t); read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "mut l: List<Text> = List.empty(); l.add(move t); read(t);",
            UseAfterMove,
            "t",
        ),
        ("pair: (Text, Int) = (t, 1); read(t);", UseAfterMove, "t"),
        ("a: Text? = t; read(t);", UseAfterMove, "t"),
        ("s: shared Text = shared t; read(t);", UseAfterMove, "t"),
        ("a: Text = o ?: make(); c: Text? = o;", UseAfterMove, "o"),
        ("a: Text = o!!; c: Text = o;", UseAfterMove, "o"),
        (
            "a: Text = if (b) { t } else { make() }; read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "a: Text = match (b) { true -> t, false -> make() }; read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "a: Text = if (b) { read(lent); t } else { make() }; read(t);",
            UseAfterMove,
            "t",
        ),
        // One error for a move.
        (
            "send(move t); read(t); read(t); read(t);",
            UseAfterMove,
            "t",
        ),
    ]);
}

#[test]
fn paths() {
    accept_in_body(&[
        "if (b) { send(move t); } else { read(t); }",
        "if (b) { send(move t); return; } read(t);",
        "if (b) { send(move t); throw Failure(); } read(t);",
        "if (b) { send(move t); panic(\"\"); }",
        "match (b) { true -> send(move t), false -> read(t) };",
        "while (b) { x: Text = make(); send(move x); }",
        "while (true) { send(move t); break; }",
        "while (true) { if (b) { send(move t); break; } read(t); }",
        "for (i: Int in 0..3) { if (b) { send(move t); return; } }",
        "mut x: Text = t; for (i: Int in 0..3) { send(move x); x = make(); }",
        "mut x: Text = t; while (b) { send(move x); if (b) { x = make(); continue; } x = make(); }",
        "mut x: Text = t; send(move x); x = make(); read(x);",
        "x: Text; if (b) { x = t; } else { x = make(); } send(move x);",
        "a: Bool = b && lent.value == 1 || t.value == 2; send(move t);",
    ]);
    reject_in_body(&[
        ("if (b) { send(move t); } read(t);", UseAfterMove, "t"),
        (
            "if (b) { read(lent); } else { send(move t); } read(t);",
            UseAfterMove,
            "t",
        ),
        ("while (b) { send(move t); }", UseAfterMove, "t"),
        ("while (b) { read(t); send(move t); }", UseAfterMove, "t"),
        ("for (i: Int in 0..3) { send(move t); }", UseAfterMove, "t"),
        (
            "for (i: Int in 0..3) { for (j: Int in 0..3) { send(move t); } }",
            UseAfterMove,
            "t",
        ),
        (
            "while (true) { if (b) { send(move t); continue; } break; }",
            UseAfterMove,
            "t",
        ),
        (
            "while (true) { if (b) { send(move t); break; } } read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "mut x: Text = t; while (b) { send(move x); if (b) { x = make(); } }",
            UseAfterMove,
            "x",
        ),
        (
            "match (b) { true -> send(move t), false -> read(lent) }; read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "mut x: Text = t; send(move x); if (b) { x = make(); } read(x);",
            UseAfterMove,
            "x",
        ),
    ]);
}

#[test]
fn errors_and_finally() {
    accept_in_body(&[
        "try { try risky(); send(move t); } catch (e: Failure) { read(t); }",
        "try { try risky(); } catch (e: Failure) { send(move t); return; } send(move t);",
        "try { try risky(); return; } catch (e: Failure) { } finally { read(t); } send(move t);",
        "try { if (b) { send(move t); return; } try risky(); } finally { read(lent); } read(t);",
        "while (b) { try { break; } finally { read(t); } } send(move t);",
        "try { try risky(); } catch (e: Failure) { throw e; }",
    ]);
    reject_in_body(&[
        ("try { try riskySend(move t); } catch (e: Failure) { read(t); }", UseAfterMove, "t"),
        ("try { send(move t); try risky(); } catch (e: Failure) { read(t); }", UseAfterMove, "t"),
        ("try { send(move t); try risky(); } catch (e: Failure) { } read(t);", UseAfterMove, "t"),
        ("try { try risky(); } catch (e: Failure) { send(move t); } read(t);", UseAfterMove, "t"),
        ("try { send(move t); return; } finally { read(t); }", UseAfterMove, "t"),
        ("try { try riskySend(move t); } finally { read(t); }", UseAfterMove, "t"),
        ("try { read(t); } finally { send(move t); } read(t);", UseAfterMove, "t"),
        ("try { try risky(); } catch (e: Failure) { send(move t); throw e; } finally { read(t); }",
            UseAfterMove, "t"),
        ("while (b) { try { send(move t); break; } finally { read(t); } }", UseAfterMove, "t"),
        // An error can also leave the 'finally' of a 'finally'.
        ("try { send(move t); } finally { try { read(lent); } finally { read(t); } }",
            UseAfterMove, "t"),
    ]);
}

#[test]
fn parts_of_a_value() {
    accept_in_body(&[
        "a: Text = user.name; read(user.mail);",
        "a: Text = user.name; m: Text = user.mail;",
        "pair: (Text, Text) = (t, make()); a: Text = pair.0; c: Text = pair.1;",
        "mut u: User = user; a: Text = u.mail; u.mail = make(); send(move u.mail);",
        "a: Text = User(make(), make()).name;",
    ]);
    reject_in_body(&[
        (
            "a: Text = user.name; read(user.name);",
            UseAfterMove,
            "user.name",
        ),
        (
            "a: Text = user.name; n: Int = user.name.value;",
            UseAfterMove,
            "user.name.value",
        ),
        ("a: Text = user.name; u: User = user;", UseAfterMove, "user"),
        (
            "u: User = user; read(user.name);",
            UseAfterMove,
            "user.name",
        ),
        (
            "pair: (Text, Text) = (t, make()); a: Text = pair.0; c: Text = pair.0;",
            UseAfterMove,
            "pair.0",
        ),
        (
            "mut u: User = user; sendUser(move u); u.mail = make();",
            UseAfterMove,
            "u.mail",
        ),
        (
            "mut u: User = user; send(move u.name); u.mail = make(); v: User = u;",
            UseAfterMove,
            "u",
        ),
    ]);
}

#[test]
fn values_of_someone_else() {
    accept_in_body(&[
        "send(lent.clone()); send(make());",
        "a: Text = node.name.clone();",
        "send(move other); other = make();",
        "for (move x: Text in move list) { send(move x); }",
        "for (move x: Text in List.of(make())) { send(move x); }",
        "for (move x: Int in 0..3) { }",
        "a: Text = o ?: return;",
    ]);
    accept(&[
        "fun makeShape(): Shape { return Shape.Empty; } \
         fun f() { match (makeShape()) { Shape.Named(x) -> send(move x), _ -> { } }; }",
        "fun f(move o: Text?) { match (o) { Some(x) -> read(x), None -> { } }; send(move o!!); }",
        "fun f(user: User): view Text { return user.name; }",
        "fun f(user: User): view Text? { return Some(user.name); }",
        "fun f(user: User, b: Bool): view Text { return if (b) { user.name } else { user.mail }; }",
        "fun f(move box: Box): Text { return box.open(); }",
        "fun f(): Text { return Box().open(); }",
        "fun f(e: shared Shape): Int { return match (e) { Shape.Named(x) -> x.value, _ -> 0 }; }",
        "fun first<T: Copy>(items: List<T>): T { return items.get(0); }",
        "fun same<T>(move x: T): T { return x; }",
    ]);
    reject_in_body(&[
        ("a: Text = lent;", NotOwned, "lent"),
        ("send(move lent);", NotOwned, "lent"),
        ("send(lent);", NotOwned, "lent"),
        ("a: Text = node.name;", NotOwned, "node.name"),
        ("a: User = node;", NotOwned, "node"),
        ("a: Text = list.get(0);", NotOwned, "list.get(0)"),
        ("a: Text = Box().look();", NotOwned, "Box().look()"),
        ("for (x: Text in list) { send(move x); }", NotOwned, "x"),
        ("match (o) { Some(x) -> send(move x), None -> { } };", NotOwned, "x"),
        ("v: view Text = t; send(move v);", NotOwned, "v"),
        ("a: Text = list.get(0).clone(); c: Text = User(make(), make()).name; d: Text = (lent, 1).0;",
            NotOwned, "(lent, 1).0"),
        ("match ((t, 1)) { (x, _) -> send(move x) };", NotOwned, "x"),
        ("match ((if (b) { t } else { make() }, 1)) { (x, _) -> send(move x) };", NotOwned, "x"),
        ("match (Some(t)) { Some(x) -> send(move x), None -> { } };", NotOwned, "x"),
        ("match (o ?: lent) { x -> send(move x) };", NotOwned, "x"),
    ]);
    reject(&[
        ("fun f(user: User): Text { return user.name; }", NotOwned, "user.name"),
        ("fun f(user: User): Text { u: view User = user; return u.name; }", NotOwned, "u.name"),
        ("fun f(user: User): Text { user.name }", NotOwned, "user.name"),
        ("fun f<T>(items: List<T>): T { return items.get(0); }", NotOwned, "items.get(0)"),
        ("title: Text = Text(1); fun f(): Text { return title; }", NotOwned, "title"),
        ("class C { static title: Text = Text(1); fun f(): Text { return title; } }",
            NotOwned, "title"),
        ("class C { static title: Text = Text(1); } fun f(): Text { return C.title; }",
            NotOwned, "C.title"),
        ("fun f(e: shared Shape) { match (e) { Shape.Named(x) -> send(move x), _ -> { } }; }",
            NotOwned, "x"),
        ("fun g(): shared Shape { return shared Shape.Empty; } \
          fun f() { match (g()) { Shape.Named(x) -> send(move x), _ -> { } }; }", NotOwned, "x"),
        ("fun g(): shared Text { return shared Text(1); } fun f() { a: Text = g(); }",
            NotOwned, "g()"),
        ("fun f(box: Box): Text { return box.open(); }", NotOwned, "box"),
        ("fun f(box: shared Box): Text { return box.open(); }", NotOwned, "box"),
        ("fun f(list: shared List<Text>) { for (move x: Text in move list) { } }", NotOwned, "list"),
        ("fun f(move box: Box) { a: Text = box.open(); c: Text = box.open(); }", UseAfterMove, "box"),
        ("fun over(t: Text) { } fun over(n: Int) { } fun take(move t: Text) { } fun take(n: Int) { } \
          fun f(s: shared Text) { over(s); take(s); }", NotOwned, "s"),
    ]);
}

#[test]
fn guards_do_not_take_the_value() {
    let code = "fun sent(move t: Text): Bool { return true; } \
        fun g(): Shape { return Shape.Empty; } \
        fun f() { match (g()) { Shape.Named(x) if (sent(move x)) -> { }, _ -> { } }; }";
    assert_eq!(errors(code), [(NotOwned, "x".to_owned())]);
    let code = "fun sent(move t: Text): Bool { return true; } \
        fun f(move t: Text, n: Int) { match (n) { 0 if (sent(move t)) -> { }, _ -> read(t) }; }";
    assert_eq!(errors(code), [(UseAfterMove, "t".to_owned())]);
}

#[test]
fn objects() {
    accept(&[
        "class C(name: Text) { fun f(): view Text { return name; } }",
        "class C(name: Text) { move fun f(): Text { return name; } }",
        "class C { mut name: Text = Text(1); mut fun f(): Text { old: Text = name; name = make(); return old; } }",
        "class C { mut a: Text = Text(1); mut fun f(b: Bool) { \
            while (b) { send(move a); a = make(); } } }",
        "class C { n: Int = 1; fun f(): Int { return n; } }",
        "class C { a: Text; init { x: Text = make(); a = x; } }",
        "fun f(mut u: User) { send(move u.mail); u.mail = make(); }",
        "class C { mut a: Text = Text(1); mut fun f(): Text { return a.clone(); } }",
    ]);
    reject(&[
        ("class C(name: Text) { fun f(): Text { return name; } }", NotOwned, "name"),
        ("class C(name: Text) { fun f(): Text { return this.name; } }", NotOwned, "this.name"),
        ("class C { fun f(): C { return this; } }", NotOwned, "this"),
        ("class C(name: Text) { mut fun f(): Text { return name; } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); mut fun f(b: Bool) { \
            send(move name); if (b) { return; } name = make(); } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); mut fun f() throws Failure { \
            send(move name); try risky(); name = make(); } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); fun g() { } mut fun f() { \
            send(move name); g(); name = make(); } }", UseAfterMove, "g"),
        ("class C { mut name: Text = Text(1); move fun g() { } mut fun f() { g(); } }",
            NotRefilled, "g"),
        ("class C { move fun g() { } fun f() { g(); } }", NotOwned, "g"),
        ("class C { move fun g() { } move fun f() { g(); g(); } }", UseAfterMove, "g"),
        ("class C { mut a: Text = Text(1); init { send(move a); } }", NotRefilled, "a"),
        ("fun f(mut t: Text) { send(move t); }", NotRefilled, "t"),
        ("fun f(mut u: User) { send(move u.name); }", NotRefilled, "u.name"),
        ("class C(name: Text) { other: Text = name; }", NotOwned, "name"),
        ("open class A(name: Text); class C(name: Text) : A(name);", NotOwned, "name"),
        ("enum E { A(t: Text), B; fun f(): Text { return match (this) { A(t) -> t, B -> make() }; } }",
            NotOwned, "t"),
    ]);
}

#[test]
fn markers() {
    accept_in_body(&["send(make());", "send(move make());"]);
    reject_in_body(&[
        ("send(t);", WrongMove, "t"),
        ("u: User = User(t, make());", WrongMove, "t"),
        ("s: Shape = Shape.Named(t);", WrongMove, "t"),
        ("a: Text? = Some(t);", WrongMove, "t"),
        ("read(move t);", WrongMove, "move"),
        ("change(move other);", WrongMove, "move"),
        ("for (move x: Text in list) { }", WrongMove, "list"),
        ("for (x: Text in move list) { }", WrongMove, "move"),
    ]);
    accept(&[
        "fun f(n: Int, move g: (move Text) -> Unit, move t: Text) { g(move t); }",
        "fun take(move n: Int) { } fun f(n: Int) { take(n); take(n); }",
    ]);
    reject(&[
        (
            "fun f(move g: (move Text) -> Unit, move t: Text) { g(t); }",
            WrongMove,
            "t",
        ),
        (
            "fun f(move g: (move Text) -> Unit, move t: Text) { g(move t); read(t); }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move g: (Text) -> Unit, move t: Text) { g(move t); }",
            WrongMove,
            "move",
        ),
    ]);
}

#[test]
fn fixes() {
    let fixed = |code: &str| {
        let source = format!("{TYPES}{}", body(code));
        let errors = diagnostics(&source);
        let [error] = &errors[..] else {
            panic!("{code}: {errors:?}");
        };
        let mut result = source.clone();
        for edit in error.fix.as_ref().unwrap().edits.iter().rev() {
            result.replace_range(edit.span.start..edit.span.end, &edit.text);
        }
        assert_eq!(diagnostics(&result), [], "{result}");
        let start = result.rfind("throws Failure {").unwrap();
        result[start + "throws Failure { ".len()..]
            .trim_end_matches(" }")
            .to_owned()
    };
    assert_eq!(fixed("send(t);"), "send(move t);");
    assert_eq!(fixed("send(mut t);"), "send(move t);");
    assert_eq!(fixed("read(move t);"), "read(t);");
    assert_eq!(fixed("read(move /* why */ t);"), "read( /* why */ t);");
    assert_eq!(fixed("change(move other);"), "change(mut other);");
    assert_eq!(fixed("keep(() -> read(t));"), "keep(move () -> read(t));");
    assert_eq!(fixed("send(move lent);"), "send(move lent);"); // 'move lent' in the signature
}

#[test]
fn arguments_of_one_call() {
    accept_in_body(&[
        "two(t, make());",
        "two(t.clone(), move t);",
        "two(lent, move t);",
    ]);
    reject_in_body(&[("two(t, move t);", UseAfterMove, "t")]);
    reject(&[
        (
            "class C { fun put(move c: C) { } } fun f(move c: C) { c.put(move c); }",
            UseAfterMove,
            "c",
        ),
        (
            "class C { move fun put(move c: C) { } } fun f(move c: C) { c.put(move c); }",
            UseAfterMove,
            "c",
        ),
        (
            "fun g(move a: Text, b: Int) { } fun f(move t: Text) { g(move t, t.value); }",
            UseAfterMove,
            "t.value",
        ),
    ]);
    accept(&["fun g(a: Int, move b: Text) { } fun f(move t: Text) { g(t.value, move t); }"]);
}

#[test]
fn lambdas() {
    accept_in_body(&[
        "run(() -> read(t)); send(move t);",
        "keep(move () -> read(t));",
        "keep(() -> println(\"\"));",
        "n: Int = 1; keep(() -> println(\"${n}\")); m: Int = n;",
        "keep(move () -> read(node.name)); read(node.name);",
        "code: () -> Unit = () -> read(t); run(code);",
        "keep(() -> { x: Text = make(); send(move x); });",
        "keep(move () -> run(() -> read(t)));",
    ]);
    reject_in_body(&[
        ("keep(() -> read(t));", LambdaWithoutMove, "() -> read(t)"),
        ("keep(move () -> read(t)); read(t);", UseAfterMove, "t"),
        (
            "keep(move () -> read(lent));",
            NotOwned,
            "move () -> read(lent)",
        ),
        ("run(() -> send(move t));", NotOwned, "t"),
        ("keep(move () -> send(move t));", NotOwned, "t"),
        ("send(move t); run(() -> read(t));", UseAfterMove, "t"),
        (
            "keep(move () -> run(() -> read(t))); read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "keep(() -> run(() -> read(t)));",
            LambdaWithoutMove,
            "() -> run(() -> read(t))",
        ),
        (
            "keep(move () -> read(user.name)); v: User = user;",
            UseAfterMove,
            "user",
        ),
        (
            "code: () -> Unit = () -> read(t); keep(move code); keep(move code);",
            UseAfterMove,
            "code",
        ),
        (
            "run(() -> { mut x: Text = make(); while (b) { send(move x); } });",
            UseAfterMove,
            "x",
        ),
    ]);
    accept(&[
        "fun f(move t: Text): () -> Int { return move () -> t.value; }",
        "fun f(texts: List<Text>): List<Int> { return texts.map((t: Text) -> t.value); }",
        "class C { mut n: Int = 1; fun f() { run(() -> println(\"${n}\")); } }",
    ]);
    reject(&[
        ("fun f(move t: Text): () -> Text { return move () -> t; }", NotOwned, "t"),
        ("fun f(users: List<User>): List<Text> { return users.map((u: User) -> u.name); }",
            NotOwned, "u.name"),
        ("class C { fun g() { } fun f() { keep(move () -> g()); } }", NotOwned, "move () -> g()"),
        ("class C(run: () -> Unit); fun f(move t: Text) { c: C = C(() -> read(t)); }",
            LambdaWithoutMove, "() -> read(t)"),
        ("class C { mut code: () -> Unit = () -> { }; mut fun f(move t: Text) { code = () -> read(t); } }",
            LambdaWithoutMove, "() -> read(t)"),
    ]);
}

#[test]
fn places_that_are_easy_to_forget() {
    accept_in_body(&[
        "mut x: Text = t; x = x; read(x);",
        "ok: Bool? = o?.equals(t); send(move t);",
        "run(() -> { other = make(); }); read(other);",
        "x: Text = t; if (b) { y: Text = x; } else { z: Text = x; }",
    ]);
    reject_in_body(&[
        ("while (takes(move t)) { }", UseAfterMove, "t"),
        ("ok: Bool = b && takes(move t); read(t);", UseAfterMove, "t"),
        (
            "ok: Bool? = maybeBox()?.swallow(move t); read(t);",
            UseAfterMove,
            "t",
        ),
        ("mut x: Text = make(); x = t; read(t);", UseAfterMove, "t"),
        (
            "mut u: User = user; u.mail = t; read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "l: List<Text> = List.of(move t, make()); read(t);",
            UseAfterMove,
            "t",
        ),
        (
            "s: String = \"${takes(move t)}\"; read(t);",
            UseAfterMove,
            "t",
        ),
    ]);
    reject(&[
        (
            "fun f(mut t: Text) { keep(move () -> read(t)); }",
            NotRefilled,
            "move () -> read(t)",
        ),
        (
            "fun f(move t: Text): Text { x: Text = t; return t; }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move t: Text): Text { x: Text = t; t }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move t: Text) throws Failure { send(move t); try riskySend(move t); }",
            UseAfterMove,
            "t",
        ),
        ("fun f(t: Text, move copy: Text = t) { }", NotOwned, "t"),
    ]);
}

#[test]
fn messages() {
    let message = |code: &str| {
        let errors = diagnostics(&format!(
            "{TYPES}\nfun f(move t: Text, move u: User, b: Bool) {{\n{code}\n}}"
        ));
        errors
            .into_iter()
            .map(|error| error.message)
            .collect::<Vec<_>>()
            .join("; ")
    };
    assert_eq!(
        message("send(move t);\nread(t);"),
        "'t' was moved on line 3"
    );
    assert_eq!(
        message("while (b) { send(move t); }"),
        "'t' was moved in the previous turn of the loop"
    );
    assert_eq!(
        message("send(move u.name);\nv: User = u;"),
        "'u.name' was moved on line 3, so 'u' is not complete"
    );
    assert_eq!(
        message("two(t, move t);"),
        "'t' is given away by another argument of this call"
    );
}

#[test]
fn deep_and_long_code() {
    let nested = |open: &str, close: &str, inner: &str| {
        format!("{}{inner}{}", open.repeat(50), close.repeat(50))
    };
    let code = nested("while (b) { ", " }", "send(move t);");
    assert_eq!(errors(&body(&code)), [(UseAfterMove, "t".to_owned())]);
    let code = nested("try { read(lent); } finally { ", " }", "read(lent);");
    assert_eq!(errors(&body(&code)), []);
    let long: String = (0..2000)
        .map(|i| format!("x{i}: Text = make(); send(move x{i}); "))
        .collect();
    assert_eq!(errors(&body(&long)), []);
}
