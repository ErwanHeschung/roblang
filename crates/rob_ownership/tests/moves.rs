//! Values that are moved.

mod common;

use common::{accept, accept_in_body, body, diagnostics, errors, reject, reject_in_body, TYPES};
use rob_diagnostics::Code::*;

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
        // The code of a message may run.
        (
            "Log.debug(\"${send(move t)}\"); read(t);",
            UseAfterMove,
            "t",
        ),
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
         fun f(): Unit { match (makeShape()) { Shape.Named(x) -> send(move x), _ -> { } }; }",
        "fun f(move o: Text?): Unit { match (o) { Some(x) -> read(x), None -> { } }; send(o ?: make()); }",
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
        ("fun f(user: User): Text { return user.name; }", NotOwned, "user.name"),
        ("fun f<T>(items: List<T>): T { return items.get(0); }", NotOwned, "items.get(0)"),
        ("title: Text = Text(1); fun f(): Text { return title; }", NotOwned, "title"),
        ("class C { static title: Text = Text(1); fun f(): Text { return title; } }",
            NotOwned, "title"),
        ("class C { static title: Text = Text(1); } fun f(): Text { return C.title; }",
            NotOwned, "C.title"),
        ("fun f(e: shared Shape): Unit { match (e) { Shape.Named(x) -> send(move x), _ -> { } }; }",
            NotOwned, "x"),
        ("fun g(): shared Shape { return shared Shape.Empty; } \
          fun f(): Unit { match (g()) { Shape.Named(x) -> send(move x), _ -> { } }; }", NotOwned, "x"),
        ("fun g(): shared Text { return shared Text(1); } fun f(): Unit { a: Text = g(); }",
            NotOwned, "g()"),
        ("fun f(box: Box): Text { return box.open(); }", NotOwned, "box"),
        ("fun f(box: shared Box): Text { return box.open(); }", NotOwned, "box"),
        ("fun f(list: shared List<Text>): Unit { for (move x: Text in move list) { } }", NotOwned, "list"),
        ("fun f(move box: Box): Unit { a: Text = box.open(); c: Text = box.open(); }", UseAfterMove, "box"),
        ("fun over(t: Text): Unit { } fun over(n: Int): Unit { } fun take(move t: Text): Unit { } fun take(n: Int): Unit { } \
          fun f(s: shared Text): Unit { over(s); take(s); }", NotOwned, "s"),
    ]);
}

#[test]
fn guards_do_not_take_the_value() {
    let code = "fun sent(move t: Text): Bool { return true; } \
        fun g(): Shape { return Shape.Empty; } \
        fun f(): Unit { match (g()) { Shape.Named(x) if (sent(move x)) -> { }, _ -> { } }; }";
    assert_eq!(errors(code), [(NotOwned, "x".to_owned())]);
    let code = "fun sent(move t: Text): Bool { return true; } \
        fun f(move t: Text, n: Int): Unit { match (n) { 0 if (sent(move t)) -> { }, _ -> read(t) }; }";
    assert_eq!(errors(code), [(UseAfterMove, "t".to_owned())]);
}

#[test]
fn objects() {
    accept(&[
        "class C { name: Text; C(name: Text) { this.name = name; } fun f(): view Text { return name; } }",
        "class C { name: Text; C(name: Text) { this.name = name; } move fun f(): Text { return name; } }",
        "class C { mut name: Text = Text(1); mut fun f(): Text { old: Text = name; name = make(); return old; } }",
        "class C { mut a: Text = Text(1); mut fun f(b: Bool): Unit { \
            while (b) { send(move a); a = make(); } } }",
        "class C { n: Int = 1; fun f(): Int { return n; } }",
        "class C { a: Text; C() { x: Text = make(); a = x; } }",
        "fun f(mut u: User): Unit { send(move u.mail); u.mail = make(); }",
        "class C { mut a: Text = Text(1); mut fun f(): Text { return a.clone(); } }",
    ]);
    reject(&[
        ("class C { name: Text; C(name: Text) { this.name = name; } fun f(): Text { return name; } }", NotOwned, "name"),
        ("class C { name: Text; C(name: Text) { this.name = name; } fun f(): Text { return this.name; } }", NotOwned, "this.name"),
        ("class C { fun f(): C { return this; } }", NotOwned, "this"),
        ("class C { name: Text; C(name: Text) { this.name = name; } mut fun f(): Text { return name; } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); mut fun f(b: Bool): Unit { \
            send(move name); if (b) { return; } name = make(); } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); mut fun f(): Unit throws Failure { \
            send(move name); try risky(); name = make(); } }", NotRefilled, "name"),
        ("class C { mut name: Text = Text(1); fun g(): Unit { } mut fun f(): Unit { \
            send(move name); g(); name = make(); } }", UseAfterMove, "g"),
        ("class C { mut name: Text = Text(1); move fun g(): Unit { } mut fun f(): Unit { g(); } }",
            NotRefilled, "g"),
        ("class C { move fun g(): Unit { } fun f(): Unit { g(); } }", NotOwned, "g"),
        ("class C { move fun g(): Unit { } move fun f(): Unit { g(); g(); } }", UseAfterMove, "g"),
        ("class C { mut a: Text = Text(1); C() { send(move a); } }", NotRefilled, "a"),
        ("fun f(mut t: Text): Unit { send(move t); }", NotRefilled, "t"),
        ("fun f(mut u: User): Unit { send(move u.name); }", NotRefilled, "u.name"),
        ("class C { name: Text; other: Text; C(name: Text) { this.name = name; this.other = this.name; } }", NotRefilled, "this.name"),
        ("open class A { name: Text; A(name: Text) { this.name = name; } } class C : A { name: Text; C(name: Text) { super(move name); this.name = name; } }", UseAfterMove, "name"),
        ("enum E { A(t: Text), B; fun f(): Text { return match (this) { E.A(t) -> t, E.B -> make() }; } }",
            NotOwned, "t"),
    ]);
}

#[test]
fn markers() {
    accept_in_body(&["send(make());"]);
    reject_in_body(&[
        ("send(move make());", WrongMove, "move"),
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
        "fun f(n: Int, move g: (move Text) -> Unit, move t: Text): Unit { g(move t); }",
        "fun take(move n: Int): Unit { } fun f(n: Int): Unit { take(n); take(n); }",
    ]);
    reject(&[
        (
            "fun f(move g: (move Text) -> Unit, move t: Text): Unit { g(t); }",
            WrongMove,
            "t",
        ),
        (
            "fun f(move g: (move Text) -> Unit, move t: Text): Unit { g(move t); read(t); }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move g: (Text) -> Unit, move t: Text): Unit { g(move t); }",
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
        for edit in error.fixes[0].edits.iter().rev() {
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
            "class C { fun put(move c: C): Unit { } } fun f(move c: C): Unit { c.put(move c); }",
            UseAfterMove,
            "c",
        ),
        (
            "class C { move fun put(move c: C): Unit { } } fun f(move c: C): Unit { c.put(move c); }",
            UseAfterMove,
            "c",
        ),
        (
            "fun g(move a: Text, b: Int): Unit { } fun f(move t: Text): Unit { g(move t, t.value); }",
            UseAfterMove,
            "t.value",
        ),
    ]);
    accept(&[
        "fun g(a: Int, move b: Text): Unit { } fun f(move t: Text): Unit { g(t.value, move t); }",
    ]);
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
            "code: () -> Unit = () -> println(\"\"); keep(move code); keep(move code);",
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
        "class C { mut n: Int = 1; fun f(): Unit { run(() -> println(\"${n}\")); } }",
    ]);
    reject(&[
        ("fun f(move t: Text): () -> Text { return move () -> t; }", NotOwned, "t"),
        ("fun f(users: List<User>): List<Text> { return users.map((u: User) -> u.name); }",
            NotOwned, "u.name"),
        ("class C { fun g(): Unit { } fun f(): Unit { keep(move () -> g()); } }", NotOwned, "move () -> g()"),
        ("data class C(run: () -> Unit); fun f(move t: Text): Unit { c: C = C(() -> read(t)); }",
            LambdaWithoutMove, "() -> read(t)"),
        ("class C { mut code: () -> Unit = () -> { }; mut fun f(move t: Text): Unit { code = () -> read(t); } }",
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
            "fun f(mut t: Text): Unit { keep(move () -> read(t)); }",
            NotRefilled,
            "move () -> read(t)",
        ),
        (
            "fun f(move t: Text): Text { x: Text = t; return t; }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move t: Text): Text { x: Text = t; return t; }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(move t: Text): Unit throws Failure { send(move t); try riskySend(move t); }",
            UseAfterMove,
            "t",
        ),
        (
            "fun f(t: Text, move copy: Text = t): Unit { }",
            NotOwned,
            "t",
        ),
    ]);
}

#[test]
fn messages() {
    let message = |code: &str| {
        let errors = diagnostics(&format!(
            "{TYPES}\nfun f(move t: Text, move u: User, b: Bool): Unit {{\n{code}\n}}"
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

#[test]
fn a_match_can_take_the_value() {
    accept(&[
        "fun f(move s: Shape): Unit { match (move s) { Shape.Named(x) -> send(move x), _ -> { } }; }",
        "fun f(move s: Shape): Text { return match (move s) { Shape.Named(x) -> x, _ -> make() }; }",
        "fun f(mut s: Shape): Unit { match (move s) { Shape.Pair(a, b) -> { s = Shape.Pair(move b, move a); }, \
          _ -> { s = Shape.Empty; } } }",
    ]);
    reject(&[
        (
            "fun f(move s: Shape): Unit { match (move s) { _ -> { } }; match (s) { _ -> { } }; }",
            UseAfterMove,
            "s",
        ),
        (
            "fun f(s: Shape): Unit { match (move s) { Shape.Named(x) -> send(move x), _ -> { } }; }",
            NotOwned,
            "s",
        ),
        (
            "fun f(move s: Shape): Unit { match (s) { Shape.Named(x) -> send(move x), _ -> { } }; }",
            NotOwned,
            "x",
        ),
        (
            "fun f(list: List<Shape>): Unit { match (move list.get(0)) { _ -> { } }; }",
            NotOwned,
            "list.get(0)",
        ),
    ]);
}

#[test]
fn a_match_that_only_reads_says_how_to_take() {
    let help = |code: &str| {
        let source = format!("{TYPES}{code}");
        diagnostics(&source).remove(0).help
    };
    let arms = "{ Shape.Named(x) -> send(move x), _ -> { } }; }";
    let owned = help(&format!("fun f(move s: Shape): Unit {{ match (s) {arms}"));
    assert_eq!(
        owned.as_deref(),
        Some("write 'match (move ...)' to take its parts")
    );
    let lent = help(&format!("fun f(s: Shape): Unit {{ match (s) {arms}"));
    assert_ne!(lent, owned);
}
