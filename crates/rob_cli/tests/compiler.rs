//! The compiler written in Rob, in `compiler/`, does the same as the one written in Rust.

use std::collections::HashSet;
use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::thread;

use rob_ast::File;
use rob_diagnostics::{Applicability, Code, Diagnostic, Edit};
use rob_lexer::{tokenize, Spanned, StrPart, Token};
use rob_ownership::{Drops, Exit, Owned, Step};
use rob_parser::{parse_file, parse_file_from, Parsed};
use rob_resolve::{resolve_files, Projects, Resolved, Target};
use rob_span::{Files, Span};
use rob_types::{check, Checked, Lenders};

/// The declarations that the tests of ownership use.
#[path = "../../rob_ownership/tests/common/mod.rs"]
mod common;
use common::body;
mod cells;
mod changes;
mod ends;
mod library;
mod made;
mod mir;
mod moves;
mod views;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rob(folder: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rob"))
        .current_dir(folder)
        .args(args)
        .env("LIBRARY_PATH", library::path(folder))
        .output()
        .unwrap();
    assert!(output.status.success(), "rob {args:?}: {output:?}");
}

/// What a folder contains, in the same order on every system: the random programs depend on it.
fn paths_in(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).unwrap();
    let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    paths
}

/// The Rob files and the pages of `folder`.
fn find(folder: &Path, files: &mut Vec<PathBuf>) {
    for path in paths_in(folder) {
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

/// The types of the declarations, as the program in Rob writes them.
fn describe_types(source: &str, file: &File, resolved: &Resolved, library: &Library) -> String {
    let places = places(source);
    let show = |span: Span| format!("{} {}", places[span.start], places[span.end]);
    let mut out = String::new();
    if !resolved.errors.is_empty() {
        for error in &resolved.errors {
            write_error(error, &places, &mut out);
        }
        return out + "\n";
    }
    let checked = check(source, file, resolved);
    for (span, ty) in &checked.types {
        writeln!(out, "{} {ty}", show(*span)).unwrap();
    }
    let sets = [
        ("copied", &checked.copied),
        ("clonable", &checked.clonable),
        ("opened", &checked.opened),
    ];
    for (title, spans) in sets {
        for span in spans {
            writeln!(out, "{} {title}", show(*span)).unwrap();
        }
    }
    for (span, name) in &checked.fixed_fields {
        let name = as_rob(&format!("{name:?}"), &places);
        writeln!(out, "fixed {} {name}", show(*span)).unwrap();
    }
    for (span, fields) in &checked.class_patterns {
        writeln!(out, "opens {} [{}]", show(*span), fields.join(", ")).unwrap();
    }
    write_calls(&checked, library, &places, &mut out);
    for (span, ty) in &checked.task_errors {
        writeln!(out, "task {} {ty}", show(*span)).unwrap();
    }
    for span in &checked.droppable {
        writeln!(out, "{} droppable", show(*span)).unwrap();
    }
    for (span, lenders) in &checked.lenders {
        let Lenders { this, params } = lenders;
        writeln!(out, "lends {} Lenders({this}, {params:?})", show(*span)).unwrap();
    }
    for (span, (reason, help)) in &checked.of_one_thread {
        writeln!(out, "thread {} Stays({reason}, {help})", show(*span)).unwrap();
    }
    for instance in &checked.instances {
        let decl = match instance.decl {
            Target::Std { file, span } => library.show(file, span),
            decl => as_rob(&format!("{decl:?}"), &places),
        };
        writeln!(out, "version {decl} {instance}").unwrap();
    }
    for error in &checked.errors {
        write_error(error, &places, &mut out);
    }
    if checked.errors.is_empty() {
        let ownership = rob_ownership::check(source, file, resolved, &checked);
        for error in &ownership.errors {
            write_error(error, &places, &mut out);
        }
        write_ends(&ownership.drops, &places, &mut out);
    }
    out + "\n"
}

/// What each exit of a block destroys.
fn write_ends(drops: &Drops, places: &[usize], out: &mut String) {
    let show = |span: Span| format!("Span({}, {})", places[span.start], places[span.end]);
    let show_step = |step: &Step| match step {
        Step::Catch(body) => format!("Catch({})", show(*body)),
        Step::Finally(body) => format!("Finally({})", show(*body)),
        Step::Drop(drop) => {
            let root = match drop.value {
                Owned::This => "This".to_owned(),
                Owned::Variable(name) => format!("Local({})", show(name)),
                Owned::Temporary(value) => format!("Temporary({})", show(value)),
                Owned::Elements(list) => format!("Loop({})", show(list)),
            };
            let missing = drop.missing.iter();
            let missing = missing.map(|m| format!("({}, {})", m.fields.join("."), m.is_tested));
            let missing: Vec<String> = missing.collect();
            let (fields, missing) = (drop.fields.join("."), missing.join(", "));
            format!(
                "Drop(Path({root}, {fields}), {}, [{missing}])",
                drop.is_tested
            )
        }
    };
    for kind in [
        Exit::End,
        Exit::Around,
        Exit::Jump,
        Exit::Error,
        Exit::Assign,
    ] {
        for ((span, exit), steps) in drops {
            if *exit == kind {
                let steps: Vec<String> = steps.iter().map(show_step).collect();
                let (start, end) = (places[span.start], places[span.end]);
                writeln!(out, "ends {kind:?} {start} {end} [{}]", steps.join(", ")).unwrap();
            }
        }
    }
}

fn write_calls(checked: &Checked, library: &Library, places: &[usize], out: &mut String) {
    let show = |span: Span| format!("{} {}", places[span.start], places[span.end]);
    let target = |target: Target| match target {
        Target::Std { file, span } => library.show(file, span),
        _ => as_rob(&format!("{target:?}"), places),
    };
    let some =
        |text: Option<String>| text.map_or("None".to_owned(), |text| format!("Some({text})"));
    for (span, member) in &checked.members {
        writeln!(out, "member {} {}", show(*span), target(*member)).unwrap();
    }
    for (span, call) in &checked.calls {
        let values = [
            some(call.target.map(target)),
            some(call.function.map(target)),
            format!("{:?}, {:?}, {:?}", call.params, call.args, call.receiver),
            format!("{}, {}", call.lends, call.lends_changes),
            format!("{:?}, {}, {}", call.sources, call.yields, call.is_async),
        ];
        writeln!(out, "call {} Passing({})", show(*span), values.join(", ")).unwrap();
    }
    for (span, call) in &checked.generic_calls {
        let args: Vec<String> = call.args.iter().map(ToString::to_string).collect();
        let values = [
            target(call.function),
            format!("[{}]", args.join(", ")),
            some(call.receiver.as_ref().map(ToString::to_string)),
        ];
        let values = values.join(", ");
        writeln!(out, "generic {} GenericCall({values})", show(*span)).unwrap();
    }
    for (span, dispatch) in &checked.dispatch {
        writeln!(out, "dispatch {} {dispatch:?}", show(*span)).unwrap();
    }
}

/// The errors of ownership that the program in Rob finds.
const OF_OWNERSHIP: [Code; 16] = [
    Code::UseAfterMove,
    Code::NotOwned,
    Code::WrongMove,
    Code::NotRefilled,
    Code::LambdaWithoutMove,
    Code::NotMutable,
    Code::WrongMut,
    Code::Conflict,
    Code::TurnConflict,
    Code::BrokenView,
    Code::ViewTooLong,
    Code::WrongSource,
    Code::StoredView,
    Code::KeptContent,
    Code::CellConflict,
    Code::ThreadConflict,
];

/// The errors of types that the program in Rob finds.
const OF_TYPES: [Code; 41] = [
    Code::InfiniteVersions,
    Code::WrongTry,
    Code::UncaughtError,
    Code::UselessCatch,
    Code::WrongParallel,
    Code::ThreadConflict,
    Code::IncompleteMatch,
    Code::OtherSpelling,
    Code::TypeMismatch,
    Code::InvalidOperands,
    Code::LiteralOutOfRange,
    Code::MissingReturn,
    Code::WrongArguments,
    Code::NotOptional,
    Code::NoSuchElement,
    Code::InvalidCast,
    Code::NotMutable,
    Code::StaticAccess,
    Code::PrivateMember,
    Code::InvalidSupertype,
    Code::MissingMethod,
    Code::InvalidOverride,
    Code::InvalidBody,
    Code::UnsatisfiedBound,
    Code::MissingValue,
    Code::MutableStatic,
    Code::EndlessType,
    Code::ReplacedObject,
    Code::MissingHash,
    Code::WrongYield,
    Code::WrongAwait,
    Code::WrongDrop,
    Code::WrongNative,
    Code::UnknownViewSource,
    Code::NoOverload,
    Code::AmbiguousCall,
    Code::NotCallable,
    Code::UnknownMember,
    Code::UnknownTypeArgument,
    Code::GenericDispatch,
    Code::SameClass,
];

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

/// Functions without calls, for what `random_program` rarely has.
const CODE: [&str; 17] = [
    "open class A { x: A?; A(x: A?) { this.x = x; } fun f(y: A?, z: Nothing?): Unit { if (y is This) { a: Unit = y; } if (z != None) { b: Unit = z; } } }",
    "fun f(a: Bool, b: Bool): Unit { while (a) { v: Int; if (b) { v = 1; } c: Int = v; } while (a) { v: Int; c: Int = v; v = 1; } }",
    "fun f(a: Bool, b: Bool): Unit { mut v: Int; w: Int; while (a) { if (b) { v = 1; continue; } while (b) { } c: Int = v; } while (a) { if (b) { w = 1; break; } while (b) { } c: Int = w; } for (i: Int in 0..3) { if (a) { w = 2; continue; } if (b) { v = 2; break; } } d: Int = v + w; }",
    "fun f(): Int { for (x: Int in return 1) { } for (x: Int in 5) { } for (x: Int in \"a\") { } for (x: Char in \"a\") { } for (x: Int in (1, 2)) { } for (x: Int in None) { } }",
    "class A : Iterable<Int> { override fun each(): yields Int { } } fun f<T: Iterable<Int>>(mut a: A, mut b: shared A, mut c: T, mut d: Iterable<Int>, mut e: Set<Int>, mut f: Map<Int, Int>, mut g: List<Int>, mut h: shared List<Int>, mut i: Iterable<Long>): Unit { for (mut x: Int in a) { } for (move x: Int in a) { } for (x: Int in a) { } for (mut x: Int in b) { } for (move x: Int in b) { } for (mut x: Int in c) { } for (move x: Int in c) { } for (mut x: Int in d) { } for (move x: Int in d) { } for (mut x: Int in e) { } for (mut x: (Int, Int) in f) { } for (mut x: Int in 0..3) { } for (mut x: Int? in g) { } for (mut x: Int in h) { } for (mut x: Int in i) { } for (mut x: Int in 5) { } for (move x: Int in g) { } }",
    "class A : Error { override fun message(): String { } } class B : Error { override fun message(): String { } } fun f(x: Int?): Int { v: Int; mut w: Int?; try { v = 1; w = 2; } catch (a: A) { v = 1; b: Int = v; } catch (c: B) { d: Int = v; w = 2; } finally { v = 3; w = 1; g: Unit = w; } e: Unit = w; try { return 1; } catch (a: A) { return 2; } finally { w = 1; } }",
    "fun f(x: Int?, y: Int?): Int { try { return 1; } finally { a: Int; a = 1; } } fun g(): Int { while (true) { } } fun h(): Int { while (true) { break; } } fun i(a: Int?): Int { while (true) { while (true) { break; } b: Int = a ?: break; } } fun j(a: Bool): Int { while (true) { if (a) { } else { break; } } } fun k(a: Bool): Int { while (true) { try { break; } catch (e: Error) { } } } fun l(a: Bool): Int { while (true) { try { } catch (e: Error) { break; } } } fun m(a: Bool): Int { while (true) { try { } catch (e: Error) { } finally { break; } } } fun n(a: Bool): Int { while (true) { { break; } } } fun o(): Int { while (true) { x: Int = break; } } fun p(): Int { while (true) { for (i: Int in 0..1) { break; } } }",
    "class A { a: Int; mut b: Int; c: Int? = None; A() { if (true) { a = 1; return; } b = 2; a = 3; a = 4; } fun f(): Unit { a = 1; b = 1; c = 1; } mut fun g(): Unit { if (c != None) { b = c; } this = this; } static fun h(): Unit { b = 1; } } class B { a: Int; b: Int; B() { a = 1; b = a; } } class C { a: Int; C() { while (true) { } } }",
    "fun f(a: (Int, Int?)?, b: shared (Int, Int), c: Int?): (Long, Int?)? { x: (Long, Double)? = (1, 2); y: (Int, Byte) = (1, 300); z: (Int?, Int) = a ?: return None; t: Int = b.1; u: Int = a.0; v: shared Int = c; w: () -> Int = f; { 1 } if (true) { 2 } else { return (1, c); } (1, 2, 3) }",
    "interface I { } open class A; class B : I { fun f(): Int { a: Unit = super; return super; } } class C : I, A { fun f(): Int { return super; } } class D : A, I { fun f(): Int { return super; } } class E : I, Error { fun f(): Int { return super; } } class F { fun f(): Int { return super; } }",
    "fun g<T>(x: T): T { return x; } class A { fun h(mut x: Int, move y: String): Unit { } fun i<T>(): Unit { } fun f(k: Bool): Unit { a: Int = println; b: Int = g; c: Int = h; d: Int = i; e: Int = panic; l: Int = A; m: Int = String; o: Int = 1 + if (k) { \"a\" } else { 2 }; p: Int = (return) as Int; } } fun j(a: () -> Int, b: () -> Int throws IoError, c: () -> Int throws Error, d: (Int) -> Int): Unit { mut x: () -> Int = b; x = d; mut y: () -> Int throws Error = a; y = b; y = c; mut z: () -> Long = a; z = b; }",
    "fun f(): Unit { bp0: Byte = 0; bn0: Byte = -0; sp0: Short = 0; sn0: Short = -0; ip0: Int = 0; in0: Int = -0; lp0: Long = 0; ln0: Long = -0; fp0: Float = 0; fn0: Float = -0; dp0: Double = 0; dn0: Double = -0; bp1: Byte = 1; bn1: Byte = -1; sp1: Short = 1; sn1: Short = -1; ip1: Int = 1; in1: Int = -1; lp1: Long = 1; ln1: Long = -1; fp1: Float = 1; fn1: Float = -1; dp1: Double = 1; dn1: Double = -1; bp2: Byte = 16777216; bn2: Byte = -16777216; sp2: Short = 16777216; sn2: Short = -16777216; ip2: Int = 16777216; in2: Int = -16777216; lp2: Long = 16777216; ln2: Long = -16777216; fp2: Float = 16777216; fn2: Float = -16777216; dp2: Double = 16777216; dn2: Double = -16777216; bp3: Byte = 16777217; bn3: Byte = -16777217; sp3: Short = 16777217; sn3: Short = -16777217; ip3: Int = 16777217; in3: Int = -16777217; lp3: Long = 16777217; ln3: Long = -16777217; fp3: Float = 16777217; fn3: Float = -16777217; dp3: Double = 16777217; dn3: Double = -16777217; bp4: Byte = 33554434; bn4: Byte = -33554434; sp4: Short = 33554434; sn4: Short = -33554434; ip4: Int = 33554434; in4: Int = -33554434; lp4: Long = 33554434; ln4: Long = -33554434; fp4: Float = 33554434; fn4: Float = -33554434; dp4: Double = 33554434; dn4: Double = -33554434; bp5: Byte = 33554435; bn5: Byte = -33554435; sp5: Short = 33554435; sn5: Short = -33554435; ip5: Int = 33554435; in5: Int = -33554435; lp5: Long = 33554435; ln5: Long = -33554435; fp5: Float = 33554435; fn5: Float = -33554435; dp5: Double = 33554435; dn5: Double = -33554435; bp6: Byte = 9007199254740992; bn6: Byte = -9007199254740992; sp6: Short = 9007199254740992; sn6: Short = -9007199254740992; ip6: Int = 9007199254740992; in6: Int = -9007199254740992; lp6: Long = 9007199254740992; ln6: Long = -9007199254740992; fp6: Float = 9007199254740992; fn6: Float = -9007199254740992; dp6: Double = 9007199254740992; dn6: Double = -9007199254740992; bp7: Byte = 9007199254740993; bn7: Byte = -9007199254740993; sp7: Short = 9007199254740993; sn7: Short = -9007199254740993; ip7: Int = 9007199254740993; in7: Int = -9007199254740993; lp7: Long = 9007199254740993; ln7: Long = -9007199254740993; fp7: Float = 9007199254740993; fn7: Float = -9007199254740993; dp7: Double = 9007199254740993; dn7: Double = -9007199254740993; bp8: Byte = 18014398509481984; bn8: Byte = -18014398509481984; sp8: Short = 18014398509481984; sn8: Short = -18014398509481984; ip8: Int = 18014398509481984; in8: Int = -18014398509481984; lp8: Long = 18014398509481984; ln8: Long = -18014398509481984; fp8: Float = 18014398509481984; fn8: Float = -18014398509481984; dp8: Double = 18014398509481984; dn8: Double = -18014398509481984; bp9: Byte = 9223372036854775807; bn9: Byte = -9223372036854775807; sp9: Short = 9223372036854775807; sn9: Short = -9223372036854775807; ip9: Int = 9223372036854775807; in9: Int = -9223372036854775807; lp9: Long = 9223372036854775807; ln9: Long = -9223372036854775807; fp9: Float = 9223372036854775807; fn9: Float = -9223372036854775807; dp9: Double = 9223372036854775807; dn9: Double = -9223372036854775807; bp10: Byte = 9223372036854775808; bn10: Byte = -9223372036854775808; sp10: Short = 9223372036854775808; sn10: Short = -9223372036854775808; ip10: Int = 9223372036854775808; in10: Int = -9223372036854775808; lp10: Long = 9223372036854775808; ln10: Long = -9223372036854775808; fp10: Float = 9223372036854775808; fn10: Float = -9223372036854775808; dp10: Double = 9223372036854775808; dn10: Double = -9223372036854775808; bp11: Byte = 18446744073709551615; bn11: Byte = -18446744073709551615; sp11: Short = 18446744073709551615; sn11: Short = -18446744073709551615; ip11: Int = 18446744073709551615; in11: Int = -18446744073709551615; lp11: Long = 18446744073709551615; ln11: Long = -18446744073709551615; fp11: Float = 18446744073709551615; fn11: Float = -18446744073709551615; dp11: Double = 18446744073709551615; dn11: Double = -18446744073709551615; bp12: Byte = 18446744073709549568; bn12: Byte = -18446744073709549568; sp12: Short = 18446744073709549568; sn12: Short = -18446744073709549568; ip12: Int = 18446744073709549568; in12: Int = -18446744073709549568; lp12: Long = 18446744073709549568; ln12: Long = -18446744073709549568; fp12: Float = 18446744073709549568; fn12: Float = -18446744073709549568; dp12: Double = 18446744073709549568; dn12: Double = -18446744073709549568; bp13: Byte = 0xFF; bn13: Byte = -0xFF; sp13: Short = 0xFF; sn13: Short = -0xFF; ip13: Int = 0xFF; in13: Int = -0xFF; lp13: Long = 0xFF; ln13: Long = -0xFF; fp13: Float = 0xFF; fn13: Float = -0xFF; dp13: Double = 0xFF; dn13: Double = -0xFF; bp14: Byte = 0x7F; bn14: Byte = -0x7F; sp14: Short = 0x7F; sn14: Short = -0x7F; ip14: Int = 0x7F; in14: Int = -0x7F; lp14: Long = 0x7F; ln14: Long = -0x7F; fp14: Float = 0x7F; fn14: Float = -0x7F; dp14: Double = 0x7F; dn14: Double = -0x7F; bp15: Byte = 0x80; bn15: Byte = -0x80; sp15: Short = 0x80; sn15: Short = -0x80; ip15: Int = 0x80; in15: Int = -0x80; lp15: Long = 0x80; ln15: Long = -0x80; fp15: Float = 0x80; fn15: Float = -0x80; dp15: Double = 0x80; dn15: Double = -0x80; bp16: Byte = 0xFFFFFFFF; bn16: Byte = -0xFFFFFFFF; sp16: Short = 0xFFFFFFFF; sn16: Short = -0xFFFFFFFF; ip16: Int = 0xFFFFFFFF; in16: Int = -0xFFFFFFFF; lp16: Long = 0xFFFFFFFF; ln16: Long = -0xFFFFFFFF; fp16: Float = 0xFFFFFFFF; fn16: Float = -0xFFFFFFFF; dp16: Double = 0xFFFFFFFF; dn16: Double = -0xFFFFFFFF; bp17: Byte = 0x1FFFFFFFF; bn17: Byte = -0x1FFFFFFFF; sp17: Short = 0x1FFFFFFFF; sn17: Short = -0x1FFFFFFFF; ip17: Int = 0x1FFFFFFFF; in17: Int = -0x1FFFFFFFF; lp17: Long = 0x1FFFFFFFF; ln17: Long = -0x1FFFFFFFF; fp17: Float = 0x1FFFFFFFF; fn17: Float = -0x1FFFFFFFF; dp17: Double = 0x1FFFFFFFF; dn17: Double = -0x1FFFFFFFF; bp18: Byte = 0xFFFFFFFFFFFFFFFF; bn18: Byte = -0xFFFFFFFFFFFFFFFF; sp18: Short = 0xFFFFFFFFFFFFFFFF; sn18: Short = -0xFFFFFFFFFFFFFFFF; ip18: Int = 0xFFFFFFFFFFFFFFFF; in18: Int = -0xFFFFFFFFFFFFFFFF; lp18: Long = 0xFFFFFFFFFFFFFFFF; ln18: Long = -0xFFFFFFFFFFFFFFFF; fp18: Float = 0xFFFFFFFFFFFFFFFF; fn18: Float = -0xFFFFFFFFFFFFFFFF; dp18: Double = 0xFFFFFFFFFFFFFFFF; dn18: Double = -0xFFFFFFFFFFFFFFFF; bp19: Byte = 127; bn19: Byte = -127; sp19: Short = 127; sn19: Short = -127; ip19: Int = 127; in19: Int = -127; lp19: Long = 127; ln19: Long = -127; fp19: Float = 127; fn19: Float = -127; dp19: Double = 127; dn19: Double = -127; bp20: Byte = 128; bn20: Byte = -128; sp20: Short = 128; sn20: Short = -128; ip20: Int = 128; in20: Int = -128; lp20: Long = 128; ln20: Long = -128; fp20: Float = 128; fn20: Float = -128; dp20: Double = 128; dn20: Double = -128; bp21: Byte = 129; bn21: Byte = -129; sp21: Short = 129; sn21: Short = -129; ip21: Int = 129; in21: Int = -129; lp21: Long = 129; ln21: Long = -129; fp21: Float = 129; fn21: Float = -129; dp21: Double = 129; dn21: Double = -129; bp22: Byte = 32767; bn22: Byte = -32767; sp22: Short = 32767; sn22: Short = -32767; ip22: Int = 32767; in22: Int = -32767; lp22: Long = 32767; ln22: Long = -32767; fp22: Float = 32767; fn22: Float = -32767; dp22: Double = 32767; dn22: Double = -32767; bp23: Byte = 32768; bn23: Byte = -32768; sp23: Short = 32768; sn23: Short = -32768; ip23: Int = 32768; in23: Int = -32768; lp23: Long = 32768; ln23: Long = -32768; fp23: Float = 32768; fn23: Float = -32768; dp23: Double = 32768; dn23: Double = -32768; bp24: Byte = 32769; bn24: Byte = -32769; sp24: Short = 32769; sn24: Short = -32769; ip24: Int = 32769; in24: Int = -32769; lp24: Long = 32769; ln24: Long = -32769; fp24: Float = 32769; fn24: Float = -32769; dp24: Double = 32769; dn24: Double = -32769; bp25: Byte = 2147483647; bn25: Byte = -2147483647; sp25: Short = 2147483647; sn25: Short = -2147483647; ip25: Int = 2147483647; in25: Int = -2147483647; lp25: Long = 2147483647; ln25: Long = -2147483647; fp25: Float = 2147483647; fn25: Float = -2147483647; dp25: Double = 2147483647; dn25: Double = -2147483647; bp26: Byte = 2147483648; bn26: Byte = -2147483648; sp26: Short = 2147483648; sn26: Short = -2147483648; ip26: Int = 2147483648; in26: Int = -2147483648; lp26: Long = 2147483648; ln26: Long = -2147483648; fp26: Float = 2147483648; fn26: Float = -2147483648; dp26: Double = 2147483648; dn26: Double = -2147483648; bp27: Byte = 2147483649; bn27: Byte = -2147483649; sp27: Short = 2147483649; sn27: Short = -2147483649; ip27: Int = 2147483649; in27: Int = -2147483649; lp27: Long = 2147483649; ln27: Long = -2147483649; fp27: Float = 2147483649; fn27: Float = -2147483649; dp27: Double = 2147483649; dn27: Double = -2147483649; bp28: Byte = 1.5; bn28: Byte = -1.5; sp28: Short = 1.5; sn28: Short = -1.5; ip28: Int = 1.5; in28: Int = -1.5; lp28: Long = 1.5; ln28: Long = -1.5; fp28: Float = 1.5; fn28: Float = -1.5; dp28: Double = 1.5; dn28: Double = -1.5; bp29: Byte = 3.5e38; bn29: Byte = -3.5e38; sp29: Short = 3.5e38; sn29: Short = -3.5e38; ip29: Int = 3.5e38; in29: Int = -3.5e38; lp29: Long = 3.5e38; ln29: Long = -3.5e38; fp29: Float = 3.5e38; fn29: Float = -3.5e38; dp29: Double = 3.5e38; dn29: Double = -3.5e38; bp30: Byte = 1e39; bn30: Byte = -1e39; sp30: Short = 1e39; sn30: Short = -1e39; ip30: Int = 1e39; in30: Int = -1e39; lp30: Long = 1e39; ln30: Long = -1e39; fp30: Float = 1e39; fn30: Float = -1e39; dp30: Double = 1e39; dn30: Double = -1e39; bp31: Byte = 340282350000000000000000000000000000000.0; bn31: Byte = -340282350000000000000000000000000000000.0; sp31: Short = 340282350000000000000000000000000000000.0; sn31: Short = -340282350000000000000000000000000000000.0; ip31: Int = 340282350000000000000000000000000000000.0; in31: Int = -340282350000000000000000000000000000000.0; lp31: Long = 340282350000000000000000000000000000000.0; ln31: Long = -340282350000000000000000000000000000000.0; fp31: Float = 340282350000000000000000000000000000000.0; fn31: Float = -340282350000000000000000000000000000000.0; dp31: Double = 340282350000000000000000000000000000000.0; dn31: Double = -340282350000000000000000000000000000000.0; }",
    "fun f(mut b: Byte, s: Short, i: Int, l: Long): Unit { b00: Unit = b << 0; b01: Unit = b << 7; b02: Unit = b << 8; b03: Unit = b << 15; b04: Unit = b << 16; b05: Unit = b << 31; b06: Unit = b << 32; b07: Unit = b << 63; b08: Unit = b << 64; b09: Unit = b << -1; b010: Unit = b << 1.5; b011: Unit = b << 0x20; b012: Unit = b << 18446744073709551615; b10: Unit = b >> 0; b11: Unit = b >> 7; b12: Unit = b >> 8; b13: Unit = b >> 15; b14: Unit = b >> 16; b15: Unit = b >> 31; b16: Unit = b >> 32; b17: Unit = b >> 63; b18: Unit = b >> 64; b19: Unit = b >> -1; b110: Unit = b >> 1.5; b111: Unit = b >> 0x20; b112: Unit = b >> 18446744073709551615; b20: Unit = b >>> 0; b21: Unit = b >>> 7; b22: Unit = b >>> 8; b23: Unit = b >>> 15; b24: Unit = b >>> 16; b25: Unit = b >>> 31; b26: Unit = b >>> 32; b27: Unit = b >>> 63; b28: Unit = b >>> 64; b29: Unit = b >>> -1; b210: Unit = b >>> 1.5; b211: Unit = b >>> 0x20; b212: Unit = b >>> 18446744073709551615; s00: Unit = s << 0; s01: Unit = s << 7; s02: Unit = s << 8; s03: Unit = s << 15; s04: Unit = s << 16; s05: Unit = s << 31; s06: Unit = s << 32; s07: Unit = s << 63; s08: Unit = s << 64; s09: Unit = s << -1; s010: Unit = s << 1.5; s011: Unit = s << 0x20; s012: Unit = s << 18446744073709551615; s10: Unit = s >> 0; s11: Unit = s >> 7; s12: Unit = s >> 8; s13: Unit = s >> 15; s14: Unit = s >> 16; s15: Unit = s >> 31; s16: Unit = s >> 32; s17: Unit = s >> 63; s18: Unit = s >> 64; s19: Unit = s >> -1; s110: Unit = s >> 1.5; s111: Unit = s >> 0x20; s112: Unit = s >> 18446744073709551615; s20: Unit = s >>> 0; s21: Unit = s >>> 7; s22: Unit = s >>> 8; s23: Unit = s >>> 15; s24: Unit = s >>> 16; s25: Unit = s >>> 31; s26: Unit = s >>> 32; s27: Unit = s >>> 63; s28: Unit = s >>> 64; s29: Unit = s >>> -1; s210: Unit = s >>> 1.5; s211: Unit = s >>> 0x20; s212: Unit = s >>> 18446744073709551615; i00: Unit = i << 0; i01: Unit = i << 7; i02: Unit = i << 8; i03: Unit = i << 15; i04: Unit = i << 16; i05: Unit = i << 31; i06: Unit = i << 32; i07: Unit = i << 63; i08: Unit = i << 64; i09: Unit = i << -1; i010: Unit = i << 1.5; i011: Unit = i << 0x20; i012: Unit = i << 18446744073709551615; i10: Unit = i >> 0; i11: Unit = i >> 7; i12: Unit = i >> 8; i13: Unit = i >> 15; i14: Unit = i >> 16; i15: Unit = i >> 31; i16: Unit = i >> 32; i17: Unit = i >> 63; i18: Unit = i >> 64; i19: Unit = i >> -1; i110: Unit = i >> 1.5; i111: Unit = i >> 0x20; i112: Unit = i >> 18446744073709551615; i20: Unit = i >>> 0; i21: Unit = i >>> 7; i22: Unit = i >>> 8; i23: Unit = i >>> 15; i24: Unit = i >>> 16; i25: Unit = i >>> 31; i26: Unit = i >>> 32; i27: Unit = i >>> 63; i28: Unit = i >>> 64; i29: Unit = i >>> -1; i210: Unit = i >>> 1.5; i211: Unit = i >>> 0x20; i212: Unit = i >>> 18446744073709551615; l00: Unit = l << 0; l01: Unit = l << 7; l02: Unit = l << 8; l03: Unit = l << 15; l04: Unit = l << 16; l05: Unit = l << 31; l06: Unit = l << 32; l07: Unit = l << 63; l08: Unit = l << 64; l09: Unit = l << -1; l010: Unit = l << 1.5; l011: Unit = l << 0x20; l012: Unit = l << 18446744073709551615; l10: Unit = l >> 0; l11: Unit = l >> 7; l12: Unit = l >> 8; l13: Unit = l >> 15; l14: Unit = l >> 16; l15: Unit = l >> 31; l16: Unit = l >> 32; l17: Unit = l >> 63; l18: Unit = l >> 64; l19: Unit = l >> -1; l110: Unit = l >> 1.5; l111: Unit = l >> 0x20; l112: Unit = l >> 18446744073709551615; l20: Unit = l >>> 0; l21: Unit = l >>> 7; l22: Unit = l >>> 8; l23: Unit = l >>> 15; l24: Unit = l >>> 16; l25: Unit = l >>> 31; l26: Unit = l >>> 32; l27: Unit = l >>> 63; l28: Unit = l >>> 64; l29: Unit = l >>> -1; l210: Unit = l >>> 1.5; l211: Unit = l >>> 0x20; l212: Unit = l >>> 18446744073709551615; b <<= 8; b <<= 7; b <<= l; b &= 300; b += 128; b += -128; }",
    "open class P : Comparable; class Q : P; class N; fun f(p: P, q: Q, n: N, i: Int, f: Float): Unit { x0: Double = 1 << 1.5; x1: Unit = 1 << 2 + 1.5; x2: Unit = 1.5 + 1; x3: Unit = 1 + 1.5; x4: Unit = ~return; x5: Unit = -return; x6: Unit = p < q; x7: Unit = q < p; x8: Unit = q < n; x9: Unit = n < q; y0: Unit = -(1.5 << 1); y1: Unit = (1 << 1) * 2.5; y2: Float = 1.5 * 2; y3: Float? = 1.5; y4: Unit = 1.5 < f; y5: Unit = i + 1.5; y6: Unit = (return) + 1; y7: Unit = 1 << return; }",
    "fun f(mut l: List<Int>): Unit { for (i: Int in l) { i = 1; } for (mut i: Int in l) { i = 2; } for (move i: Int in l) { i = 3; } for (i: Int in 0..3) { i = 4; } try { } catch (e: List<Int, Int>) { e = 5; } catch (e: Set<List<Int>>) { } catch (mut_: Map<Error, Int>) { } }",
    "open class P : Comparable { override fun compareTo(other: P): Int { return 0; } } class Q : P; class A<T: Set<List<Int>>> { static mut s: List<Int, Int> = 1; fun f<U: Set<List<Int>>, V: List<Int, Int>>(): Unit { } } fun g<T: Numeric, U: Numeric>(t: T, u: U, p: P, q: Q, x: List<Int, Int>, y: List<Int, Int>?): Unit { a: Unit = t + u; b: Unit = t * t; c: Unit = p < q; d: Unit = q < p; e: Unit = x ?: 1; f: Unit = y ?: 1; h: Unit = t < u; }",
    "interface I<T> { } class N; class S<T: Comparable>; class A<T: I<S<N>>> { fun f<U: I<S<N>>>(): Unit { } } interface J<T> { fun g(): Unit where T: I<S<N>>; }",
];

/// Calls and members, right and wrong.
const CALLS: [&str; 21] = [
    "class S { static fun f(a: Int): Int { return a; } static fun g<T>(a: T): T { return a; } x: Int = 1; } class G<T: Comparable> { v: T; w: List<T>; G(v: T, w: List<T>) { this.v = v; this.w = w; } static fun h(a: T): T { return a; } static fun i(): Int { return 1; } } class N; fun f(n: N): Unit { a: Unit = S.f(1); b: Unit = S.g(1); c: Unit = S.x; d: Unit = G.v; e: Unit = G.w; g: Unit = G.h(n); h: Unit = G.h(1); i: Unit = G.i(); j: Unit = S.f<Int>(1); k: Unit = S.g<Int>(1); l: Unit = G.h<Int>(1); }",
    "fun f(mut a: Array<Int, 1>, mut b: Array<Int, 0>, mut c: Array<Int, 4>, n: Int): Unit { a.get(0); a.get(1); a.get(18446744073709551615); a.get(-1); a.get(-n); a.set(1, 2); a.getMut(2); b.get(0); b.swap(0, 1); c.swap(4, 3); c.swap(3, 4); c.set(3, 9); c.get(~1); c.get(n); }",
    "class H : Droppable { value: Int; H(value: Int) { this.value = value; } mut fun drop(): Unit { } mut fun drop(a: Int): Unit { } mut fun f(): Unit { drop(); drop(1); } } class D { mut fun drop(): Unit { } } fun f(mut h: H, mut s: shared H, mut d: D): Unit { h.drop(); h.drop(1); s.drop(); d.drop(); }",
    "interface I<T> { } open class B<T: Comparable> { a: T; b: Int; B(a: T, b: Int = 1) { this.a = a; this.b = b; } } class N; class A : I<Int> { A() { super(1); } } class C : I<Int>; class D : B<Int> { D() { super(1); } } class E : B<Int> { E() { super(\"a\"); } } class F : B<Int> { F() { super(1, 2, 3); } } class G : B<Int> { G() { super(b = 2, a = 1); } } class H : B { H() { super(1); } } class J : B<Int, Int> { J() { super(1); } } class K : B<N> { K() { super(N()); } } class L : B<Int>; class M<T: Comparable> : B<T> { x: T; M(x: T) { super(x); this.x = x; } } class O : Error { O() { super(1 + \"a\"); } }",
    "open class A { mut a: Int?; mut b: Int?; mut fun f(): Unit { } fun g(): Unit { } mut fun h(): Unit { if (a != None && b != None) { x: Unit = (a, b); g(); y: Unit = (a, b); f(); z: Unit = (a, b); } if (a != None) { this.g(); y: Unit = a; this.f(); z: Unit = a; } } } class B : A { c: A = A(); mut fun i(mut p: A): Unit { if (a != None && p.a != None) { super.g(); x: Unit = (a, p.a); super.f(); y: Unit = (a, p.a); p.g(); z: Unit = (a, p.a); p.f(); t: Unit = (a, p.a); } } }",
    "fun f(l: Long, x: Int?): Unit { a: Unit = 8.max(3); b: Unit = 8.max(l); c: Long = 8.max(l); d: Unit = 3000000000.max(1); e: Unit = 3000000000.nope(); g: Unit = 1.nope(); h: Byte = 300.max(1); i: Byte = 30.max(1); j: Unit = (-8).abs(); k: Unit = 1.5.max(2); m: Unit = 1.toByte(); n: Double = 1.max(2); o: Unit = (~8).max(3); p: Unit = 8?.max(3); q: Unit = 18446744073709551615.max(1); r: Unit = 9223372036854775807.max(1); }",
    "fun p(a: Int): Unit { } fun p(a: String): Unit { } private fun q(a: Int): Unit { } class A { private fun a(): Int { return 1; } private static fun b(): Int { return 1; } fun a(x: Int): Int { return x; } static fun c(x: Int): Int { return x; } fun c(x: String): Int { return 1; } fun d(x: String): Int { return 1; } static fun e(): Unit { a(1); c(1); c(\"a\"); d(\"a\"); b(); A.b(); A.d(\"a\"); this.a(); } } open class P { private fun s(): Int { return 1; } private fun t(): Int { return 1; } fun t(a: Int): Int { return a; } } class Q : P { fun u(): Unit { s(); t(); t(1); this.s(); this.t(); super.s(); } } fun f(a: A): Unit { a.a(); a.a(1); A.b(); a.b(); a.c(\"a\"); a.c(1); A.c(1); A.c(\"a\"); A.d(\"a\"); a.b; a.a; a.d; p(1); p(\"a\"); p(1.5); p(None); q(1); }",
    "interface I { fun same(o: This): Bool; fun gen<T>(a: T): T { return a; } fun plain(a: Int): Int; fun self(): This; } open class C : I { override open fun same(o: This): Bool { return true; } override fun plain(a: Int): Int { b: Unit = same(this); c: Unit = gen(1); d: Unit = this.gen(\"a\"); return self().plain(1); } override fun self(): This { return this; } } class D : C; fun f<T: I>(i: I, c: C, d: D, t: T): Unit { a: Unit = i.same(i); b: Unit = c.same(c); e: Unit = d.same(d); g: Unit = t.same(t); h: Unit = i.gen(1); j: Unit = c.gen(1); k: Unit = t.gen(1); l: Unit = i.self(); m: Unit = t.self(); n: Unit = i.gen<Int>(1); o: Unit = t.plain(1); }",
    "data class N(x: Int); fun f(w: weak N, l: weak List<Int>, n: N, t: (Int, String), k: (Int) -> Int, g: List<N>): Unit { w.x; w.clone(); w.nope; w.get(); w.get()?.x; l.size(); w.clone; n.clone(); n.hash(); n.getX(); n.getY(); n.y; n.get(); t.clone(); t.hash(); k.clone(); k.call(1); k(1); k(1, 2); k(\"a\"); g.clone(); g.hash(); g.push(n); g.length; g.sizes(); n.toString(); n.equals(n); n.x(); n.x(1); }",
    "data class M<T>(x: T) : Clonable; class N; fun f<T, U: Comparable>(t: T, u: U, m: List<T>, n: N): Unit { t.clone(); t.hash(); t.nope(); u.clone(); u.compareTo(u); u.compareT(u); t.toString(); t.toStrin(); m.clone(); n.compareTo(n); n.clone; }",
    "fun k(f: (mut Int, String, move List<Int>) -> view String, g: (String) -> Int, mut a: Int, mut b: Long, mut c: Int?, l: List<Int>): Unit { x: Unit = f(mut a, \"a\", l); y: Unit = f(mut b, \"a\", move l); z: Unit = f(mut c, \"a\", l); t: Unit = f(a, \"a\"); u: Unit = g(\"a\"); v: Unit = g(1); w: Unit = a(1); s: Unit = (g)(\"a\"); r: Unit = k(1); }",
    "fun o(a: Int): Int { return a; } fun o(a: Long): Long { return a; } fun p(a: Double): Int { return 1; } fun p(a: String): Int { return 1; } fun q<T>(a: T): T { return a; } fun q(a: Int): Int { return a; } fun r<T>(a: List<T>): Int { return 1; } fun r<T>(a: T): Int { return 1; } fun s(a: Int?): Int { return 1; } fun s(a: Int): Int { return 1; } fun t(a: Int, b: Long): Int { return 1; } fun t(a: Long, b: Int): Int { return 1; } fun u(mut a: Int?): Int { return 1; } fun u(a: String): Int { return 1; } fun f(i: Int, l: Long, b: Byte, x: Int?, mut y: Int, g: List<Int>): Unit { o(1); o(3000000000); o(i); o(l); o(b); o(1.5); p(1); p(1.5); p(i); q(1); q(i); q(l); q(\"a\"); r(g); r(i); s(1); s(i); s(x); s(None); t(1, 1); t(i, 1); t(1, i); t(i, l); t(i, i); u(mut y); u(\"a\"); o(return); }",
    "class N; fun a<T, U>(x: T, y: T): U { return x; } fun b<N: Size>(x: Array<Int, N>): Unit { } fun c<T: Size>(): Unit { } fun d<T>(): Unit { } fun e<T: Comparable>(x: T, y: Int): T { return x; } fun e<T>(x: T): T { return x; } class A<T, N: Size> { x: T; A(x: T) { this.x = x; } static fun k<U>(u: U): U { return u; } static fun m<S: Size>(): Unit { } } fun f(z: Array<Int, 3>, n: N): Unit { a<Int, Int>(1, 2); a<Int>(1, 2); a(1, 2); b(z); b<3>(z); b<4>(z); b<Int>(z); c<3>(); c<Int>(); c<String>(); d<3>(); d<Int>(); d(); e(n, 1); e(1, 1); e<N>(n, 1); e<N>(n); e<Int, Int>(1); A.k<3>(1); A.k<Int>(1); A.m<3>(); A.m<Int>(); A<Int, 3>(1); A<3, 3>(1); A<Int, Int>(1); A<Int>(1); A(1); v: A<Int, 3> = A(1); w: A<Int, 3> = A(\"a\"); }",
    "open class S; class C : S; class D : S; fun p<T>(a: T, b: T): T { return a; } fun q<T>(a: List<T>, b: T): T { return b; } fun r<T>(a: T?, b: T): T { return b; } fun s<T, U>(a: (T, U), b: T): U { return b; } fun t<T>(a: () -> T, b: T): T { return b; } fun u<T>(a: (T) -> Int, b: T): T { return b; } fun v<T, E>(a: () -> T throws E): T { return a(); } fun w<T: Comparable>(a: T, b: T): List<T> { return a; } fun x<T>(a: shared T, b: weak T): T { return a; } fun f(c: C, d: D, s2: S, l: List<C>, i: Int, g: Long, o: Int?, z: () -> Int, y: (Long) -> Int, h: shared C, k: () -> Int throws IoError): Unit { a1: Unit = p(c, d); a2: Unit = p(c, s2); a3: Unit = p(1, g); a4: Unit = p(1.5, 1); a5: Unit = p(1, 1.5); a6: Unit = p(i, \"a\"); a7: S = p(c, d); a8: Unit = p(None, 1); a9: Int? = p(1, 2); b1: Unit = q(l, c); b2: Unit = q(l, s2); b3: Unit = q(List.of(1, 2), g); b4: Unit = r(None, 1); b5: Unit = r(o, 1); b6: Unit = r(o, o); b7: Unit = s((1, \"a\"), 2); b8: Unit = s((1, \"a\"), \"b\"); b9: Unit = t(z, 2); c1: Unit = t(z, g); c2: Unit = u(y, 2); c3: Unit = u(y, i); c4: Unit = v(z); c5: Unit = v(k); c6: Unit = w(1, 2); c7: List<Long> = w(1, 2); c8: List<S> = w(c, d); c9: Unit = x(h, weak(h)); d1: Unit = p(h, c); d2: List<Int?> = List.of(1, None); d3: List<Int> = List.empty(); d4: Unit = List.empty(); d5: Map<String, Int> = Map.empty(); d6: Unit = p((None, 1), (2, None)); }",
    "enum E<T: Comparable> { A, B(x: T), C(a: T, b: List<T>) } class N; enum F { G, H(a: Int) } fun f(n: N, h: Int): Unit { a: Unit = E.A; b: E<Int> = E.A; c: Unit = E.B(1); d: Unit = E.B(n); e: Unit = E.C(1, List.of(2)); g: E<Long> = E.B(1); i: Unit = E.B; j: Unit = E.A(1); k: Unit = F.G; l: Unit = F.H(1); m: Unit = F.H(a = 1); o: Unit = F.H(b = 1); p: Unit = F.H(a = 1, a = 2); q: Unit = E(1); r: E<N> = E.B(n); s: Unit = Some(E.A); t: E<Int>? = Some(E.A); u: Unit = Some(1, 2); v: Unit = None(1); w: Long? = Some(1); x: Unit = Some; y: Int?? = Some(None); }",
    "class N { mut a: Int?; b: (Int, Int); N(a: Int?, b: (Int, Int)) { this.a = a; this.b = b; } mut fun m(): mut view Int { return a; } mut fun o(): mut view Int? { return a; } fun r(): view Int { return a; } mut fun s(): mut view Shape { return a; } fun p(): (Int, Int) { return b; } } interface Shape { } class Circle : Shape; fun one(mut a: Int): Unit { } fun two(mut a: Int?): Unit { } fun pair(mut a: (Int, Int)): Unit { } fun shape(mut a: Shape): Unit { } fun any<T>(mut a: T): Unit { } fun any2<T>(mut a: T, b: T): Unit { } fun f(mut n: N, mut c: Circle, mut s: Shape, mut x: Int?, mut l: List<Int>, mut k: shared Circle, mut t: (Int, Int), mut y: Long, mut g: N?): Unit { one(mut n.a); two(mut n.a); two(mut n.o()); one(mut n.m()); one(mut n.r()); pair(mut n.b); pair(mut t); pair(mut n.p()); shape(mut c); shape(mut s); shape(mut n.s()); shape(mut k); any(mut c); any(mut s); any(mut n.s()); any2(mut c, s); any2(mut s, c); one(mut y); one(mut x); if (x != None) { one(mut x); two(mut x); any(mut x); } v: mut view Int? = n.o(); two(mut v); w: view (Int, Int) = n.p(); pair(mut w); two(mut g?.a); two(mut (if (true) { x } else { v })); two(mut (x ?: v)); two(mut (v as Int?)); two(mut t.0); one(mut t.0); one(x); one(mut l.getMut(0)); one(mut l.get(0)); }",
    "class N { mut a: Int?; b: Int; N(a: Int?, b: Int) { this.a = a; this.b = b; this.b = 1; this.b = 2; } mut fun m(): mut view Int { return b; } mut fun o(): mut view Int? { return a; } fun r(): view Int { return b; } mut fun s(): mut view Shape { return b; } mut fun q(o: N): Unit { this.b = 1; this.a = 2; o.a = 1; o.b = 1; this.c = 1; } fun p(): Int { return 1; } } interface Shape { } fun f(mut n: N, s: Shape, mut l: List<Int>, mut a: Array<Int, 3>, mut c: Cell<Int>, mut m: Map<Int, Int>): Unit { n.m() = 1; n.m() += 1; n.m() = \"a\"; n.o() = 1; n.r() = 1; n.p() = 1; n.s() = s; n.nope() = 1; l.getMut(0) = 1; l.getMut(0) += 1; a.getMut(1) = 2; c.getMut() = 3; m.getMut(1) = 4; l.set(0) = 1; l.get(0) = 1; f() = 1; N.b = 1; n.p = 2; g: Unit = n.a; n.a = 1; h: Unit = n.a; n.a = None; i: Unit = n.a; }",
    "class P : Equatable { x: Int; P(x: Int) { this.x = x; } override fun equals(o: P): Bool { return true; } fun equals(o: Int): Bool { return true; } } open class Q : Equatable { override open fun equals(o: Q): Bool { return true; } } class R : Q { override fun equals(o: Q): Bool { return super.equals(o); } } class N { fun equals(o: N): Bool { return true; } } fun f(a: P, b: P, n: N, s: String, i: Int, j: Int, o: Int?, l: List<Int>): Unit { a.equals(b); a.equals(1); a.equals((b)); a.equals( b ); n.equals(n); s.equals(\"a\"); i.equals(j); i.equals(i + j); i.equals(1); i.equals(l.get(0)); i.equals(-j); a.x.equals(b.x); i.equals(i.max(j)); i.equals(if (true) { 1 } else { 2 }); a?.equals(b); i.equals(o); a.equals(b, b); s.equals(\"${i}\"); }",
    "class T { fun each(): yields view Int { } } class U : Iterable<Int> { override fun each(): yields view Int { } } class V { fun each(a: Int = 1): yields Int { } mut fun ch(): yields mut view Int { } } fun g(): yields Int { } fun h(l: List<Int>): yields view Int { } fun k<T>(a: List<T>): yields view T { } fun f(t: T, u: U, mut v: V, l: List<Int>, m: List<Long>, mut n: List<Int>): Unit { for (x: Int in t.each()) { } for (x: Int in u.each()) { } for (x: Int in l.each()) { } for (x: Int in v.each()) { } for (x: Int in v.each(1)) { } for (x: Int in l?.each()) { } for (x: Int in g()) { } for (mut x: Int in g()) { } for (move x: Int in g()) { } for (x: Int in h(l)) { } for (mut x: Int in h(l)) { } for (move x: Int in h(l)) { } for (mut x: Int in v.ch()) { } for (x: Int in v.ch()) { } for (move x: Int in v.ch()) { } for (x: Long in k(l)) { } for (x: Long in k(m)) { } for (x: Int in k(List.of(1))) { } for (x: Long in k(List.of(1))) { } for (x: Long in List.of(1, 2)) { } for (x: Long in g()) { } for (x: Int in g() ?: g()) { } g(); y: Unit = h(l); for (x: Int in h(g())) { } for (x: Int in n.getMut(0)) { } }",
    "class N; open class S; class C : S; fun o(a: N): Int { return 1; } fun o(a: Int): Int { return 1; } fun e<T: Comparable>(a: T, b: Int): T { return a; } fun e<T>(a: T, b: String): T { return a; } fun z<T>(b: T, a: List<T>): T { return b; } fun p<T>(a: T, b: T): T { return a; } fun f(n: shared N, m: N, c: C, l: List<S>, k: List<C>, g: (mut Int?) -> Int, h: (mut S) -> Int, mut i: Int, mut j: Int?, mut s: C, u: Int?): Unit { a1: Unit = o(n); a2: Unit = e<N>(m, 1); a3: Unit = e<N>(m, \"a\"); a4: Unit = e(m, 1); a5: Unit = z(c, l); a6: Unit = z(c, k); a7: Unit = p(List.empty(), l); a8: Unit = p(l, List.empty()); a9: Unit = p(List.of(None), List.of(1)); b1: Unit = g(mut i); b2: Unit = g(mut j); b3: Unit = h(mut s); b4: Unit = z(1, List.of(u)); b5: Unit = p(z(c, l), c); b6: Unit = z(u, List.of(1)); b7: Unit = p(Some(1), 2); b8: Unit = p(k, l); }",
    "class N { mut a: Int?; N(a: Int?) { this.a = a; } fun getMut(i: Int): Int { return i; } fun lent(): view Int? { return a; } } fun two(mut a: Int?): Unit { } fun three(mut a: Int?, b: Int): Unit { } fun pair(mut a: (Int, Int)): Unit { } fun f(mut x: Int?, mut n: N, mut m: Mutex<Int>, mut l: List<Int?>, mut p: List<(Int, Int)>, k: Bool): Unit { if (x != None) { two(mut x); a1: Unit = x; } if (x != None) { three(mut x, x); a2: Unit = x; } if (n.a != None) { three(mut n.a, n.a); a3: Unit = n.a; } m.getMut() = 1; n.getMut(1) = 2; n.getMut(0) = 1; two(mut (if (k) { x } else { n.a })); two(mut (if (k) { 1 } else { n.a })); two(mut (if (k) { n.lent() } else { 1 })); two(mut (if (k) { 1 } else { n.lent() })); two(mut (if (k) { 1 } else { 2 })); two(mut (l.get(0) ?: 1)); two(mut l.getMut(0)); pair(mut p.getMut(0)); pair(mut p.get(0)); two(mut (if (k) { p.get(0).0 } else { 1 })); }",
];

/// Versions of the generic code, sometimes infinite.
const VERSIONS: [&str; 19] = [
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T>(x: T): Unit { g(Box(1)); } fun f(): Unit { g(1); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T>(move x: T): Unit { g(Box(x)); } fun f(): Unit { g(1); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T: Clonable>(x: T): Unit { g(Some(x.clone())); } fun f(): Unit { g(1); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T: Clonable>(x: T): Unit { g((x.clone(), x.clone())); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T: Clonable>(x: T): Unit { g((x.clone(), x.clone())); } fun f(): Unit { g(1); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun g<T: Clonable>(x: T): Unit { g(List.of(x.clone())); g(Some(x.clone())); } X: Int = 1; fun f(): Unit { g(1); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } data class R<T>(next: (shared R<Box<T>>)?); fun f(r: R<Int>): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } data class R<T>(next: (shared R<List<T>>)?); fun f(): Unit { r: R<Int>? = None; }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun f(b: Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Int>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun f(b: Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Int>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun f(b: Box<(Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Int)>): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun f(b: Box<(Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Pair<Int, Int>, Int, Int)>): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } type P = Pair<Int, Box<Bool>>; class K<T> { p: Pair<T, P>; q: Box<T>?  = None; K(p: Pair<T, P>) { this.p = p; } fun k(): Pair<P, T>? { return None; } } fun f(k: K<Int>, l: K<shared Box<Long>>, m: (Box<Int>) -> Box<Bool>?, w: (weak Box<Byte>)?): Unit { p: Pair<Int, String> = Pair(1, \"a\"); q: Pair<String, Int> = p.swap(); r: Pair<Bool, Int> = p.with(true); t: List<Int> = List.of(1); u: List<Bool> = t.map((x: Int) -> x == 1); x: List<Box<Int>> = t.map((x: Int) -> Box(x)); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } interface V { fun visit<T>(x: T): Int; fun other<T>(x: T): Int { return 1; } } class A : V { override fun visit<T>(x: T): Int { return 1; } } class B<E> : V { e: E; B(e: E) { this.e = e; } fun visit(): Int { return 2; } fun first<X>(x: X): Int { return 1; } override fun visit<T>(x: T): Int { return first(1); } } enum N : V { X, Y; override fun visit<T>(x: T): Int { return 2; } } fun g<T: V>(v: T): Unit { v.visit(1); v.other(\"a\"); v.visit(Box(true)); } fun f(a: A, b: B<Int>, n: N, s: shared A): Unit { g(a); g(b); g(n); a.visit(1.5); b.visit('c'); a.other(1); g(a); }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun swap(): Pair<B, A> where A: Clonable, B: Clonable { return Pair(b.clone(), a.clone()); } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun h<T, E: Error>(f: () -> T throws E): T throws E { return try f(); } class Bad : Error { override fun message(): String { return \"\"; } } fun f(k: Task<Int>, a: Array<Int, 3>, b: Array<Array<Bool, 2>, 3>): Int { h(() -> 1); try { return try h(() -> { throw Bad(); }); } catch (e: Bad) { return 1; } }",
    "data class Box<T>(value: T); interface Q { fun all(): List<This>; fun one(): Box<Box<This>>? { return None; } } class C : Q { override fun all(): List<C> { return List.empty(); } }",
    "data class Box<T>(value: T); class K { fun m<T>(x: T): Unit { } y: Box<Int>? = None; fun n(): Unit { z: List<Box<Char>> = List.empty(); m(1); } } fun f(): Unit { }",
    "data class Box<T>(value: T); class Pair<A, B> { a: A; b: B; Pair(a: A, b: B) { this.a = a; this.b = b; } fun with<C>(move c: C): Pair<C, Int> { return Pair(c, 1); } } fun f(): Unit { Pair(Box(1), true).with('c').with(true).with(Box('c')); }",
    "data class Box<T>(value: T); data class Pair<A, B>(a: A, b: B); fun f(x: Box<Pair<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Box<Int>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>, Int>>): Unit { }",
];

/// `throw`, `try`, `await`, `yield`, tasks and parallel loops.
const ERRORS_AND_THREADS: [&str; 15] = [
    "class G : Error { override fun message(): String { return \"\"; } fun f(): Int throws This { throw G(); } fun g(move o: This): Int { try { throw o; } catch (e: This) { return 1; } } fun h(): Int throws This { return f(); } } class E2 : Error { override fun message(): String { return \"\"; } fun f(o: G): Int throws This { return try o.f(); } }",
    "open class E1 : Error { override fun message(): String { return \"1\"; } } class E2 : E1; class E3 : Error { override fun message(): String { return \"3\"; } } fun a(): Int throws E1 { throw E1(); } fun b(): Int throws E3 { throw E3(); } fun c(): Int throws E2 { throw E1(); } fun d(): Int throws Error { throw E3(); } fun e(): Int { throw E1(); } fun f(): Unit { throw E3(); } fun h(): () -> Int { throw E3(); } fun i(): () -> Int throws E1 { throw E3(); } fun j(): (() -> Int) throws E1 { throw E3(); } fun k(): shared () -> Int { throw E3(); } fun n(): () -> (() -> Int) throws E1 { throw E3(); } fun o(): E1 throws E3 { throw E3(); } fun p(): Unit { throw o(); } fun l(): (() -> Int)? { throw E3(); } fun m(x: Int?): Int { return x ?: throw E1(); } class A { x: Int; y: Int; z: Int = throw E1(); A(x: Int = throw E1()) { this.x = x; y = 1; throw E1(); } fun f(): Int { throw E2(); } } class B : Base { B() { super(throw E1()); } } open class Base { x: Int; Base(x: Int) { this.x = x; } } interface I { fun f(): Int throws E1; fun g(): Int { throw E1(); } } enum E { X; fun f(): Int { throw E1(); } } K: Int = throw E1(); test \"x\" { throw E1(); } fun main(): Unit { throw E1(); }",
    "open class E1 : Error { override fun message(): String { return \"1\"; } } class E2 : E1; class E3 : Error { override fun message(): String { return \"3\"; } } class N { x: Int; N(x: Int) { this.x = x; } fun n(): N throws E1 { throw E1(); } fun o(): N { return N(1); } fun p(): (Int, N) throws E1 { throw E1(); } } fun a(): Int throws E1 { throw E1(); } fun b(): Int { throw E1(); } fun r(): Int? throws E1 { throw E1(); } fun all(n: N, o: N?): Int throws Error { a(); try a(); try b(); try 1; try  n; try (1 + a()); a() + try a(); n.n(); try n.n(); n.n().n(); try n.n().n(); (try n.n()).n(); try n.n().x; try n.p().0; n.p().1.n(); try (n.n() as N); n.n() as N; n.n()  .o(); o?.n(); try o?.n(); o?.n()?.o(); try n.o(); -a(); try -a(); try { a(); try a(); try b(); } catch (e: E1) { a(); try a(); } finally { a(); try a(); } \"${a()} ${try a()}\"; (a(), try a()).0; if (a() == 1) { a() } else { try a() }; match (a()) { 1 -> a(), _ if (a() == 1) -> try a(), _ -> try a().abs() }; while (a() == 1) { try a(); } for (x: Int in 0..a()) { a(); } r() ?: 1; r()?.abs(); r() == None; x: Int; x = a(); return a(); } fun main(): Unit throws E1 { try a(); }",
    "open class E1 : Error { override fun message(): String { return \"1\"; } } class E2 : E1; class E3 : Error { override fun message(): String { return \"3\"; } } fun a(): Int throws E1 { throw E1(); } fun b(): Int throws E3 { throw E3(); } fun c(): Int throws E2 { throw E2(); } fun d(): Int throws Error { throw E3(); } fun f(): Unit { try { try a(); } catch (e: E1) { } try { try a(); } catch (e: E2) { } try { try c(); } catch (e: E1) { } catch (e: E2) { } try { try d(); } catch (e: E1) { } catch (e: E2) { } catch (e: E3) { } catch (e: Error) { } catch (e: E1) { } try { } catch (e: E1) { } try { try a(); try b(); } catch (e: E3) { } try { try { try a(); try b(); } catch (e: E1) { try c(); } } catch (e: E3) { throw e; } try { try { try a(); } finally { try b(); } } catch (e: E1) { } catch (e: E3) { } try { a(); b(); } catch (e: E1) { } try { throw E2(); } catch (e: E1) { } catch (e: E1) { } try { x: () -> Int throws E1 = () -> try a(); } catch (e: E1) { } try { 1; } finally { throw E1(); } }",
    "class E1 : Error { override fun message(): String { return \"1\"; } } class E3 : Error { override fun message(): String { return \"3\"; } } fun a(): Int throws E1 { throw E1(); } fun b(): Int throws E3 { throw E3(); } fun made(): E1 throws E3 { throw E3(); } fun run<T, E: Error>(f: () -> T throws E): T throws E { return try f(); } fun safe_<E: Error>(f: () -> Int throws E): Int { try { return try f(); } catch (e: Error) { return 1; } } fun pass<E: Error>(f: () -> Int throws E): Int throws Error { return try f(); } fun lost<E: Error>(f: () -> Int throws E): Int { return try f(); } fun where_<E: Error>(f: () -> Int throws E): Int throws Error { return try f(); } class G<E: Error> { f: () -> Int throws E; G(f: () -> Int throws E) { this.f = f; } fun g(): Int throws Error { return try f(); } fun h(): Int throws E { return try f(); } fun i(): Int throws E1 { return f(); } fun j<F: Error>(k: () -> Int throws F): Int throws F { try { try k(); } catch (e: E) { } return try k(); } } fun one(f: () -> Int): Int { return f(); } fun two(f: () -> Int throws E1): Int { return 1; } fun f(k: Bool): Unit { run(() -> try a()); try run(() -> try a()); run(() -> a()); run(() -> 1); try run(() -> 1); run(() -> { if (k) { return try a(); } return try b(); }); run(() -> { throw try made(); }); one(() -> 1); two(() -> a()); two(() -> try a()); two(() -> 1); x: () -> Int = () -> { try { return try a(); } catch (e: E1) { return 1; } }; y: () -> () -> Int throws E1 = () -> () -> try a(); safe_(() -> try a()); try pass(() -> try b()); try { try pass(() -> try b()); } catch (e: Error) { } }",
    "class E1 : Error { override fun message(): String { return \"1\"; } } class E3 : Error { override fun message(): String { return \"3\"; } } fun a(): Int throws E1 { throw E1(); } fun b(): Int throws E3 { throw E3(); } fun one(f: () -> Int): Int { return f(); } fun f(): Unit { x: () -> Int = () -> try a(); one(() -> a()); one(() -> { throw E3(); }); }",
    "class E1 : Error { override fun message(): String { return \"1\"; } } async fun a(): Int throws E1 { throw E1(); } async fun b(): Int { return 1; } fun c(): Int throws E1 { throw E1(); } class N { z: Int; async fun n(): N throws E1 { return this.clone_(); } fun clone_(): N { return N(1); } y: Int; N(z: Int) { this.z = z; y = await b(); } } data class M(q: Int = await b()); async fun f(n: N): Int throws E1 { a(); try a(); await a(); try await a(); b(); await b(); try await b(); try b(); n.n(); await n.n(); try await n.n(); (await n.n()).n(); n.n().z; await (n.n()); await n.n().n(); x: Int = await b() + b(); one(() -> 1); one(() -> await b()); return await b(); } fun one(f: () -> Int): Int { return 1; } fun g(t: Task<Int>, u: Task<Int, E1>): Unit { await b(); await t; await u; try await u; try await t; spawn(() -> b()).join(); } async fun h(t: Task<Int>, u: Task<Int, E1>): Int { try { await u; try await u; t.join(); u.join(); try u.join(); } catch (e: E1) { } try { a(); try a(); } catch (e: E1) { } return await t; } test \"w\" { await b(); await a(); try await a(); } interface I { fun i(): Int { return await b(); } } public_: Int = await b(); /* fun */ fun  refund(): Int { return await b(); } static_: Int = b();",
    "class E1 : Error { override fun message(): String { return \"1\"; } } async fun a(): Int throws E1 { throw E1(); } async fun b(): Int { return 1; } fun c(): Int throws E1 { throw E1(); } async fun f(k: Int): Unit { spawn(() -> a()); spawn(() -> try a()); spawn(() -> try await a()); spawn(() -> await try a()); spawn(() -> await a()); spawn(() -> await b()); spawn(() -> try b()); spawn(() -> c()); spawn(() -> try c()); spawn(() -> try  c()); spawn(() -> try 1); spawn(() -> { return await b(); }); spawn(() -> { try { return try c(); } catch (e: E1) { return k; } }); spawn(() -> { return try c(); }); spawn(() -> c() + 1); await spawn(() -> a()); try await spawn(() -> a()); try await spawn(() -> c()); await spawn(() -> c()); try { try await spawn(() -> c()); } catch (e: E1) { } x: Task<Int, E1> = spawn(() -> c()); y: Int = try await x; }",
    "async fun a(): Int { return 1; } fun b(): Int { return 1; } async fun f(t: Task<Int>, u: Task<List<Int>>, s: shared Task<Int>): Unit { await 1; await b(); x: String = await a(); y: Int = await t; z: Unit = await u; await try a(); await \"a\"; await s; await None; await a; w: Long = await a(); await (() -> a()); await return; await a().abs(); await (await a()); v: List<Int> = await u; await spawn(a); await spawn(() -> 1); }",
    "data class N(mut x: Int) : Clonable; class C { l: List<N>; s: List<shared N>; C(l: List<N>, s: List<shared N>) { this.l = l; this.s = s; } fun a(): yields N { yield N(1); yield 1; yield each l; yield each this.b(); yield each this.c(); for (n: N in l) { yield n.clone(); yield n; } } fun b(): yields view N { yield each l; yield each this.a(); yield each this.c(); yield N(1); for (n: N in l) { yield n; } } fun c(): yields view N { yield each this.b(); } mut fun d(): yields mut view N { yield each mut l; yield each l; yield each move l; } fun e(): yields shared N { yield each s; } fun f(): yields Int { yield 1; yield \"a\"; yield None; yield each l; yield each List.of(1, 2); yield each List.of(1, 2); yield each k(); return; } fun k(): Int { return 1; } fun g(): yields Long { yield 1; x: Unit = yield 2; } fun h(): yields Int { return 1; } fun i(): yields view Int { yield each this.f(); yield each List.of(1, 2); yield 1; } fun j(): yields N { yield each move List.of(N(1)); yield each List.of(N(1)); } } fun gen<T: Clonable>(l: List<T>): yields T { yield each l; for (x: T in l) { yield x.clone(); } } fun lent<T>(l: List<T>): yields view T { yield each l; yield each move l; } fun loop_(c: C, mut d: C): Unit { for (n: N in c.a()) { } for (mut n: N in d.d()) { } for (move n: N in c.b()) { } for (move n: N in c.a()) { } x: Unit = c.a(); }",
    "class E : Error { override fun message(): String { return \"a\"; } } class N; fun f(k: Bool, e: E, s: shared E, o: E?): Int { if (k) { throw 1; } if (k) { throw N(); } if (k) { throw None; } if (k) { throw o; } if (k) { throw s; } if (k) { throw \"a\"; } if (k) { throw (throw e); } if (k) { throw if (k) { e } else { E() }; } throw e; } fun g<T, U: Error>(t: T, u: U, k: Bool): Int throws U { if (k) { throw t; } throw u; } fun h(): Int { throw E(); return \"a\"; } fun i(x: Int?): Int { y: Int = x ?: throw E(); z: Int; if (y == 1) { throw E(); } else { z = 1; } return z; }",
    "data class C(mut c: Cell<Int>, x: Int); data class P(p: C); open class O; data class Q(c: Cell<Int>) : O; enum V { A(c: Cell<Int>), B } class W { fun w(a: Int): Int { return a; } mut n: Int = 1; static s: Int = 1; fun f(): Unit { spawn(() -> n); spawn(() -> this.n); spawn(() -> w(1)); spawn(() -> this); spawn(() -> s); } } fun free(): Int { return 1; } class X { f: () -> Int; fun g(k: Int): Int { return k; } static S: Int = 1; X(f: () -> Int) { this.f = f; } fun h(k: Int): Unit { spawn(() -> this); spawn(() -> 1); spawn(() -> free()); spawn(() -> k + 1); spawn(() -> S); spawn(() -> g(1)); spawn(() -> (() -> 1)()); } fun g(): Unit { spawn(() -> f()); spawn(() -> g()); } } fun f<T, S: Sendable, R: Primitive>(c: Cell<Int>, sc: shared Cell<Int>, m: shared Mutex<Cell<Int>>, a: shared Atomic<Int>, l: List<shared C>, g: () -> Int, t: T, s: S, r: R, st: shared T, sr: shared R, o: O, so: shared O, v: V, k: Task<Int>, i: Int, w: weak C, tu: (Int, shared C)): Unit { spawn(() -> c); spawn(() -> sc); spawn(() -> m); spawn(() -> a); spawn(() -> l); spawn(() -> g()); spawn(() -> t); spawn(() -> s); spawn(() -> r); spawn(() -> st); spawn(() -> sr); spawn(() -> o); spawn(() -> so); spawn(() -> v); spawn(() -> k); spawn(() -> i); spawn(() -> w); spawn(() -> tu); spawn(() -> { i + i; sc.get(); sc.get(); return sc; }); spawn(g); spawn((() -> 1)); spawn(() -> { q: Int = i; return q; }); spawn(() -> () -> c); }",
    "data class C(mut c: Cell<Int>); class E : Error { c: shared Cell<Int>; E(c: shared Cell<Int>) { this.c = c; } override fun message(): String { return \"a\"; } } fun a(): Int throws E { throw E(shared Cell(1)); } fun f(): Unit { spawn(() -> a()); spawn(() -> try a()); spawn(() -> { return try a(); }); }",
    "class N { mut x: Int; N(x: Int) { this.x = x; } fun m(l: List<Int>): Unit { parallel for (i: Int in l) { y: Int = x; this.m(l); } } } fun g(): yields Int { yield 1; } fun f(n: Int, l: List<Int>, mut ml: List<Int>, c: List<shared Cell<Int>>, mut mc: List<shared Cell<Int>>, mut cells: List<Cell<Int>>, a: Array<Int, 4>, s: Set<Int>, k: Cell<Int>, sk: shared Cell<Int>, h: () -> Int): Int { parallel for (i: Int in 0..n) { x: Int = i; } parallel for (i: Int in l) { } parallel for (mut i: Int in ml) { i = 1; } parallel for (move i: Int in l) { } parallel for (i: shared Cell<Int> in c) { } parallel for (mut i: shared Cell<Int> in mc) { } parallel for (i: Int in a) { } parallel for (i: Int in s) { } parallel for (i: Int in g()) { } parallel for (i: Int in 5) { } parallel for (i: Int in l.nope()) { } parallel for (i: Cell<Int> in cells) { } parallel for (mut i: Cell<Int> in cells) { } parallel for (i: Int in 0..n) { k.get(); sk.get(); h(); n + 1; } parallel for (i: Int in 0..n) { if (i == 1) { return 1; } if (i == 2) { break; } if (i == 3) { continue; } while (true) { break; } for (j: Int in 0..n) { break; return 2; } z: () -> Int = () -> { return 1; }; try { break; } catch (e: Error) { return 1; } finally { break; } match (i) { 1 -> break, 2 -> return 1, _ -> continue } u: Int = if (i == 1) { return 3 } else { 1 }; { break; } } return 1; }",
    "async fun w(): Int { return 1; } async fun f(n: Int): Int { parallel for (i: Int in 0..n) { await w(); x: Int = await w(); while (await w() == 1) { } if (await w() == 1) { } } return 1; } fun g(n: Int): yields Int { parallel for (i: Int in 0..n) { yield 1; yield each List.of(1, 2); } parallel for (i: Int in 0..n) { parallel for (j: Int in 0..n) { break; } } }",
];

/// Constructors, often wrong.
const CONSTRUCTORS: [&str; 48] = [
    "open class A { n: Int; A(n: Int) { this.n = n; } } class B : A(3) { } data class C(x: Int) : A(x);",
    "class A { x: Int; A(a: Int) { this(\"a\"); } A(b: String) { this(3); } }",
    "data class A(x: Int) { A() { this(3); } } data class B(x: Int) { mut y: Int; }",
    "open data class P(x: Int); class Q : P { y: Int; Q(a: Int) { super(a); y = x + 1; } } open class E { message: String; E(message: String) { this.message = message; } } class F : E, Error { F() { super(\"bad\"); } } open class G<T> { v: T; G(v: T) { this.v = v; } } class H : G<String> { H(s: String) { super(move s); } } class I : G<Int> { I() { super(3); println(\"i ${v}\"); } I(a: Int, b: Int) { this(); for (i: Int in 0..b) { if (i == a) { return; } println(\"${i}\"); } } } fun main(): Unit { println(\"${Q(3).y}\"); println(H(\"s\").v); println(\"${I(2, 5).v}\"); }",
    "open class P { P(n: Int) { } } class A : P { x: Int = 2; A() { super(x); } A(a: Int) { super(this.x); } A(s: String) { super(f()); } fun f(): Int { return 1; } }",
    "class A { x: Int; fun A(a: Int): Unit { } }",
    "class A(x: Int, mut name: String = \"a\") { fun f(): Int { return x; } } fun main(): Unit { println(\"${A(1).f()}\"); }",
    "class A(x: Int); fun main(): Unit { println(\"${A(1).x}\"); }",
    "class A { x: Int; init { x = 1; } }",
    "class A { x: Int; y: Int; z: Int; A(a: List<Int>) { x = 1; y = 1; b: List<Int> = a.map((v: Int) -> v + x); z = 2; f: (Int) -> Int = (v: Int) -> v + z; println(\"${f(3)}\"); } } fun main(): Unit { println(\"${A(List.of(1)).z}\"); }",
    "open class P { P(n: Int) { } } class A : P { x: Int; A(a: Int) { x = 1; super(a); } } class B : P; class C : P { C() { } } class D { D() { super(); } fun f(): Unit { this(); } }",
    "class A { x: Int; y: Int; A(b: Bool) { if (b) { x = 1; } } A() { this(true); } }",
    "class A { x: String; y: String; A(a: String) { x = a; y = a; } }",
    "class A { x: String; A(move a: String) { x = a; } A(mut a: Int) { x = \"e\"; } A(public b: Bool) { x = \"e\"; } }",
    "class A { x: Int; A(first: Int, second: Int = 2) { x = first - second; } } fun main(): Unit { println(\"${A(4, 1).x}\"); }",
    "class A { x: Int; } fun main(): Unit { println(\"${A().x}\"); }",
    "class A { x: Int; A(a: Int) { x = a; } A(a: Int, b: Int) { x = a + b; } } fun main(): Unit { a: A = A(\"x\"); b: A = A(1, 2, 3); }",
    "class A { B(a: Int) { } }",
    "class A { open A(a: Int) { } override A() { } static A(s: String) { } }",
    "class A { mut x: Int; A() { x += 1; } A(a: Int) { this.x += 1; x = 1; } A(a: String) { println(\"${this.x}\"); x = 2; } }",
    "class A { x: Int; private A(a: Int) { x = a; } static fun make(): A { return A(3); } } fun main(): Unit { a: A = A(3); b: A = A.make(); println(\"${b.x}\"); }",
    "class A { x: Int; private A(a: Int) { x = a; } static fun make(): A { return A(3); } } fun main(): Unit { b: A = A.make(); println(\"${b.x}\"); }",
    "class A { x: Int; A(a: Int) { x = a; x = 3; } A() { this(1); x = 2; } }",
    "class A { x: Int; A(a: Int): Unit { x = a; return 3; } A() { x = 1; return 3; } }",
    "class A { x: Int; A(a: Int) { x = a; } A(b: Int) { x = b; } }",
    "class A { x: Int; A(a: Int); }",
    "open class P { n: String; P(n: String) { this.n = n; } } class A : P { A(n: String) { super(n); } }",
    "class A { x: Int; A(a: Int) throws Error { x = a; } fun A2(): Unit { } }",
    "class A { x: String; y: String; A(a: String) { y = x; x = a; } }",
    "class A { x: String; y: String; n: Int; A(a: String) { println(\"${n}\"); y = x.clone(); println(this.x); show(); x = a; n = 3; } fun show(): Unit { println(x); } }",
    "class A { x: Int = 1; A(a: Int = x) { } A(b: String = this.toString()) { } A(c: Bool, d: Int = f()) { } fun f(): Int { return 1; } }",
    "S: String = \"s\"; data class D(t: String = S, n: Int = S.length()); class C { t: String; C(t: String = S) { this.t = t; } }",
    "class A { x: Int?; mut y: Int = 1; A(o: Int?) { x = o; if (x != None) { x = None; z: Int = x; y = z; } if (this.x != None) { y = this.x; this.x = None; y = this.x; } } }",
    "class A { x: Int; mut y: Int; A(o: A) { x = 1; o.x = 2; y = 3; o.y = 4; } A(mut_: A, z: Int) { this(mut_); x = z; } } data class P(x: Int, mut y: Int) { mut fun f(): Unit { x = 1; y = 2; } }",
    "class N { x: Int = 1; } data class P<T>(a: T); fun f(p: P<P<N>>, q: P<P<Int>>): Unit { a: P<P<N>> = p.clone(); b: P<P<Int>> = q.clone(); c: Bool = p == p; }",
    "class K { items: Cell<List<Int>> = Cell(List.empty()); } open class B { n: Int = 1; B(k: shared K) { k.items.getMut().add(1); } } class D : B { D(k: shared K) { super(k); } } class E : B { E(k: shared K) { super(k); } E(k: shared K, n: Int) { this(k); } } class O { n: Int; O(k: shared K) { n = 1; } } fun f(k: shared K): Unit { k.items.getMut().add(D(k).n); } fun g(k: shared K): Unit { k.items.getMut().add(E(k, 2).n); } fun h(k: shared K): Unit { k.items.getMut().add(O(k).n); }",
    "open class B { mut n: Int = 4; mut s: String; B() { s = \"b\"; n = 5; } } data class D(x: Int) : B; class E : B { y: Int = 3; mut z: String = \"z\"; E(x: Int) { z = \"x${x}\"; } E(s: String) { this(1); z += s; } } fun f(): Int { return D(1).n + D(2).s.length() + E(\"e\").n + E(3).z.length(); }",
    "class A { x: Int; A(t: String) { x = 1; t } A(n: Int) { this(\"a\") } A(b: Bool) { x = 2; this.x + 1 } }",
    "class A { x: Int; A(a: Int) = 3; }",
    "class { A() { } } enum E { X; init { } E() { } } class I { init: Int; I() { init = 3; } } interface J { init { x = 1; } J() { } }",
    "class A(x: Int, y: String = \"a\") : B(x) { init { } } data class C(x: Int) : B(x, 2) { init { } } class D() : B; class E(); class F(;",
    "class K { items: Cell<List<Int>> = Cell(List.empty()); } open class B { n: Int = 1; B(k: shared K) { k.items.getMut().add(1); } } class D : B { D(k: shared K) { super(k); } } class E : B { E(k: shared K) { super(k); } E(k: shared K, n: Int) { this(k); } } class O { n: Int; O(k: shared K) { n = 1; } } fun f(k: shared K): Unit { for (i: Int in k.items.getMut()) { println(\"${D(k).n + i}\"); } } fun g(k: shared K): Unit { for (i: Int in k.items.getMut()) { println(\"${E(k, 2).n + i}\"); } } fun h(k: shared K): Unit { for (i: Int in k.items.getMut()) { println(\"${O(k).n + i}\"); } }",
    "data class P(x: Int, mut y: Int) { fun f(): Unit { z: () -> Int = () -> x; w: Int? = 1; } } data class Q(x: Int?, mut y: Int?) { fun g(): Int { if (x == None || y == None) { return 1; } f: () -> Int = () -> x; h: () -> Int = () -> y; return x + y; } }",
    "class K { items: Cell<List<Int>> = Cell(List.empty()); } open class B { n: Int = 1; B() { } B(k: shared K) { k.items.getMut().add(1); } } open class S { n: Int = 1; S(k: shared K? = None) { if (k != None) { k.items.getMut().add(1); } } } class D : B; class E : S { m: Int = 2; } class G : S { G(a: Int) { } } class R : S { R(run: () -> Int) { super(None); n = run(); } } fun f(k: shared K): Unit { for (i: Int in k.items.getMut()) { println(\"${D().n + i}\"); println(\"${E().n + i}\"); println(\"${G(1).n + i}\"); println(\"${R(() -> 1).n + i}\"); println(\"${R(() -> { k.items.getMut().add(1); return 1; }).n + i}\"); } }",
    "class K { static items: Mutex<List<Int>> = Mutex(List.empty()); } fun bump(): Int { K.items.getMut().add(1); return 1; } class A { n: Int = bump(); A(a: Int) { } A(b: String) { this(1); } } class C { n: Int = bump(); C() { } } fun f(): Unit { for (i: Int in K.items.getMut()) { println(\"${A(1).n + i}\"); println(\"${A(\"b\").n + i}\"); println(\"${C().n + i}\"); } }",
    "class A { A(); }",
    "class A { x: Int = 1; fun f(a: Int = x): Int { return a; } fun g(a: Int = this.x): Int { return a; } static fun h(a: Int = x): Int { return a; } } fun x(a: Int = y): Int { return a; }",
    "fun g(a: Int): Int { return a; } class A { mut x: Int?; mut y: Int = 0; A(o: Int?) { x = o; if (x == None) { y = 1; return; } for (i: Int in 0..3) { y = x + g(i); } } A(o: Int?, b: Int) { x = o; if (x == None) { return; } f: () -> Int = () -> x; y = f(); } mut fun m(): Int { if (x == None) { return 1; } h: () -> Int = () -> 2; return x + h(); } }",
];

/// `match` and its patterns.
const MATCHES: [&str; 10] = [
    "enum C { Red, Green, Blue } enum S { Circle(r: Int), Rect(w: Int, h: Int?), Empty } enum T { Leaf, Node(left: shared T, right: shared T) } fun f(c: C, s: S, t: T, h: shared S, o: Int?, oo: Int??, b: Bool, n: Int, x: String, oc: C?): Unit { match (c) { C.Red -> 1 }; match (c) { C.Red -> 1, z if (true) -> 2 }; match (c) { C.Red | C.Green -> 1, C.Blue -> 2 }; match (s) { S.Empty -> 1 }; match (s) { S.Circle(1) -> 1, S.Rect(_, _) -> 2, S.Empty -> 3 }; match (h) { S.Circle(r) -> r, S.Rect(h = Some(z), w = 1) -> z, S.Rect(w, _) -> w }; match (o) { Some(z) -> z }; match (o) { Some(1) -> 1, None -> 0 }; match (oo) { None -> 0, Some(Some(z)) -> 2 }; match (oc) { None -> 0, Some(C.Red) -> 2 }; match (b) { true -> 1 }; match (b) { false -> 1 }; match (n) { 0 -> 1, 1 -> 2 }; match (x) { \"a\" -> 1 }; match ((b, b)) { (true, _) -> 1, (_, true) -> 2 }; match ((n, b)) { (0, _) -> 1, (_, true) -> 2 }; match (t) { T.Leaf -> 0, T.Node(T.Leaf, _) -> 1 }; match (t) { T.Leaf -> 0, T.Node(l, r) -> 1 }; match (1.5) { -1.5 -> 1, 0.5..=1.5 -> 2 }; match ('a') { 'a'..='z' -> 1 }; match ((b, c, s)) { (true, C.Red, S.Circle(_)) -> 1 }; match ((b, c, s)) { (true, C.Red, _) | (_, C.Blue, S.Empty) -> 1, (false, _, S.Rect(1, None)) -> 2 }; }",
    "enum E<T> { A, B(value: T, more: List<T>); fun f(): Int { return match (this) { E.A -> 1 }; } fun g(): T? { return match (this) { E.A -> None, E.B(v, m) -> v }; } } data class P(a: Int, private b: String); data class Q<T>(a: T, b: T?) { fun f(q: Q<Int>): Unit { match (q) { Q(a, Some(b)) -> a, Q(1, None) -> 2 }; match (this) { Q(a = z) -> z }; match (this) { Q(b = y, a = z) -> (y, z) }; } } class R; fun f(p: P, q: Q<Long>, e: E<Int>, s: shared P, d: shared Q<shared P>): Unit { match (p) { P(a, b) -> 1 }; match (p) { P(a, _) -> a }; match (p) { P(b = \"a\", a = 1) -> 1 }; match (s) { P(1, _) -> 1 }; match (q) { Q(a, b) -> (a, b) }; match (d) { Q(P(1, _), None) -> 1, Q(P(a, _), Some(P(b, _))) -> a + b }; match (e) { E.B(v, m) -> (v, m), E.A -> (1, 2) }; match (e) { E.B(1, _) -> 1 }; match (e) { P(a, _) -> 1 }; match (p) { E.A -> 1, None -> 2, Some(x) -> x }; match (p) { Q(a, b) -> a, _ -> 1 }; match (None) { Some(x) -> x, None -> 1 }; }",
    "enum S { Circle(r: Int), Rect(w: Int, h: Int) } fun f<T>(s: S, n: Int, b: Byte, o: Int?, t: T, l: Long, d: Double, x: String, p: (Int, String), c: List<Int>): Unit { match (s) { S.Circle(1, 2) -> 1, S.Circle -> 2, S.Rect(w = 1, z = 2) -> 3, S.Rect(w = 1, w = q) -> q, S.Rect(q, r) -> q + r, _ -> 1 }; match (n) { \"a\" -> 1, 'a' -> 2, true -> 3, 1.5 -> 4, 3000000000 -> 6, -3000000000 -> 7, None -> 8, Some(1) -> 9, S.Circle(_) -> 1, (1, 2) -> 2, _ -> 3 }; match (b) { 300 -> 1, -128 -> 2, 128 -> 3, 0xFF -> 4, -129 -> 5, 1..=200 -> 6, _ -> 8 }; match (o) { 1 -> 1, \"a\" -> 2, -1 -> 3, Some(\"a\") -> 4, Some(300000000000) -> 5, (1, 2) -> 6, _ -> 7 }; match (t) { 1 -> 1, \"a\" -> 2, None -> 3, S.Circle(z) -> z, (1, 2) -> 4, _ -> 5 }; match (l) { 1 -> 1, -1 -> 2, 1.5 -> 3, 3000000000 -> 4, _ -> 5 }; match (d) { 1 -> 1, -1 -> 2, 1.5 -> 3, -1.5 -> 4, _ -> 5 }; match (x) { \"a\" | \"b\" -> 1, 1 | \"c\" -> 2, z -> z }; match (p) { (1, \"a\") -> 1, (1, 2) -> 2, (1, 2, 3) -> 3, (a, b) -> (a, b) }; match (c) { 1 -> 1, z -> z }; match (undefined_()) { (1, y) -> y, S.Circle(k) -> k, z -> z }; } fun undefined_(): Lost<Int> { return 1; } class Lost;",
    "enum S { A(x: Int, y: Int?), B(x: Int, z: String), D(x: (Int, Long)) } fun f(s: S, t: (Int, Long), o: (Int?, Int?)): Unit { match (s) { S.A(x, _) | S.B(x, _) -> x, S.D((x, y)) -> (x, y) }; match (s) { S.A(1, Some(x)) | S.B(x, _) -> x, _ -> 1 }; match (s) { S.A(_, x) | S.B(x, _) -> x, _ -> 1 }; match (s) { S.B(_, x) | S.B(x, _) | S.D(x) -> x, _ -> 1 }; match (t) { (x, 1) | (1, x) -> x, _ -> 1 }; match (o) { (Some(x), None) | (None, Some(x)) -> x, (x, y) -> x ?: y }; match (o) { (Some(1 | 2), x) | (x, Some(3..=4)) -> x, (None, _) -> 1 }; match (o) { (Some(1 | 2 | 3), _) | (None, Some(_)) -> 1 }; }",
    "data class N(mut a: Int?); enum S { A(n: N), B(x: Int) } fun g(mut x: Int): Unit { } fun h(mut x: N): Unit { } fun f(mut n: Int, mut o: Int?, mut s: S): Unit { match (n) { z -> { z = 1; } }; match (n) { z -> { z += 1; } }; match (n) { z -> g(mut z) }; match (o) { Some(z) -> { z = 1; g(mut z); }, None -> { } }; match (s) { S.A(m) -> { m.a = 1; h(mut m); m = N(1); }, S.B(x) -> { x = 2; } }; match (s) { m -> { m = S.B(1); } }; match (s) { S.B(1) -> { s = S.B(2); }, _ -> { y: Int = 1; y = 2; } }; }",
    "fun f(k: Bool, n: Int, o: Int?, p: Int?, mut q: Int?): Unit { a: Unit = match (n) { 0 -> 1, _ -> 2 }; b: Int = match (n) { 0 -> \"a\", _ -> 2 }; c: Unit = match (n) { 0 -> 1, _ -> \"a\" }; d: Unit = match (n) { 0 -> None, _ -> 2 }; e: Unit = match (n) { 0 -> return, _ -> 2 }; g: Unit = match (n) { 0 -> return, _ -> return }; } fun g(k: Bool, n: Int, o: Int?, p: Int?, mut q: Int?): Int { h: Unit = match (n) { 0 -> { }, _ -> 2 }; i: Long = match (n) { 0 -> 1, _ -> n }; j: Int? = match (n) { 0 -> None, _ -> n }; match (n) { 0 -> 1, _ -> \"a\" } match (n) { _ if o -> 1, _ if o != None -> o, _ if (p != None && o != None) -> p + o, _ -> o }; match (n) { 0 -> { if (o == None) { return 1; } }, _ -> return 2 }; l: Unit = o; match (n) { 0 -> { if (p == None) { return 1; } }, _ -> { } }; m: Unit = p; match (q == None) { true -> return 1, false -> { } }; q = 1; match (n) { 0 -> { q = None; }, _ -> { } }; r: Unit = q; q = 1; match (n) { 0 -> { q = 2; }, _ -> { q = 3; } }; s: Unit = q; match (n) { _ if (return 1) -> 1, _ -> 2 }; return match (n) { 0 -> 1, _ -> \"a\" }; }",
    "fun f(n: Int, k: Bool): Int { x: Int; match (n) { 0 -> { x = 1; }, _ -> { x = 2; } } a: Int = x; y: Int; match (n) { 0 -> { y = 1; }, _ -> { } } b: Int = y; z: Int; match (n) { 0 -> { z = 1; }, _ -> { return 1; } } c: Int = z; w: Int; match (n) { 0 -> { return 1; }, _ -> { return 2; } } d: Int = w; while (k) { v: Int; match (n) { 0 -> { v = 1; }, 1 -> break, _ -> continue } e: Int = v; } match (n) { 0 -> return 1, _ -> return 2 } } fun g(n: Int): Int { while (true) { match (n) { 0 -> 1, _ -> break } } } fun h(n: Int): Int { while (true) { match (n) { 0 -> 1, _ -> continue } } } fun i(n: Int): Int { while (true) { match (n) { 0 -> { while (true) { break; } }, _ -> 2 } } } fun j(n: Int): Int { match (n) { 0 -> 1, _ -> 2 } } fun k(n: Int): Int { match (n) { 0 -> { return 1; }, _ -> { return 2; } } } fun l(n: Int): Int { match (return 1) { _ -> 2 } }",
    "class A { mut a: Int?; l: List<Int>; A(a: Int?, l: List<Int>) { this.a = a; this.l = l; } fun i(k: Bool): view Int? { return match (k) { true -> a, false -> None }; } } fun over(a: Int): Int { return 1; } fun over(a: String): String { return a; } fun mut_(mut a: Int?): Unit { } fun two(mut p: (Int, Int)): Unit { } fun lent(mut a: A): mut view Int? { return a.a; } fun f(mut a: A, mut b: Int?, mut p: (Int, Int), k: Bool): Unit { x: Unit = over(match (k) { true -> 1, false -> 2 }); y: Unit = over(match (k) { true -> \"a\", false -> \"b\" }); z: Unit = over(match (k) { true -> 1, false -> \"b\" }); mut_(mut match (k) { true -> b, false -> a.a }); mut_(mut match (k) { true -> lent(mut a), false -> None }); mut_(mut match (k) { true -> None, false -> lent(mut a) }); mut_(mut match (k) { true -> 1, false -> 2 }); two(mut match (k) { true -> p, false -> (1, 2) }); mut_(mut match (k) { true -> if (k) { b } else { None }, false -> None }); l: Unit = (n: Int?) -> match (n) { Some(z) -> z, None -> 0 }; m: Unit = (n: Int) -> match (n) { 0 -> \"a\", _ -> 1 }; o: Unit = () -> { match (k) { true -> { return 1; }, false -> { return \"a\"; } }; }; }",
    "fun f(r: Result_, l: List<Int>, e: (Int, (Bool, Bool)?), s: shared (Int, Bool), t: (shared (Int, Bool), Int), o: shared Int?): Unit { match (r) { Result_.Ok(Some((a, _))) -> a, Result_.Ok(None) | Result_.Bad(_) -> 1 }; match (e) { (1, None) -> 1, (_, Some((true, false))) -> 2 }; match (e) { (_, None) -> 1, (_, Some((true, _) | (_, true))) -> 2 }; match (s) { (1, true) -> 1, _ -> 2 }; match (t) { ((1, _), a) -> a, _ -> 1 }; match (o) { Some(x) -> x, None -> 1 }; match (l.first()) { Some(x) if (x > 1) -> x, None -> 1 }; match (l.get(0)) { x if (x == 0) -> 1, 0..=2 | 5 -> 3 }; } enum Result_ { Ok(value: (Int, String)?), Bad(error: String) }",
    "enum E { V0(a: Bool), V1(a: Bool), V2(a: Bool), V3, V4, V5 } fun f(e: E, b: Bool, p: (Bool, E), n: (Int, Int, Bool, Bool)): Unit { match (e) { E.V5 -> 1 }; match (e) { E.V0(true) -> 1, E.V1(true) -> 2, E.V2(true) -> 3, E.V3 | E.V4 | E.V5 -> 1 }; match (p) { (true, E.V0(false)) -> 1 }; match (p) { (true, _) -> 1, (_, E.V0(_) | E.V3) -> 2 }; match (n) { (1, 2, true, _) -> 1, (_, 3, _, false) -> 2, (4, _, _, _) -> 3 }; match (n) { (1, 2, _, _) | (3, _, true, _) -> 1, (_, _, false, _) | (_, _, true, true) -> 2 }; match (n) { _ -> 1 }; match (n) { x -> x }; match (b) { true | false -> 1 }; match (e) { E.V0(_) | E.V1(_) | E.V2(true) -> 1, E.V3 -> 2 }; }",
];

/// Lambdas, right and wrong.
const LAMBDAS: [&str; 10] = [
    "fun one(f: (Int) -> Int): Int { return f(1); } fun two<T, U>(a: T, f: (T) -> U): U { return f(a); } fun pick<T>(f: () -> T, b: T): T { return b; } fun g(l: Long, x: Int?): Unit { a: Unit = one((n: Int) -> n); b: Unit = one((n: Int) -> \"a\"); c: Unit = one((n: String) -> 1); d: Unit = one(() -> 1); e: Unit = two(1, (n: Int) -> n.toString()); f: Unit = two(1, (n: Long) -> n); h: Unit = two(1, (n: Long) -> (n: Int) -> 1.5); i: Unit = pick(() -> 1, l); j: Unit = pick(() -> l, 1); k: Unit = pick(() -> None, 1); m: Unit = two(x, (n: Int?) -> n ?: 1); n: Unit = two(Some(3), (n: Long?) -> n); o: Unit = two(1, (n: Int) -> { }); p: Unit = two(1, (n: Int) -> { n; }); q: Unit = () -> 1; r: Unit = (n: Int, mut m: Long, move o: String) -> (n, m, o); }",
    "fun f(k: Bool, l: Long, i: Int): Unit { a: Unit = () -> { return 1; }; b: Unit = () -> { if (k) { return 1; } return l; }; c: Unit = () -> { if (k) { return l; } return 1; }; d: Unit = () -> { if (k) { return \"a\"; } return 1; }; e: Unit = () -> { if (k) { return None; } return 1; }; g: Unit = () -> { if (k) { return 1.5; } if (k) { return 1; } return 2; }; h: Unit = () -> { if (k) { return 3000000000; } return i; }; j: Unit = () -> { if (k) { return i; } }; m: Unit = () -> { return () -> { return \"a\"; }; }; n: () -> Int = () -> { return \"a\"; }; o: () -> Int? = () -> { if (k) { return 1; } return None; }; p: () -> Unit = () -> { return 1; }; q: () -> Unit = () -> 1; r: () -> Int = () -> { }; s: () -> Int = () -> { 1 }; t: Unit = () -> { 1 }; u: () -> Unit = () -> { f(k, l, i) }; v: Unit = () -> { f(k, l, i) }; w: Unit = () -> { return; }; x: () -> Int = () -> { return; }; y: Unit = () -> { return (return 1); }; z: Unit = () -> { if (k) { return Some(1); } return Some(\"a\"); }; }",
    "open class E1 : Error; class E2 : E1; class E3 : Error; open class E4 : Error; class E5 : E4; class E6 : E4; class N; fun a(): Int throws E1 { return 1; } fun b(): Int throws E3 { return 1; } fun c(): Int throws E5 { return 1; } fun d(): Int throws E6 { return 1; } fun run<T, E>(f: () -> T throws E): T throws E { return f(); } fun f(k: Bool, e1: (Int) -> Int throws E1): Unit { v1: Unit = () -> a(); v2: Unit = () -> a() + b(); v3: Unit = () -> c() + d(); v4: Unit = () -> () -> a(); v5: Unit = () -> { try { a(); } catch (e: E1) { } }; v6: Unit = () -> { try { a(); b(); } catch (e: E1) { c(); } finally { d(); } }; v7: Unit = () -> { try { a(); } catch (e: Error) { } catch (e: N) { } }; v8: Unit = () -> run(() -> a()); v9: Unit = () -> run(() -> 1); w1: Unit = () -> e1(1); w2: Unit = () -> { if (k) { a(); } else { b(); } }; w3: Unit = () -> { if (a() == 1) { } }; w4: Unit = () -> { while (a() == 1) { c(); } }; w5: Unit = () -> { for (x: Int in 0..a()) { c(); } }; w6: Unit = () -> { x: Int = a(); y: Int; return (x, c()); }; w7: () -> Int = () -> a(); w8: () -> Int throws E1 = () -> 1; w9: () -> Int throws E1 = () -> a(); x1: () -> Int throws Error = () -> a(); y1: Unit = () -> { try { b(); } catch (e: E1) { } }; y2: Unit = () -> { try { a(); } catch (e: E1) { b(); } }; y3: Unit = () -> { try { a(); } catch (e: E1) { } finally { c(); } }; x2: Unit = run(() -> a()); x3: Unit = run(a); x4: Unit = () -> { \"${a()}\"; -b(); (c(), 1).0; }; x5: Unit = () -> if (k) { a() } else { c() }; x6: Unit = () -> one(() -> a(), b()); x7: () -> Int throws Error = () -> a(); } fun one(f: () -> Int throws E1, x: Int): Int { return x; }",
    "class N { mut a: Int?; b: Int?; mut c: Int? = 1; N(a: Int?, b: Int?) { this.a = a; this.b = b; if (this.b != None) { f: Unit = () -> this.b; } } fun m(): Unit { if (a != None && b != None && c != None) { f: Unit = () -> (a, b, c); } } mut fun n(): Unit { if (a != None && b != None) { f: Unit = () -> (a, b); g: Unit = (a, b); h: Unit = () -> { a = None; }; i: Unit = (a, b); } } } fun f(x: Int?, mut y: Int?, n: N, mut m: N): Unit { if (x != None && y != None && n.a != None && m.a != None && m.b != None) { a: Unit = () -> (x, y, n.a, m.a, m.b); b: Unit = (x, y, n.a, m.a, m.b); c: Unit = () -> { y = None; }; d: Unit = (x, y, n.a, m.a, m.b); e: Unit = () -> { m.n(); }; g: Unit = (x, y, n.a, m.a, m.b); h: Unit = () -> { if (y != None) { z: Unit = y; y = None; t: Unit = y; } }; i: Unit = () -> reset(mut m.a); j: Unit = (m.a, m.b); } } fun reset(mut a: Int?): Unit { }",
    "fun f(k: Bool): Unit { x: Int; a: Unit = () -> { x = 1; }; b: Int = x; y: Int; c: Unit = () -> y; y = 1; d: Unit = () -> y; z: Int; e: Unit = () -> { z = 1; z = 2; }; z = 3; mut t: Int; g: Unit = () -> { t = 1; }; t = 2; h: Unit = t; while (k) { u: Int; i: Unit = () -> { u = 1; }; if (k) { break; } j: Unit = () -> { while (k) { break; } }; } w: Int; l: Unit = () -> { w: Int = 1; return w; }; m: Unit = w; } class A { x: Int; A() { f: Unit = () -> { x = 1; return; }; } } class B { x: Int; B() { f: Unit = () -> { return; }; x = 1; } }",
    "fun f(l: List<Int>, s: List<String>, o: Int?, m: Map<String, Int>): Unit { a: Unit = l.map((n: Int) -> n * 2); b: Unit = l.map((n: Int) -> n.toString()); c: Unit = l.map((n: Long) -> n); d: Unit = l.filter((n: Int) -> n); e: Unit = l.reduce(0, (a: Int, b: Int) -> a + b); g: Unit = l.reduce(\"\", (a: String, b: Int) -> \"${a}${b}\"); h: Unit = l.reduce(0, (a: Long, b: Int) -> a + b); i: Unit = s.sortedBy((x: String) -> x.length()); j: Unit = s.sortedBy((x: String) -> f); k: Unit = o.map((n: Int) -> n + 1); n: Unit = o.map((n: Int) -> None); p: Unit = l.map((n: Int) -> if (n == 1) { None } else { n }); q: Unit = l.map((n: Int) -> { if (n == 1) { return 1; } return 1.5; }); r: List<Long> = l.map((n: Int) -> 1); t: List<Long> = l.map((n: Int) -> n); u: List<Int?> = l.map((n: Int) -> n); v: Unit = l.map(1); w: Unit = l.map((n: Int) -> l.map((m: Int) -> (n, m))); }",
    "fun over(f: (Int) -> Int): Int { return 1; } fun over(f: (String) -> Int): String { return \"a\"; } fun over(a: Int): Bool { return true; } fun kind<T>(f: () -> T): T { return f(); } fun kind(f: () -> Int): Long { return 1; } fun f(k: Bool): Unit { a: Unit = over((n: Int) -> 1); b: Unit = over((n: String) -> 1); c: Unit = over((n: Long) -> 1); d: Unit = over((n: Int) -> 1.5); e: Unit = over(1); g: Unit = kind(() -> 1); h: Unit = kind(() -> \"a\"); i: Unit = over((n: Int) -> { 1 }); j: Unit = over((n: Int) -> { \"a\" == \"a\" }); l: Unit = kind(() -> { \"a\".equals(\"b\") }); m: Unit = kind(() -> { return \"a\".equals(\"b\"); }); n: Unit = kind(() -> { x: Int = \"a\"; return \"b\"; }); o: Unit = kind(() -> { x: Int = \"a\"; return 1; }); }",
    "class E : Error; class C : Clonable; fun a(): Int throws E { return 1; } fun b(): shared C throws E { return shared C(); } fun f(g: () -> Int, h: () -> Int throws E): Unit { t1: Unit = spawn(() -> 1); t2: Unit = spawn(() -> a()); t3: Unit = spawn(g); t4: Unit = spawn(h); t5: Unit = spawn(() -> { return 1; }); t6: Unit = spawn(() -> g()); t7: Unit = spawn(() -> h()); t8: Task<Int> = spawn(() -> 1); t9: Task<Long, E> = spawn(() -> 1); u1: Unit = spawn((n: Int) -> n); u2: Unit = spawn(); u3: Unit = spawn(() -> 1, 2); u4: Unit = spawn(() -> { a(); }); }",
    "class V { a: Int; l: List<Int>; V(a: Int, l: List<Int>) { this.a = a; this.l = l; } fun g(f: (Int) -> view Int): Unit { } fun h(): Unit { g((n: Int) -> a); x: (V) -> view List<Int> = (v: V) -> v.l; y: (V) -> List<Int> = (v: V) -> v.l; z: Unit = (v: V) -> v.l; t: (V) -> view Int = (v: V) -> { return v.a; }; this.g((n: String) -> 1); } static fun s(): Unit { x: Unit = () -> a; y: Unit = () -> this; } fun this_(): Unit { x: Unit = () -> this; y: Unit = () -> h(); z: Unit = () -> super; } } fun mode(f: (mut Int) -> Unit, g: (move String) -> Unit): Unit { } fun f(): Unit { mode((mut n: Int) -> { n = 2; }, (move s: String) -> { }); mode((n: Int) -> { n = 2; }, (s: String) -> { }); x: Unit = ((n: Int) -> n)(1); y: Unit = ((n: Int) -> n)(\"a\"); z: Unit = (() -> 1)(1); w: (() -> Int)? = () -> 1; v: (Int, () -> Long) = (1, () -> 1); u: shared (() -> Int) = shared () -> 1; }",
    "class A<T: Comparable> { f: (T) -> Bool; g: () -> T throws Error; mut h: (T, T) -> T = (a: T, b: T) -> if (a < b) { a } else { b }; fun use(a: T): T { if (f(a)) { return h(a, a); } return g(); } static z: (Int) -> Int = (n: Int) -> n; A(f: (T) -> Bool = (x: T) -> x == x, g: () -> T throws Error) { this.f = f; this.g = g; } } open class B { f: () -> Int; B(f: () -> Int) { this.f = f; } } class C : B { C() { super(() -> 1); } } class D : B { D() { super(() -> \"a\"); } } K: (Int) -> List<8> = (n: List<8>) -> n; fun d(f: (Int) -> Int = (n: Int) -> n): Unit { } fun u(): Unit { a: Unit = A(() -> 1); b: Unit = A(f = (x: Int) -> true, g = () -> 1); c: Unit = A(f = (x: Int) -> true, g = () -> \"a\"); e: A<Long> = A(g = () -> 1); }",
];

/// Values for `random_code`. The names are those of `random_program`.
const VALUES: [&str; 47] = [
    "a", "b", "c", "d", "s", "t", "k", "h", "w", "p", "n", "u", "v", "z", "l", "g", "m", "f", "o",
    "x", "y", "q", "r", "this", "1", "2", "300", "0xFF", "1.5", "true", "\"ab\"", "'c'", "None",
    "Some", "()", "helper", "Node", "e", "i", "super", "ZOO", "TREE", "CELLS", "CELL", "POINT",
    "HANDLE", "ANIMAL",
];

/// Those that can be absent, or that have a more precise type.
const UNSURE: [&str; 12] = [
    "c", "t", "o", "y", "u", "z", "q", "C2", "s2", "s3", "h", "r",
];

/// What the random programs call.
const TO_CALL: &str = "fun over(a: Int): Int { return 1; }
    fun over(a: Long): Long { return 1; }
    fun over(a: String, b: Int = 1): String { return a; }
    fun over<T>(a: List<T>): T? { return None; }
    fun over(a: Shape): Unit { }
    fun same<T>(a: T, b: T): T { return a; }
    fun pair<T: Clonable, U>(a: T, b: U?): (T, U) { return (a, b); }
    fun inside<T: Comparable>(a: List<T>, b: T): view(a) T { return a; }
    fun change<T>(mut a: T, b: T): mut view T { return a; }
    fun reset(mut a: Int?): Unit { }
    fun lent(mut a: List<Int>): mut view Int { return a; }
    fun maybe(mut a: Node): mut view Node? { return a; }
    fun shaped(mut a: Shape, mut b: (Int, Long)): Unit { }
    fun take(move a: Node, move b: List<Node>): Node { return a; }
    fun make<T>(): List<T> { return 1; }
    fun count(a: Int): yields Int { }
    fun each<T>(a: List<T>): yields view T { }
    fun changed(mut a: List<Int>): yields mut view Int { }
    async fun later(a: Int): Int { return a; }
    fun sized<T, N: Size>(a: Array<T, N>, b: T): Array<T, N> { return a; }
    private fun hidden(a: Int): Unit { }
    fun failing(a: Int): Int throws Failure { return a; }
    fun over(f: (Int) -> Int): (Int) -> Int { return f; }
    fun apply<T, U>(a: T, f: (T) -> U): U { return f(a); }
    fun run<T, E>(f: () -> T throws E): T throws E { return f(); }
    fun either<T>(f: () -> T, a: T): T { return a; }
    fun show(f: (Int) -> view String, g: () -> Int throws Failure): Unit { }
    interface Item<T> {
        fun item(a: T): T;
        fun alike(other: This): Bool;
        fun twice<U>(value: U): U { return value; }
        mut fun grow(a: Int): Unit { }
    }
    abstract class Animal<T> : Item<T> {
    mut name: String;
    private age: Int;
    open_: T?;
        call: (Int) -> String = 1;

    Animal(name: String, age: Int, open_: T?) {
        this.name = name;
        this.age = age;
        this.open_ = open_;
    }

    private fun secret(): Int { return age; }
        static fun of(a: Int): Animal<Int> { return a; }
        static fun of(a: String, b: T): T { return b; }
        static fun build<U>(value: U, b: T): (T, U) { return b; }
        mut fun rename(name: String): mut view String { return name; }
        open fun size(): Int { return 1; }
        fun me(): This { return this; }
        fun many(): yields view T { }
    }
    class Dog : Animal<Int>, Clonable { a: Int; b: Long; value: Int = 1; Dog(a: Int, b: Long = 2) { super(\"a\", 1, None); this.a = a; this.b = b; } }
    class Handle : Droppable { value: Int; Handle(value: Int) { this.value = value; } mut fun drop(): Unit { } mut fun drop(a: Int): Unit { } }
    data class Point<T>(a: T, b: T) : Hashable;
    enum Tree<T> { Leaf, One(value: T), Two(a: Tree<T>, b: List<T>); fun size(): Int { return 1; } }
    ZOO: shared Dog = Dog(1);
    TREE: Tree<Int> = Tree.Leaf;
    CELLS: Array<Int, 3> = Array.of(1, 2, 3);
    CELL: Cell<Int?> = Cell(None);
    POINT: Point<Long> = Point(1, 2);
    HANDLE: Handle = Handle(1);
    ANIMAL: Animal<Int> = ZOO;
    ";

/// The functions and the types that the random programs call.
const CALLED: [&str; 46] = [
    "apply", "apply", "apply", "run", "run", "either", "either", "show", "over", "over", "over",
    "over", "same", "same", "pair", "inside", "change", "change", "reset", "lent", "maybe",
    "shaped", "take", "make", "count", "each", "changed", "later", "sized", "hidden", "failing",
    "Dog", "Handle", "Point", "Animal", "Node", "K1", "Some", "Cell", "List", "f0", "f1", "f2",
    "println", "helper", "s",
];

/// What the random programs write after a dot.
const MEMBERS: [&str; 62] = [
    "name",
    "age",
    "open_",
    "call",
    "secret",
    "of",
    "rename",
    "size",
    "me",
    "many",
    "item",
    "alike",
    "twice",
    "grow",
    "value",
    "drop",
    "a",
    "b",
    "clone",
    "hash",
    "equals",
    "toString",
    "compareTo",
    "get",
    "getMut",
    "set",
    "add",
    "length",
    "first",
    "last",
    "contains",
    "isEmpty",
    "each",
    "keys",
    "put",
    "remove",
    "max",
    "min",
    "abs",
    "toInt",
    "toLong",
    "toDouble",
    "pow",
    "getName",
    "getValue",
    "push",
    "len",
    "charAt",
    "join",
    "slice",
    "swap",
    "j",
    "f0",
    "f1",
    "f2",
    "s2",
    "s3",
    "q",
    "i",
    "nam",
    "sizes",
    "upgrade",
];

const OWNERS: [&str; 20] = [
    "Animal", "Animal", "Dog", "Point", "Tree", "Tree", "Tree", "List", "Map", "Array", "Array",
    "Cell", "Int", "String", "Handle", "K0", "K1", "Shape", "Item", "Set",
];

const STATICS: [&str; 20] = [
    "of", "of", "of", "build", "build", "size", "Leaf", "One", "Two", "Two", "empty", "empty",
    "filled", "name", "f0", "f1", "f2", "s2", "s3", "parse",
];

const OPERATORS: [&str; 21] = [
    "?:", "||", "&&", "==", "!=", "<", ">", "<=", ">=", "..", "|", "^", "&", "<<", ">>", ">>>",
    "+", "-", "*", "/", "%",
];

const WRITTEN: [&str; 25] = [
    "Int",
    "Int?",
    "Long",
    "Byte",
    "Double",
    "Float",
    "String",
    "Bool",
    "Char",
    "T",
    "T?",
    "Node",
    "Node?",
    "shared Node",
    "weak Node",
    "Shape",
    "Unit",
    "(Int, Long)",
    "List<Int>",
    "Failure",
    "This",
    "Nothing?",
    "Map<Node, Int>",
    "List<8>",
    "Int??",
];

/// A condition that says something about a value.
fn random_condition(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let name = UNSURE[random(UNSURE.len())];
    let part = |random: &mut _| random_condition(depth - 1, random);
    match random(if depth == 0 { 5 } else { 11 }) {
        0 | 1 => format!("{name} != None"),
        2 => format!("{name} == None"),
        3 => format!("None {} {name}", ["==", "!="][random(2)]),
        4 => format!("{name} is {}", WRITTEN[random(WRITTEN.len())]),
        5 | 6 => format!("({} && {})", part(random), part(random)),
        7 | 8 => format!("({} || {})", part(random), part(random)),
        9 => format!("!({})", part(random)),
        _ => random_expr(depth - 1, random),
    }
}

/// An expression that can be read, but that is often wrong.
fn random_expr(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    if depth == 0 || random(4) == 0 {
        return VALUES[random(VALUES.len())].to_owned();
    }
    let part = |random: &mut _| random_expr(depth - 1, random);
    match random(61) {
        56.. => random_match(depth, random),
        26..29 => {
            let safe = ["", "", "?"][random(3)];
            format!("{}{safe}.{}", part(random), MEMBERS[random(MEMBERS.len())])
        }
        29..37 => {
            let object = match random(2) {
                0 => part(random),
                _ => VALUES[random(23)].to_owned(),
            };
            let safe = ["", "", "", "?"][random(4)];
            let name = MEMBERS[random(MEMBERS.len())];
            format!("{object}{safe}.{name}{}", random_args(depth, random))
        }
        37..43 => {
            let name = CALLED[random(CALLED.len())];
            format!("{name}{}", random_args(depth, random))
        }
        43..48 => {
            let types = OWNERS[random(OWNERS.len())];
            let name = match types {
                // Another name is an error of names.
                "Tree" => ["Leaf", "One", "Two"][random(3)],
                _ => STATICS[random(STATICS.len())],
            };
            format!("{types}.{name}{}", random_args(depth, random))
        }
        48..56 => random_lambda(depth, random),
        0..8 => {
            let (left, right) = (part(random), part(random));
            format!("({left} {} {right})", OPERATORS[random(OPERATORS.len())])
        }
        8 => format!("({} != None && {})", part(random), part(random)),
        9 => format!("({} == None || {})", part(random), part(random)),
        10 => format!("(!{})", part(random)),
        11 => format!("(-{})", part(random)),
        12 => format!("(~{})", part(random)),
        13 => format!("(shared {})", part(random)),
        14 => format!("weak({})", part(random)),
        15 => format!("({}, {})", part(random), part(random)),
        16 => format!("({} is {})", part(random), WRITTEN[random(WRITTEN.len())]),
        17 => format!("({} as {})", part(random), WRITTEN[random(WRITTEN.len())]),
        18 => format!("{}.{}", ["p", "o", "(1, 2)"][random(3)], random(3)),
        19 => format!("\"${{{}}}\"", part(random)),
        20 => format!("({} ?: return {})", part(random), part(random)),
        21..24 => {
            let (condition, value, other) = (part(random), part(random), part(random));
            let condition = match random(2) {
                0 => condition,
                _ => random_condition(1, random),
            };
            format!("if ({condition}) {{ {value} }} else {{ {other} }}")
        }
        24 => format!(
            "if ({}) {{ return; }} else {{ {} }}",
            part(random),
            part(random)
        ),
        _ => format!(
            "{{ {} {} }}",
            random_code(1, depth - 1, false, random),
            part(random)
        ),
    }
}

/// The random programs above have errors of types, so their calls to `throw` are never read. This one
/// has no such error: each expression is an `Int`.
fn random_throws(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut out = "open class E1 : Error { override fun message(): String { return \"\"; } }
        class E2 : E1;
        class E3 : Error { override fun message(): String { return \"\"; } }
        class N { x: Int; N(x: Int) { this.x = x; } fun n(): N throws E3 { throw E3(); } }
        fun run<T, E: Error>(f: () -> T throws E): T throws E { return try f(); }
        fun only(f: () -> Int throws E1): Int { return 1; }
        fun never(f: () -> Int): Int { return 1; }
        fun a(): Int throws E1 { throw E1(); }
        fun b(): Int throws E2 { throw E2(); }
        fun c(): Int throws Error { throw E3(); }
        fun d(): Int { return 1; }
        async fun p(): Int throws E3 { throw E3(); }
        async fun q(): Int { return 1; }
        "
    .to_owned();
    for i in 0..5 {
        let start = ["fun", "fun", "async fun"][random(3)];
        let throws = ["", "", " throws E1", " throws E3", " throws Error"][random(5)];
        let code = throwing_code(3, 2, random);
        let last = throwing(2, random);
        writeln!(
            out,
            "{start} f{i}(k: Bool, n: N): Int{throws} {{ {code} return {last}; }}"
        )
        .unwrap();
    }
    let (default, field) = (throwing(1, random), throwing(1, random));
    let (init, constant) = (throwing_code(2, 1, random), throwing(1, random));
    writeln!(
        out,
        "class Z {{ k: Bool; n: N; x: Int; y: Int = {}; Z(k: Bool, n: N, x: Int = {}) {{ this.k = k; this.n = n; this.x = x; {init} }} }}
        C1: Int = {}; test \"t\" {{ {} }} fun main(): Unit {{ {} }}",
        without_params(&default),
        without_params(&field),
        without_params(&constant),
        without_params(&throwing_code(2, 1, random)),
        without_params(&throwing_code(2, 1, random)),
    )
    .unwrap();
    out
}

/// A program without errors of types, whose values move on many paths.
fn random_moves(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut count = 0;
    let mut code = |start: &[&str], in_loop: bool, random: &mut _| {
        let mut texts = start.iter().map(|t| (*t).to_owned()).collect();
        moving(3, 5, &mut texts, in_loop, &mut count, random)
    };
    let of_f = ["t", "t", "lent", "other", "user.name", "user.mail"];
    let of_c = ["item", "item", "this.last", "t"];
    let mut out = format!("{}{}", common::TYPES, body(&code(&of_f, false, random)));
    let params = "(move t: Text, move user: User, move list: List<Text>, b: Bool, move o: Text?)";
    for (i, receiver) in ["", "mut ", "move "].iter().enumerate() {
        let texts = match *receiver {
            "" => ["this.item", "this.item", "user.name", "t"],
            _ => of_c,
        };
        let code = code(&texts, false, random);
        let class = ["", " : Droppable"][random(2)];
        let drop = ["", "override mut fun drop(): Unit { }"][usize::from(!class.is_empty())];
        write!(
            out,
            "\nclass C{i}{class} {{ mut item: Text = make(); mut last: Text = make(); {drop}
            {receiver}fun m{params}: Unit throws Failure {{ {code} }} }}"
        )
        .unwrap();
    }
    let yielded = value(&["t".to_owned(), "x".to_owned()], random);
    let kind = ["", "view "][random(2)];
    let given = value(&["t".to_owned(), "x".to_owned()], random);
    write!(
        out,
        "\nfun each(t: Text, move x: Text, b: Bool, o: Text?): yields {kind}Text {{ yield {yielded}; yield {given}; }}
        class D {{ t: Text; b: Bool; o: Text?; mut item: Text = {}; D(t: Text, b: Bool, o: Text?) {{ this.t = t; this.b = b; this.o = o; {} }} }}",
        value(&["t".to_owned()], random),
        "send(move item); item = make();".repeat(random(2)) + ["", "send(move item);"][random(2)],
    )
    .unwrap();
    out
}

/// A value of the type `Text`.
fn value(texts: &[String], random: &mut impl FnMut(usize) -> usize) -> String {
    let text = &texts[random(texts.len())];
    let other = &texts[random(texts.len())];
    match random(9) {
        0 => "make()".to_owned(),
        1 => format!("{text}.clone()"),
        2 => format!("(if (b) {{ {text} }} else {{ {other} }})"),
        3 => format!("(o ?: {text})"),
        4 => format!("(match (b) {{ true -> {text}, false -> make() }})"),
        _ => text.clone(),
    }
}

/// Statements that move the values of `texts`.
fn moving(
    depth: usize,
    length: usize,
    texts: &mut Vec<String>,
    in_loop: bool,
    count: &mut usize,
    random: &mut impl FnMut(usize) -> usize,
) -> String {
    let mut out = String::new();
    let known = texts.len();
    for _ in 0..=random(length) {
        let text = texts[random(texts.len())].clone();
        let other = texts[random(texts.len())].clone();
        let given = value(texts, random);
        let can_change = |text: &&String| {
            text.starts_with('m') || ["other", "item", "this.last"].contains(&text.as_str())
        };
        let changed = texts.iter().filter(can_change).nth(random(3)).cloned();
        *count += 1;
        let new = format!("v{count}");
        let kind = random(if depth == 0 { 16 } else { 30 });
        let mut inside = |name: Option<&str>, in_loop: bool, random: &mut _| {
            let size = texts.len();
            texts.extend(name.map(str::to_owned));
            let code = moving(depth - 1, 3, texts, in_loop, count, random);
            texts.truncate(size);
            code
        };
        let statement = match kind {
            0 | 1 => format!("send(move {text});"),
            2 => format!("send({given});"),
            3 => format!("read({text});"),
            4 => format!("two({text}, move {other});"),
            5..=7 => match (changed, kind) {
                (None, _) => "sendUser(move user);".to_owned(),
                (Some(changed), 5) => format!("change(mut {changed});"),
                (Some(changed), _) => format!("{changed} = {given};"),
            },
            8 => format!("try riskySend(move {text});"),
            9 => format!("Mouth().swallow(move {text});"),
            10 => format!("if (b && takes(move {text})) {{ read({other}); }}"),
            11 => format!("maybeBox()?.swallow(move {text});"),
            12 => format!("{new}: (Text, Text) = ({text}, {other}); send(move {new}.0);"),
            13 => {
                let (start, new) = match random(2) {
                    0 => ("", new),
                    _ => ("mut ", format!("m{count}")),
                };
                let code = format!("{start}{new}: Text = {given};");
                texts.push(new);
                code
            }
            14 => {
                let code = format!("{new}: view Text = {text};");
                texts.push(new);
                code
            }
            15 => match (in_loop, random(3)) {
                (true, 0) => "if (b) { break; }".to_owned(),
                (true, 1) => "if (b) { continue; }".to_owned(),
                (_, 2) => "if (b) { throw Failure(); }".to_owned(),
                _ => "if (b) { return; }".to_owned(),
            },
            16 | 17 => format!(
                "if (b) {{ {} }} else {{ {} }}",
                inside(None, in_loop, random),
                inside(None, in_loop, random)
            ),
            18 => format!("while (b) {{ {} }}", inside(None, true, random)),
            19 => format!("while (true) {{ {} break; }}", inside(None, true, random)),
            20 => format!(
                "for ({new}: Text in list) {{ {} }}",
                inside(Some(&new), true, random)
            ),
            21 => format!(
                "for (move {new}: Text in list) {{ {} }}",
                inside(Some(&new), true, random)
            ),
            22 | 23 => {
                let end = [" ", " finally "][random(2)];
                let end = match end {
                    " " => String::new(),
                    _ => format!("finally {{ {} }}", inside(None, in_loop, random)),
                };
                format!(
                    "try {{ {} try risky(); {} }} catch (_e: Failure) {{ {} }} {end}",
                    inside(None, in_loop, random),
                    inside(None, in_loop, random),
                    inside(None, in_loop, random)
                )
            }
            24 => format!(
                "try {{ {} }} finally {{ {} }}",
                inside(None, in_loop, random),
                inside(None, in_loop, random)
            ),
            25 => {
                let word = ["", "move "][random(2)];
                format!(
                    "match ({word}o) {{ Some({new}) -> {{ {} }}, None -> {{ {} }} }}",
                    inside(Some(&new), in_loop, random),
                    inside(None, in_loop, random)
                )
            }
            26 => format!(
                "match (Shape.Pair({text}, make())) {{
                    Shape.Named({new}) | Shape.Pair({new}, _) if takes({new}.clone()) -> {{ {} }},
                    Shape.Pair(_, {new}) -> {{ {} }}, _ -> {{ }} }}",
                inside(Some(&new), in_loop, random),
                inside(Some(&new), in_loop, random)
            ),
            27 => format!("run(() -> {{ read({text}); send({given}); }});"),
            28 => format!("keep(() -> {{ read({text}); }});"),
            _ => format!("keep(move () -> {{ read({text}); read({other}); }});"),
        };
        out.push_str(&statement);
        out.push(' ');
    }
    texts.truncate(known);
    out
}

/// A program without errors of types, whose values change and are used at the same time.
fn random_changes(random: &mut impl FnMut(usize) -> usize) -> String {
    let code = (0..12).map(|_| changing(2, random)).collect::<String>();
    let body = changes::body(&code);
    format!("{}{}{body}", common::TYPES, changes::PARTS)
}

/// A value of the type `Text`, that can change or not.
fn changed_text(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    const PLACES: [&str; 20] = [
        "h.item",
        "h.item",
        "h.item",
        "h.inner.item",
        "h.fixed",
        "h.box.item",
        "h.duo.0",
        "h.other.0",
        "hr.item",
        "hs.item",
        "node.mail",
        "us.mail",
        "user.name",
        "t",
        "lent",
        "other",
        "other",
        "h.look()",
        "h.edit()",
        "make()",
    ];
    if depth == 0 || random(2) == 0 {
        return PLACES[random(PLACES.len())].to_owned();
    }
    let mut text = || changed_text(depth - 1, random);
    let (a, b) = (text(), text());
    match random(8) {
        0 => format!("first({a}, {b})"),
        1 => format!("firstMut(mut {a}, {b})"),
        2 => format!("(if (b) {{ {a} }} else {{ {b} }})"),
        3 => format!("(h.maybe ?: {a})"),
        4 => format!("(match (b) {{ true -> {a}, false -> {{ {b} }} }})"),
        5 => format!("h.list.get({})", changed_number(depth - 1, random)),
        6 => format!("h.list.getMut({})", changed_number(depth - 1, random)),
        _ => format!("{a}.clone()"),
    }
}

/// A value of the type `Int`, with calls that change something.
fn changed_number(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let kind = random(if depth == 0 { 5 } else { 10 });
    match kind {
        0 => "1".to_owned(),
        1 => "h.n".to_owned(),
        2 => "hr.n".to_owned(),
        3 => "h.size()".to_owned(),
        4 => "h.nums.get(0)".to_owned(),
        5 | 6 => format!("h.add({})", changed_number(depth - 1, random)),
        7 => format!("num({})", changed_text(depth - 1, random)),
        8 => format!("bump(mut {})", changed_text(depth - 1, random)),
        _ => {
            let left = changed_number(depth - 1, random);
            format!("({left} + {})", changed_number(depth - 1, random))
        }
    }
}

/// A statement that changes values.
fn changing(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let marker = ["mut ", "mut ", "mut ", ""][random(4)];
    let (a, b) = (changed_text(2, random), changed_text(2, random));
    let number = changed_number(2, random);
    let kind = random(if depth == 0 { 11 } else { 18 });
    let mut inside = || changing(depth - 1, random) + &changing(depth - 1, random);
    match kind {
        0 => format!("change({marker}{a}); "),
        1 | 2 => format!("set({marker}{a}, {b}); "),
        3 => format!("pair(mut {a}, {marker}{b}); "),
        4 => format!("three({a}, {number}, {b}); "),
        5 => format!("h.addText({a}); "),
        6 => format!("h.n += {number}; h.n = {number}; "),
        7 => format!("h.nums.set({number}, {number}); "),
        8 => format!("if (b) {{ v: view Text = {a}; read(v); }} "),
        9 => format!("if (b) {{ v: mut view Text = {a}; change(mut v); }} "),
        10 => format!("read({marker}{a}); "),
        11 => format!("run(() -> {{ {} }}); ", inside()),
        12 => format!("h.loop(() -> {{ {} }}); ", inside()),
        13 => format!("if (b) {{ {} }} else {{ {} }} ", inside(), inside()),
        14 => format!(
            "for (x: Text in h.list) {{ change({marker}x); {} }} ",
            inside()
        ),
        15 => format!(
            "for (mut x: Text in h.list) {{ change(mut x); {} }} ",
            inside()
        ),
        _ => {
            let part = ["i", "0", "i + 1"][random(3)];
            let other = ["h.nums.get(i)", "h.nums.get(0)", "h.nums.size()", "h.n"][random(4)];
            let more = [
                "",
                "change(mut other); ",
                "h.add(i); ",
                "read(h.list.get(i)); ",
            ];
            let more = more[random(4)];
            format!("parallel for (i: Int in 0..3) {{ h.nums.set({part}, {other}); {more}}} ")
        }
    }
}

/// A program without errors of types, which uses cells and locks while their content is lent.
fn random_cells(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut code = String::new();
    // What each function does decides what the others can do.
    for name in ["g0", "g1", "g2", "g3"] {
        let value = number_of_cells(2, random);
        code += &format!("fun {name}(p: shared Pool, q: shared Pool, m: Int, b: Bool): Int {{ ");
        for _ in 0..random(3) {
            code += &using_cells(1, random);
        }
        code += &format!("return {value}; }} ");
    }
    code += "fun f(p: shared Pool, q: shared Pool, m: Int, b: Bool): Unit { ";
    for _ in 0..8 {
        code += &using_cells(2, random);
    }
    format!("{}{}{code}}}", cells::PARTS, cells::DROPS)
}

/// A value of the type `Int`, that can come from a cell.
fn number_of_cells(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    const PLACES: [&str; 20] = [
        "m",
        "m",
        "p.size()",
        "q.far()",
        "p.edit()",
        "p.locked()",
        "p.count.get()",
        "p.count.getMut()",
        "p.ints.getMut().size()",
        "p.ints.get().size()",
        "p.lock.getMut().size()",
        "p.other.get()",
        "p.other.getMut()",
        "visit(p)",
        "make(p).number()",
        "leave(make(q))",
        "g0(p, q, m, b)",
        "g1(q, p, m, b)",
        "g2(p, q, m, b)",
        "g3(p, q, m, b)",
    ];
    if depth == 0 || random(3) == 0 {
        return PLACES[random(PLACES.len())].to_owned();
    }
    let a = number_of_cells(depth - 1, random);
    let b = number_of_cells(depth - 1, random);
    match random(9) {
        0 => format!("both({a}, {b})"),
        1 => format!("({a} + {b})"),
        2 => format!("(if (b) {{ {a} }} else {{ {b} }})"),
        3 => format!("(match ({a}) {{ 1 -> {b}, _ -> m }})"),
        4 => format!("apply(() -> {a})"),
        5 => format!("p.ints.getMut().get({a})"),
        6 => format!("p.names.getMut().getOrPut(\"a\", () -> {a})"),
        7 => format!("(p.maybe.getMut() ?: {a})"),
        _ => format!("Hall(Some(Guest({a}, p))).count()"),
    }
}

/// A statement that uses cells or locks.
fn using_cells(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let value = number_of_cells(2, random);
    if depth == 0 || random(3) == 0 {
        return match random(9) {
            0 => format!("p.ints.getMut().add({value}); "),
            1 => format!("p.count.set({value}); "),
            2 => format!("p.lock.getMut().add({value}); "),
            3 => format!("p.other.set({value}); "),
            4 => format!("println(\"${{{value}}} ${{p.lock.getMut()}}\"); "),
            5 => format!("p.lock.getMutWhen((l: List<Int>) -> l.size() > {value}).add(1); "),
            6 => format!("both({value}, 1); "),
            7 => "make(p); ".to_owned(),
            _ => format!("p.maybe.set(Some({value})); "),
        };
    }
    let first = using_cells(depth - 1, random);
    let body = first + &using_cells(depth - 1, random);
    match random(8) {
        0 => format!("for (x{depth}: Int in p.ints.getMut()) {{ {body}}} "),
        1 => format!("for (x{depth}: Int in p.lock.getMut()) {{ {body}}} "),
        2 => format!("for (x{depth}: Int in counted(p)) {{ {body}}} "),
        3 => format!("match (p.names.getMut()) {{ x{depth} -> {{ {body}}} }} "),
        4 => format!("if ({value} == 1) {{ {body}}} "),
        5 => format!("while ({value} == 1) {{ {body}}} "),
        6 => format!("for (x{depth}: Int in 0..{value}) {{ {body}}} "),
        _ => format!("if (b) {{ y: Guest = make(p); {body}}} "),
    }
}

/// A program without errors of types, whose views can last too long.
fn random_views(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut code = String::from(
        "mut v0: view Text = lent; mut v1: view Text = h.item; mut v2: mut view Text = other; \
         mut code: () -> Unit = () -> read(lent); ",
    );
    let mut names = 0;
    for _ in 0..8 {
        code += &viewing(2, false, &mut names, random);
    }
    let body = changes::body(&code);
    format!("{}{}{body}", common::TYPES, changes::PARTS)
}

/// A value of the type `Text`, that a view can read.
fn viewed_text(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    const PLACES: [&str; 16] = [
        "h.item",
        "h.item",
        "h.inner.item",
        "h.look()",
        "h.edit()",
        "h.list.get(0)",
        "hr.look()",
        "node.name",
        "other",
        "other",
        "lent",
        "v0",
        "v1",
        "v2",
        "make()",
        "hold().item",
    ];
    if depth == 0 || random(3) > 0 {
        return PLACES[random(PLACES.len())].to_owned();
    }
    let a = viewed_text(depth - 1, random);
    let b = viewed_text(depth - 1, random);
    match random(6) {
        0 => format!("first({a}, {b})"),
        1 => format!("(if (b) {{ {a} }} else {{ {b} }})"),
        2 => format!("(if (b) {{ x: Text = make(); first(x, {a}) }} else {{ {b} }})"),
        3 => format!("(h.maybe ?: {a})"),
        4 => format!("(match (h.maybe) {{ Some(x) -> x, None -> {{ {a} }} }})"),
        _ => format!("(match (Some(make())) {{ Some(x) -> x, None -> {a} }})"),
    }
}

/// A statement that keeps, reads or breaks views. `names` counts the variables that are declared.
fn viewing(
    depth: usize,
    is_in_loop: bool,
    names: &mut usize,
    random: &mut impl FnMut(usize) -> usize,
) -> String {
    let text = viewed_text(2, random);
    let view = ["v0", "v0", "v1", "v2"][random(4)];
    let kind = random(if depth == 0 { 14 } else { 25 });
    *names += 1;
    let new = format!("x{names}");
    let mut inside = |is_in_loop: bool| {
        let first = viewing(depth - 1, is_in_loop, names, random);
        first + &viewing(depth - 1, is_in_loop, names, random)
    };
    match kind {
        0..=2 => format!("{view} = {text}; "),
        3 | 4 => format!("read({view}); "),
        5 => "h.item = make(); ".to_owned(),
        6 => "h.add(1); ".to_owned(),
        7 => "other = make(); ".to_owned(),
        8 => "h.list.clear(); h.maybe = None; ".to_owned(),
        9 => format!("{new}: Text = make(); {view} = {new}; "),
        10 => format!("code = () -> read({text}); "),
        11 => "code(); ".to_owned(),
        12 if is_in_loop => "if (b) { break; } ".to_owned(),
        13 if is_in_loop => "if (b) { continue; } ".to_owned(),
        12 => "try risky(); ".to_owned(),
        13 => "if (b) { return; } ".to_owned(),
        14 | 15 => format!(
            "if (b) {{ {} }} else {{ {} }} ",
            inside(is_in_loop),
            inside(is_in_loop)
        ),
        16 => format!("while (b) {{ {} }} ", inside(true)),
        17 => format!(
            "for ({new}: Text in h.list) {{ v0 = {new}; {} }} ",
            inside(true)
        ),
        18 => format!(
            "for (mut {new}: Text in h.texts()) {{ v1 = {new}; {} }} ",
            inside(true)
        ),
        19 => format!(
            "for (move {new}: Text in h.list.clone()) {{ v0 = {new}; {} }} ",
            inside(true)
        ),
        20 => format!(
            "match (h.some()) {{ Some({new}) -> {{ v0 = {new}; {} }}, None -> {{ {} }} }} ",
            inside(is_in_loop),
            inside(is_in_loop)
        ),
        21 => format!(
            "try {{ {} try risky(); {} }} catch (_e: Failure) {{ {} }} ",
            inside(is_in_loop),
            inside(is_in_loop),
            inside(is_in_loop)
        ),
        22 => format!(
            "try {{ {} }} finally {{ {} }} ",
            inside(is_in_loop),
            inside(false)
        ),
        23 => {
            // `run` does not throw.
            let code = inside(false);
            let code = if code.contains("try") {
                "read(v0);"
            } else {
                &code
            };
            format!("run(() -> {{ {code} }}); ")
        }
        _ => format!(
            "{{ {new}: view Text = {text}; {} read({new}); }}; ",
            inside(is_in_loop)
        ),
    }
}

/// The same code, where there is no `k` and no `n`.
fn without_params(code: &str) -> String {
    code.replace("(k)", "(true)").replace("n.n()", "N(1).n()")
}

fn throwing(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let word = ["", "try ", "try ", "try  "][random(4)];
    let name = ["a", "b", "c", "d"][random(4)];
    if depth == 0 {
        return match random(7) {
            0 => "1".to_owned(),
            1 => format!("({word}await p())"),
            2 => format!("({word}await q())"),
            3 => format!("{}()", ["p", "q"][random(2)]),
            _ => format!("({word}{name}())"),
        };
    }
    let inside = throwing(depth - 1, random);
    let called = ["run", "run", "only", "never"][random(4)];
    match random(18) {
        0 => format!("({inside} + {})", throwing(depth - 1, random)),
        1 => format!(
            "(if (k) {{ {inside} }} else {{ {} }})",
            throwing(depth - 1, random)
        ),
        2 => format!("(match ({inside}) {{ 1 -> {name}(), _ -> throw E3() }})"),
        3 | 4 => format!("({word}{called}(() -> {inside}))"),
        5 => format!(
            "({word}{called}(() -> {{ {} return {inside}; }}))",
            throwing_code(1, depth - 1, random)
        ),
        6 => format!("({word}await spawn(() -> {inside}))"),
        7 => format!("({word}await spawn(() -> {word}{name}()))"),
        8 => format!("({word}spawn(() -> {name}()).join())"),
        9 => format!("({word}spawn(() -> p()).join())"),
        10 => format!("({word}n.n().x)"),
        11 => format!("({word}{name}().abs())"),
        12 => format!("({word}n.n().n().x)"),
        13 => format!("(-{word}{inside})"),
        14 => format!("({word}{inside})"),
        15 => format!("({inside}, {word}{name}()).1"),
        _ => throwing(0, random),
    }
}

fn throwing_code(count: usize, depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let mut out = String::new();
    for _ in 0..count {
        let value = throwing(depth.min(1), random);
        let number = random(1_000_000);
        if depth == 0 || random(2) == 0 {
            match random(6) {
                0 => write!(out, "if (k) {{ throw E{}(); }} ", 1 + random(3)).unwrap(),
                _ => write!(out, "x{number}: Int = {value}; ").unwrap(),
            }
            continue;
        }
        let body = throwing_code(2, depth - 1, random);
        match random(6) {
            0 => write!(out, "while ({value} == 1) {{ {body} }} ").unwrap(),
            1 => write!(out, "for (i{number}: Int in 0..{value}) {{ {body} }} ").unwrap(),
            _ => {
                write!(out, "try {{ {body} }} ").unwrap();
                for _ in 0..=random(3) {
                    let error = ["E1", "E2", "E3", "Error"][random(4)];
                    let code = throwing_code(random(2), depth - 1, random);
                    write!(out, "catch (e: {error}) {{ {code} }} ").unwrap();
                }
                if random(3) == 0 {
                    let code = throwing_code(1, depth - 1, random);
                    write!(out, "finally {{ {code} }} ").unwrap();
                }
            }
        }
    }
    out
}

/// In parentheses, so that an operator can come after it.
fn random_match(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let subject = match random(3) {
        0 => random_expr(depth - 1, random),
        _ => VALUES[random(24)].to_owned(),
    };
    let mut arms = Vec::new();
    for _ in 0..=random(4) {
        let pattern = random_pattern(2, &mut 0, random);
        let guard = match random(4) {
            0 => format!(" if ({})", random_condition(1, random)),
            _ => String::new(),
        };
        let body = match random(6) {
            0 => format!("{{ {} }}", random_code(2, depth - 1, false, random)),
            1 => "return".to_owned(),
            2 if pattern.contains("e1") && !pattern.contains(" | ") => "e1".to_owned(),
            _ => random_expr(depth - 1, random),
        };
        arms.push(format!("{pattern}{guard} -> {body}"));
    }
    if random(2) == 0 {
        arms.push("_ -> 1".to_owned());
    }
    format!("(match ({subject}) {{ {} }})", arms.join(", "))
}

/// `names` is the number of names already declared by the pattern.
fn random_pattern(
    depth: usize,
    names: &mut usize,
    random: &mut impl FnMut(usize) -> usize,
) -> String {
    let simple = [
        "_",
        "1",
        "-1",
        "300",
        "1..=3",
        "true",
        "false",
        "\"a\"",
        "'a'",
        "1.5",
        "None",
        "Tree.Leaf",
    ];
    let kind = random(if depth == 0 { 7 } else { 14 });
    let mut parts = |count: usize, random: &mut _| {
        let parts = (0..count).map(|_| random_pattern(depth - 1, names, random));
        parts.collect::<Vec<_>>().join(", ")
    };
    match kind {
        0..5 => simple[random(simple.len())].to_owned(),
        7 | 8 => format!("Some({})", parts(1, random)),
        9 | 10 => format!("({})", parts(2, random)),
        11 => format!("Tree.One({})", parts(1, random)),
        12 => match random(3) {
            0 => format!("Point({})", parts(2, random)),
            1 => format!("Tree.Two(b = _, a = {})", parts(1, random)),
            _ => format!("Tree.Two({})", parts(2, random)),
        },
        // Without a name: each side would need the same ones.
        13 => {
            let mut side = || simple[random(simple.len())];
            format!("{} | {}", side(), side())
        }
        _ => {
            *names += 1;
            format!("e{names}")
        }
    }
}

/// A lambda, in parentheses because it goes as far as it can.
fn random_lambda(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let mut params = Vec::new();
    for name in ["a", "x1"].iter().take([0, 0, 1, 1, 1, 2][random(6)]) {
        let mode = ["", "", "", "mut ", "move "][random(5)];
        params.push(format!("{mode}{name}: {}", WRITTEN[random(WRITTEN.len())]));
    }
    let value = match params.is_empty() || random(2) == 0 {
        true => random_expr(depth - 1, random),
        false => "a".to_owned(),
    };
    let body = match random(4) {
        0 => {
            let code = random_code(2, depth - 1, false, random);
            format!("{{ {code} return {value}; }}")
        }
        1 => format!("{{ {} }}", random_code(2, depth - 1, false, random)),
        _ => value,
    };
    format!("(({}) -> {body})", params.join(", "))
}

/// The arguments of a call, sometimes with type arguments.
fn random_args(depth: usize, random: &mut impl FnMut(usize) -> usize) -> String {
    let count = [0, 0, 1, 1, 1, 1, 2, 2, 3][random(9)];
    let mut args = Vec::new();
    for _ in 0..count {
        let name = match random(8) {
            0 => ["a = ", "b = ", "value = ", "other = ", "name = "][random(5)],
            _ => "",
        };
        let mode = ["", "", "mut ", "move "][random(4)];
        let value = match random(3) {
            0 => random_expr(depth - 1, random),
            _ => VALUES[random(VALUES.len())].to_owned(),
        };
        args.push(format!("{name}{mode}{value}"));
    }
    let types = match random(12) {
        0 => format!("<{}>", WRITTEN[random(WRITTEN.len())]),
        1 => format!("<{0}, {0}>", WRITTEN[random(WRITTEN.len())]),
        _ => String::new(),
    };
    format!("{types}({})", args.join(", "))
}

fn random_code(
    count: usize,
    depth: usize,
    in_loop: bool,
    random: &mut impl FnMut(usize) -> usize,
) -> String {
    let mut out = String::new();
    for _ in 0..count {
        let value = random_expr(random(3), random);
        let condition = match random(3) {
            0 => value.clone(),
            _ => random_condition(random(3), random),
        };
        let name = match random(2) {
            0 => VALUES[random(24)],
            _ => UNSURE[random(UNSURE.len())],
        };
        let ty = WRITTEN[random(WRITTEN.len())];
        let number = random(1_000_000);
        if random(3) == 0 {
            // Shows what is known here.
            writeln!(out, "n{number}: Unit = (c, t, o, y, u, z, C2, s2, s3, h);").unwrap();
        }
        let kinds = if depth == 0 { 9 } else { 17 };
        match random(kinds) {
            0..4 if name != "this" => {
                let op = ["", "", "", "", "+", "-", "<<", "&"][random(8)];
                writeln!(out, "{name} {op}= {value};").unwrap();
            }
            4 => writeln!(out, "l{number}: {ty} = {value};").unwrap(),
            5 => writeln!(out, "return {value};").unwrap(),
            6 if in_loop => out.push_str(["break;", "continue;"][random(2)]),
            7 => writeln!(out, "if ({condition}) {{ return; }}").unwrap(),
            0..9 => writeln!(out, "l{number}: String = \"${{{value}}}\";").unwrap(),
            9..13 => {
                let then = random_code(2, depth - 1, in_loop, random);
                writeln!(out, "if ({condition}) {{ {then} }}").unwrap();
                if random(2) == 0 {
                    let other = random_code(2, depth - 1, in_loop, random);
                    out.truncate(out.trim_end().len());
                    writeln!(out, " else {{ {other} }}").unwrap();
                }
            }
            13 => {
                let condition = ["true", &condition][random(2)];
                let body = random_code(3, depth - 1, true, random);
                writeln!(out, "while ({condition}) {{ {body} }}").unwrap();
            }
            14 | 15 => {
                let body = random_code(3, depth - 1, true, random);
                let mode = ["", "", "mut ", "move "][random(4)];
                let values = ["g", "m", "0..a", "this", &value][random(5)];
                writeln!(out, "for ({mode}e{number}: {ty} in {values}) {{ {body} }}").unwrap();
            }
            _ => {
                let body = random_code(2, depth - 1, in_loop, random);
                let error = ["Failure", "Failure", "Node"][random(3)];
                let handler = random_code(1, depth - 1, in_loop, random);
                writeln!(
                    out,
                    "try {{ {body} }} catch (e{number}: {error}) {{ {handler} }}"
                )
                .unwrap();
                if random(2) == 0 {
                    let last = random_code(1, depth - 1, in_loop, random);
                    out.truncate(out.trim_end().len());
                    writeln!(out, " finally {{ {last} }}").unwrap();
                }
            }
        }
    }
    out
}

/// Functions that are often wrong.
fn random_program(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut out = "interface Shape { } class Failure : Error { }
        fun helper(mut a: Int, b: List<Int>): Int { return 1; }
        C1: Int = 1;
        C2: Int? = 1;
        open class Base<A> : Shape {
    mut q: A?;
    private i: Int;
            open e: Int = 1;

    Base(q: A?, i: Int) {
        this.q = q;
        this.i = i;
    }
}
        "
    .to_owned();
    out.push_str(TO_CALL);
    out.push_str("class Node : Clonable;\n");
    let names = [
        "a: Int",
        "b: Long",
        "mut c: Int?",
        "d: Double",
        "s: String",
        "mut t: String?",
        "k: Bool",
        "mut h: shared Node",
        "w: weak Node",
        "p: (Int, Long)",
        "o: (Int, Int?)?",
        "l: Byte",
        "g: List<Int>",
        "mut m: Map<String, Int>",
        "f: Float",
        "mut x: T",
        "y: T?",
        "mut z: Shape",
        "n: Int",
        "mut u: Int?",
        "v: String",
    ];
    for i in 0..4 {
        let mut methods = String::new();
        for j in 0..3 {
            // The others are those of the fields.
            let params = names.into_iter().filter(|_| random(6) > 0);
            let params: Vec<_> = params.collect();
            let kind = ["fun", "mut fun", "static fun"][random(3)];
            let result = WRITTEN[random(WRITTEN.len())];
            let body = random_code(4, 2, false, random);
            let last = random_expr(1, random);
            let last = [format!("return {last};"), String::new(), last][random(3)].clone();
            let locals = "u: Int; mut n: Int?; v: String;";
            let locals = locals.split_inclusive(';').filter(|_| random(3) > 0);
            let locals: String = locals.collect();
            writeln!(
                methods,
                "{kind} f{j}({}): {result} {{ {locals} {body} {last} }}",
                params.join(", ")
            )
            .unwrap();
        }
        let bound = ["", ": Numeric", ": Comparable"][random(3)];
        let fields = names.join("; ");
        let init = random_code(3, 1, false, random);
        let value = ["1", "C1", "\"a\"", "C1 + 2", "None"][random(5)];
        let open = ["", "open "][random(2)];
        let first = ["super(None, 1);", "super(None, 1);", "super(1);", ""][random(4)];
        let next = random_code(2, 1, false, random);
        let other = ["this(1);", "this(\"a\");", "super(None, j);", ""][random(4)];
        let other =
            ["", &format!("K{i}(j: Int, v: String) {{ {other} {next} }}")][random(2)].to_owned();
        writeln!(
            out,
            "{open}class K{i}<T{bound}> : Base<T> {{ {fields}; mut r: Int??; j: Int; \
             static s2: Int? = 1; static mut s3: Int? = 1; \
             K{i}(j: Int = {value}) {{ {first} this.j = j; {init} }} {other} {methods} }}"
        )
        .unwrap();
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
const FOREIGN: [&str; 50] = [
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
    "final x: Int = 1;",
    "final int x = 1; final y = 2;",
    "switch (n) { 1 -> f(), _ -> {} }",
    "x = switch (y) { _ -> 1 } + 2;",
    "switch (n) { case 1: f(); break; default: { g(); } } x: Int = 1;",
    "switch (n) { case 1: f();",
    "switch (n) { 1 -> f()",
    "if (a instanceof A && b) {}",
    "x = a instanceof A instanceof B is C;",
    "switch(final); final: Int = switch; instanceof = final + 1;",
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

/// The same code with a few other types, and without a few words of the declarations. The names still
/// exist, so the types are read.
fn other_types(source: &str, random: &mut impl FnMut(usize) -> usize) -> String {
    let mut out = String::new();
    let mut end = 0;
    for Spanned { span, .. } in &tokenize(source).tokens {
        out.push_str(&source[end..span.start]);
        end = span.end;
        let text = &source[span.start..span.end];
        if TYPES.contains(&text) && random(8) == 0 {
            out.push_str(TYPES[random(TYPES.len())]);
        } else if !(WORDS.contains(&text) && random(8) == 0) {
            out.push_str(text);
        }
    }
    out + &source[end..]
}

const TYPES: [&str; 14] = [
    "Int",
    "Long",
    "Double",
    "Bool",
    "String",
    "Unit",
    "Pointer",
    "Error",
    "List<Int>",
    "Cell<String>",
    "Clonable",
    "Copy",
    "Hashable",
    "Droppable",
];

const WORDS: [&str; 12] = [
    "override", "open", "view", "mut", "move", "static", "private", "abstract", "data", "async",
    "native", "yields",
];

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
const OTHER_SPELLINGS: [&str; 35] = [
    "fun f(): Bool { return switch (x) { A.B(_) -> true, _ -> false }; }\nfun g(): Bool { return a && switch (x) { A.B -> true, _ -> false }; }",
    "fun f(): Unit { for (mut (a: A, _) in mut b) { } for ((é: A, b: B) in mut c) { } for ((_, b: B) in  move c) { } }",
    "fun f(): Unit { (_: Int, a: Int) = x; for ((a: A, _ : List<Int>) in xs) { } (mut a: Int, b: Int) = c; }",
    "fun f(): Unit { (a, b) = c; }\nfun g(): Unit { for ((a: Int) in b) { } }\nfun h(): Unit { for ((mut a: Int, b: Int) in c) { } }\nfun i(): Unit { (a: Int, ) = c; }\nfun j(): Unit { (a: Int, b: Int); }",
    "fun f(): Unit { for (mut a: A in mut b) { } for (move a: A in  move  /* c */ b) { } for (é: A in mut b) { } for (_: A in move b) { } for (mut a: A in move b) { } for (move a: A in move () -> 1) { } }",
    "class A {}",
    "class A // é\n{ }",
    "class A: B, B // a\n// b\n  {\n}",
    "class A { /* a */ }",
    "class A : Clonable, Copy;",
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
    "fun f(): Unit { a = match (é.b) { A.B(_) | C -> true, _ -> false }; b = !match (a()) { A.B -> false, _ -> true }; }",
    "fun f(): Unit { a = match (a ?: b) { Some(A.B(x, 1)) -> false, _ -> true } == match (a) { None -> true, _ -> false }; }",
    "fun f(): Unit { a = match (a) { Some(_) -> false, _ -> true } && match (a) { A.B /* a */ -> true, _ -> false }; }",
    "fun f(): Unit { match (a) { 1 -> true, _ -> false } match (a) { A.B if c -> true, _ -> false } match (a) { b.A -> true, _ -> true } }",
    "fun f(): Unit { a is A.B(c, (d, E.F(_)) | g) | H; a is None; a is Some(_) && !(b is c.D.E); a is Some(None); }",
    "fun f(): Unit { a is b.C; a is B.C is D; a is A<B>; a is A(); a is A | 1; a is None?; a is }",
];

/// Programs of several files, with an error that needs them.
const PACKAGES: [&[&str]; 18] = [
    &[
        "package a; private fun f(x: Int): Int { return x; } fun g(): Unit { f(1); f(\"a\"); f(true); }",
        "package a; private fun f(x: String): Int { return 1; } fun f(x: Bool): Int { return 1; } fun h(): Unit { f(1); f(\"a\"); f(true); }",
    ],
    &["package a;\nclass User;\nprivate class Key;\nfun f(x: Key): Unit {}", "import a.User;\nimport a.Key;\nimport a.Usr;\nx: User = User();"],
    &["package a;\nclass User;\nprivate class Key;", "package b;\nclass User;", "x: User = User();\ny: Key = 1;", "package c;\n// é\ny: User = 1;", "package c;\nimport a.User;\nz: Usr = b;", "import a.*;\nimport b.*;\nx: User = User;"],
    &["package a.b;\nfun f(): Unit {}", "import a.b;\nimport a.b.*;\nimport a.*;\nimport a.b as c;\nfun main(): Unit { a.b.f(); a; }", "package a.b;\nfun f(): Unit {}\nfun main(): Unit {}\nclass List;"],
    &["class A;", "class A;\nimport java.util.ArrayList;\nimport std.collections.List;\nimport std.Lst;\nimport std.a.*;\nimport x;\n", "package a;\nx: A = A();"],
    &["package a;\nopen class A { x: Int; private y: Int; private z: Int = 1; w: Int = 2; A(x: Int, y: Int) { this.x = x; this.y = y; } private fun g(): Unit {} }", "package a;\nclass B : A { B(q: Int) { super(move q, 1); } fun f(): Unit { x; y; z; w; q; g(); toString(); } }", "class C : a.A(1, 2) { fun f(): Unit { x; y; u; } }\nclass D : a.B(1) { fun f(): Unit { x; q; } }\nclass E : a.X { fun f(): Unit { x; q; } }\nclass F : a.X(move q) { q: Int; F(q: Int) { this.q = q; } fun f(): Unit { q; } }"],
    &["package a;\nenum E { A, B(x: Int); static C: Int = 1; fun f(): Unit { A; B(1); C; } }", "import a.E;\nfun f(e: E): Unit { E.A; E.D; E.C; E.d; match (e) { E.A | E.Z -> 1, A -> 2, B(x) -> x, a.E.B(x) -> x, a.F.B(x) -> 1, a -> 1 }; }"],
    &["fun f(): Unit { print(1); }", "test \"a b\" { f(); }\ntest \"a b\" { }", "package p;\ntest \"a b\" { }\ntest \"c\" { }"],
    &["package a;\ndata class P(x: Int);\ndata class Q(x: Int);", "import a.*;\nfun f(p: P): Unit { match (p) { P(x) -> x, Q(x) -> x, R(x) -> 1 } }"],
    &["package a;\ntype Users = List<User>;\nclass User;", "import a.*;\nimport a.Users as Us;\nclass C : Users { }\nfun f(x: Users<Int>, y: Us): Unit { Users(); match (y) { Users.A(x) -> 1 }; }"],
    &["package a;\nfun f(x: Int): Unit {}", "package a;\nfun f(y: Int): Unit {}\nfun f(y: String): Unit {}\nprivate f: Int = 1;", "package a;\nimport b.f;\nfun f(): Unit {}\nclass f;"],
    &["package a;\nprivate fun f(): Unit {}", "package a;\nfun g(): Unit { f(); h(); }", "package b;\nfun h(): Unit {}\nprivate fun h(x: Int): Unit {}", "package c;\nfun h(): Unit { f(); }"],
    &["", ""],
    &["package a;", "package a;\nimport a.x;\nimport a.*;", "import b.*;\nx: Int = foo;\ny: Foo = foo();"],
    &["import x.y;", "fun f(): Unit { y(); x(); }"],
    &["package a;\nopen class A;\nclass Key;\ninterface Any { fun f(): Unit; }\nfun f(): Unit;\ntype B = Key;\nfun g(x: B): Unit {}\nfun g(x: Key): Unit {}", "package b;\nimport a.*;\nclass Key : A, Key, Any;\nclass B : a.Key;\nfun f(): Unit;\nprivate native fun g(x: Key): a.Key;"],
    &["package a;\nopen class A;\nclass Key;\ninterface Any { fun f(): Unit; }\nfun f(): Unit;", "package b;\nimport a.A;\nclass Key : A, Key, a.Any;\nclass B : a.Key;\nfun f(): Unit;\nprivate native fun g(x: Key): a.Key;"],
    &["class List<T>;\nclass Copy;\nx: List<Int> = 1;", "class A : Copy, std.Copy;\ny: std.List<List<Int>> = 1;\nclass Task<T>;\nz: Task<Int> = 1;"],
];

/// Programs of one file, for what the others do not have.
const NAMES: [&str; 16] = [
    "type A = B; type B = List<(A) -> Int throws C>; type C = Int; type D<T, U: Any> = Map<T, U>; x: D<Int> = D(1); y: A<Int> = 1;",
    "type A = A?; type B = (weak A, shared B, view C); type C = List<Int>; class X : C { }",
    "class A : Any, B; class B : C, Any { } class C: Any; fun f<T: Any, U: B + Any, V: Any + B>(): Unit {}",
    "x: Option<Int> = Option.Some(1); y: Weak<A?> = Option.None; z: Option<(Int) -> Int> = 1; a: Option<weak A> = 1; b: Weak<weak A> = 1; c: Weak<e> = None; class A; class E;",
    "z: std.Option<std.Weak<Option<Int>>> = std.Option.Some(1); fun f(): Unit { match (z) { std.Option.Some(x) -> x, Option.None -> 1 }; }",
    "fun f(): Int throws Nothing { } fun g(): Int\n  throws   Nothing { } f: () -> Int throws Nothing = 1;",
    "fun f(): Unit { break; while (break) { continue; } while (true) { f: () -> Unit = () -> { break; }; g(() -> { while (true) { continue; } }); } () -> continue; }",
    "fun f(x: view Int, y: List<view Int>, z: (view Int) -> view Int): view(x, this, q) Int { a: view(x) Int = x; b: (view Int, Int) = 1; for (i: view Int in y) { } }",
    "class A { fun f(x: Int): view(this, x) Int { } fun g(): view(this) Int; }",
    "fun f(x: (Int?, Int?)): Unit { match (x) { (Some(a), None) | (None, Some(a)) -> a, (Some(a), Some(b)) | (Some(b), _) -> a, ((Some(c) | c, _) | (_, c)) -> c }; }",
    "enum E { A(x: Int, y: Int), B(x: Int); fun f(): Unit { match (this) { E.A(x, y) | E.B(y) | E.B(x) -> x, (E.A(z, _) | E.A(_, z)) | E.B(z) -> z, A(x) -> x, B -> 1 } } }",
    "class Console; fun f(): Unit { console.log(1); Self; string; self; nulll; HashMap(); }",
    "class A : B { mut o: Int; private p: Int; q: Int; A(n: Int, m: Int, o: Int, p: Int) { super(move n, g(move m), move o, move p, () -> move m); this.o = o; this.p = p; this.q = n; } fun f(): Unit { n; m; o; p; } } open class B { x: Int; B(x: Int) { this.x = x; } }",
    "fun f(): Unit { totl = 1; total = 2; x: Int = 1; x.y = 3; y += 1; z: List<This> = 1; super.f(); This.a; }",
    "class A<T, U: B<T>> { fun f<T, V: W>(x: T): Unit where V: X, Q: Int, U: Any { } } interface B<T> : Any, C { fun f(): T { return this; } }",
    "fun main(): Unit { try { a: Int = 1; } catch (e: Error) { a; e; } catch (e: Eror) { e; } finally { e; } for (_: Int in 0..1) { _; } }",
];

/// Declarations, right and wrong, for what the other programs do not have.
const DECLARATIONS: [&str; 44] = [
    "data class P(name: String, n: Int); fun make(): (P, String) { return (P(\"a\", 1), \"b\"); } fun a(xs: List<(String, Int)>): Unit { for ((name: String, age: String) in xs) { age += 1; } for ((name: Nope, _) in xs) { } for ((name: String, age: Int, more: Int) in xs) { more += 1; } for ((name: String, age: Int) in List.of(1, 2)) { } for ((name: String, _) in 3) { } } fun b(): Unit { (p: P, s: Int) = make(); (p2: P, _, _) = make(); (c: Int, c: Int) = (1, 2); (d: Int, _) = 3; (e: Int, _) = (1, List.empty()); (_, _) = make(); d += 1; }",
    "fun a(xs: List<(String, Int)>): String { for ((name: String, _) in xs) { return name; } for ((name: String, _) in xs) { keep(move name); } t: (String, Int) = (\"a\", 1); (b: String, _) = t; println(t.0); (c: String, _) = xs.get(0); (mut d: String, e: Int) = (\"a\", 2); d = \"b\"; return d; } fun g(mut xs: List<(String, Int)>): Unit { for ((name: String, _) in xs) { xs.clear(); println(name); } for (move (name: String, _) in xs) { } for (mut (name: String, n: Int) in xs) { n += 1; name = \"\"; keep(move name); } } fun keep(move s: String): Unit { } fun h(c: Cell<List<(String, Int)>>): Unit { for ((name: String, _) in c.getMut()) { c.getMut().clear(); kept: view String = name; println(kept); } }",
    "class A : Long { A() { super(1 + \"a\"); } } class B : String { B() { super(); } }",
    "data class A(x: Int) : Droppable { mut fun drop(): Unit {} } data class B(a: A); fun f<T: Clonable>(x: List<T>): Unit {} data class C(b: List<B>) : Clonable; class D<T: Clonable>; x: D<A> = 1; y: D<B> = 1;",
    "data class A(x: Atomic<String>, y: Atomic<Int>, z: Atomic<A>, t: Mutex<A>); data class B<T: Primitive>(x: Atomic<T>); x: B<Bool> = 1;",
    "class A<T: Size>; x: A<String> = 1; y: A<8> = 1; z: Array<Int, 99999999999> = 1; a: Array<Int, 18446744073709551615> = 1; b: Array<Int, String> = 1; c: Array<8, 8> = 1; d: List<8> = 1; fun f<N: Size, T>(x: Array<T, N>, y: Array<N, T>, z: N): N {}",
    "class A : Sendable; class B : Primitive; interface C : Sendable { }",
    "interface I { fun a(): Int; async fun b(): Int; fun c(): yields Int; mut fun d(): Unit; fun e(mut x: String, move y: String): Unit; fun f(x: String, y: String): view(x) String; fun g(): view String; mut fun h(): mut view String; fun i(): Int throws IoError; fun j(): String throws Error; fun k(): Error; } class A : I { s: String; A(s: String) { this.s = s; } private override fun a(): Int { } override fun b(): Int { } override fun c(): Int { } override fun d(): Unit { } override fun e(x: String, y: String): Unit { } override fun f(x: String, y: String): view(this, y) String { } override fun g(): String { } override mut fun h(): view String { } override fun i(): Int throws Error { } override fun j(): String throws Int { } override fun k(): IoError { } }",
    "interface I { fun f(x: String, y: String): view(x) String; fun g(x: String): view(x) String; fun h(): yields view String; fun i(): yields Int; fun j(): yields view Int; fun k(x: Int): Int; } class A : I { s: String; A(s: String) { this.s = s; } override fun f(x: String, y: String): view(y) String { } override fun g(x: String): view String { } override fun h(): yields String { } override fun i(): yields view Int { } override fun j(): yields Long { } override fun k(x: Long): Int { } fun k(): Int { } }",
    "interface I { fun f(): yields Int; fun g(): Int; } class A : I { fun f(): Int { } override fun g(): yields Int { } fun h(): yields Int throws IoError { } async fun i(): yields Int { } async fun j(): view String { } static fun k(x: String): view String { } static fun m(x: String): view(x) String? { } }",
    "interface I<T> { fun f(x: T, g: (mut T) -> view T throws IoError): (T, List<T>); } class A : I<Int> { } class B : I<List<String>> { override fun f(x: List<String>): Int { } } interface J<T> : I<T?> { fun g(): Map<T, This>; } class C : J<() -> Int> { } class D : J<() -> (Int) -> Int throws IoError> { } class E : J<Task<Int>>, I<Task<Int, IoError>> { }",
    "x: Cell<Int> = 1; y: Pointer = 1; z: Task<Int> = 1; u: () -> Unit = 1; data class A(x: Cell<Int>, y: A?); v: A = 1; w: List<(Int, A)> = 1; a: Mutex<A> = 1; b: Mutex<shared A> = 1; class B { static x: B = 1; static mut y: Int = 1; static mut z: String = 1; static mut t: shared B = 1; static u: weak B = 1; }",
    "interface I { } data class A(c: Cell<Int>) : I; data class B<T>(x: T) : I; x: List<I> = 1; interface J { } class C : J; data class D<T: Sendable>(x: T) : J; y: J = 1; data class E<T>(x: E<List<T>>?); z: E<Int> = 1; data class F<T: Primitive>(x: T); t: F<Int> = 1; enum G<T> { A(x: T), B(x: Cell<T>) } u: G<Int> = 1; interface K { } data class L<T: Primitive>(x: T) : K; v: K = 1;",
    "fun f<T: Sendable>(x: T): Unit {} fun g<T, U: Sendable>(x: Atomic<T>): Unit { } class A<T: Sendable>; data class B<T, U: Sendable + Clonable>(x: A<T>, y: A<U>, z: A<List<U>>, t: A<() -> Int>, u: A<Pointer>, v: A<shared U>, w: A<Cell<Int>>, a: A<shared Cell<Int>>, b: A<Task<U>>);",
    "type A = Int; type B = A; class C { fun f(x: A): Unit {} fun f(x: Int): Unit {} fun f(x: List<B>): Unit {} fun f(x: List<A>): Unit {} } fun g(x: A): Unit {}\nfun g(x: Int): Unit {}",
    "type V = view String; type F<T> = (T, V) -> V throws T; class A { fun f(x: String): V { } } fun g(x: F<Int>, y: F<IoError>): V? { } type L<K> = Map<K, List<K>>; x: L<Cell<Int>> = 1; type M = L<Cell<Int>>; y: M = 1; type N<T, U> = L<(T, U)>; z: N<L<Int>, () -> Int> = 1; data class B(x: L<B>, y: M?);",
    "data class A(x: B); data class B(x: C); enum C { X(a: A), Y } enum D { X(a: D), Y(x: Int, y: (D, Int)) } enum E { X } data class F(x: E, y: F?, z: List<F>, t: Array<F, 2>, u: Cell<F>, v: shared F); data class G<T>(x: G<List<T>>?, y: G<T>?, z: G<Int>?); data class H(x: H?) : Copy; open class I { x: J; I(x: J) { this.x = x; } } class J : I; data class K(x: L<K>); data class L<T>(x: T);",
    "data class A(x: List<A>, y: Double); data class B(x: () -> Int); data class C(x: Int) { override fun equals(o: C): Bool { } } data class D(x: Int) { override fun hash(): Long { } } data class E(x: B) { override fun clone(): E { } override fun equals(o: E): Bool { } } open data class F(x: Int); class G : F; class H<T: Hashable + Clonable>; a: H<A> = 1; b: H<B> = 1; c: H<C> = 1; d: H<D> = 1; e: H<E> = 1; f: H<F> = 1; g: H<G> = 1; h: H<(Int, String)?> = 1; i: H<List<Int>> = 1; j: H<Map<Int, Int>> = 1; k: H<shared A> = 1; l: H<weak A> = 1; m: H<Set<B>> = 1; n: H<Array<Int, 3>> = 1; data class I(x: Double, y: B) : Hashable, Copy; class J : Hashable { x: Int; J(x: Int) { this.x = x; } override fun equals(o: J): Bool { } fun hash(x: Int): Long { } }",
    "interface I { fun f(): Int { return 1; } fun g(): String; } interface J { fun f(): Int { return 2; } } interface K : J { override fun f(): Int { return 3; } } class A : I, J { } class B : J, K { } abstract class C : I { abstract fun h(): Int; abstract fun i(): Int { } } class D : C { g: String; h: Int; D(g: String, h: Int) { this.g = g; this.h = h; } } class E : C, J { g: view String; private i: Int; E(g: view String, i: Int) { this.g = g; this.i = i; } override fun h(): Int { } } class F { abstract fun f(): Int; fun g(): Int; } interface L { fun toString(): String; fun x(): Cell<Int>; fun y(): view Cell<Int>; } data class M(x: Cell<Int>, y: Cell<Int>) : L;",
    "open class A { open fun f(): Int { } fun g(): Int { } open private fun h(): Int { } static fun i(): Int { } } class B : A { fun f(): Int { } override fun g(): Int { } override fun h(): Int { } override fun i(): Int { } private static fun j(): Int { } override open fun f(x: Int): Int { } static override fun k(): Int { } } class C : A { private fun f(): Int { } } class D : B; open class E<T> : A; class F : E<Int>, E<String>, I<Int>; interface I<T> : I<T> { }",
    "private native fun main(): Unit; native fun rob_a(x: Int): Int { } private native fun e2(move x: String): String; private native async fun b<T>(x: T): yields Int throws IoError; class A { native fun f(): Int; native x: Int = 1; } native class B { } private native fun c(x: A, mut y: String, mut z: Int, mut t: Pointer?, u: view String, v: List<Int>, w: Pointer, mut a: Pointer): view Pointer; private native fun d(): Unit; private native fun e(): String?; private native fun g(): Pointer; ",
    "type F = (String, Pointer?) -> String; private native fun a(f: F, g: F?, mut h: F, i: (mut Int, A, Int) -> A): F; class A; private native fun b(f: () -> Int throws IoError, g: ((Int) -> view Pointer)?, h: () -> Unit, i: () -> Pointer?, j: () -> Pointer, k: () -> Long): (Int) -> Int; type G = ((Pointer) -> A)?; private native fun c(g: G, h: (Int?) -> Int?): Int; private native fun d(x: Int?, y: Char, z: Unit, mut t: Int?, mut u: () -> Int): Char;",
    "open class A : Droppable { override open mut fun drop(): Unit { } } class B : A, Copy; class C : Droppable, Clonable { a: A; C(a: A) { this.a = a; } override mut fun drop(): Unit { } } class D : Droppable, Clonable { override mut fun drop(): Unit { } override fun clone(): D { } } enum E : Droppable { X } open class F; class G : F, Droppable { override mut fun drop(): Unit { } mut fun drop(x: Int): Unit { } }",
    "class A : (Int) -> Int, Int, String, List<Int>, A, Option<Int>, This; class B<T> : T; interface C : D { } interface D : C, B<Int> { } enum E : C, E { X } open class F : Copy; interface G : Copy { } abstract class H : G; class I : F, G;",
    "class A<T: Comparable, U: Iterable<T>>; x: A<Int, List<Int>> = 1; y: A<Int, List<String>> = 1; z: A<Error, Map<Int, Int>> = 1; t: A = 1; u: A<Int> = 1; v: Map<Int> = 1; w: Int<Int> = 1; a: Task<Int> = 1; b: Task<Int, Int> = 1; c: Task = 1; d: Task<Int, IoError, Int> = 1; interface B { fun f(x: This): Unit; } class C<T: B>; class D : B { override fun f(x: D): Unit { } } e: C<D> = 1; f: C<B> = 1; g: C<shared D> = 1; h: C<shared B> = 1; class E<T: Copy>; i: E<Copy> = 1; interface F { mut fun f(): Unit; } class G<T: F>; class H : F { override mut fun f(): Unit { } } j: G<shared H> = 1; k: G<H> = 1; l: G<F> = 1;",
    "class A<T, U> { fun f<V: Clonable>(x: V, y: T): This where T: Clonable, U: V { } fun g(x: T, y: This): Unit { } static fun h(x: This): This { } } fun f<T: Copy, U>(x: T, y: U, z: List<T>, t: (T, U)?, u: Option<U>, v: shared U): Unit { } open class B { fun f(x: This): This { } }",
    "fun f(): Int; fun g(x: Int = 1): Unit throws Int { } class A { x: Int; y: () -> Int throws String; x: Task<Int> = 1; A(x: Int = 1, y: () -> Int throws String) { this.x = x; this.y = y; } }",
    "interface I : J { fun f(): Unit; } interface J : I { fun g(): Unit; } class A<T: I>; class B : J; x: A<shared I> = 1; y: A<I> = 1; z: A<B> = 1; t: A<shared B> = 1;",
    "class A<T: Hashable + Clonable>; class B<T: Equatable>; data class C(f: () -> Int); a: A<(C, Int)> = 1; b: A<(Int, C)> = 1; c: A<C?> = 1; data class D(f: () -> Int, x: Int) { override fun equals(o: D): Bool { } override fun hash(): Long { } override fun clone(): D { } } d: A<D> = 1; data class E(d: D, x: List<E>) { override fun hash(): Long { } } e: A<E> = 1; data class F(c: C) { override fun hash(): Long { } } f: A<F> = 1; g: B<F> = 1; data class G(c: C) { override fun hash(): Long { } override fun equals(o: G): Bool { } } h: A<G> = 1; i: B<G> = 1;",
    "open class A { mut fun f(): Unit { } } class B : A; class C<T: A>; a: C<shared B> = 1; b: C<shared A> = 1; c: C<A> = 1; d: C<B> = 1; e: C<Int> = 1; f: C<(B, B)> = 1; interface I { mut fun f(): Unit; } interface J : I { fun g(): Unit; } class D : J { override mut fun f(): Unit { } override fun g(): Unit { } } class E<T: J>; g: E<shared D> = 1; h: E<shared J> = 1; i: E<D> = 1; j: E<J> = 1; interface K { fun same(o: This): Bool; } interface L : K { } class F<T: L>; k: F<L> = 1; l: F<shared L> = 1; m: F<K> = 1; interface M : Comparable { } class G<T: M, U: Comparable>; n: G<M, M> = 1; open class H : Copy; class N<T: H>; o: N<H> = 1;",
    "interface I { fun f0(): (Int) -> Int; fun f1(): (Long) -> Int; fun f2(): (Int) -> Long; fun f3(): (mut Int) -> Int; fun f4(): (Int, Int) -> Int; fun f5(): (Int) -> Int throws IoError; fun f6(): (Int) -> view Int; fun f7(): () -> This; fun f8(): (This) -> Int; fun f9(): () -> Int throws Int; fun f10(): (This, Int)?; fun f11(): This?; fun f12(): shared This; fun f13(): Error?; fun f14(): IoError?; fun f15(): shared IoError; fun f16(): weak Error; fun f17(): weak IoError; fun f18(): (Error, Int); fun f19(): (IoError, Int); fun f20(): IoError; } class A : I { override fun f0(): (Int) -> Int { } override fun f1(): (Long) -> Int { } override fun f2(): (Int) -> Long { } override fun f3(): (mut Int) -> Int { } override fun f4(): (Int, Int) -> Int { } override fun f5(): (Int) -> Int throws IoError { } override fun f6(): (Int) -> view Int { } override fun f7(): () -> This { } override fun f8(): (This) -> Int { } override fun f9(): () -> Int throws Int { } override fun f10(): (This, Int)? { } override fun f11(): This? { } override fun f12(): shared This { } override fun f13(): Error? { } override fun f14(): IoError? { } override fun f15(): shared IoError { } override fun f16(): weak Error { } override fun f17(): weak IoError { } override fun f18(): (Error, Int) { } override fun f19(): (IoError, Int) { } override fun f20(): IoError { } } class B : I { override fun f0(): (Long) -> Int { } override fun f1(): (Int) -> Long { } override fun f2(): (mut Int) -> Int { } override fun f3(): (Int, Int) -> Int { } override fun f4(): (Int) -> Int throws IoError { } override fun f5(): (Int) -> view Int { } override fun f6(): () -> This { } override fun f7(): (This) -> Int { } override fun f8(): () -> Int throws Int { } override fun f9(): (This, Int)? { } override fun f10(): This? { } override fun f11(): shared This { } override fun f12(): Error? { } override fun f13(): IoError? { } override fun f14(): shared IoError { } override fun f15(): weak Error { } override fun f16(): weak IoError { } override fun f17(): (Error, Int) { } override fun f18(): (IoError, Int) { } override fun f19(): IoError { } override fun f20(): (Int) -> Int { } } class C : I { override fun f0(): IoError { } override fun f1(): (Int) -> Int { } override fun f2(): (Long) -> Int { } override fun f3(): (Int) -> Long { } override fun f4(): (mut Int) -> Int { } override fun f5(): (Int, Int) -> Int { } override fun f6(): (Int) -> Int throws IoError { } override fun f7(): (Int) -> view Int { } override fun f8(): () -> This { } override fun f9(): (This) -> Int { } override fun f10(): () -> Int throws Int { } override fun f11(): (This, Int)? { } override fun f12(): This? { } override fun f13(): shared This { } override fun f14(): Error? { } override fun f15(): IoError? { } override fun f16(): shared IoError { } override fun f17(): weak Error { } override fun f18(): weak IoError { } override fun f19(): (Error, Int) { } override fun f20(): (IoError, Int) { } } class D : I { override fun f0(): (mut Int) -> Int { } override fun f1(): (Int, Int) -> Int { } override fun f2(): (Int) -> Int throws IoError { } override fun f3(): (Int) -> view Int { } override fun f4(): () -> This { } override fun f5(): (This) -> Int { } override fun f6(): () -> Int throws Int { } override fun f7(): (This, Int)? { } override fun f8(): This? { } override fun f9(): shared This { } override fun f10(): Error? { } override fun f11(): IoError? { } override fun f12(): shared IoError { } override fun f13(): weak Error { } override fun f14(): weak IoError { } override fun f15(): (Error, Int) { } override fun f16(): (IoError, Int) { } override fun f17(): IoError { } override fun f18(): (Int) -> Int { } override fun f19(): (Long) -> Int { } override fun f20(): (Int) -> Long { } } class E : I { override fun f0(): (Error, Int) { } override fun f1(): (IoError, Int) { } override fun f2(): IoError { } override fun f3(): (Int) -> Int { } override fun f4(): (Long) -> Int { } override fun f5(): (Int) -> Long { } override fun f6(): (mut Int) -> Int { } override fun f7(): (Int, Int) -> Int { } override fun f8(): (Int) -> Int throws IoError { } override fun f9(): (Int) -> view Int { } override fun f10(): () -> This { } override fun f11(): (This) -> Int { } override fun f12(): () -> Int throws Int { } override fun f13(): (This, Int)? { } override fun f14(): This? { } override fun f15(): shared This { } override fun f16(): Error? { } override fun f17(): IoError? { } override fun f18(): shared IoError { } override fun f19(): weak Error { } override fun f20(): weak IoError { } } ",
    "interface J { fun g(x: (Int) -> Int): Int; fun g(x: (Long) -> Int): Int; fun g(x: (Int) -> Long): Int; fun g(x: (mut Int) -> Int): Int; fun g(x: (Int, Int) -> Int): Int; fun g(x: (Int) -> Int throws IoError): Int; fun g(x: (Int) -> view Int): Int; fun g(x: () -> This): Int; fun g(x: (This) -> Int): Int; fun g(x: () -> Int throws Int): Int; } class A : J { override fun g(x: (Int) -> Int): Int { } override fun g(x: (Int) -> Long): Int { } override fun g(x: (Int, Int) -> Int): Int { } override fun g(x: (Int) -> view Int): Int { } override fun g(x: (This) -> Int): Int { } } class B : J { override fun g(x: (Long) -> Int): Int { } override fun g(x: (mut Int) -> Int): Int { } override fun g(x: (Int) -> Int throws IoError): Int { } override fun g(x: () -> This): Int { } override fun g(x: () -> Int throws Int): Int { } } class C : J { override fun g(x: String): Int { } } class D : J, List<Int>, K { override fun h(x: Int): Int { } } class K;",
    "interface I<T> { fun f(): (T) -> Int; fun g(): (Int) -> T throws T; fun h(): () -> Int throws T; fun i(): (mut T, Int) -> List<T>; fun j(): yields T; fun k(): yields mut view T; fun l(): yields shared T; } class A<U> : I<U> { override fun f(): (U) -> Int { } override fun g(): (Int) -> U throws U { } override fun h(): () -> Int throws U { } override fun i(): (mut U, Int) -> List<U> { } override fun j(): yields view U { } override fun k(): yields U { } override fun l(): yields view shared U { } } class B : I<Int> { override fun j(): yields view Int { } override fun k(): yields mut view Int { } } class C : I<Int> { override fun j(): yields mut view Int { } override fun k(): yields view Int { } override fun l(): yields mut view shared Int { } }",
    "data class A<T>(x: A<() -> T>?, y: A<(T) -> Int>); data class B<T>(x: B<() -> Int throws T>); data class C<T>(x: C<(Int, T) -> Int>); data class D<T>(x: D<T?>); data class E<T>(x: E<(T, Int)>); data class F<T>(x: F<Int>); data class G<T>(x: H<G<T>>); data class H<T>(x: H<List<T>>?, y: T);",
    "private native fun a(x: view Int, y: Option<Int>, z: Weak<A>, t: Option<Pointer>, é: Int): Int; class A; private native fun b(f: () -> view Int, g: () -> view String, h: (Int) -> Int throws IoError): Int; private native fun c(x: view Pointer, y: view (() -> Int)): Option<String>;",
    "data class A<T: Primitive>(x: T, y: Cell<T>); data class B<T: Sendable + Copy>(x: T, y: shared T); data class C<T: Copy>(x: T); data class D<T: Primitive>(x: shared T); class E { static a: A<Int> = 1; static b: B<Int> = 1; static c: C<Int> = 1; static d: D<Int> = 1; static mut e: (Int, String) = 1; static mut f: (Int, Bool)? = 1; static mut g: weak E = 1; fun f<T: Primitive, U>(x: Task<T>, y: Task<U>): Unit { } } class F<T: Sendable>; data class G<T: Primitive, U: Sendable, V>(a: F<T>, b: F<shared T>, c: F<U>, d: F<shared U>, e: F<V>, f: F<shared V>, g: F<(T, V)>);",
    "abstract class A { abstract fun equals(o: A): Bool; abstract fun hash(): Long; } data class B(x: () -> Int) { fun hash(): Long; fun equals(o: B): Bool; fun clone(): B; } class C<T: Hashable>; class D<T: Equatable>; class E<T: Clonable>; a: C<B> = 1; b: D<B> = 1; c: E<B> = 1;",
    "interface A { mut fun x(): Int; } data class B(x: Int) : A; interface C { fun x(): yields Int; } data class D(x: Int) : C; interface E { async fun x(): Int; } data class F(x: Int) : E; interface G { fun x(): (Int, Int); } data class H(x: (Int, Int)) : G; interface I { fun x(): () -> Int; } data class J(x: () -> Int) : I; interface K { fun x(): view (() -> Int); } data class L(x: () -> Int) : K; interface M { fun x(): String; } data class N(x: String) : M; data class O(x: Copy) : P; interface P { fun x(): Copy; } data class Q(x: List<() -> Int>) : R; interface R { fun x(): List<() -> Int>; }",
    "open class A { open fun f(): Int { } fun g(): Int { } } interface B { fun f(): Int { return 1; } fun g(): Int { return 1; } } class C : A, B; class D : B, A; interface E : B { override fun f(): Int { return 1; } } class F : B, E; class G : E, B, H; interface H { fun f(): Int { return 1; } } abstract class I { abstract fun f(): Int; open fun g(): Int; } class J : I; class K : I, B; class L : H, I;",
    "class A : Equatable, Clonable, Hashable { override fun equals(o: Int): Bool { } fun hash(x: Int): Long { } fun clone(x: Int): A { } } class B : Equatable, Clonable, Hashable { x: () -> Int; B(x: () -> Int) { this.x = x; } override fun equals(o: B): Bool { } override fun hash(): Long { } override fun clone(): B { } } class C : Hashable { x: () -> Int; C(x: () -> Int) { this.x = x; } override fun equals(o: C): Bool { } } class D : Hashable { x: Int; D(x: Int) { this.x = x; } override fun equals(o: D): Bool { } } interface E : Hashable { override fun hash(): Long { return 1L; } } data class F(x: () -> Int) : E; class G : E, Clonable { x: Int; G(x: Int) { this.x = x; } override fun equals(o: G): Bool { } } open class H : Hashable { x: Int; H(x: Int) { this.x = x; } override fun hash(): Long { } override fun equals(o: H): Bool { } } data class I(x: () -> Int) : H, Equatable; data class J(x: () -> Int);  data class K(x: J) : Copy; data class L(x: J) : Clonable, Equatable; interface M : Clonable, Equatable { } interface N : Clonable { } data class O(x: Int) : M, N; interface P { fun clone(): Q; fun hash(): Long; } data class Q(x: Int) : P;",
    "class A : (Int, Int) { override fun f(): Int { } } class B : Int { override override fun f(): Int { } } interface C { fun f(): Int; } class D : C { override override fun f(): Int { } } class E : C, (Int, Int); class F<T> : T, C { override fun g(): Int { } }",
    "interface A<T> { fun f(): T; } data class B<T>(x: T); class C : A<B<Int>> { override fun f(): B<String> { } } class D : A<(B<Int>)?> { override fun f(): B<Int> { } } class E : A<List<Int>?> { override fun f(): List<String>? { } } interface F { fun x(): Int; } class G : F { c: Cell<Int>; G(c: Cell<Int>) { this.c = c; } override fun x(): Int { } } data class H(f: F, g: List<F>, h: B<F>); open class I; data class J(c: Cell<Int>) : I; class K { static a: I = 1; static b: H = 1; static c: J = 1; static d: shared I = 1; static e: F = 1; }",
    "class A<T, U: () -> T> { fun f(x: (T) -> Int, y: () -> Int throws T): Unit { } } interface B<T> { fun f(x: (T) -> Int): Unit; fun g(x: () -> Int throws T): Unit; fun h(x: (Int) -> T): Unit; } class C : B<Int> { override fun f(x: (Int) -> Int): Unit { } override fun g(x: () -> Int throws Int): Unit { } override fun h(x: (Int) -> Int): Unit { } } data class D<T>(x: List<D<(T) -> Int>>, y: (D<() -> Int throws T>, Int)); enum E<T> { A(x: E<(T) -> Int>), B(x: E<() -> Int throws T>), C }",
    "type Never = Nothing; fun f(a: Task<Int , Nothing >, b: Task<List<Int>,Never>, c: Task<Task<Int, Nothing>, Nothing>, d: Task<Int?, Error>): Unit {} class Task2<A, B> { a: Task2<A, Nothing>; }",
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
        let threads: Vec<_> = (0..count.min(16)).map(start).collect();
        let results = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap());
        results.collect()
    });
    all.sort_by_key(|(index, _)| *index);
    all.into_iter().map(|(_, result)| result).collect()
}

/// The compiler written in Rob, that the one written in Rust makes. It is in the folder of a project.
static COMPILER: LazyLock<PathBuf> = LazyLock::new(|| {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compiler");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let source = root().join("compiler");
    fs::copy(source.join("rob.toml"), folder.join("rob.toml")).unwrap();
    copy(&source.join("src"), &folder.join("src"));
    library::path(&folder); // not three times at the same moment
    let commands: [&[&str]; 3] = [&["fmt", "--check"], &["test"], &["build"]];
    parallel(&commands, |arguments| rob(&folder, arguments));
    folder.join(format!("target/debug/compiler{EXE_SUFFIX}"))
});

#[test]
fn same_as_the_compiler_in_rust() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compared");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();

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
    sources.extend(CONSTRUCTORS.map(str::to_owned));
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

    for source in CALLS
        .into_iter()
        .chain(LAMBDAS)
        .chain(MATCHES)
        .chain(ERRORS_AND_THREADS)
    {
        assert!(parse_file(source).errors.is_empty(), "{source}");
        check_names(source);
    }
    let mut programs: Vec<_> = sources
        .into_iter()
        .chain(NAMES.map(str::to_owned))
        .chain(DECLARATIONS.map(str::to_owned))
        .chain(CODE.map(str::to_owned))
        .chain(CALLS.map(str::to_owned))
        .chain(LAMBDAS.map(str::to_owned))
        .chain(MATCHES.map(str::to_owned))
        .chain(ERRORS_AND_THREADS.map(str::to_owned))
        .chain(VERSIONS.map(str::to_owned))
        .chain(code_in_tests())
        .chain(moves_in_tests())
        .map(|source| vec![("a.rob".to_owned(), source)])
        .collect();
    // Its types are right, but not its syntax.
    let wrong = "fun f(): Int { return 1; } }";
    programs.push(vec![("a.rob".to_owned(), wrong.to_owned())]);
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
        for _ in 0..3 {
            programs.push(vec![(
                "a.rob".to_owned(),
                other_types(&source, &mut random),
            )]);
        }
    }
    let written = DECLARATIONS
        .iter()
        .chain(&CODE)
        .chain(&CALLS)
        .chain(&LAMBDAS)
        .chain(&MATCHES)
        .chain(&CONSTRUCTORS)
        .chain(&ERRORS_AND_THREADS);
    let written: Vec<_> = written.map(|&source| source.to_owned()).collect();
    for source in written.iter().chain(&code_in_tests()) {
        programs.push(vec![("a.rob".to_owned(), other_types(source, &mut random))]);
    }
    for i in 0..450 {
        let source = match i < 300 {
            true => random_program(&mut random),
            false => random_throws(&mut random),
        };
        check_names(&source);
        programs.push(vec![("a.rob".to_owned(), source)]);
    }
    let of_moves = moves::STATEMENTS.iter().map(|code| body(code));
    let of_moves = of_moves.chain(moves::DECLARATIONS.map(str::to_owned));
    let of_moves = of_moves.map(|code| moves::PARTS.to_owned() + &code);
    let of_changes = changes::STATEMENTS.iter().map(|code| changes::body(code));
    let of_changes = of_changes.chain(changes::DECLARATIONS.map(str::to_owned));
    let of_changes = of_changes.map(|code| changes::PARTS.to_owned() + &code);
    let of_views = views::STATEMENTS.iter().map(|code| changes::body(code));
    let of_views = of_views.chain(views::DECLARATIONS.map(str::to_owned));
    let of_views = of_views.map(|code| changes::PARTS.to_owned() + &code);
    let mut sources: Vec<String> = of_moves.chain(of_changes).chain(of_views).collect();
    sources
        .iter_mut()
        .for_each(|code| code.insert_str(0, common::TYPES));
    sources.extend((0..200).map(|_| random_moves(&mut random)));
    sources.extend((0..200).map(|_| random_changes(&mut random)));
    sources.extend((0..200).map(|_| random_views(&mut random)));
    let parts = cells::PARTS;
    let with_ends = format!("{parts}{}", cells::DROPS);
    let of_cells = cells::STATEMENTS.map(|code| format!("{parts}{}{code} }}", cells::HEAD));
    sources.extend(of_cells);
    let of_ends = cells::ENDS.map(|code| format!("{with_ends}{}{code} }}", cells::HEAD_OF_ENDS));
    sources.extend(of_ends);
    sources.extend(cells::DECLARATIONS.map(|code| format!("{parts}{code}")));
    sources.extend(cells::MORE_ENDS.map(|code| format!("{with_ends}{code}")));
    sources.extend((0..200).map(|_| random_cells(&mut random)));
    let of_ends = include_str!("../../rob_ownership/tests/drops/order.rob").split("//// ");
    let of_ends = of_ends.filter_map(|program| program.split_once('\n'));
    sources.extend(of_ends.map(|(_, code)| common::TYPES.to_owned() + code));
    for _ in 0..400 {
        let source = common::TYPES.to_owned() + &ends::random_ends(&mut random);
        // Otherwise, the ends are not known.
        assert_eq!(common::diagnostics(&source), [], "{source}");
        sources.push(source);
    }
    for source in sources {
        common::diagnostics(&source); // it has no other errors
        programs.push(vec![("a.rob".to_owned(), source)]);
    }
    let of_mir = mir::PROGRAMS.map(|source| vec![("a.rob".to_owned(), source.to_owned())]);
    programs.extend(of_mir.clone());
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rob"))
    {
        let source = fs::read_to_string(file).unwrap();
        programs.push(vec![("a.rob".to_owned(), source)]);
    }
    let valid = compare_programs(&folder, &programs);
    mir::compare(&folder, &valid, 45_000);
    mir::llvm::compare(&folder, &valid, 104_000);
    for program in &of_mir {
        assert!(valid.contains(program), "has errors: {program:?}");
    }
}

/// The types of a program are only read if its names exist.
fn check_names(source: &str) {
    let mut files = Files::default();
    let mut all = String::new();
    files.add(&mut all, "a.rob", source);
    let parsed = vec![parse_file(&all).file];
    let (_, resolved) = resolve_files(&all, files, parsed, &Projects::default());
    assert!(resolved.errors.is_empty(), "{:?}", resolved.errors);
}

/// The programs in the tests of the stages after the parser, and those of the documentation. Those
/// with escaped characters are cut.
fn code_in_tests() -> Vec<String> {
    let folders = ["resolve", "types", "ownership"].map(|s| format!("crates/rob_{s}/tests"));
    let mut files = Vec::new();
    for folder in folders.iter().map(String::as_str) {
        let paths = paths_in(&root().join(folder));
        files.extend(paths.into_iter().map(|path| (path, "\"")));
    }
    let mut paths = Vec::new();
    find(&root().join("crates/rob_cli/tests/rejected"), &mut paths);
    files.extend(paths.into_iter().map(|path| (path, "////")));
    let mut pages = Vec::new();
    find(&root().join("docs"), &mut pages);
    files.extend(pages.into_iter().map(|path| (path, "```")));

    let words = ["fun ", "class ", "interface ", "enum "];
    let mut found = Vec::new();
    for (path, separator) in files.iter().filter(|(path, _)| path.is_file()) {
        let text = fs::read_to_string(path).unwrap();
        // After the separator, a line has the title of the program, or its language.
        let texts = text.split(separator).map(|text| match *separator {
            "\"" => text,
            _ => text.split_once('\n').map_or("", |(_, code)| code),
        });
        let programs = texts.filter(|text| words.iter().any(|word| text.contains(word)));
        found.extend(programs.map(str::to_owned));
    }
    found
}

/// The programs in the tests of the ownership rules, with the declarations that they use.
fn moves_in_tests() -> Vec<String> {
    let mut found = Vec::new();
    for path in paths_in(&root().join("crates/rob_ownership/tests")) {
        if path.is_file() {
            let text = fs::read_to_string(path).unwrap();
            found.extend(strings(&text).into_iter().map(|code| {
                let is_whole = ["fun ", "class ", "enum "].iter().any(|w| code.contains(w));
                match is_whole {
                    true => format!("{}{code}", common::TYPES),
                    false => format!("{}{}", common::TYPES, body(&code)),
                }
            }));
        }
    }
    found.retain(|source| parse_file(source).errors.is_empty());
    found
}

/// The strings of a file in Rust.
fn strings(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut string = String::new();
        while let Some(c) = chars.next().filter(|c| *c != '"') {
            match c {
                '\\' => match chars.next() {
                    Some('n') => string.push('\n'),
                    // The next line continues this one.
                    Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                    Some(c) => string.push(c),
                    None => {}
                },
                _ => string.push(c),
            }
        }
        found.push(string);
    }
    found
}

/// Compares what the names of each program refer to, and its types. A program is a list of files,
/// with their names.
/// Returns the programs without errors.
fn compare_programs(
    folder: &Path,
    programs: &[Vec<(String, String)>],
) -> Vec<Vec<(String, String)>> {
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
        let mut all = String::new();
        let mut files = Files::default();
        let mut parsed = Vec::new();
        for ((_, text), name) in program.iter().zip(&names[1..]) {
            let span = files.add(&mut all, name, text);
            parsed.push(parse_file_from(&all, span.start).file);
        }
        let (whole, resolved) = resolve_files(&all, files, parsed, &Projects::default());
        let types = describe_types(&all, &whole, &resolved, &library);
        let described = describe_names(&all, &resolved, &library);
        (names, described, types)
    });
    let mut arguments = Vec::new();
    let mut expected = Vec::new();
    let mut types = Vec::new();
    for (names, described, typed) in results {
        arguments.push(names);
        expected.push(described);
        types.push(typed);
    }
    let is_tested = |code: &str, results: &[String]| {
        let error = format!("error {code} ");
        results.iter().any(|result| result.contains(&error))
    };
    for code in Code::ALL.iter().map(|code| code.as_str()) {
        let is_of_names = code.starts_with("E02");
        assert!(
            !is_of_names || is_tested(code, &expected),
            "{code} is not tested"
        );
    }
    for code in OF_TYPES.iter().chain(&OF_OWNERSHIP) {
        let code = code.as_str();
        assert!(is_tested(code, &types), "{code} is not tested");
    }
    let valid = programs.iter().zip(&types);
    let valid = valid.filter(|(_, types)| !types.lines().any(|line| line.starts_with("error ")));
    let valid = valid.map(|(program, _)| program.clone()).collect();
    let std = root().join("std");
    for (command, expected) in [("names", expected), ("types", types)] {
        let mut first = vec![command.to_owned()];
        for file in rob_std::files() {
            first.push(std.join(file.name).to_str().unwrap().to_owned());
        }
        run_and_compare(folder, &first, &arguments, &expected);
    }
    valid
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
    let run = |arguments: &[Vec<String>], expected: &[String]| {
        let output = Command::new(&*COMPILER)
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
