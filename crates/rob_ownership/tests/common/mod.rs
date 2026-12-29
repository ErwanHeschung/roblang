//! Programs made of a few statements.
#![allow(dead_code)] // each file of tests uses a part

use rob_diagnostics::Code;
use rob_diagnostics::Diagnostic;
use rob_parser::parse_file;
use rob_resolve::resolve;

/// `Text` stands for any type that is not `Copy`.
pub const TYPES: &str = "data class Text(value: Int) : Clonable, Equatable; \
    data class User(name: Text, mut mail: Text); \
    data class Point(x: Int, y: Int) : Copy; \
    enum Shape { Named(text: Text), Pair(a: Text, b: Text), Empty } \
    class Failure : Error { override fun message(): String { return \"\"; } } \
    class Box { \
        mut item: Text = Text(1); \
        move fun open(): Text { return item; } \
        fun look(): view Text { return item; } \
        fun check(other: Text): Bool { return true; } \
    } \
    fun read(t: Text): Unit { } fun sendUser(move u: User): Unit { } fun change(mut t: Text): Unit { } fun send(move t: Text): Unit { } \
    fun two(a: Text, move b: Text): Unit { } \
    fun risky(): Unit throws Failure { } \
    fun riskySend(move t: Text): Unit throws Failure { } \
    fun keep(move run: () -> Unit): Unit { } fun run(code: () -> Unit): Unit { } \
    fun make(): Text { return Text(1); } \
    fun set(mut t: Text, value: Text): Unit { } \
    fun pair(mut a: Text, mut b: Text): Unit { } \
    fun takes(move t: Text): Bool { return true; } \
    class Mouth { fun swallow(move t: Text): Bool { return true; } } \
    fun maybeBox(): Mouth? { return None; } ";

pub fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let parsed = parse_file(source);
    assert_eq!(parsed.errors, [], "{source}");
    let resolved = resolve(source, &parsed.file);
    assert_eq!(resolved.errors, [], "{source}");
    let checked = rob_types::check(source, &parsed.file, &resolved);
    assert_eq!(checked.errors, [], "{source}");
    rob_ownership::check(source, &parsed.file, &resolved, &checked).errors
}

/// The errors of declarations, with the text they point to.
pub fn errors(code: &str) -> Vec<(Code, String)> {
    let source = format!("{TYPES}{code}");
    let show = |e: Diagnostic| (e.code, source[e.span.start..e.span.end].to_owned());
    diagnostics(&source).into_iter().map(show).collect()
}

/// `t` is owned, `lent` is borrowed, and `other` can change.
pub fn body(statements: &str) -> String {
    format!(
        "fun f(move t: Text, lent: Text, mut other: Text, move user: User, move list: List<Text>, \
         b: Bool, node: shared User, move o: Text?): Unit throws Failure {{ {statements} }}"
    )
}

pub fn accept(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(code), [], "{code}");
    }
}

pub fn accept_in_body(programs: &[&str]) {
    for code in programs {
        assert_eq!(errors(&body(code)), [], "{code}");
    }
}

pub fn reject(programs: &[(&str, Code, &str)]) {
    for (code, expected, text) in programs {
        assert_eq!(errors(code), [(*expected, text.to_string())], "{code}");
    }
}

pub fn reject_in_body(programs: &[(&str, Code, &str)]) {
    for (code, expected, text) in programs {
        let found = errors(&body(code));
        assert_eq!(found, [(*expected, text.to_string())], "{code}");
    }
}
