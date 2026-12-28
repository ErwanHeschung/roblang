//! The simple code that both compilers write for the same programs.

pub mod llvm;
mod programs;
mod simple;

use std::collections::{BTreeMap, BTreeSet};
use std::env::consts::EXE_SUFFIX;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

use rob_mir::{Function, Program};
use rob_resolve::{resolve_files, Projects};
use rob_span::Files;

pub use programs::PROGRAMS;

use super::{parallel, places, root};

/// The name of what is not a function: the types, the methods of each object, and the constants.
const TABLES: &str = "of the program";

/// The files of a program: their names and their texts.
type Texts = Vec<(String, String)>;

/// Gives the programs to the compiler in Rob, and compares each function that it writes. There must
/// be at least `least` of them.
pub fn compare(folder: &Path, programs: &[Texts], least: usize) {
    let numbered: Vec<_> = programs.iter().enumerate().collect();
    let parts: Vec<_> = numbered.chunks(20).collect();
    let results = parallel(&parts, |programs| compare_part(folder, programs));
    let count: usize = results.iter().sum();
    assert!(count >= least, "only {count} functions");
}

/// Gives programs to a command of the compiler in Rob, and returns what it writes for each one.
fn run(folder: &Path, programs: &[(usize, &Texts)], command: &str) -> Vec<String> {
    let mut arguments = vec![command.to_owned()];
    for file in rob_std::files() {
        let path = root().join("std").join(file.name);
        arguments.push(path.to_str().unwrap().to_owned());
    }
    for (number, program) in programs {
        arguments.push("--".to_owned());
        for (name, text) in *program {
            let path = folder.join(format!("{command}/{number}")).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            arguments.push(format!("{command}/{number}/{name}"));
        }
    }
    let output = Command::new(folder.join(format!("target/debug/compiler{EXE_SUFFIX}")))
        .current_dir(folder)
        .args(&arguments)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    let numbers: Vec<_> = programs.iter().map(|(number, _)| number).collect();
    assert!(output.status.success(), "{numbers:?}: {error}");
    let output = String::from_utf8(output.stdout).unwrap();
    let written = output.split("//// program\n").skip(1).map(str::to_owned);
    let written: Vec<_> = written.collect();
    assert_eq!(written.len(), programs.len());
    written
}

fn compare_part(folder: &Path, programs: &[(usize, &Texts)]) -> usize {
    let written = run(folder, programs, "mir");
    let mut count = 0;
    for ((number, program), written) in programs.iter().zip(written) {
        let Some(expected) = functions(number, program) else {
            continue; // the compiler in Rust refuses it
        };
        if expected.is_empty() {
            assert!(
                written.contains("//// skipped "),
                "mir/{number}: not refused"
            );
            continue;
        }
        let mut found = BTreeSet::new();
        // A function can have this mark in its texts, but not at the start of a line.
        let written = format!("\n{written}");
        for part in written.split("\n//// ").skip(1) {
            let (title, text) = part.split_once('\n').unwrap_or((part, ""));
            let (kind, name) = title.split_once(' ').unwrap();
            let Some(code) = expected.get(name) else {
                panic!("mir/{number}: '{name}' is only in Rob\n{text}");
            };
            found.insert(name);
            assert!(kind != "skipped", "mir/{number}: {name}: {text}");
            count += 1;
            let text = same_texts(text.trim_end());
            let code = same_texts(code.trim_end());
            assert!(
                text == code,
                "mir/{number}: {name}\nrob:\n{text}\nrust:\n{code}"
            );
        }
        let mut others = expected.keys();
        if let Some(name) = others.find(|name| !found.contains(name.as_str())) {
            panic!("mir/{number}: '{name}' is only in Rust");
        }
    }
    count
}

/// Rust hides more characters than Rob: `\u{3000}`.
fn same_texts(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let number = rest
            .strip_prefix("\\u{")
            .and_then(|after| after.split_once('}'));
        if let Some((number, after)) = number {
            let number = u32::from_str_radix(number, 16).unwrap();
            out.push(char::from_u32(number).unwrap());
            rest = after;
        } else {
            out.push_str(&rest[..2]); // `\\` or `\n`
            rest = &rest[2..];
        }
    }
    out + rest
}

/// The simple code of a program, whose files are in the folder `group`. `None` if it has errors, and an
/// error if they are only found here.
fn lowered(group: &str, number: &usize, program: &Texts) -> Option<Result<Program, ()>> {
    let mut all = String::new();
    let mut files = Files::default();
    let mut parsed = Vec::new();
    for (name, text) in program {
        let span = files.add(&mut all, format!("{group}/{number}/{name}"), text);
        let file = rob_parser::parse_file_from(&all, span.start);
        if !file.errors.is_empty() {
            return None;
        }
        parsed.push(file.file);
    }
    let (whole, resolved) = resolve_files(&all, files, parsed, &Projects::default());
    if !resolved.errors.is_empty() {
        return None;
    }
    let checked = rob_types::check(&all, &whole, &resolved);
    if !checked.errors.is_empty() {
        return None;
    }
    let ownership = rob_ownership::check(&all, &whole, &resolved, &checked);
    if !ownership.errors.is_empty() {
        return None;
    }
    let lowered = rob_mir::lower(&all, &whole, &resolved, &checked, &ownership.drops);
    Some(lowered.map_err(|_| ()))
}

/// The functions of a program, by name. `None` if it has errors, and nothing if they are only found here.
fn functions(number: &usize, program: &Texts) -> Option<BTreeMap<String, String>> {
    let Ok(mut lowered) = lowered("mir", number, program)? else {
        return Some(BTreeMap::new());
    };
    let mut all = String::new();
    let mut files = Files::default();
    for (name, text) in program {
        files.add(&mut all, name, text);
    }
    let places = places(&all);
    let describe = |function: Function| {
        let positions = positions(&function, &places);
        let name = function.name.clone();
        let program = Program {
            functions: vec![function],
            ..Program::default()
        };
        (name, rob_mir::to_text(&program) + &positions)
    };
    let functions = std::mem::take(&mut lowered.functions);
    let mut all: BTreeMap<_, _> = functions.into_iter().map(describe).collect();
    all.insert(TABLES.to_owned(), rob_mir::to_text(&lowered));
    Some(all)
}

/// Where the parts of a function come from in the source.
fn positions(function: &Function, places: &[usize]) -> String {
    let show =
        |at: Option<usize>| at.map_or("None".to_owned(), |at| format!("Some({})", places[at]));
    let mut out = format!("at {}", show(function.at));
    for scope in &function.scopes {
        write!(out, " {}..{}", places[scope.start], places[scope.end]).unwrap();
    }
    out += "\nlocals";
    for local in &function.locals {
        write!(out, " {} {}", show(local.at), local.is_owned).unwrap();
    }
    for block in &function.blocks {
        out += "\nblock";
        for statement in &block.statements {
            write!(out, " {}", places[statement.at]).unwrap();
        }
        write!(out, " {}", places[block.end_at]).unwrap();
    }
    out + "\n"
}
