//! The `rob` command.
//!
//! Exit codes: 0 when all is well, 1 when the program has errors, 2 when the command could
//! not run.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use rob_ast::File;
use rob_diagnostics::{to_json, to_text, Diagnostic};
use rob_ownership::{check as check_ownership, Drops};
use rob_parser::parse_file;
use rob_resolve::{resolve, Resolved};
use rob_types::{check as check_types, Checked};

const USAGE: &str = "\
Usage: rob check [--json] <file.rob>
       rob mir <file.rob>

check   checks the syntax, the names and the types of a file, and who owns or changes each value
mir     writes the program in the form that the compiler uses inside (see docs/mir.md)

  --json    write one JSON object per error, on the standard output
";

const PROGRAM_HAS_ERRORS: u8 = 1;
const COMMAND_FAILED: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            print(io::stdout(), USAGE);
            ExitCode::SUCCESS
        }
        [command, path] if command == "check" && !is_flag(path) => check(Path::new(path), false),
        [command, flag, path] if command == "check" && flag == "--json" && !is_flag(path) => {
            check(Path::new(path), true)
        }
        [command, path] if command == "mir" && !is_flag(path) => mir(Path::new(path)),
        [command, flag] if command == "check" && (flag == "--help" || flag == "-h") => {
            print(io::stdout(), USAGE);
            ExitCode::SUCCESS
        }
        _ => {
            print(io::stderr(), USAGE);
            ExitCode::from(COMMAND_FAILED)
        }
    }
}

fn is_flag(arg: &OsStr) -> bool {
    arg.to_string_lossy().starts_with('-')
}

/// Ignores write errors, such as a pipe closed by `head`.
fn print(mut stream: impl io::Write, text: &str) {
    let _ = stream.write_all(text.as_bytes());
}

fn read(path: &Path) -> Result<String, ExitCode> {
    fs::read_to_string(path).map_err(|error| {
        let name = path.display();
        let message = format!("error: cannot read {name}: {error}\n");
        print(io::stderr(), &message);
        ExitCode::from(COMMAND_FAILED)
    })
}

fn check(path: &Path, json: bool) -> ExitCode {
    let name = path.display().to_string();
    let source = match read(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let errors = analyze(&source).err().unwrap_or_default();
    if json {
        let mut out = String::new();
        for error in &errors {
            out.push_str(&to_json(&name, &source, error));
            out.push('\n');
        }
        print(io::stdout(), &out);
    } else if errors.is_empty() {
        print(io::stdout(), &format!("{name}: no errors found\n"));
    } else {
        print_errors(&name, &source, &errors);
    }
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(PROGRAM_HAS_ERRORS)
    }
}

fn print_errors(name: &str, source: &str, errors: &[Diagnostic]) {
    let mut out = String::new();
    for error in errors {
        out.push_str(&to_text(name, source, error));
        out.push('\n');
    }
    let plural = if errors.len() == 1 { "" } else { "s" };
    let _ = writeln!(out, "{name}: {} error{plural}", errors.len());
    print(io::stderr(), &out);
}

fn mir(path: &Path) -> ExitCode {
    let name = path.display().to_string();
    let source = match read(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let program = match analyze(&source) {
        Ok(analyzed) => rob_mir::lower(
            &source,
            &analyzed.file,
            &analyzed.resolved,
            &analyzed.checked,
            &analyzed.drops,
        ),
        Err(errors) => {
            print_errors(&name, &source, &errors);
            return ExitCode::from(PROGRAM_HAS_ERRORS);
        }
    };
    let problems: Vec<String> = match &program {
        Ok(program) => {
            print(io::stdout(), &rob_mir::to_text(program));
            let problems = rob_mir::verify(program).into_iter();
            problems
                .map(|problem| format!("bug of the compiler: {problem}"))
                .collect()
        }
        Err(items) => {
            let items = items.iter().map(|item| {
                let line = source[..item.span.start].matches('\n').count() + 1;
                format!("{name}:{line}: cannot compile {} yet", item.what)
            });
            items.collect()
        }
    };
    if problems.is_empty() {
        return ExitCode::SUCCESS;
    }
    print(io::stderr(), &(problems.join("\n") + "\n"));
    ExitCode::from(COMMAND_FAILED)
}

/// What the stages know about a program without errors.
struct Analyzed {
    file: File,
    resolved: Resolved,
    checked: Checked,
    drops: Drops,
}

/// Each stage only runs when the previous one found no errors. Otherwise, a declaration that
/// could not be read would make its uses look wrong too.
fn analyze(source: &str) -> Result<Analyzed, Vec<Diagnostic>> {
    let stop = |errors: Vec<Diagnostic>| match errors.is_empty() {
        true => Ok(()),
        false => Err(errors),
    };
    let parsed = parse_file(source);
    let errors = parsed.errors.iter();
    stop(errors.map(|error| error.to_diagnostic(source)).collect())?;
    let file = parsed.file;
    let mut resolved = resolve(source, &file);
    stop(std::mem::take(&mut resolved.errors))?;
    let mut checked = check_types(source, &file, &resolved);
    stop(std::mem::take(&mut checked.errors))?;
    let ownership = check_ownership(source, &file, &resolved, &checked);
    stop(ownership.errors)?;
    Ok(Analyzed {
        file,
        resolved,
        checked,
        drops: ownership.drops,
    })
}
