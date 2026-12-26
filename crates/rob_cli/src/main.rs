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
use rob_codegen::Mode;
use rob_diagnostics::{to_json, to_text, Diagnostic};
use rob_mir::Program;
use rob_ownership::{check as check_ownership, Drops};
use rob_parser::parse_file;
use rob_resolve::{resolve, Resolved};
use rob_types::{check as check_types, Checked};

const USAGE: &str = "\
Usage: rob check [--json] <file.rob>
       rob build [--release] [-o <program>] <file.rob>
       rob mir <file.rob>

check   checks the syntax, the names and the types of a file, and who owns or changes each value
build   makes a program that the computer can run
mir     writes the program in the form that the compiler uses inside (see docs/mir.md)

  --json    write one JSON object per error, on the standard output
  --release make a program that runs faster. It does not stop at a calculation whose result does not
            fit, and a debugger cannot follow it
  -o        where to write the program: by default 'name' for 'name.rob', in the current folder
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
        [command, flag] if is_command(command) && (flag == "--help" || flag == "-h") => {
            print(io::stdout(), USAGE);
            ExitCode::SUCCESS
        }
        [command, options @ ..] if command == "build" => match build_options(options) {
            Some((path, output, is_release)) => build(path, output, is_release),
            None => refuse_usage(),
        },
        _ => refuse_usage(),
    }
}

fn refuse_usage() -> ExitCode {
    print(io::stderr(), USAGE);
    ExitCode::from(COMMAND_FAILED)
}

/// The source, where to write the program, and whether it must run fast. Each option can only be
/// there once.
fn build_options(options: &[OsString]) -> Option<(&Path, Option<&Path>, bool)> {
    let (path, mut options) = options.split_last().filter(|(path, _)| !is_flag(path))?;
    let mut output = None;
    let mut is_release = false;
    while let Some((flag, rest)) = options.split_first() {
        options = rest;
        if flag == "--release" && !is_release {
            is_release = true;
        } else if flag == "-o" && output.is_none() {
            let (name, rest) = rest.split_first()?;
            output = Some(Path::new(name));
            options = rest;
        } else {
            return None;
        }
    }
    Some((Path::new(path), output, is_release))
}

fn is_command(arg: &OsStr) -> bool {
    ["check", "build", "mir"].iter().any(|name| arg == *name)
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
    let source = match read(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    match translate(path, &source, |program| {
        print(io::stdout(), &rob_mir::to_text(program))
    }) {
        Ok(_) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

fn build(path: &Path, output: Option<&Path>, is_release: bool) -> ExitCode {
    let is_rob = path.extension().is_some_and(|extension| extension == "rob");
    let output = match (output, path.file_stem()) {
        (Some(output), _) => output,
        (None, Some(name)) if is_rob => Path::new(name),
        // The program could take the place of the source.
        _ => {
            let name = path.display();
            let message = format!("error: '{name}' does not end with '.rob': add '-o <program>'\n");
            print(io::stderr(), &message);
            return ExitCode::from(COMMAND_FAILED);
        }
    };
    let source = match read(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let program = match translate(path, &source, |_| ()) {
        Ok(program) => program,
        Err(code) => return code,
    };
    let source = &source;
    let mode = match is_release {
        true => Mode::Release,
        false => Mode::Debug { path, source },
    };
    let Err(error) = rob_codegen::build(&program, mode, output) else {
        return ExitCode::SUCCESS;
    };
    let name = path.display();
    let lines = error.to_string();
    let lines: Vec<String> = lines
        .lines()
        .map(|line| format!("{name}: {line}\n"))
        .collect();
    print(io::stderr(), &lines.concat());
    ExitCode::from(match error {
        rob_codegen::Error::Main(_) => PROGRAM_HAS_ERRORS,
        _ => COMMAND_FAILED,
    })
}

/// The MIR of a file, or the exit code once the errors are written. `show` runs before the MIR is
/// checked.
fn translate(path: &Path, source: &str, show: impl FnOnce(&Program)) -> Result<Program, ExitCode> {
    let name = path.display().to_string();
    let analyzed = analyze(source).map_err(|errors| {
        print_errors(&name, source, &errors);
        ExitCode::from(PROGRAM_HAS_ERRORS)
    })?;
    let Analyzed {
        file,
        resolved,
        checked,
        drops,
    } = &analyzed;
    let program = rob_mir::lower(source, file, resolved, checked, drops);
    let problems: Vec<String> = match &program {
        Ok(program) => {
            show(program);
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
    match program {
        Ok(program) if problems.is_empty() => Ok(program),
        _ => {
            print(io::stderr(), &(problems.join("\n") + "\n"));
            Err(ExitCode::from(COMMAND_FAILED))
        }
    }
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
