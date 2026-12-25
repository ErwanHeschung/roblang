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

use rob_parser::{parse_file, ParseError};
use rob_span::LineColumn;

const USAGE: &str = "\
Usage: rob check <file.rob>

Reports the syntax errors of a file. Types and ownership are not checked yet.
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
        [command, path] if command == "check" && !is_flag(path) => check(Path::new(path)),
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

fn check(path: &Path) -> ExitCode {
    let name = path.display();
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
    let errors = parse_file(&source).errors;
    if errors.is_empty() {
        print(io::stdout(), &format!("{name}: no syntax errors\n"));
        return ExitCode::SUCCESS;
    }
    let mut out = String::new();
    for error in &errors {
        out.push_str(&render(&name.to_string(), &source, error));
        out.push('\n');
    }
    let plural = if errors.len() == 1 { "" } else { "s" };
    let _ = writeln!(out, "{name}: {} syntax error{plural}", errors.len());
    print(io::stderr(), &out);
    ExitCode::from(PROGRAM_HAS_ERRORS)
}

/// The message, then the line of code with the problem underlined.
fn render(name: &str, source: &str, error: &ParseError) -> String {
    let LineColumn { line, column } = LineColumn::new(source, error.span.start);
    let text = source.lines().nth(line - 1).unwrap_or("");
    let before: String = text.chars().take(column - 1).collect();
    // Tabs are kept, so that the marker lines up whatever their width.
    let padding: String = before
        .chars()
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let left = text.chars().count().saturating_sub(column - 1);
    let width = source[error.span.start..error.span.end].chars().count();
    let marker = "^".repeat(width.min(left).max(1));
    let number = line.to_string();
    let gutter = " ".repeat(number.len());
    format!(
        "{name}:{line}:{column}: error: {}\n {number} | {text}\n {gutter} | {padding}{marker}\n",
        error.kind
    )
}
