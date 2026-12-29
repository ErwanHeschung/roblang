//! The LLVM code that both compilers write for the same programs.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use rob_codegen::Mode;
use rob_mir::Program;

use super::simple::PROGRAMS;
use super::{lowered, parallel, run, Texts};

/// Compares each function that the compiler in Rob can translate. There must be at least `least` of
/// them, and each function of `PROGRAMS` must be translated.
pub fn compare(folder: &Path, programs: &[Texts], least: usize) {
    let own = PROGRAMS.iter();
    let own = own.map(|text| vec![("a.rob".to_owned(), (*text).to_owned())]);
    let own: Vec<_> = own.collect();
    let numbered: Vec<_> = programs.iter().chain(&own).enumerate().collect();
    let parts: Vec<_> = numbered.chunks(20).collect();
    let results = parallel(&parts, |part| compare_part(folder, part, programs.len()));
    let count: usize = results.iter().sum();
    assert!(count >= least, "only {count} functions");
}

/// The programs from `strict` on have only what is translated.
fn compare_part(folder: &Path, programs: &[(usize, &Texts)], strict: usize) -> usize {
    let mut count = 0;
    let written = run(folder, programs, "llvm");
    for ((number, program), written) in programs.iter().zip(written) {
        let is_strict = *number >= strict;
        let Some((source, files, Ok(program))) = lowered("llvm", number, program) else {
            assert!(!is_strict, "llvm/{number} has errors");
            continue; // the compiler in Rust refuses it
        };
        let (files, source) = (&files, &source[..]);
        let modes = [Mode::Debug { files, source }, Mode::Release];
        for (title, mode) in ["debug", "release"].into_iter().zip(modes) {
            let place = format!("llvm/{number}, {title}");
            let mark = format!("//// {title}\n");
            let (_, written) = written.split_once(&mark).expect(&place);
            let written = written.split("//// release\n").next().unwrap();
            count += compare_program(&place, &program, written, mode, is_strict);
        }
    }
    count
}

fn compare_program(
    place: &str,
    program: &Program,
    written: &str,
    mode: Mode,
    is_strict: bool,
) -> usize {
    let (code, skipped) = written
        .split_once("\n//// skipped")
        .unwrap_or((written, ""));
    let is_whole = skipped.is_empty();
    assert!(is_whole || !is_strict, "{place}: skipped{skipped}");
    let expected = match rob_codegen::code(program, mode) {
        Ok(expected) => Module::new(&expected),
        Err(error) => {
            assert!(!is_whole, "{place}: only Rust says '{error}'");
            return 0;
        }
    };
    let found = match rob_codegen::read_code(code) {
        Ok(found) => Module::new(&found),
        Err(error) => panic!("{place}: {error}"),
    };
    let mut count = 0;
    for (name, code) in &found.parts {
        let is_ours = name.trim_start_matches(['@', '"']).starts_with("rob.");
        let start = code.lines().next().unwrap_or_default();
        if is_ours && (start.starts_with("declare") || start.contains(" = external ")) {
            // Another function uses it, but it is not translated yet.
            assert!(!is_whole, "{place}: {name} has no code");
            continue;
        }
        let Some(expected) = expected.parts.get(name) else {
            panic!("{place}: '{name}' is only in Rob\n{code}");
        };
        let different = || difference(code, expected);
        assert!(code == expected, "{place}: {name}\n{}", different());
        count += usize::from(code.starts_with("define"));
    }
    let mut others = expected.parts.keys();
    let other = others.find(|name| !found.parts.contains_key(*name));
    assert!(
        other.is_none() || !is_whole,
        "{place}: '{other:?}' is only in Rust"
    );
    count
}

/// The lines around the first one that is not the same.
fn difference(rob: &str, rust: &str) -> String {
    let same = rob.lines().zip(rust.lines()).take_while(|(a, b)| a == b);
    let first = same.count().saturating_sub(12);
    let near = |text: &str| {
        text.lines()
            .skip(first)
            .take(30)
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("rob:\n{}\nrust:\n{}", near(rob), near(rust))
}

/// What a module declares and defines, by name. The names that the compilers choose for values,
/// blocks and constants are not kept: each value has its place in the function, and each constant is
/// replaced by what it contains. What a debugger needs follows each function that uses it.
struct Module {
    parts: BTreeMap<String, String>,
}

impl Module {
    fn new(code: &str) -> Self {
        let mut names: BTreeMap<&str, String> = BTreeMap::new();
        let mut parts = BTreeMap::new();
        for line in code.lines() {
            let is_hidden = ["@fixed", "!", "attributes #"];
            if is_hidden.iter().any(|start| line.starts_with(start)) {
                if let Some((name, value)) = line.split_once(" = ") {
                    let name = name.strip_prefix("attributes ").unwrap_or(name);
                    names.insert(name, without_folder(value));
                }
            }
        }
        for name in ["!llvm.module.flags", "!llvm.dbg.cu"] {
            if let Some(content) = names.get(name) {
                let mut values = BTreeMap::new();
                let text = replaced(content, &names, Some(&mut values)) + "\n";
                parts.insert(name.to_owned(), text + &nodes(&names, &mut values, true));
            }
        }
        let mut lines = code.lines();
        while let Some(line) = lines.next() {
            let is_function = line.starts_with("define ");
            if !is_function && !line.starts_with("declare ") && !line.starts_with('@') {
                continue;
            }
            let name = global_name(line);
            if name.starts_with("@fixed") {
                continue;
            }
            let mut text = String::new();
            if !is_function {
                text = replaced(line, &names, None);
            } else {
                let mut values = BTreeMap::new();
                text += &replaced(line, &names, Some(&mut values));
                text += "\n";
                for line in lines.by_ref().take_while(|line| *line != "}") {
                    // Blocks have a comment with those that lead to them.
                    let block = line.split_once(" ;").filter(|_| !line.starts_with(' '));
                    let line = block.map_or(line, |(block, _)| block.trim_end());
                    text += &replaced(line, &names, Some(&mut values));
                    text += "\n";
                }
                text += &nodes(&names, &mut values, false);
            }
            parts.insert(name.to_owned(), text);
        }
        Self { parts }
    }
}

/// The compilers do not start from the same folder.
fn without_folder(node: &str) -> String {
    let start = "directory: \"";
    let Some((before, after)) = node.split_once(start) else {
        return node.to_owned();
    };
    let after = after.split_once('"').unwrap().1;
    format!("{before}{start}\"{after}")
}

/// What the nodes in `values` contain, and those that they use. They can lead to each other. The one of
/// the whole program is only described if `is_whole`.
fn nodes(
    names: &BTreeMap<&str, String>,
    values: &mut BTreeMap<String, usize>,
    is_whole: bool,
) -> String {
    let mut out = String::new();
    let known = values.iter().filter(|(name, _)| name.starts_with('!'));
    let mut waiting: BTreeMap<usize, String> = known
        .map(|(name, number)| (*number, name.clone()))
        .collect();
    while let Some((number, name)) = waiting.pop_first() {
        let content = &names[&name[..]];
        let content = match is_whole || !content.contains("!DICompileUnit(") {
            true => {
                let first = values.len();
                let text = replaced(content, names, Some(values));
                for used in content.split('!').skip(1) {
                    let used = &format!("!{used}")[..];
                    let used = &used[..name_length(used)];
                    if let Some(number) = values.get(used).filter(|number| **number >= first) {
                        waiting.insert(*number, used.to_owned());
                    }
                }
                text
            }
            false => "the program".to_owned(),
        };
        writeln!(out, "!{number} = {content}").unwrap();
    }
    out
}

/// The first name of the program in a line, such as `@"rob.f(Int)"`.
fn global_name(line: &str) -> &str {
    let start = line.find('@').unwrap();
    &line[start..start + name_length(&line[start..])]
}

/// The size of the name at the start of the text, after its first character.
fn name_length(text: &str) -> usize {
    if text[1..].starts_with('"') {
        return text[2..].find('"').map_or(text.len(), |end| end + 3);
    }
    let is_name = |c: char| c.is_ascii_alphanumeric() || "._$-".contains(c);
    text[1..]
        .find(|c| !is_name(c))
        .map_or(text.len(), |end| end + 1)
}

/// Puts what the constants contain in place of their names, and numbers the `values` of a function
/// from their first use.
fn replaced(
    line: &str,
    names: &BTreeMap<&str, String>,
    mut values: Option<&mut BTreeMap<String, usize>>,
) -> String {
    let mut out = String::new();
    let mut rest = line;
    if let Some(values) = values.as_deref_mut() {
        // The name of a block, where it starts.
        if let Some(label) = line.strip_suffix(':').filter(|_| !line.starts_with(' ')) {
            let next = values.len();
            return format!("%{}:", values.entry(format!("%{label}")).or_insert(next));
        }
    }
    while let Some(at) = rest.find(['%', '@', '!', '#', '"']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // A text: its characters are not names.
        let size = match rest.starts_with('"') {
            true => rest[1..].find('"').map_or(rest.len(), |end| end + 2),
            false => name_length(rest),
        };
        let name = &rest[..size];
        rest = &rest[size..];
        match (names.get(name), values.as_deref_mut()) {
            (Some(_), Some(values)) if name.starts_with('!') => {
                let next = values.len();
                let number = values.entry(name.to_owned()).or_insert(next);
                out.push_str(&format!("!{number}"));
            }
            (Some(content), _) => {
                out.push('[');
                out.push_str(&replaced(content, names, None));
                out.push(']');
            }
            (None, Some(values)) if name.starts_with('%') => {
                let next = values.len();
                let number = values.entry(name.to_owned()).or_insert(next);
                out.push_str(&format!("%{number}"));
            }
            _ => out.push_str(name),
        }
    }
    out + rest
}
