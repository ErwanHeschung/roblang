//! The compiler written in Rob, in `compiler/`, does the same as the one written in Rust.

use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use rob_lexer::{tokenize, Spanned, StrPart, Token};
use rob_parser::{parse_file, ParseErrorKind, Parsed};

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
        let (start, end) = (places[error.span.start], places[error.span.end]);
        writeln!(out, "error {start} {end} {}", error.kind).unwrap();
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

/// The same code with a few tokens removed, written twice, or put in the place of others. Without
/// `?`: the parser in Rob does not know the advice for `a ? b : c` yet, and Rust can hide it.
fn damaged(source: &str, random: &mut impl FnMut(usize) -> usize) -> String {
    let tokens = tokenize(source).tokens;
    let mut out = String::new();
    let mut end = 0;
    for Spanned { token, span } in &tokens {
        out.push_str(&source[end..span.start]);
        end = span.end;
        if *token == Token::Question {
            continue;
        }
        let text = &source[span.start..span.end];
        let other = &tokens[random(tokens.len())];
        match random(120) {
            0 => {}
            1 => write!(out, "{text} {text}").unwrap(),
            2 if other.token != Token::Question => {
                out.push_str(&source[other.span.start..other.span.end]);
            }
            _ => out.push_str(text),
        }
    }
    out + &source[end..]
}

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

#[test]
fn lexer_and_parser() {
    // The thread of a test has a small stack, and `{:?}` needs a lot for a deep tree.
    let compare_all = thread::Builder::new()
        .stack_size(1 << 26)
        .spawn(compare_all);
    assert!(compare_all.unwrap().join().is_ok());
}

fn compare_all() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compiler");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let source = root().join("compiler");
    fs::copy(source.join("rob.toml"), folder.join("rob.toml")).unwrap();
    copy(&source.join("src"), &folder.join("src"));
    rob(&folder, &["fmt", "--check"]);
    rob(&folder, &["test"]);
    rob(&folder, &["build"]);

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

    let mut random = random();
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rob"))
    {
        let source = fs::read_to_string(file).unwrap();
        let damaged = damaged(&source, &mut random);
        // A wrong token also hides the advice of its line.
        if tokenize(&damaged).errors.is_empty() {
            sources.push(damaged);
        }
    }

    let expected: Vec<_> = sources.iter().map(|source| describe(source)).collect();
    compare(&folder, "tokens", &sources, &expected);

    // The advice for people who write another language is not in Rob yet.
    let is_advice = |kind: &ParseErrorKind| matches!(kind, ParseErrorKind::Foreign(_));
    let (sources, expected): (Vec<_>, Vec<_>) = sources
        .into_iter()
        .map(|source| (parse_file(&source), source))
        .filter(|(parsed, _)| !parsed.errors.iter().any(|error| is_advice(&error.kind)))
        .map(|(parsed, source)| {
            let tree = describe_tree(&source, &parsed);
            (source, tree)
        })
        .unzip();
    compare(&folder, "tree", &sources, &expected);
}

/// Gives the sources to the program in Rob, and compares what it writes.
fn compare(folder: &Path, command: &str, sources: &[String], expected: &[String]) {
    let names: Vec<_> = (0..sources.len()).map(|i| format!("{i}.txt")).collect();
    for (name, source) in names.iter().zip(sources) {
        fs::write(folder.join(name), source).unwrap();
    }
    let program = folder.join(format!("target/debug/compiler{EXE_SUFFIX}"));
    for (names, expected) in names.chunks(100).zip(expected.chunks(100)) {
        let output = Command::new(&program)
            .current_dir(folder)
            .arg(command)
            .args(names)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = same_floats(&String::from_utf8(output.stdout).unwrap());
        let expected = same_floats(&expected.concat());
        if text != expected {
            let place = text
                .bytes()
                .zip(expected.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let near = |text: &str| {
                let bytes =
                    &text.as_bytes()[place.saturating_sub(200)..(place + 200).min(text.len())];
                String::from_utf8_lossy(bytes).into_owned()
            };
            panic!(
                "{command} {names:?}\nrob: {}\nrust: {}",
                near(&text),
                near(&expected)
            );
        }
    }
}
