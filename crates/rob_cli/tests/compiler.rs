//! The compiler written in Rob, in `compiler/`, does the same as the one written in Rust.

use std::collections::HashSet;
use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rob_ast::{Decl, DeclKind, File};
use rob_diagnostics::{Applicability, Code, Diagnostic, Edit};
use rob_lexer::{tokenize, Spanned, StrPart, Token};
use rob_parser::{parse_file, parse_file_from, Parsed};
use rob_resolve::{resolve_files, Projects, Resolved, Target};
use rob_span::{Files, Span};
use rob_types::{check, Lenders};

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

/// The types of the declarations, as the program in Rob writes them.
fn describe_types(source: &str, file: &File, resolved: &Resolved) -> String {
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
    let mut declared = Declared::default();
    for decl in &file.declarations {
        declared.read(decl);
    }
    declared.names.sort();
    let types = declared
        .names
        .iter()
        .map(|span| (span, &checked.types[span]));
    types.for_each(|(span, ty)| writeln!(out, "{} {ty}", show(*span)).unwrap());
    for (title, spans) in [("copied", &checked.copied), ("clonable", &checked.clonable)] {
        for span in declared.names.iter().filter(|span| spans.contains(span)) {
            writeln!(out, "{} {title}", show(*span)).unwrap();
        }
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
    for error in &checked.errors {
        let is_in_code = |code: &Span| code.start <= error.span.start && error.span.end <= code.end;
        if is_of_declaration(error) && !declared.code.iter().any(is_in_code) {
            write_error(error, &places, &mut out);
        }
    }
    out + "\n"
}

/// The errors that the program in Rob finds in the types of the declarations.
const OF_DECLARATIONS: [Code; 14] = [
    Code::LiteralOutOfRange,
    Code::WrongArguments,
    Code::InvalidSupertype,
    Code::MissingMethod,
    Code::InvalidOverride,
    Code::InvalidBody,
    Code::UnsatisfiedBound,
    Code::MutableStatic,
    Code::EndlessType,
    Code::MissingHash,
    Code::WrongYield,
    Code::WrongAwait,
    Code::WrongDrop,
    Code::WrongNative,
];

/// Whether an error outside of the code comes from the declaration, and not from what this code
/// does.
fn is_of_declaration(error: &Diagnostic) -> bool {
    let of_code = [
        Code::MissingReturn,
        Code::NotCallable,
        Code::MissingValue,
        Code::UncaughtError,
        Code::InfiniteVersions,
    ];
    // The others are about the constructor of a base class.
    let is_about_types = ["type parameter", "size of an array"].map(|t| error.message.contains(t));
    !of_code.contains(&error.code)
        && (error.code != Code::WrongArguments || is_about_types.contains(&true))
}

/// The parts of the declarations.
#[derive(Default)]
struct Declared {
    /// The fields, the constants and the parameters.
    names: Vec<Span>,
    /// The code, whose types the program in Rob does not check.
    code: Vec<Span>,
}

impl Declared {
    fn read(&mut self, decl: &Decl) {
        let members = match &decl.kind {
            DeclKind::Class(item) => {
                for param in item.constructor.iter().flatten() {
                    self.names.push(param.name.span);
                    self.code.extend(param.default.iter().map(|e| e.span));
                }
                let args = item.supertypes.iter().flat_map(|s| &s.args).flatten();
                self.code.extend(args.map(|arg| arg.value.span));
                &item.members
            }
            DeclKind::Interface(item) => &item.members,
            DeclKind::Enum(item) => &item.members,
            DeclKind::Function(item) => {
                self.names.extend(item.params.iter().map(|p| p.name.span));
                let defaults = item.params.iter().filter_map(|p| p.default.as_ref());
                self.code.extend(defaults.map(|e| e.span));
                self.code.extend(item.body.iter().map(|body| body.span));
                return;
            }
            DeclKind::Field(item) => {
                self.names.push(item.name.span);
                self.code.extend(item.value.iter().map(|e| e.span));
                return;
            }
            DeclKind::Init(body) => return self.code.push(body.span),
            DeclKind::Alias(_) => return,
        };
        members.iter().for_each(|member| self.read(member));
    }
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
const PACKAGES: [&[&str]; 17] = [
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
    &["package a;\nopen class A;\nclass Key;\ninterface Any { fun f(): Unit; }\nfun f(): Unit;\ntype B = Key;\nfun g(x: B): Unit {}\nfun g(x: Key): Unit {}", "package b;\nimport a.*;\nclass Key : A, Key, Any;\nclass B : a.Key;\nfun f(): Unit;\nprivate native fun g(x: Key): a.Key;"],
    &["package a;\nopen class A;\nclass Key;\ninterface Any { fun f(): Unit; }\nfun f(): Unit;", "package b;\nimport a.A;\nclass Key : A, Key, a.Any;\nclass B : a.Key;\nfun f(): Unit;\nprivate native fun g(x: Key): a.Key;"],
    &["class List<T>;\nclass Copy;\nx: List<Int> = 1;", "class A : Copy, std.Copy;\ny: std.List<List<Int>> = 1;\nclass Task<T>;\nz: Task<Int> = 1;"],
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

/// Declarations, right and wrong, for what the other programs do not have.
const DECLARATIONS: [&str; 40] = [
    "data class A(x: Int) : Droppable { mut fun drop(): Unit {} } data class B(a: A); fun f<T: Clonable>(x: List<T>): Unit {} class C(b: List<B>) : Clonable; class D<T: Clonable>; x: D<A> = 1; y: D<B> = 1;",
    "class A(x: Atomic<String>, y: Atomic<Int>, z: Atomic<A>, t: Mutex<A>); class B<T: Primitive>(x: Atomic<T>); x: B<Bool> = 1;",
    "class A<T: Size>; x: A<String> = 1; y: A<8> = 1; z: Array<Int, 99999999999> = 1; a: Array<Int, 18446744073709551615> = 1; b: Array<Int, String> = 1; c: Array<8, 8> = 1; d: List<8> = 1; fun f<N: Size, T>(x: Array<T, N>, y: Array<N, T>, z: N): N {}",
    "class A : Sendable; class B : Primitive; interface C : Sendable { }",
    "interface I { fun a(): Int; async fun b(): Int; fun c(): yields Int; mut fun d(): Unit; fun e(mut x: String, move y: String): Unit; fun f(x: String, y: String): view(x) String; fun g(): view String; mut fun h(): mut view String; fun i(): Int throws IoError; fun j(): String throws Error; fun k(): Error; } class A(s: String) : I { private override fun a(): Int { } override fun b(): Int { } override fun c(): Int { } override fun d(): Unit { } override fun e(x: String, y: String): Unit { } override fun f(x: String, y: String): view(this, y) String { } override fun g(): String { } override mut fun h(): view String { } override fun i(): Int throws Error { } override fun j(): String throws Int { } override fun k(): IoError { } }",
    "interface I { fun f(x: String, y: String): view(x) String; fun g(x: String): view(x) String; fun h(): yields view String; fun i(): yields Int; fun j(): yields view Int; fun k(x: Int): Int; } class A(s: String) : I { override fun f(x: String, y: String): view(y) String { } override fun g(x: String): view String { } override fun h(): yields String { } override fun i(): yields view Int { } override fun j(): yields Long { } override fun k(x: Long): Int { } fun k(): Int { } }",
    "interface I { fun f(): yields Int; fun g(): Int; } class A : I { fun f(): Int { } override fun g(): yields Int { } fun h(): yields Int throws IoError { } async fun i(): yields Int { } async fun j(): view String { } static fun k(x: String): view String { } static fun m(x: String): view(x) String? { } }",
    "interface I<T> { fun f(x: T, g: (mut T) -> view T throws IoError): (T, List<T>); } class A : I<Int> { } class B : I<List<String>> { override fun f(x: List<String>): Int { } } interface J<T> : I<T?> { fun g(): Map<T, This>; } class C : J<() -> Int> { } class D : J<() -> (Int) -> Int throws IoError> { } class E : J<Task<Int>>, I<Task<Int, IoError>> { }",
    "x: Cell<Int> = 1; y: Pointer = 1; z: Task<Int> = 1; u: () -> Unit = 1; class A(x: Cell<Int>, y: A?); v: A = 1; w: List<(Int, A)> = 1; a: Mutex<A> = 1; b: Mutex<shared A> = 1; class B { static x: B = 1; static mut y: Int = 1; static mut z: String = 1; static mut t: shared B = 1; static u: weak B = 1; }",
    "interface I { } class A(c: Cell<Int>) : I; class B<T>(x: T) : I; x: List<I> = 1; interface J { } class C : J; class D<T: Sendable>(x: T) : J; y: J = 1; class E<T>(x: E<List<T>>?) ; z: E<Int> = 1; class F<T: Primitive>(x: T); t: F<Int> = 1; enum G<T> { A(x: T), B(x: Cell<T>) } u: G<Int> = 1; interface K { } class L<T: Primitive>(x: T) : K; v: K = 1;",
    "fun f<T: Sendable>(x: T): Unit {} fun g<T, U: Sendable>(x: Atomic<T>): Unit { } class A<T: Sendable>; class B<T, U: Sendable + Clonable>(x: A<T>, y: A<U>, z: A<List<U>>, t: A<() -> Int>, u: A<Pointer>, v: A<shared U>, w: A<Cell<Int>>, a: A<shared Cell<Int>>, b: A<Task<U>>);",
    "type A = Int; type B = A; class C { fun f(x: A): Unit {} fun f(x: Int): Unit {} fun f(x: List<B>): Unit {} fun f(x: List<A>): Unit {} } fun g(x: A): Unit {}\nfun g(x: Int): Unit {}",
    "type V = view String; type F<T> = (T, V) -> V throws T; class A { fun f(x: String): V { } } fun g(x: F<Int>, y: F<IoError>): V? { } type L<K> = Map<K, List<K>>; x: L<Cell<Int>> = 1; type M = L<Cell<Int>>; y: M = 1; type N<T, U> = L<(T, U)>; z: N<L<Int>, () -> Int> = 1; class B(x: L<B>, y: M?);",
    "class A(x: B); class B(x: C); enum C { X(a: A), Y } enum D { X(a: D), Y(x: Int, y: (D, Int)) } enum E { X } class F(x: E, y: F?, z: List<F>, t: Array<F, 2>, u: Cell<F>, v: shared F); class G<T>(x: G<List<T>>?, y: G<T>?, z: G<Int>?); class H(x: H?) : Copy; open class I(x: J); class J : I; class K(x: L<K>); class L<T>(x: T);",
    "data class A(x: List<A>, y: Double); data class B(x: () -> Int); data class C(x: Int) { override fun equals(o: C): Bool { } } data class D(x: Int) { override fun hash(): Long { } } data class E(x: B) { override fun clone(): E { } override fun equals(o: E): Bool { } } open data class F(x: Int); class G : F; class H<T: Hashable + Clonable>; a: H<A> = 1; b: H<B> = 1; c: H<C> = 1; d: H<D> = 1; e: H<E> = 1; f: H<F> = 1; g: H<G> = 1; h: H<(Int, String)?> = 1; i: H<List<Int>> = 1; j: H<Map<Int, Int>> = 1; k: H<shared A> = 1; l: H<weak A> = 1; m: H<Set<B>> = 1; n: H<Array<Int, 3>> = 1; class I(x: Double, y: B) : Hashable, Copy; class J(x: Int) : Hashable { override fun equals(o: J): Bool { } fun hash(x: Int): Long { } }",
    "interface I { fun f(): Int { return 1; } fun g(): String; } interface J { fun f(): Int { return 2; } } interface K : J { override fun f(): Int { return 3; } } class A : I, J { } class B : J, K { } abstract class C : I { abstract fun h(): Int; abstract fun i(): Int { } } class D(g: String, h: Int) : C { } class E(g: view String, private i: Int) : C, J { override fun h(): Int { } } class F { abstract fun f(): Int; fun g(): Int; } interface L { fun toString(): String; fun x(): Cell<Int>; fun y(): view Cell<Int>; } class M(x: Cell<Int>, y: Cell<Int>) : L;",
    "open class A { open fun f(): Int { } fun g(): Int { } open private fun h(): Int { } static fun i(): Int { } } class B : A { fun f(): Int { } override fun g(): Int { } override fun h(): Int { } override fun i(): Int { } private static fun j(): Int { } override open fun f(x: Int): Int { } static override fun k(): Int { } } class C : A { private fun f(): Int { } } class D : B; open class E<T> : A; class F : E<Int>, E<String>, I<Int>; interface I<T> : I<T> { }",
    "private native fun main(): Unit; native fun rob_a(x: Int): Int { } private native fun e2(move x: String): String; private native async fun b<T>(x: T): yields Int throws IoError; class A { native fun f(): Int; native x: Int = 1; } native class B { } private native fun c(x: A, mut y: String, mut z: Int, mut t: Pointer?, u: view String, v: List<Int>, w: Pointer, mut a: Pointer): view Pointer; private native fun d(): Unit; private native fun e(): String?; private native fun g(): Pointer; ",
    "type F = (String, Pointer?) -> String; private native fun a(f: F, g: F?, mut h: F, i: (mut Int, A, Int) -> A): F; class A; private native fun b(f: () -> Int throws IoError, g: ((Int) -> view Pointer)?, h: () -> Unit, i: () -> Pointer?, j: () -> Pointer, k: () -> Long): (Int) -> Int; type G = ((Pointer) -> A)?; private native fun c(g: G, h: (Int?) -> Int?): Int; private native fun d(x: Int?, y: Char, z: Unit, mut t: Int?, mut u: () -> Int): Char;",
    "open class A : Droppable { override open mut fun drop(): Unit { } } class B : A, Copy; class C(a: A) : Droppable, Clonable { override mut fun drop(): Unit { } } class D : Droppable, Clonable { override mut fun drop(): Unit { } override fun clone(): D { } } enum E : Droppable { X } open class F; class G : F, Droppable { override mut fun drop(): Unit { } mut fun drop(x: Int): Unit { } }",
    "class A : (Int) -> Int, Int, String, List<Int>, A, Option<Int>, This; class B<T> : T; interface C : D { } interface D : C, B<Int> { } enum E : C, E { X } open class F : Copy; interface G : Copy { } abstract class H : G; class I : F, G;",
    "class A<T: Comparable, U: Iterable<T>>; x: A<Int, List<Int>> = 1; y: A<Int, List<String>> = 1; z: A<Error, Map<Int, Int>> = 1; t: A = 1; u: A<Int> = 1; v: Map<Int> = 1; w: Int<Int> = 1; a: Task<Int> = 1; b: Task<Int, Int> = 1; c: Task = 1; d: Task<Int, IoError, Int> = 1; interface B { fun f(x: This): Unit; } class C<T: B>; class D : B { override fun f(x: D): Unit { } } e: C<D> = 1; f: C<B> = 1; g: C<shared D> = 1; h: C<shared B> = 1; class E<T: Copy>; i: E<Copy> = 1; interface F { mut fun f(): Unit; } class G<T: F>; class H : F { override mut fun f(): Unit { } } j: G<shared H> = 1; k: G<H> = 1; l: G<F> = 1;",
    "class A<T, U> { fun f<V: Clonable>(x: V, y: T): This where T: Clonable, U: V { } fun g(x: T, y: This): Unit { } static fun h(x: This): This { } } fun f<T: Copy, U>(x: T, y: U, z: List<T>, t: (T, U)?, u: Option<U>, v: shared U): Unit { } open class B { fun f(x: This): This { } }",
    "fun f(): Int; fun g(x: Int = 1): Unit throws Int { } class A(x: Int = 1, y: () -> Int throws String) { init { } x: Task<Int> = 1; }",
    "interface I : J { fun f(): Unit; } interface J : I { fun g(): Unit; } class A<T: I>; class B : J; x: A<shared I> = 1; y: A<I> = 1; z: A<B> = 1; t: A<shared B> = 1;",
    "class A<T: Hashable + Clonable>; class B<T: Equatable>; data class C(f: () -> Int); a: A<(C, Int)> = 1; b: A<(Int, C)> = 1; c: A<C?> = 1; data class D(f: () -> Int, x: Int) { override fun equals(o: D): Bool { } override fun hash(): Long { } override fun clone(): D { } } d: A<D> = 1; data class E(d: D, x: List<E>) { override fun hash(): Long { } } e: A<E> = 1; data class F(c: C) { override fun hash(): Long { } } f: A<F> = 1; g: B<F> = 1; data class G(c: C) { override fun hash(): Long { } override fun equals(o: G): Bool { } } h: A<G> = 1; i: B<G> = 1;",
    "open class A { mut fun f(): Unit { } } class B : A; class C<T: A>; a: C<shared B> = 1; b: C<shared A> = 1; c: C<A> = 1; d: C<B> = 1; e: C<Int> = 1; f: C<(B, B)> = 1; interface I { mut fun f(): Unit; } interface J : I { fun g(): Unit; } class D : J { override mut fun f(): Unit { } override fun g(): Unit { } } class E<T: J>; g: E<shared D> = 1; h: E<shared J> = 1; i: E<D> = 1; j: E<J> = 1; interface K { fun same(o: This): Bool; } interface L : K { } class F<T: L>; k: F<L> = 1; l: F<shared L> = 1; m: F<K> = 1; interface M : Comparable { } class G<T: M, U: Comparable>; n: G<M, M> = 1; open class H : Copy; class N<T: H>; o: N<H> = 1;",
    "interface I { fun f0(): (Int) -> Int; fun f1(): (Long) -> Int; fun f2(): (Int) -> Long; fun f3(): (mut Int) -> Int; fun f4(): (Int, Int) -> Int; fun f5(): (Int) -> Int throws IoError; fun f6(): (Int) -> view Int; fun f7(): () -> This; fun f8(): (This) -> Int; fun f9(): () -> Int throws Int; fun f10(): (This, Int)?; fun f11(): This?; fun f12(): shared This; fun f13(): Error?; fun f14(): IoError?; fun f15(): shared IoError; fun f16(): weak Error; fun f17(): weak IoError; fun f18(): (Error, Int); fun f19(): (IoError, Int); fun f20(): IoError; } class A : I { override fun f0(): (Int) -> Int { } override fun f1(): (Long) -> Int { } override fun f2(): (Int) -> Long { } override fun f3(): (mut Int) -> Int { } override fun f4(): (Int, Int) -> Int { } override fun f5(): (Int) -> Int throws IoError { } override fun f6(): (Int) -> view Int { } override fun f7(): () -> This { } override fun f8(): (This) -> Int { } override fun f9(): () -> Int throws Int { } override fun f10(): (This, Int)? { } override fun f11(): This? { } override fun f12(): shared This { } override fun f13(): Error? { } override fun f14(): IoError? { } override fun f15(): shared IoError { } override fun f16(): weak Error { } override fun f17(): weak IoError { } override fun f18(): (Error, Int) { } override fun f19(): (IoError, Int) { } override fun f20(): IoError { } } class B : I { override fun f0(): (Long) -> Int { } override fun f1(): (Int) -> Long { } override fun f2(): (mut Int) -> Int { } override fun f3(): (Int, Int) -> Int { } override fun f4(): (Int) -> Int throws IoError { } override fun f5(): (Int) -> view Int { } override fun f6(): () -> This { } override fun f7(): (This) -> Int { } override fun f8(): () -> Int throws Int { } override fun f9(): (This, Int)? { } override fun f10(): This? { } override fun f11(): shared This { } override fun f12(): Error? { } override fun f13(): IoError? { } override fun f14(): shared IoError { } override fun f15(): weak Error { } override fun f16(): weak IoError { } override fun f17(): (Error, Int) { } override fun f18(): (IoError, Int) { } override fun f19(): IoError { } override fun f20(): (Int) -> Int { } } class C : I { override fun f0(): IoError { } override fun f1(): (Int) -> Int { } override fun f2(): (Long) -> Int { } override fun f3(): (Int) -> Long { } override fun f4(): (mut Int) -> Int { } override fun f5(): (Int, Int) -> Int { } override fun f6(): (Int) -> Int throws IoError { } override fun f7(): (Int) -> view Int { } override fun f8(): () -> This { } override fun f9(): (This) -> Int { } override fun f10(): () -> Int throws Int { } override fun f11(): (This, Int)? { } override fun f12(): This? { } override fun f13(): shared This { } override fun f14(): Error? { } override fun f15(): IoError? { } override fun f16(): shared IoError { } override fun f17(): weak Error { } override fun f18(): weak IoError { } override fun f19(): (Error, Int) { } override fun f20(): (IoError, Int) { } } class D : I { override fun f0(): (mut Int) -> Int { } override fun f1(): (Int, Int) -> Int { } override fun f2(): (Int) -> Int throws IoError { } override fun f3(): (Int) -> view Int { } override fun f4(): () -> This { } override fun f5(): (This) -> Int { } override fun f6(): () -> Int throws Int { } override fun f7(): (This, Int)? { } override fun f8(): This? { } override fun f9(): shared This { } override fun f10(): Error? { } override fun f11(): IoError? { } override fun f12(): shared IoError { } override fun f13(): weak Error { } override fun f14(): weak IoError { } override fun f15(): (Error, Int) { } override fun f16(): (IoError, Int) { } override fun f17(): IoError { } override fun f18(): (Int) -> Int { } override fun f19(): (Long) -> Int { } override fun f20(): (Int) -> Long { } } class E : I { override fun f0(): (Error, Int) { } override fun f1(): (IoError, Int) { } override fun f2(): IoError { } override fun f3(): (Int) -> Int { } override fun f4(): (Long) -> Int { } override fun f5(): (Int) -> Long { } override fun f6(): (mut Int) -> Int { } override fun f7(): (Int, Int) -> Int { } override fun f8(): (Int) -> Int throws IoError { } override fun f9(): (Int) -> view Int { } override fun f10(): () -> This { } override fun f11(): (This) -> Int { } override fun f12(): () -> Int throws Int { } override fun f13(): (This, Int)? { } override fun f14(): This? { } override fun f15(): shared This { } override fun f16(): Error? { } override fun f17(): IoError? { } override fun f18(): shared IoError { } override fun f19(): weak Error { } override fun f20(): weak IoError { } } ",
    "interface J { fun g(x: (Int) -> Int): Int; fun g(x: (Long) -> Int): Int; fun g(x: (Int) -> Long): Int; fun g(x: (mut Int) -> Int): Int; fun g(x: (Int, Int) -> Int): Int; fun g(x: (Int) -> Int throws IoError): Int; fun g(x: (Int) -> view Int): Int; fun g(x: () -> This): Int; fun g(x: (This) -> Int): Int; fun g(x: () -> Int throws Int): Int; } class A : J { override fun g(x: (Int) -> Int): Int { } override fun g(x: (Int) -> Long): Int { } override fun g(x: (Int, Int) -> Int): Int { } override fun g(x: (Int) -> view Int): Int { } override fun g(x: (This) -> Int): Int { } } class B : J { override fun g(x: (Long) -> Int): Int { } override fun g(x: (mut Int) -> Int): Int { } override fun g(x: (Int) -> Int throws IoError): Int { } override fun g(x: () -> This): Int { } override fun g(x: () -> Int throws Int): Int { } } class C : J { override fun g(x: String): Int { } } class D : J, List<Int>, K { override fun h(x: Int): Int { } } class K;",
    "interface I<T> { fun f(): (T) -> Int; fun g(): (Int) -> T throws T; fun h(): () -> Int throws T; fun i(): (mut T, Int) -> List<T>; fun j(): yields T; fun k(): yields mut view T; fun l(): yields shared T; } class A<U> : I<U> { override fun f(): (U) -> Int { } override fun g(): (Int) -> U throws U { } override fun h(): () -> Int throws U { } override fun i(): (mut U, Int) -> List<U> { } override fun j(): yields view U { } override fun k(): yields U { } override fun l(): yields view shared U { } } class B : I<Int> { override fun j(): yields view Int { } override fun k(): yields mut view Int { } } class C : I<Int> { override fun j(): yields mut view Int { } override fun k(): yields view Int { } override fun l(): yields mut view shared Int { } }",
    "class A<T>(x: A<() -> T>?, y: A<(T) -> Int>); class B<T>(x: B<() -> Int throws T>); class C<T>(x: C<(Int, T) -> Int>); class D<T>(x: D<T?>); class E<T>(x: E<(T, Int)>); class F<T>(x: F<Int>); class G<T>(x: H<G<T>>); class H<T>(x: H<List<T>>?, y: T);",
    "private native fun a(x: view Int, y: Option<Int>, z: Weak<A>, t: Option<Pointer>, é: Int): Int; class A; private native fun b(f: () -> view Int, g: () -> view String, h: (Int) -> Int throws IoError): Int; private native fun c(x: view Pointer, y: view (() -> Int)): Option<String>;",
    "class A<T: Primitive>(x: T, y: Cell<T>); class B<T: Sendable + Copy>(x: T, y: shared T); class C<T: Copy>(x: T); class D<T: Primitive>(x: shared T); class E { static a: A<Int> = 1; static b: B<Int> = 1; static c: C<Int> = 1; static d: D<Int> = 1; static mut e: (Int, String) = 1; static mut f: (Int, Bool)? = 1; static mut g: weak E = 1; fun f<T: Primitive, U>(x: Task<T>, y: Task<U>): Unit { } } class F<T: Sendable>; class G<T: Primitive, U: Sendable, V>(a: F<T>, b: F<shared T>, c: F<U>, d: F<shared U>, e: F<V>, f: F<shared V>, g: F<(T, V)>);",
    "abstract class A { abstract fun equals(o: A): Bool; abstract fun hash(): Long; } data class B(x: () -> Int) { fun hash(): Long; fun equals(o: B): Bool; fun clone(): B; } class C<T: Hashable>; class D<T: Equatable>; class E<T: Clonable>; a: C<B> = 1; b: D<B> = 1; c: E<B> = 1;",
    "interface A { mut fun x(): Int; } class B(x: Int) : A; interface C { fun x(): yields Int; } class D(x: Int) : C; interface E { async fun x(): Int; } class F(x: Int) : E; interface G { fun x(): (Int, Int); } class H(x: (Int, Int)) : G; interface I { fun x(): () -> Int; } class J(x: () -> Int) : I; interface K { fun x(): view (() -> Int); } class L(x: () -> Int) : K; interface M { fun x(): String; } class N(x: String) : M; class O(x: Copy) : P; interface P { fun x(): Copy; } class Q(x: List<() -> Int>) : R; interface R { fun x(): List<() -> Int>; }",
    "open class A { open fun f(): Int { } fun g(): Int { } } interface B { fun f(): Int { return 1; } fun g(): Int { return 1; } } class C : A, B; class D : B, A; interface E : B { override fun f(): Int { return 1; } } class F : B, E; class G : E, B, H; interface H { fun f(): Int { return 1; } } abstract class I { abstract fun f(): Int; open fun g(): Int; } class J : I; class K : I, B; class L : H, I;",
    "class A : Equatable, Clonable, Hashable { override fun equals(o: Int): Bool { } fun hash(x: Int): Long { } fun clone(x: Int): A { } } class B(x: () -> Int) : Equatable, Clonable, Hashable { override fun equals(o: B): Bool { } override fun hash(): Long { } override fun clone(): B { } } class C(x: () -> Int) : Hashable { override fun equals(o: C): Bool { } } class D(x: Int) : Hashable { override fun equals(o: D): Bool { } } interface E : Hashable { override fun hash(): Long { return 1L; } } class F(x: () -> Int) : E; class G(x: Int) : E, Clonable { override fun equals(o: G): Bool { } } open class H(x: Int) : Hashable { override fun hash(): Long { } override fun equals(o: H): Bool { } } class I(x: () -> Int) : H, Equatable; class J(x: () -> Int);  class K(x: J) : Copy; class L(x: J) : Clonable, Equatable; interface M : Clonable, Equatable { } interface N : Clonable { } class O(x: Int) : M, N; interface P { fun clone(): Q; fun hash(): Long; } class Q(x: Int) : P;",
    "class A : (Int, Int) { override fun f(): Int { } } class B : Int { override override fun f(): Int { } } interface C { fun f(): Int; } class D : C { override override fun f(): Int { } } class E : C, (Int, Int); class F<T> : T, C { override fun g(): Int { } }",
    "interface A<T> { fun f(): T; } class B<T>(x: T); class C : A<B<Int>> { override fun f(): B<String> { } } class D : A<(B<Int>)?> { override fun f(): B<Int> { } } class E : A<List<Int>?> { override fun f(): List<String>? { } } interface F { fun x(): Int; } class G(c: Cell<Int>) : F { override fun x(): Int { } } class H(f: F, g: List<F>, h: B<F>); open class I; class J(c: Cell<Int>) : I; class K { static a: I = 1; static b: H = 1; static c: J = 1; static d: shared I = 1; static e: F = 1; }",
    "class A<T, U: () -> T> { fun f(x: (T) -> Int, y: () -> Int throws T): Unit { } } interface B<T> { fun f(x: (T) -> Int): Unit; fun g(x: () -> Int throws T): Unit; fun h(x: (Int) -> T): Unit; } class C : B<Int> { override fun f(x: (Int) -> Int): Unit { } override fun g(x: () -> Int throws Int): Unit { } override fun h(x: (Int) -> Int): Unit { } } class D<T>(x: List<D<(T) -> Int>>, y: (D<() -> Int throws T>, Int)); enum E<T> { A(x: E<(T) -> Int>), B(x: E<() -> Int throws T>), C }",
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
        .chain(DECLARATIONS.map(str::to_owned))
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
        for _ in 0..3 {
            programs.push(vec![(
                "a.rob".to_owned(),
                other_types(&source, &mut random),
            )]);
        }
    }
    for source in DECLARATIONS
        .map(str::to_owned)
        .iter()
        .chain(&code_in_tests())
    {
        programs.push(vec![("a.rob".to_owned(), other_types(source, &mut random))]);
    }
    compare_programs(&folder, &programs);
}

/// The programs in the tests of the stages after the parser, and those of the documentation. Those
/// with escaped characters are cut.
fn code_in_tests() -> Vec<String> {
    let folders = ["resolve", "types", "ownership"].map(|s| format!("crates/rob_{s}/tests"));
    let mut files = Vec::new();
    for folder in folders.iter().map(String::as_str) {
        for entry in fs::read_dir(root().join(folder)).unwrap() {
            files.push((entry.unwrap().path(), "\""));
        }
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

/// Compares what the names of each program refer to, and the types of its declarations. A program is a list of files, with their names.
fn compare_programs(folder: &Path, programs: &[Vec<(String, String)>]) {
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
        let types = describe_types(&all, &whole, &resolved);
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
    for code in OF_DECLARATIONS.map(|code| code.as_str()) {
        assert!(is_tested(code, &types), "{code} is not tested");
    }
    let std = root().join("std");
    for (command, expected) in [("names", expected), ("types", types)] {
        let mut first = vec![command.to_owned()];
        for file in rob_std::files() {
            first.push(std.join(file.name).to_str().unwrap().to_owned());
        }
        run_and_compare(folder, &first, &arguments, &expected);
    }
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
