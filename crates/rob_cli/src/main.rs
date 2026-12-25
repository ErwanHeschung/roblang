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

use rob_diagnostics::{to_json, to_text, Diagnostic};
use rob_parser::parse_file;
use rob_resolve::resolve;

const USAGE: &str = "\
Usage: rob check [--json] <file.rob>

Checks the syntax and the names of a file. Types and ownership are not checked yet.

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

fn check(path: &Path, json: bool) -> ExitCode {
    let name = path.display().to_string();
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            print(
                io::stderr(),
                &format!("error: cannot read {name}: {error}\n"),
            );
            return ExitCode::from(COMMAND_FAILED);
        }
    };
    let errors = errors(&source);
    if json {
        let mut out = String::new();
        for error in &errors {
            out.push_str(&to_json(&name, &source, error));
            out.push('\n');
        }
        print(io::stdout(), &out);
    } else if errors.is_empty() {
        print(
            io::stdout(),
            &format!("{name}: syntax and names are valid\n"),
        );
    } else {
        let mut out = String::new();
        for error in &errors {
            out.push_str(&to_text(&name, &source, error));
            out.push('\n');
        }
        let plural = if errors.len() == 1 { "" } else { "s" };
        let _ = writeln!(out, "{name}: {} error{plural}", errors.len());
        print(io::stderr(), &out);
    }
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(PROGRAM_HAS_ERRORS)
    }
}

/// Names are only checked when the syntax is valid. Otherwise, a declaration that could not
/// be read would make its uses look wrong too.
fn errors(source: &str) -> Vec<Diagnostic> {
    let parsed = parse_file(source);
    if parsed.errors.is_empty() {
        return resolve(source, &parsed.file).errors;
    }
    let errors = parsed.errors.iter();
    errors.map(|error| error.to_diagnostic(source)).collect()
}
