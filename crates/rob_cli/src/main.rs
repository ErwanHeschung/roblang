//! The `rob` command.
//!
//! Exit codes: 0 when all is well, 1 when the program has errors, 2 when the command could
//! not run.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod explain;
mod project;
mod run;

use rob_ast::{DeclKind, File};
use rob_codegen::Mode;
use rob_diagnostics::{to_json, to_text, Diagnostic};
use rob_mir::Program;
use rob_ownership::{check as check_ownership, Drops};
use rob_parser::parse_file;
use rob_resolve::{resolve, Resolved};
use rob_types::{check as check_types, Checked};

use project::Project;
use run::Folder;

const USAGE: &str = "\
Usage: rob check [--json] [<file.rob>]
       rob build [--release] [-o <program>] [<file.rob>]
       rob run [--release] [<file.rob>]
       rob test [<file.rob>]
       rob mir [<file.rob>]
       rob explain <code>

check   checks the syntax, the names and the types of a file, and who owns or changes each value
build   makes a program that the computer can run
run     makes the program and runs it
test    runs each 'test \"name\" { ... }' of a file
mir     writes the program in the form that the compiler uses inside (see docs/mir.md)
explain writes the rule behind an error code, such as E0312, with two examples

Without a file, the command is for the project of the current folder: 'rob.toml' has its name, and
'src/main.rob' its code.

  --json    write one JSON object per error, on the standard output
  --release make a program that runs faster. It does not stop at a calculation whose result does not
            fit, and a debugger cannot follow it
  -o        where to write the program: by default 'name' for 'name.rob', in the current folder. For a
            project, 'target/debug/name', or 'target/release/name'
";

const PROGRAM_HAS_ERRORS: u8 = 1;
const COMMAND_FAILED: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let Some((command, args)) = args.split_first() else {
        return refuse_usage();
    };
    let is_help = |arg: &OsString| arg == "--help" || arg == "-h";
    let flags = match command.to_str() {
        Some("--help" | "-h") if args.is_empty() => &[][..],
        Some("check") => &["--json"],
        Some("build") => &["--release", "-o"],
        Some("run") => &["--release"],
        Some("test" | "mir" | "explain") => &[],
        _ => return refuse_usage(),
    };
    if is_help(command) || matches!(args, [arg] if is_help(arg)) {
        print(io::stdout(), USAGE);
        return ExitCode::SUCCESS;
    }
    if command == "explain" {
        return match args {
            [code] if !is_flag(code) => explain_code(&code.to_string_lossy()),
            _ => refuse_usage(),
        };
    }
    let Some(options) = Options::read(args, flags) else {
        return refuse_usage();
    };
    let code = match command.to_str() {
        Some("check") => check(&options),
        Some("build") => build(&options),
        Some("run") => run_program(&options),
        Some("test") => test(&options),
        _ => mir(&options),
    };
    code.unwrap_or_else(|code| code)
}

fn refuse_usage() -> ExitCode {
    print(io::stderr(), USAGE);
    ExitCode::from(COMMAND_FAILED)
}

fn explain_code(code: &str) -> ExitCode {
    match explain::explain(code) {
        Some(text) => {
            print(io::stdout(), &text);
            ExitCode::SUCCESS
        }
        None => fail(format!("no error has the code '{code}'")),
    }
}

/// What follows the name of a command.
#[derive(Default)]
struct Options {
    /// Without a file, the command is for a project.
    file: Option<PathBuf>,
    output: Option<PathBuf>,
    is_release: bool,
    is_json: bool,
}

impl Options {
    /// `None` if they are not valid. Each one can only be there once, and the file comes last.
    fn read(mut args: &[OsString], flags: &[&str]) -> Option<Self> {
        let mut options = Self::default();
        while let Some((arg, rest)) = args.split_first() {
            args = rest;
            if !is_flag(arg) {
                options.file = Some(arg.into());
                return args.is_empty().then_some(options);
            }
            let flag = flags.iter().find(|flag| arg == **flag)?;
            match *flag {
                "--release" if !options.is_release => options.is_release = true,
                "--json" if !options.is_json => options.is_json = true,
                "-o" if options.output.is_none() => {
                    let (name, rest) = args.split_first()?;
                    options.output = Some(name.into());
                    args = rest;
                }
                _ => return None,
            }
        }
        Some(options)
    }

    /// The file to read, and its project if there is no file in the command.
    fn source(&self) -> Result<(PathBuf, Option<Project>), ExitCode> {
        if let Some(file) = &self.file {
            return Ok((file.clone(), None));
        }
        let project = Project::find().map_err(fail)?;
        Ok((project.source(), Some(project)))
    }
}

/// Reports that the command could not run.
fn fail(message: impl AsRef<str>) -> ExitCode {
    print(
        io::stderr(),
        &format!("error: {}\n", message.as_ref().trim_end()),
    );
    ExitCode::from(COMMAND_FAILED)
}

fn is_flag(arg: &OsStr) -> bool {
    arg.to_string_lossy().starts_with('-')
}

/// Ignores write errors, such as a pipe closed by `head`.
fn print(mut stream: impl io::Write, text: &str) {
    let _ = stream.write_all(text.as_bytes());
}

fn read(path: &Path) -> Result<String, ExitCode> {
    fs::read_to_string(path)
        .map_err(|error| fail(format!("cannot read {}: {error}", path.display())))
}

fn check(options: &Options) -> Result<ExitCode, ExitCode> {
    let (path, _) = options.source()?;
    let name = path.display().to_string();
    let source = read(&path)?;
    let errors = analyze(&source).err().unwrap_or_default();
    if options.is_json {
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
    Ok(match errors.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::from(PROGRAM_HAS_ERRORS),
    })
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

fn mir(options: &Options) -> Result<ExitCode, ExitCode> {
    let (path, _) = options.source()?;
    let source = read(&path)?;
    translate(&path, &source, |program| {
        print(io::stdout(), &rob_mir::to_text(program))
    })?;
    Ok(ExitCode::SUCCESS)
}

fn build(options: &Options) -> Result<ExitCode, ExitCode> {
    let (path, project) = options.source()?;
    let is_rob = path.extension().is_some_and(|extension| extension == "rob");
    let output = match (&options.output, project, path.file_stem()) {
        (Some(output), _, _) => output.clone(),
        (None, Some(project), _) => project.program(options.is_release).map_err(fail)?,
        (None, None, Some(name)) if is_rob => name.into(),
        // The program could take the place of the source.
        _ => {
            let name = path.display();
            return Err(fail(format!(
                "'{name}' does not end with '.rob': add '-o <program>'"
            )));
        }
    };
    let source = read(&path)?;
    let (program, _) = translate(&path, &source, |_| ())?;
    make(&path, &source, &program, options.is_release, None, &output)?;
    Ok(ExitCode::SUCCESS)
}

fn run_program(options: &Options) -> Result<ExitCode, ExitCode> {
    let (path, project) = options.source()?;
    let source = read(&path)?;
    let (program, _) = translate(&path, &source, |_| ())?;
    // The program of a file alone does not stay.
    let folder = Folder::new().map_err(fail)?;
    let output = match project {
        Some(project) => project.program(options.is_release).map_err(fail)?,
        None => folder.join("program"),
    };
    make(&path, &source, &program, options.is_release, None, &output)?;
    let code = run::run(&output).map_err(fail)?;
    // The system only keeps this part.
    Ok(ExitCode::from((code & 0xFF) as u8))
}

fn test(options: &Options) -> Result<ExitCode, ExitCode> {
    let (path, _) = options.source()?;
    let source = read(&path)?;
    let (program, tests) = translate(&path, &source, |_| ())?;
    if tests.is_empty() {
        print(
            io::stdout(),
            &format!("{}: no tests found\n", path.display()),
        );
        return Ok(ExitCode::SUCCESS);
    }
    let folder = Folder::new().map_err(fail)?;
    let output = folder.join("tests");
    let names: Vec<&str> = tests.iter().map(|name| &name[..]).collect();
    make(&path, &source, &program, false, Some(&names), &output)?;
    let mut failed = 0;
    run::run_tests(&output, tests.len(), |index, outcome| {
        let mut text = format!("{} ... ", tests[index]);
        match outcome {
            Ok(()) => text += "ok\n",
            Err(written) => {
                failed += 1;
                text += "FAILED\n";
                for line in written.lines() {
                    text += &format!("    {line}\n");
                }
            }
        }
        print(io::stdout(), &text);
    });
    let passed = tests.len() - failed;
    print(
        io::stdout(),
        &format!("\n{passed} passed, {failed} failed\n"),
    );
    Ok(match failed {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::from(PROGRAM_HAS_ERRORS),
    })
}

/// Writes the program that the computer can run.
fn make(
    path: &Path,
    source: &str,
    program: &Program,
    is_release: bool,
    tests: Option<&[&str]>,
    output: &Path,
) -> Result<(), ExitCode> {
    let mode = match is_release {
        true => Mode::Release,
        false => Mode::Debug { path, source },
    };
    let name = path.display();
    rob_codegen::build(program, mode, tests, output).map_err(|error| {
        let lines = error.to_string();
        let lines = lines.lines().map(|line| format!("{name}: {line}\n"));
        print(io::stderr(), &lines.collect::<String>());
        ExitCode::from(match error {
            rob_codegen::Error::Main(_) => PROGRAM_HAS_ERRORS,
            _ => COMMAND_FAILED,
        })
    })
}

/// The MIR of a file and the names of its tests, or the exit code once the errors are written. `show` runs before the MIR is
/// checked.
fn translate(
    path: &Path,
    source: &str,
    show: impl FnOnce(&Program),
) -> Result<(Program, Vec<String>), ExitCode> {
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
        Ok(program) if problems.is_empty() => {
            let functions = file
                .declarations
                .iter()
                .filter_map(|decl| match &decl.kind {
                    DeclKind::Function(function) if function.is_test => Some(function),
                    _ => None,
                });
            let names = functions.map(|function| function.name.text.clone());
            Ok((program, names.collect()))
        }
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
