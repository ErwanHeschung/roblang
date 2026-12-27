//! The compiler written in Rob, in `compiler/`, does the same as the one written in Rust.

use std::collections::HashSet;
use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rob_diagnostics::{Applicability, Code, Diagnostic, Edit};
use rob_lexer::{tokenize, Spanned, StrPart, Token};
use rob_parser::{parse_file, parse_file_from, Parsed};
use rob_resolve::{resolve, resolve_files, Projects, Resolved, Target};
use rob_span::{Files, Span};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rob(folder: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rob"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "rob {args:?}: {output:?}");
}

/// The Rob files and the pages of `folder`.
fn find(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let is_text = path.extension().is_some_and(|e| e == "rob" || e == "md");
        if path.is_dir() && !path.ends_with("target") {
            find(&path, files);
        } else if is_text {
            files.push(path);
        }
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy(&path, &target);
        } else {
            fs::copy(&path, target).unwrap();
        }
    }
}

/// The place of each byte in characters, as Rob counts them.
fn places(source: &str) -> Vec<usize> {
    let mut places = vec![0; source.len() + 1];
    for (count, (byte, _)) in source.char_indices().enumerate() {
        places[byte] = count;
    }
    places[source.len()] = source.chars().count();
    places
}

/// The tokens, as the program in Rob writes them.
fn describe(source: &str) -> String {
    let places = places(source);
    let lexed = tokenize(source);
    let mut out = String::new();
    write_tokens(&lexed.tokens, &places, &mut out);
    for error in lexed.errors {
        let (start, end) = (places[error.span.start], places[error.span.end]);
        writeln!(out, "error {start} {end} {}", error.kind).unwrap();
    }
    out + "\n"
}

fn write_tokens(tokens: &[Spanned], places: &[usize], out: &mut String) {
    for Spanned { token, span } in tokens {
        write!(out, "{} {} ", places[span.start], places[span.end]).unwrap();
        match token {
            Token::Int(value) => writeln!(out, "Int({})", value.cast_signed()).unwrap(),
            Token::Char(c) => writeln!(out, "Char {}", u32::from(*c)).unwrap(),
            Token::Ident(name) => writeln!(out, "Ident({name})").unwrap(),
            Token::Str(parts) => {
                out.push_str("Str\n");
                for part in parts {
                    write_part(part, places, out);
                }
                out.push_str("end\n");
            }
            _ => writeln!(out, "{token:?}").unwrap(),
        }
    }
}

fn write_part(part: &StrPart, places: &[usize], out: &mut String) {
    match part {
        StrPart::Text(text) => {
            out.push_str("text");
            for c in text.chars() {
                write!(out, " {}", u32::from(c)).unwrap();
            }
            out.push('\n');
        }
        StrPart::Interpolation { tokens, span } => {
            let (start, end) = (places[span.start], places[span.end]);
            writeln!(out, "interpolation {start} {end}").unwrap();
            write_tokens(tokens, places, out);
        }
    }
}

/// The tree, as the program in Rob writes it.
fn describe_tree(source: &str, parsed: &Parsed) -> String {
    let places = places(source);
    let mut out = as_rob(&format!("{:?}", parsed.file), &places) + "\n";
    for error in &parsed.errors {
        write_error(&error.to_diagnostic(source), &places, &mut out);
    }
    out + "\n"
}

fn write_error(error: &Diagnostic, places: &[usize], out: &mut String) {
    let code = error.code.as_str();
    let (start, end) = (places[error.span.start], places[error.span.end]);
    writeln!(out, "error {code} {start} {end} {}", error.message).unwrap();
    if let Some(help) = &error.help {
        writeln!(out, "help {help}").unwrap();
    }
    for fix in &error.fixes {
        let is_safe = fix.applicability == Applicability::Safe;
        writeln!(out, "fix {is_safe} {}", fix.title).unwrap();
        for Edit { span, text } in &fix.edits {
            let (start, end) = (places[span.start], places[span.end]);
            writeln!(out, "edit {start} {end} {text}").unwrap();
        }
    }
}

/// The places of the standard library, as the program in Rob counts them: its files follow each
/// other.
struct Library {
    /// For each file: where it starts, and the place of each byte in it.
    files: Vec<(usize, Vec<usize>)>,
}

impl Library {
    fn new() -> Self {
        let mut start = 0;
        let mut files = Vec::new();
        for file in rob_std::files() {
            let places = places(file.source);
            let next = start + places[file.source.len()] + 1;
            files.push((start, places));
            start = next;
        }
        Self { files }
    }

    fn show(&self, file: usize, span: Span) -> String {
        let (first, places) = &self.files[file];
        format!(
            "Std(Span({}, {}))",
            first + places[span.start],
            first + places[span.end]
        )
    }
}

/// What the names refer to, as the program in Rob writes it.
fn describe_names(source: &str, resolved: &Resolved, library: &Library) -> String {
    let places = places(source);
    let show = |span: Span| format!("{} {}", places[span.start], places[span.end]);
    let mut out = String::new();
    for (span, target) in &resolved.targets {
        let target = match target {
            Target::Std { file, span } => library.show(*file, *span),
            _ => as_rob(&format!("{target:?}"), &places),
        };
        writeln!(out, "{} {target}", show(*span)).unwrap();
    }
    for (span, first) in &resolved.again {
        let first = as_rob(&format!("{first:?}"), &places);
        writeln!(out, "again {} {first}", show(*span)).unwrap();
    }
    for (span, view) in &resolved.stored_views {
        writeln!(out, "view {} {view:?}", show(*span)).unwrap();
    }
    let mut names: Vec<_> = resolved.names.iter().collect();
    names.sort();
    for (span, name) in names {
        writeln!(out, "name {} {name}", show(*span)).unwrap();
    }
    for error in &resolved.errors {
        write_error(error, &places, &mut out);
    }
    out + "\n"
}

/// From what `{:?}` writes to what `toString` writes: `Unary { op: Neg }` becomes `Unary(Neg)`.
fn as_rob(debug: &str, places: &[usize]) -> String {
    let mut out = String::new();
    let mut rest = debug;
    let mut in_span = false;
    while let Some(c) = rest.chars().next() {
        let word = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        if c == '"' || c == '\'' {
            let text = unquote(&mut rest, c);
            out.push_str(&text);
        } else if c.is_ascii_digit() {
            let is_part = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
            let (number, after) = rest.split_at(rest.find(|c| !is_part(c)).unwrap());
            rest = after;
            match number.parse::<u64>() {
                Ok(byte) if in_span => {
                    let place = places[usize::try_from(byte).unwrap()];
                    write!(out, "{place}").unwrap();
                }
                Ok(value) => write!(out, "{}", value.cast_signed()).unwrap(),
                Err(_) => out.push_str(number),
            }
        } else if word > 0 && rest[word..].starts_with(": ") {
            rest = &rest[word + 2..]; // the name of a field
        } else if word > 0 {
            let name = &rest[..word];
            in_span = name == "Span";
            out.push_str(if name == "File" { "SourceFile" } else { name });
            rest = &rest[word..];
        } else if let Some(after) = rest.strip_prefix(" { ") {
            out.push('(');
            rest = after;
        } else if let Some(after) = rest.strip_prefix(" }") {
            out.push(')');
            in_span = false;
            rest = after;
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Takes the text or the character at the start of `rest`.
fn unquote(rest: &mut &str, quote: char) -> String {
    let mut text = String::new();
    let mut chars = rest[1..].chars();
    loop {
        match chars.next().unwrap() {
            c if c == quote => break,
            '\\' => match chars.next().unwrap() {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'r' => text.push('\r'),
                '0' => text.push('\0'),
                'u' => {
                    let code: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                    text.extend(char::from_u32(u32::from_str_radix(&code, 16).unwrap()));
                }
                c => text.push(c),
            },
            c => text.push(c),
        }
    }
    *rest = chars.as_str();
    text
}

/// Rob writes `0.00001`, and Rust writes `1e-5`.
fn same_floats(line: &str) -> String {
    let mut pieces = line.split("Float(");
    let mut out = pieces.next().unwrap().to_owned();
    for piece in pieces {
        out.push_str("Float(");
        let end = piece.find(')').unwrap_or(0);
        match piece[..end].parse::<f64>() {
            Ok(value) => write!(out, "{value:?}{}", &piece[end..]).unwrap(),
            Err(_) => out.push_str(piece),
        }
    }
    out
}

/// Numbers that look random, below a limit.
fn random() -> impl FnMut(usize) -> usize {
    let mut state = 1u64;
    move |limit| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % limit as u64).unwrap()
    }
}

/// Pieces of other languages, to put in Rob code.
const FOREIGN: [&str; 40] = [
    "null",
    "new ",
    "&",
    "&mut ",
    "++",
    "--",
    "++;",
    "[]",
    "[0]",
    "[i][1] = ",
    "[0x10]",
    "[a] += ",
    "=>",
    "-> ",
    "var x = 1;",
    "var ",
    "let mut ",
    "val ",
    "const x: Int = ",
    "x := 2;",
    "int ",
    "String s",
    "void f() {}",
    "fn ",
    "def f(int a, List<long> b) ",
    "function",
    " extends A ",
    " implements B ",
    "for (int i = 0; i < 3; i++) {}",
    "for (String s : list) {}",
    "do { f(); } while (a);",
    "do {\n    f();\n} while (a)",
    "do { continue; } while (a);",
    "?",
    "()?;",
    "!!",
    " ? a : b",
    "(x) => x",
    "..=",
    "[18446744073709551615]",
];

/// The same code with a few tokens removed, written twice, or put in the place of others, and a few
/// pieces of other languages.
fn damaged(source: &str, random: &mut impl FnMut(usize) -> usize) -> String {
    let tokens = tokenize(source).tokens;
    let mut out = String::new();
    let mut end = 0;
    for Spanned { span, .. } in &tokens {
        out.push_str(&source[end..span.start]);
        end = span.end;
        let text = &source[span.start..span.end];
        let other = &tokens[random(tokens.len())];
        match random(120) {
            0 => {}
            1 => write!(out, "{text} {text}").unwrap(),
            2 => out.push_str(&source[other.span.start..other.span.end]),
            3 => write!(out, "{text}{}", FOREIGN[random(FOREIGN.len())]).unwrap(),
            4 => out.push_str(FOREIGN[random(FOREIGN.len())]),
            _ => out.push_str(text),
        }
    }
    out + &source[end..]
}

/// The same code with a few names that have a wrong letter, or that are in the place of others.
fn misspelled(source: &str, random: &mut impl FnMut(usize) -> usize) -> String {
    let tokens = tokenize(source).tokens;
    let names: Vec<_> = tokens
        .iter()
        .filter(|t| matches!(t.token, Token::Ident(_)))
        .map(|t| t.span)
        .collect();
    let mut out = String::new();
    let mut end = 0;
    for span in &names {
        out.push_str(&source[end..span.start]);
        end = span.end;
        let name = &source[span.start..span.end];
        let other = names[random(names.len())];
        let letter = random(name.len());
        match random(150) {
            0 => write!(out, "{}{}", &name[..letter], &name[letter + 1..]).unwrap(),
            1 => write!(out, "{}e{}", &name[..letter], &name[letter..]).unwrap(),
            2 => out.push_str(&name.to_uppercase()),
            3 | 4 => out.push_str(&source[other.start..other.end]),
            5 => out.push_str(FOREIGN_NAMES[random(FOREIGN_NAMES.len())]),
            _ => out.push_str(name),
        }
    }
    out + &source[end..]
}

const FOREIGN_NAMES: [&str; 12] = [
    "string",
    "ArrayList",
    "HashMap",
    "console",
    "self",
    "This",
    "Some",
    "Option",
    "Any",
    "Weak",
    "Nothing",
    "print",
];

/// Pieces of code, right and wrong, in an order that means nothing.
fn soups() -> Vec<String> {
    let pieces: Vec<&str> = concat!(
        "\" \" \" ${ } { $ $name $this $_ $5 \\ \\n \\q \\u{e9} \\u{} \\u{D800} \\u{110000} ",
        "\\u{1F600} \\u{fffffffffffffffff} ' ' 'a' 'ab' '\\'' '' 'é' // /* */ /*/ é € 😀 @ # ",
        "1 0 12abc 0x 0x_1 0xFF_ec 0b102 0b1_ 0o17 0o8 1.5 1.5f 1e 1.5e 1e+ 1e5 1E-5 1e_5 1_e5 ",
        "2.5e+3 2e+3x 0x1e+3 1._5 1_.5 1.5_ 0..10 .0.1 .0.1e5 .0.0x1 .1.5e+3 0X1e5 0Xe 1.2.3.4 1e999 ",
        "18446744073709551615 18446744073709551616 18446744073709551620 28446744073709551616 ",
        "9223372036854775808 0xFFFFFFFFFFFFFFFF 0x10000000000000000 0o1777777777777777777777 ",
        "0o2000000000000000000000 99999999999999999999999999999 1e-999 0.1 123456789.125 ",
        "+ += - -= -> * *= / /= % %= & && &= | || |= ^ ^= < << <<= <= > >> >= = == ! != !! ",
        "? ?. ?: . .. ..= ~ , : ; ( ) [ ] _ __ _x mut mutable null public is isA x"
    )
    .split(' ')
    .collect();
    let mut random = random();
    let mut soups = vec![String::new(), "\"${".repeat(100)];
    for _ in 0..400 {
        let mut soup = String::new();
        for _ in 0..random(60) {
            soup.push_str(pieces[random(pieces.len())]);
            soup.push_str(["", "", " ", "\n", "\t"][random(5)]);
        }
        soups.push(soup);
    }
    soups
}

/// What Rob writes in another way, and other errors with a fix.
const OTHER_SPELLINGS: [&str; 24] = [
    "class A {}",
    "class A // é\n{ }",
    "class A: B, B // a\n// b\n  {\n}",
    "class A { /* a */ }",
    "class A() : Clonable, Copy;",
    "class A : Copy, Clonable, Copy, Clonable;",
    "class A<T: B + B + Clonable + Copy>;",
    "interface A : B, C, B { abstract \t open fun f(): Unit; }",
    "public  open abstract class A { open abstract fun f(): Unit; public x: Int; }",
    "class A { open fun f(): Unit {} static static fun g(): Unit {} }",
    "enum A { B; open fun f(): Unit {} }",
    "static fun f() { return (); }\noverride  X: Int = +1;",
    "fun f<T>(): Unit where T: A {}",
    "fun f<T: A, U>(): Unit where T: B + C, U: D // é\n{}",
    "fun f<T>(): Unit throws E where T: A, U: B;",
    "class A<T, U> { fun f<V>(): Unit where T: A, T: B, V: C {} }",
    "class A<T, U> { fun f(): Unit where T: A, U: B, T: C {} }",
    "class A<T> { fun f(): Unit where T: A, T: B, T: C {} }",
    "fun f(): Unit { x = \"é $name $\"; g(move a, (1, move  b)) }",
    "fun f(): Unit { return move x\n match (a) { 1 -> 2\n 2 -> 3 }\n}",
    "fun f(): Unit { fun g(): Unit {} }\nmut fun h(open: Int): Unit { yield 1; }",
    "@a\n# b\nfun f(): Int { x = try { 1 } catch (e: E) { 2 }; }",
    "class A { class B; }\nimport c.D;\nX: Int;",
    "fun f(): Unit { x = if (a) { 1 }; try { } a..b..c; 1 = 2; match (x) { \"${a}\" -> 1, 9..=0 -> 2 } }",
];

/// Programs of several files, with an error that needs them.
const PACKAGES: [&[&str]; 14] = [
    &["package a;\nclass User;\nprivate class Key;\nfun f(x: Key): Unit {}", "import a.User;\nimport a.Key;\nimport a.Usr;\nx: User = User();"],
    &["package a;\nclass User;\nprivate class Key;", "package b;\nclass User;", "x: User = User();\ny: Key = 1;", "package c;\n// é\ny: User = 1;", "package c;\nimport a.User;\nz: Usr = b;", "import a.*;\nimport b.*;\nx: User = User;"],
    &["package a.b;\nfun f(): Unit {}", "import a.b;\nimport a.b.*;\nimport a.*;\nimport a.b as c;\nfun main(): Unit { a.b.f(); a; }", "package a.b;\nfun f(): Unit {}\nfun main(): Unit {}\nclass List;"],
    &["class A;", "class A;\nimport java.util.ArrayList;\nimport std.collections.List;\nimport std.Lst;\nimport std.a.*;\nimport x;\n", "package a;\nx: A = A();"],
    &["package a;\nopen class A(x: Int, private y: Int) { private z: Int = 1; w: Int = 2; private fun g(): Unit {} }", "package a;\nclass B(q: Int) : A(move q, 1) { fun f(): Unit { x; y; z; w; q; g(); toString(); } }", "class C : a.A(1, 2) { fun f(): Unit { x; y; u; } }\nclass D : a.B(1) { fun f(): Unit { x; q; } }\nclass E : a.X { fun f(): Unit { x; q; } }\nclass F(q: Int) : a.X(move q) { fun f(): Unit { q; } }"],
    &["package a;\nenum E { A, B(x: Int); static C: Int = 1; fun f(): Unit { A; B(1); C; } }", "import a.E;\nfun f(e: E): Unit { E.A; E.D; E.C; E.d; match (e) { E.A | E.Z -> 1, A -> 2, B(x) -> x, a.E.B(x) -> x, a.F.B(x) -> 1, a -> 1 }; }"],
    &["fun f(): Unit { print(1); }", "test \"a b\" { f(); }\ntest \"a b\" { }", "package p;\ntest \"a b\" { }\ntest \"c\" { }"],
    &["package a;\ndata class P(x: Int);\nclass Q(x: Int);", "import a.*;\nfun f(p: P): Unit { match (p) { P(x) -> x, Q(x) -> x, R(x) -> 1 } }"],
    &["package a;\ntype Users = List<User>;\nclass User;", "import a.*;\nimport a.Users as Us;\nclass C : Users { }\nfun f(x: Users<Int>, y: Us): Unit { Users(); match (y) { Users.A(x) -> 1 }; }"],
    &["package a;\nfun f(x: Int): Unit {}", "package a;\nfun f(y: Int): Unit {}\nfun f(y: String): Unit {}\nprivate f: Int = 1;", "package a;\nimport b.f;\nfun f(): Unit {}\nclass f;"],
    &["package a;\nprivate fun f(): Unit {}", "package a;\nfun g(): Unit { f(); h(); }", "package b;\nfun h(): Unit {}\nprivate fun h(x: Int): Unit {}", "package c;\nfun h(): Unit { f(); }"],
    &["", ""],
    &["package a;", "package a;\nimport a.x;\nimport a.*;", "import b.*;\nx: Int = foo;\ny: Foo = foo();"],
    &["import x.y;", "fun f(): Unit { y(); x(); }"],
];

/// Programs of one file, for what the others do not have.
const NAMES: [&str; 16] = [
    "type A = B; type B = List<(A) -> Int throws C>; type C = Int; type D<T, U: Any> = Map<T, U>; x: D<Int> = D(1); y: A<Int> = 1;",
    "type A = A?; type B = (weak A, shared B, view C); type C = List<Int>; class X : C { }",
    "class A : Any, B; class B : C, Any { } class C: Any; fun f<T: Any, U: B + Any, V: Any + B>(): Unit {}",
    "x: Option<Int> = Option.Some(1); y: Weak<A?> = Option.None; z: Option<(Int) -> Int> = 1; a: Option<weak A> = 1; b: Weak<weak A> = 1; class A;",
    "z: std.Option<std.Weak<Option<Int>>> = std.Option.Some(1); fun f(): Unit { match (z) { std.Option.Some(x) -> x, Option.None -> 1 }; }",
    "fun f(): Int throws Nothing { } fun g(): Int\n  throws   Nothing { } f: () -> Int throws Nothing = 1;",
    "fun f(): Unit { break; while (break) { continue; } while (true) { f: () -> Unit = () -> { break; }; g(() -> { while (true) { continue; } }); } () -> continue; }",
    "fun f(x: view Int, y: List<view Int>, z: (view Int) -> view Int): view(x, this, q) Int { a: view(x) Int = x; b: (view Int, Int) = 1; for (i: view Int in y) { } }",
    "class A { fun f(x: Int): view(this, x) Int { } fun g(): view(this) Int; }",
    "fun f(x: (Int?, Int?)): Unit { match (x) { (Some(a), None) | (None, Some(a)) -> a, (Some(a), Some(b)) | (Some(b), _) -> a, ((Some(c) | c, _) | (_, c)) -> c }; }",
    "enum E { A(x: Int, y: Int), B(x: Int); fun f(): Unit { match (this) { E.A(x, y) | E.B(y) | E.B(x) -> x, (E.A(z, _) | E.A(_, z)) | E.B(z) -> z, A(x) -> x, B -> 1 } } }",
    "class Console; fun f(): Unit { console.log(1); Self; string; self; nulll; HashMap(); }",
    "class A(n: Int, m: Int, mut o: Int, private p: Int) : B(move n, g(move m), move o, move p, () -> move m) { q: Int = n; fun f(): Unit { n; m; o; p; } } open class B(x: Int);",
    "fun f(): Unit { totl = 1; total = 2; x: Int = 1; x.y = 3; y += 1; z: List<This> = 1; super.f(); This.a; }",
    "class A<T, U: B<T>> { fun f<T, V: W>(x: T): Unit where V: X, Q: Int, U: Any { } } interface B<T> : Any, C { fun f(): T { return this; } }",
    "fun main(): Unit { try { a: Int = 1; } catch (e: Error) { a; e; } catch (e: Eror) { e; } finally { e; } for (_: Int in 0..1) { _; } }",
];

/// `work` on each item, with several threads. Their stack is large, because `{:?}` needs a lot for a
/// deep tree.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let run = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else {
                return done;
            };
            done.push((index, work(item)));
        }
    };
    let count = thread::available_parallelism().map_or(1, usize::from);
    let mut all: Vec<(usize, R)> = thread::scope(|scope| {
        let start = |_| {
            let thread = thread::Builder::new().stack_size(1 << 26);
            thread.spawn_scoped(scope, run).unwrap()
        };
        let threads: Vec<_> = (0..count.min(8)).map(start).collect();
        let results = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap());
        results.collect()
    });
    all.sort_by_key(|(index, _)| *index);
    all.into_iter().map(|(_, result)| result).collect()
}

#[test]
fn same_as_the_compiler_in_rust() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compiler");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let source = root().join("compiler");
    fs::copy(source.join("rob.toml"), folder.join("rob.toml")).unwrap();
    copy(&source.join("src"), &folder.join("src"));
    let commands: [&[&str]; 3] = [&["fmt", "--check"], &["test"], &["build"]];
    parallel(&commands, |arguments| rob(&folder, arguments));

    let mut files = Vec::new();
    for name in [
        "benchmarks",
        "compiler",
        "crates",
        "docs",
        "examples",
        "std",
    ] {
        find(&root().join(name), &mut files);
    }
    assert!(files.len() > 200);
    let mut sources: Vec<_> = files
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    // Unfinished files, as in an editor.
    let main = fs::read_to_string(root().join("compiler/src/main.rob")).unwrap();
    sources.extend((0..main.len()).step_by(7).map(|end| main[..end].to_owned()));
    sources.extend(soups());
    // Alone and in a few places: each piece of another language.
    for piece in FOREIGN {
        for (before, after) in [
            ("", ""),
            ("fun f(): Unit { ", " }"),
            ("fun f(): Unit { x = a", "; }"),
            ("fun f(): Unit { g(", "y); }"),
            ("fun f(): Unit { match (x) { ", " -> 1 } }"),
            ("fun f(a: Int", "): Int {}"),
            ("class A", "B { "),
            ("class A { ", " }"),
        ] {
            sources.push(format!("{before}{piece}{after}"));
        }
    }

    sources.extend(OTHER_SPELLINGS.map(str::to_owned));

    let mut random = random();
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rob"))
    {
        let source = fs::read_to_string(file).unwrap();
        for _ in 0..3 {
            let damaged = damaged(&source, &mut random);
            // A wrong token also hides the advice of its line.
            if tokenize(&damaged).errors.is_empty() {
                sources.push(damaged);
            }
        }
    }

    let expected = parallel(&sources, |source| describe(source));
    compare(&folder, "tokens", &sources, &expected);

    let expected = parallel(&sources, |source| {
        describe_tree(source, &parse_file(source))
    });
    let advice = expected.iter().flat_map(|tree| tree.lines());
    let fixes: HashSet<_> = advice.filter(|line| line.starts_with("fix ")).collect();
    assert!(fixes.len() > 80, "only {} fixes", fixes.len());
    for code in Code::ALL.iter().map(|code| code.as_str()) {
        let is_tested = || {
            expected
                .iter()
                .any(|tree| tree.contains(&format!("\nerror {code} ")))
        };
        assert!(code >= "E0200" || is_tested(), "{code} is not tested");
    }
    compare(&folder, "tree", &sources, &expected);

    let mut programs: Vec<_> = sources
        .into_iter()
        .chain(NAMES.map(str::to_owned))
        .chain(code_in_tests())
        .map(|source| vec![("a.rob".to_owned(), source)])
        .collect();
    for files in PACKAGES {
        let name = |(i, text): (usize, &&str)| (format!("{i}.rob"), (*text).to_owned());
        programs.push(files.iter().enumerate().map(name).collect());
    }
    for name in [
        "compiler/src",
        "examples/dogfood/src",
        "examples/json/src",
        "std",
    ] {
        let folder = root().join(name);
        let mut paths = Vec::new();
        find(&folder, &mut paths);
        paths.retain(|path| path.extension().is_some_and(|e| e == "rob"));
        paths.sort();
        let read = |path: &PathBuf| {
            let name = path.strip_prefix(&folder).unwrap().to_str().unwrap();
            (name.replace('\\', "/"), fs::read_to_string(path).unwrap())
        };
        let program: Vec<_> = paths.iter().map(read).collect();
        for _ in 0..6 {
            let wrong =
                |(name, text): &(String, String)| (name.clone(), misspelled(text, &mut random));
            programs.push(program.iter().map(wrong).collect());
        }
        programs.push(program);
    }
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rob"))
    {
        let source = fs::read_to_string(file).unwrap();
        programs.push(vec![("a.rob".to_owned(), misspelled(&source, &mut random))]);
    }
    compare_names(&folder, &programs);
}

/// The programs in the tests of the stages after the parser. Those with escaped characters are cut.
fn code_in_tests() -> Vec<String> {
    let mut found = Vec::new();
    for stage in ["resolve", "types", "ownership"] {
        let folder = root().join(format!("crates/rob_{stage}/tests"));
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                let tests = fs::read_to_string(path).unwrap();
                let texts = tests.split('"');
                found.extend(texts.filter(|t| t.contains("fun ")).map(str::to_owned));
            }
        }
    }
    found
}

/// Compares what the names of each program refer to. A program is a list of files, with their names.
fn compare_names(folder: &Path, programs: &[Vec<(String, String)>]) {
    let library = Library::new();
    let numbered: Vec<_> = programs.iter().enumerate().collect();
    let results = parallel(&numbered, |(number, program)| {
        let mut names = vec!["--".to_owned()];
        for (name, text) in *program {
            let path = folder.join(number.to_string()).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            names.push(format!("{number}/{name}"));
        }
        let described = if let [(_, text)] = &program[..] {
            describe_names(text, &resolve(text, &parse_file(text).file), &library)
        } else {
            let mut all = String::new();
            let mut files = Files::default();
            let mut parsed = Vec::new();
            for ((_, text), name) in program.iter().zip(&names[1..]) {
                let span = files.add(&mut all, name, text);
                parsed.push(parse_file_from(&all, span.start).file);
            }
            let resolved = resolve_files(&all, files, parsed, &Projects::default()).1;
            describe_names(&all, &resolved, &library)
        };
        (names, described)
    });
    let (arguments, expected): (Vec<_>, Vec<_>) = results.into_iter().unzip();
    let codes = Code::ALL.iter().map(|code| code.as_str());
    for code in codes.filter(|code| code.starts_with("E02")) {
        let is_tested = expected
            .iter()
            .any(|names| names.contains(&format!("\nerror {code} ")));
        assert!(is_tested, "{code} is not tested");
    }
    let std = root().join("std");
    let mut first = vec!["names".to_owned()];
    for file in rob_std::files() {
        first.push(std.join(file.name).to_str().unwrap().to_owned());
    }
    run_and_compare(folder, &first, &arguments, &expected);
}

/// Gives the sources to the program in Rob, and compares what it writes.
fn compare(folder: &Path, command: &str, sources: &[String], expected: &[String]) {
    let names: Vec<_> = (0..sources.len())
        .map(|i| vec![format!("{i}.txt")])
        .collect();
    for (name, source) in names.iter().zip(sources) {
        fs::write(folder.join(&name[0]), source).unwrap();
    }
    run_and_compare(folder, &[command.to_owned()], &names, expected);
}

/// `arguments` has those of each program, after the `first` ones.
fn run_and_compare(
    folder: &Path,
    first: &[String],
    arguments: &[Vec<String>],
    expected: &[String],
) {
    let program = folder.join(format!("target/debug/compiler{EXE_SUFFIX}"));
    let run = |arguments: &[Vec<String>], expected: &[String]| {
        let output = Command::new(&program)
            .current_dir(folder)
            .args(first)
            .args(arguments.iter().flatten())
            .output()
            .unwrap();
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        let text = same_floats(&String::from_utf8(output.stdout).unwrap());
        let expected = same_floats(&expected.concat());
        if text != expected {
            let lines = text.lines().zip(expected.lines());
            let count = lines.take_while(|(a, b)| a == b).count();
            let near = |text: &str| {
                let lines = text.lines().skip(count.saturating_sub(5)).take(10);
                lines.collect::<Vec<_>>().join("\n")
            };
            panic!(
                "{} {arguments:?}\nrob:\n{}\nrust:\n{}",
                first[0],
                near(&text),
                near(&expected)
            );
        }
    };
    // Each process is given a part, because a command cannot be too long.
    let parts: Vec<_> = arguments.chunks(50).zip(expected.chunks(50)).collect();
    parallel(&parts, |(arguments, expected)| run(arguments, expected));
}
