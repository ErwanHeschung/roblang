//! The `rob` command.
//!
//! Exit codes: 0 when all is well, 1 when the program has errors, 2 when the command could
//! not run.

use std::collections::HashMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod complete;
mod cursor;
mod doc;
mod explain;
mod lsp;
mod navigate;
mod packages;
mod project;
mod run;
mod sources;
mod terminal;

use rob_ast::{DeclKind, File};
use rob_codegen::Mode;
use rob_diagnostics::{to_json, to_text, Applicability, Diagnostic, Edit};
use rob_mir::Program;
use rob_ownership::{check as check_ownership, Drops};
use rob_resolve::{resolve_files, Resolved};
use rob_types::{check as check_types, Checked};

use project::Project;
use run::Folder;
use sources::{read_saved, shown, Sources};

const USAGE: &str = "\
Usage: rob new [<folder>]
       rob check [--fix] [--json] [<file.rob>]
       rob build [--release] [-o <program>] [<file.rob>]
       rob run [--release] [<file.rob>] [-- <arguments>]
       rob test [<file.rob>]
       rob fmt [--check] [<file.rob>]
       rob add <address or folder>
       rob remove <name>
       rob update [<name>]
       rob mir [<file.rob>]
       rob explain <code>
       rob bind <header.h> [<name>...]
       rob doc [<name>]
       rob guide
       rob lsp
       rob --version

new     makes a project that can already run. Its name is the one of its folder. Without
        a folder, it asks for what it needs
check   checks the syntax, the names and the types of a file, and who owns or changes each value
build   makes a program that the computer can run
run     makes the program and runs it. What follows '--' is for the program
test    runs each 'test \"name\" { ... }' of a file
fmt     writes the code again in the style of the language, and names the files that change
add     lets the project use the code of another one: the last version of a git address, such as
        'https://github.com/ada/json', or a folder
remove  removes a dependency of the project
update  takes the last version of each dependency that does not break the project, or of one
mir     writes the program in the form that the compiler uses inside (see docs/mir.md)
explain writes the rule behind an error code, such as E0312, with two examples
bind    writes the 'native' functions of a C library from its header, such as 'sqlite3.h', to put in
        a file. With names, only for these functions and constants
doc     writes what the standard library says about a name, such as 'List', 'List.get' or 'println'.
        Without a name, it writes all of them
guide   writes a short guide to the language, also made for AI agents
lsp     answers an editor, which starts it to show the errors while you type

Without a file, the command is for the project of the current folder: 'rob.toml' has its name, and
'src' its files. The program starts in 'src/main.rob'.

  --check   only name the files that are not in the style, and end with the code 1 if there is one
  --fix     apply the fixes that need no review, then show the errors that remain
  --json    write one JSON object per error, on the standard output
  --release make a program that runs faster. It does not stop at a calculation whose result does not
            fit, and a debugger cannot follow it
  -o        where to write the program: by default 'name' for 'name.rob', in the current folder. For a
            project, 'target/debug/name', or 'target/release/name'
";

const PROGRAM_HAS_ERRORS: u8 = 1;
const COMMAND_FAILED: u8 = 2;
const MAX_FIX_ROUNDS: usize = 50;

fn main() -> ExitCode {
    // Windows gives 1 MiB to the first thread, which is not enough for a code with many levels.
    let work = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(command);
    match work.map(std::thread::JoinHandle::join) {
        Ok(Ok(code)) => code,
        // The panic is already written.
        Ok(Err(_)) => ExitCode::from(101),
        Err(error) => fail(format!("cannot start: {error}")),
    }
}

fn command() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let Some((command, args)) = args.split_first() else {
        return refuse_usage();
    };
    let is_help = |arg: &OsString| arg == "--help" || arg == "-h";
    let flags = match command.to_str() {
        Some("--help" | "-h" | "--version") if args.is_empty() => &[][..],
        Some("check") => &["--fix", "--json"],
        Some("build") => &["--release", "-o"],
        Some("run") => &["--release"],
        Some("fmt") => &["--check"],
        Some(
            "new" | "add" | "remove" | "update" | "bind" | "test" | "mir" | "explain" | "doc"
            | "guide" | "lsp",
        ) => &[],
        _ => return refuse_usage(),
    };
    if command == "--version" {
        print(
            io::stdout(),
            concat!("rob ", env!("CARGO_PKG_VERSION"), "\n"),
        );
        return ExitCode::SUCCESS;
    }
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
    if command == "doc" || command == "guide" {
        let text = match args {
            [] if command == "guide" => doc::guide().to_owned(),
            [] => doc::names(),
            [name] if command == "doc" && !is_flag(name) => {
                let name = name.to_string_lossy();
                match doc::doc(&name) {
                    Some(text) => text,
                    None => {
                        return fail(format!(
                            "the standard library has no '{name}': 'rob doc' writes all its names"
                        ))
                    }
                }
            }
            _ => return refuse_usage(),
        };
        print(io::stdout(), &text);
        return ExitCode::SUCCESS;
    }
    if command == "bind" {
        return match args {
            [header, names @ ..] if !args.iter().any(|arg| is_flag(arg)) => {
                let text = |arg: &OsString| arg.to_string_lossy().into_owned();
                let names: Vec<String> = names.iter().map(text).collect();
                match rob_bind::bind(&text(header), &names) {
                    Ok(code) => {
                        print(io::stdout(), &code);
                        ExitCode::SUCCESS
                    }
                    Err(error) => fail(error),
                }
            }
            _ => refuse_usage(),
        };
    }
    if command == "lsp" {
        return match args {
            [] => lsp::serve().map_or_else(fail, |()| ExitCode::SUCCESS),
            _ => refuse_usage(),
        };
    }
    if command == "add" || command == "remove" || command == "update" {
        if args.iter().any(|arg| is_flag(arg)) {
            return refuse_usage();
        }
        let names: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
        let done = match (command.to_str(), &names[..]) {
            (Some("add"), [place]) => packages::add(place),
            (Some("remove"), [name]) => packages::remove(name),
            (Some("update"), []) => packages::update(None),
            (Some("update"), [name]) => packages::update(Some(name)),
            _ => return refuse_usage(),
        };
        return done.map_or_else(fail, |text| {
            print(io::stdout(), &text);
            ExitCode::SUCCESS
        });
    }
    if command == "new" {
        return match args {
            [] if terminal::can_ask() => ask_new_project(),
            [folder] if !is_flag(folder) => new_project(Path::new(folder)),
            _ => refuse_usage(),
        };
    }
    // What follows `--` belongs to the program.
    let (args, given) = match args.iter().position(|arg| arg == "--") {
        Some(index) if command == "run" => (&args[..index], &args[index + 1..]),
        _ => (args, &[][..]),
    };
    let Some(options) = Options::read(args, flags) else {
        return refuse_usage();
    };
    let code = match command.to_str() {
        Some("check") => check(&options),
        Some("build") => build(&options),
        Some("run") => run_program(&options, given),
        Some("test") => test(&options),
        Some("fmt") => format(&options),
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

fn new_project(folder: &Path) -> ExitCode {
    if let Err(error) = Project::create(folder, true) {
        return fail(error);
    }
    let name = shown(folder);
    let next = format!("cd {name} && rob run");
    if terminal::is_used() {
        terminal::title("rob new");
        terminal::success(&format!("Created {name}"));
        terminal::end(&format!("To run it: {next}"));
    } else {
        let text = format!("created '{name}'. To run it: {next}\n");
        print(io::stdout(), &text);
    }
    ExitCode::SUCCESS
}

fn ask_new_project() -> ExitCode {
    terminal::title("rob new");
    let Ok(answers) = terminal::ask_new_project() else {
        // The question already shows that it was cancelled.
        return ExitCode::from(COMMAND_FAILED);
    };
    let name = &answers.folder;
    if let Err(error) = Project::create(Path::new(name), answers.has_example) {
        terminal::cancel(&error);
        return ExitCode::from(COMMAND_FAILED);
    }
    terminal::end(&format!("Done. To run it: cd {name} && rob run"));
    ExitCode::SUCCESS
}

/// What follows the name of a command.
#[derive(Default)]
struct Options {
    /// Without a file, the command is for a project.
    file: Option<PathBuf>,
    output: Option<PathBuf>,
    is_release: bool,
    is_json: bool,
    is_check: bool,
    is_fix: bool,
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
                "--check" if !options.is_check => options.is_check = true,
                "--fix" if !options.is_fix => options.is_fix = true,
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

    /// The files to read, and their project if there is no file in the command.
    fn sources(&self) -> Result<(Sources, Option<Project>), ExitCode> {
        if let Some(file) = &self.file {
            return Ok((Sources::file(file, &read_saved).map_err(fail)?, None));
        }
        let project = Project::find().map_err(fail)?;
        Ok((
            Sources::project(&project, &read_saved).map_err(fail)?,
            Some(project),
        ))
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

fn check(options: &Options) -> Result<ExitCode, ExitCode> {
    let (mut sources, project) = options.sources()?;
    let mut errors = analyze(&sources).err().unwrap_or_default();
    if options.is_fix {
        let count;
        (sources, errors, count) = fix(sources, errors, project.as_ref())?;
        if !options.is_json {
            let plural = if count == 1 { "fix" } else { "fixes" };
            let name = &sources.name;
            print(io::stdout(), &format!("{name}: {count} {plural} applied\n"));
        }
    }
    if options.is_json {
        let mut out = String::new();
        for error in &errors {
            out.push_str(&to_json(&sources.files, &sources.text, error));
            out.push('\n');
        }
        print(io::stdout(), &out);
    } else if errors.is_empty() {
        print(
            io::stdout(),
            &format!("{}: no errors found\n", sources.name),
        );
    } else {
        print_errors(&sources, &errors);
    }
    Ok(match errors.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::from(PROGRAM_HAS_ERRORS),
    })
}

/// Applies the fixes that need no review, and writes the files. Returns the program and the errors
/// that remain, and the number of fixes.
fn fix(
    mut sources: Sources,
    mut errors: Vec<Diagnostic>,
    project: Option<&Project>,
) -> Result<(Sources, Vec<Diagnostic>, usize), ExitCode> {
    let mut changed: HashMap<PathBuf, String> = HashMap::new();
    let mut count = 0;
    // The next stage of the compiler can find other errors, and two fixes can touch each other. A
    // wrong pair of fixes that undo each other must still stop.
    for _ in 0..MAX_FIX_ROUNDS {
        let edits = safe_edits(&sources, &errors);
        if edits.is_empty() {
            break;
        }
        count += edits.len();
        let edits: Vec<_> = edits.into_iter().flatten().collect();
        changed.extend(sources.edited(&edits));
        let read = |path: &Path| match changed.get(path) {
            Some(text) => Ok(text.clone()),
            None => read_saved(path),
        };
        sources = match project {
            Some(project) => Sources::project(project, &read),
            None => Sources::file(Path::new(&sources.name), &read),
        }
        .map_err(fail)?;
        errors = analyze(&sources).err().unwrap_or_default();
    }
    for (path, text) in &changed {
        let written = fs::write(path, text);
        written.map_err(|error| fail(format!("cannot write {}: {error}", shown(path))))?;
    }
    Ok((sources, errors, count))
}

/// The changes of each error that has only one safe fix. Those that touch another one wait.
fn safe_edits<'a>(sources: &Sources, errors: &'a [Diagnostic]) -> Vec<&'a [Edit]> {
    let mut chosen: Vec<&[Edit]> = Vec::new();
    let is_own = |error: &&Diagnostic| sources.dependency(error.span.start).is_none();
    for error in errors.iter().filter(is_own) {
        let mut safe = error
            .fixes
            .iter()
            .filter(|fix| fix.applicability == Applicability::Safe);
        let (Some(fix), None) = (safe.next(), safe.next()) else {
            continue;
        };
        let touches = |a: &Edit| {
            let mut others = chosen.iter().copied().flatten();
            others.any(|b| a.span.start <= b.span.end && b.span.start <= a.span.end)
        };
        if !fix.edits.is_empty() && !fix.edits.iter().any(touches) {
            chosen.push(&fix.edits);
        }
    }
    chosen
}

fn print_errors(sources: &Sources, errors: &[Diagnostic]) {
    let mut out = String::new();
    for error in errors {
        let text = to_text(&sources.files, &sources.text, error);
        out.push_str(&terminal::color_error(&text));
        out.push('\n');
    }
    let plural = if errors.len() == 1 { "" } else { "s" };
    let _ = writeln!(out, "{}: {} error{plural}", sources.name, errors.len());
    print(io::stderr(), &out);
}

fn mir(options: &Options) -> Result<ExitCode, ExitCode> {
    let (sources, _) = options.sources()?;
    translate(&sources, |program| {
        print(io::stdout(), &rob_mir::to_text(program))
    })?;
    Ok(ExitCode::SUCCESS)
}

fn build(options: &Options) -> Result<ExitCode, ExitCode> {
    let (sources, project) = options.sources()?;
    let path = options.file.as_deref().unwrap_or(Path::new(""));
    let is_rob = path.extension().is_some_and(|extension| extension == "rob");
    let output = match (&options.output, project, path.file_stem()) {
        (Some(output), _, _) => run::executable(output),
        (None, Some(project), _) => project.program(options.is_release).map_err(fail)?,
        (None, None, Some(name)) if is_rob => run::executable(Path::new(name)),
        // The program could take the place of the source.
        _ => {
            let name = shown(path);
            return Err(fail(format!(
                "'{name}' does not end with '.rob': add '-o <program>'"
            )));
        }
    };
    let (program, _) = translate(&sources, |_| ())?;
    let is_release = options.is_release;
    make(&sources, &program, is_release, None, &output)?;
    Ok(ExitCode::SUCCESS)
}

fn run_program(options: &Options, given: &[OsString]) -> Result<ExitCode, ExitCode> {
    let (sources, project) = options.sources()?;
    let (program, _) = translate(&sources, |_| ())?;
    // The program of a file alone does not stay.
    let folder = Folder::new().map_err(fail)?;
    let output = match project {
        Some(project) => project.program(options.is_release).map_err(fail)?,
        None => run::executable(&folder.join("program")),
    };
    let is_release = options.is_release;
    make(&sources, &program, is_release, None, &output)?;
    let code = run::run(&output, given).map_err(fail)?;
    // The system only keeps this part.
    Ok(ExitCode::from((code & 0xFF) as u8))
}

fn test(options: &Options) -> Result<ExitCode, ExitCode> {
    let (sources, _) = options.sources()?;
    let (program, tests) = translate(&sources, |_| ())?;
    if tests.is_empty() {
        print(io::stdout(), &format!("{}: no tests found\n", sources.name));
        return Ok(ExitCode::SUCCESS);
    }
    let folder = Folder::new().map_err(fail)?;
    let output = run::executable(&folder.join("tests"));
    let names: Vec<&str> = tests.iter().map(|name| &name[..]).collect();
    make(&sources, &program, false, Some(&names), &output)?;
    let mut failed = 0;
    let is_terminal = terminal::is_used();
    if is_terminal {
        terminal::title("rob test");
    }
    run::run_tests(&output, tests.len(), |index, outcome| {
        failed += usize::from(outcome.is_err());
        if is_terminal {
            return terminal::test(&tests[index], outcome);
        }
        let mut text = format!("{} ... ", tests[index]);
        match outcome {
            Ok(()) => text += "ok\n",
            Err(written) => {
                text += "FAILED\n";
                for line in written.lines() {
                    text += &format!("    {line}\n");
                }
            }
        }
        print(io::stdout(), &text);
    });
    let passed = tests.len() - failed;
    match is_terminal {
        true => terminal::end_tests(passed, failed),
        false => print(
            io::stdout(),
            &format!("\n{passed} passed, {failed} failed\n"),
        ),
    }
    Ok(match failed {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::from(PROGRAM_HAS_ERRORS),
    })
}

/// Writes each file again in the style of the language. If one has an error, none changes.
fn format(options: &Options) -> Result<ExitCode, ExitCode> {
    let sources = match &options.file {
        Some(file) => Sources::file(file, &read_saved),
        None => Project::find().and_then(|project| Sources::own(&project, &read_saved)),
    };
    let sources = sources.map_err(fail)?;
    let mut changed = Vec::new();
    for (name, text) in sources.each() {
        match rob_fmt::format(text) {
            Ok(new) if new == text => {}
            Ok(new) => changed.push((name, new)),
            Err(rob_fmt::Error::Syntax(_)) => {
                print_errors(&sources, &sources.parse().err().unwrap_or_default());
                return Err(ExitCode::from(PROGRAM_HAS_ERRORS));
            }
            Err(rob_fmt::Error::Changed) => {
                let message = "bug of the compiler: the new text would be another program";
                return Err(fail(format!("{name}: {message}")));
            }
        }
    }
    for (name, new) in &changed {
        if !options.is_check {
            let written = fs::write(name, new);
            written.map_err(|error| fail(format!("cannot write {name}: {error}")))?;
        }
        print(io::stdout(), &format!("{name}\n"));
    }
    Ok(match options.is_check && !changed.is_empty() {
        true => ExitCode::from(PROGRAM_HAS_ERRORS),
        false => ExitCode::SUCCESS,
    })
}

/// Writes the program that the computer can run.
fn make(
    sources: &Sources,
    program: &Program,
    is_release: bool,
    tests: Option<&[&str]>,
    output: &Path,
) -> Result<(), ExitCode> {
    let mode = match is_release {
        true => Mode::Release,
        false => Mode::Debug {
            files: &sources.files,
            source: &sources.text,
        },
    };
    let (name, libraries) = (&sources.name, &sources.libraries);
    rob_codegen::build(program, mode, tests, libraries, output).map_err(|error| {
        let lines = error.to_string();
        let lines = lines.lines().map(|line| format!("{name}: {line}\n"));
        print(io::stderr(), &lines.collect::<String>());
        ExitCode::from(match error {
            rob_codegen::Error::Main(_) => PROGRAM_HAS_ERRORS,
            _ => COMMAND_FAILED,
        })
    })
}

/// The MIR of a program and the names of its tests, or the exit code once the errors are written.
/// `show` runs before the MIR is checked.
fn translate(
    sources: &Sources,
    show: impl FnOnce(&Program),
) -> Result<(Program, Vec<String>), ExitCode> {
    let analyzed = analyze(sources).map_err(|errors| {
        print_errors(sources, &errors);
        ExitCode::from(PROGRAM_HAS_ERRORS)
    })?;
    let Analyzed {
        file,
        resolved,
        checked,
        drops,
    } = &analyzed;
    let program = rob_mir::lower(&sources.text, file, resolved, checked, drops);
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
                let start = item.span.start;
                let name = sources.files.name(sources.files.index(start));
                let line = sources.files.position(&sources.text, start).line;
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
fn analyze(sources: &Sources) -> Result<Analyzed, Vec<Diagnostic>> {
    let stop = |errors: Vec<Diagnostic>| match errors.is_empty() {
        true => Ok(()),
        false => Err(errors),
    };
    let source = &sources.text[..];
    let (files, parsed) = (sources.files.clone(), sources.parse()?);
    let (file, mut resolved) = resolve_files(source, files, parsed, &sources.projects);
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
