//! Makes an executable from machine code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use crate::{cache, failed, Error};

/// The C compiler knows where the system keeps what every executable needs.
const COMPILER: &str = if cfg!(windows) { "gcc" } else { "cc" };

const OPTIONS: [&str; 2] = ["-std=c11", "-O2"];

#[cfg(not(windows))]
const RUNTIME: &str = include_str!("../runtime/runtime.c");
#[cfg(windows)]
const RUNTIME: &str = concat!(
    include_str!("../runtime/windows.c"),
    "#line 1 \"runtime.c\"\n",
    include_str!("../runtime/runtime.c")
);

/// A folder that is removed at the end, even after an error.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A part of `runtime.c` that only some programs need.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Part {
    Threads,
    Http,
    Server,
    Request,
}

impl Part {
    fn args(self) -> &'static [&'static str] {
        match self {
            Part::Threads => &["-pthread", "-DROB_THREADS"],
            Part::Http => &["-DROB_HTTP"],
            Part::Server => &["-DROB_SERVER"],
            Part::Request => &["-DROB_REQUEST"],
        }
    }

    fn library(self) -> Option<&'static str> {
        match self {
            Part::Http if cfg!(windows) => Some("-lwinhttp"),
            Part::Server if cfg!(windows) => Some("-lws2_32"),
            // Before version 2.34 of the C library, `dlopen` was in its own file.
            Part::Http => Some("-ldl"),
            _ => None,
        }
    }
}

/// `more` is C code that this program needs.
pub(crate) fn link(
    objects: &[Vec<u8>],
    more: Option<&str>,
    parts: &[Part],
    libraries: &[String],
    executable: &Path,
    is_debug: bool,
    can_reuse: bool,
) -> Result<(), Error> {
    let folder = folder()?;
    let mut files = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        let file = folder.0.join(format!("program{index}.o"));
        write(&file, object)?;
        files.push(file);
    }
    let args: Vec<&str> = parts.iter().flat_map(|part| part.args()).copied().collect();
    let codes = [("runtime", Some(RUNTIME)), ("unicode", more)];
    for (name, code) in codes {
        if let Some(code) = code {
            files.push(compile(&folder.0, name, &args, code, can_reuse)?);
        }
    }
    // A name that starts with '-' would be read as an option.
    let executable = match executable.is_relative() {
        true => Path::new(".").join(executable),
        false => executable.to_owned(),
    };
    let mut command = Command::new(COMPILER);
    command.args(&args).args(files).arg("-o").arg(&executable);
    // Before those of the system, which they can need.
    command.args(libraries.iter().map(|name| format!("-l{name}")));
    command.arg("-lm");
    command.args(parts.iter().filter_map(|part| part.library()));
    if cfg!(windows) {
        // The program must also start on a computer without MinGW.
        command.args(["-static-libgcc", "-Wl,-Bstatic,-lpthread,-Bdynamic"]);
        // As much as on the other systems.
        command.arg("-Wl,--stack,8388608");
    }
    run(&mut command, "link")?;
    if cfg!(target_os = "macos") && is_debug {
        // The program only says which objects have what a debugger needs, and they are removed. This
        // puts it next to the program.
        let output = Command::new("dsymutil").arg(&executable).output();
        let is_right = output.is_ok_and(|output| output.status.success());
        if !is_right {
            return Err(failed(
                "'dsymutil' cannot prepare the program for a debugger",
            ));
        }
    }
    Ok(())
}

fn write(file: &Path, content: &[u8]) -> Result<(), Error> {
    fs::write(file, content).map_err(|error| failed(format!("cannot write the code: {error}")))
}

/// The machine code of a C file. It can come from an earlier program.
fn compile(
    folder: &Path,
    name: &str,
    args: &[&str],
    code: &str,
    can_reuse: bool,
) -> Result<PathBuf, Error> {
    let mut all = OPTIONS.to_vec();
    all.extend(args);
    let place = cache::place(COMPILER, &all, code);
    if let Some(place) = place.iter().find(|place| can_reuse && place.is_file()) {
        return Ok(place.clone());
    }
    let source = folder.join(format!("{name}.c"));
    let object = folder.join(format!("{name}.o"));
    write(&source, code.as_bytes())?;
    let mut command = Command::new(COMPILER);
    command
        .args(&all)
        .arg("-c")
        .arg(&source)
        .arg("-o")
        .arg(&object);
    run(&mut command, "compile")?;
    if let Some(place) = place {
        cache::keep(&place, |part| fs::copy(&object, part));
    }
    Ok(object)
}

fn run(command: &mut Command, action: &str) -> Result<(), Error> {
    // The messages of the linker are read below.
    let output = command.env("LC_ALL", "C").output().map_err(|error| {
        failed(format!(
            "cannot run '{COMPILER}', which links programs: {error}"
        ))
    })?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stderr);
    let native = native_problems(&reason);
    if !native.is_empty() {
        return Err(failed(native.join("\n")));
    }
    Err(failed(format!(
        "'{COMPILER}' cannot {action} the program:\n{}",
        reason.trim_end()
    )))
}

/// What the linker does not find for the `native` functions, in the words of Rob.
fn native_problems(reason: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for line in reason.lines() {
        // On Linux, then on macOS, where C adds a '_' to each name.
        let library = line.split_once("cannot find -l").map(|(_, rest)| rest);
        let library =
            library.or_else(|| line.split_once("library '")?.1.strip_suffix("' not found"));
        let function = line
            .split_once("undefined reference to `")
            .map(|(_, name)| name);
        let function = function.or_else(|| {
            line.trim()
                .strip_prefix("\"_")?
                .strip_suffix("\", referenced from:")
        });
        let problem = if let Some(name) = library {
            let name = name.split([':', ' ']).next().unwrap_or(name);
            format!("the C library '{name}' of 'rob.toml' is not installed, or not for developers")
        } else if let Some(name) = function {
            let name = name.trim_end_matches('\'');
            format!(
                "no C library has the 'native' function '{name}': add its library to 'rob.toml', \
                 with 'libraries = [\"...\"]' in '[native]'"
            )
        } else {
            continue;
        };
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }
    problems
}

/// A new folder. It is never one that exists already, which could belong to someone else.
fn folder() -> Result<Folder, Error> {
    let mut number = 0;
    loop {
        let path = std::env::temp_dir().join(format!("rob-{}-{number}", process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(Folder(path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => {
                let path = path.display();
                return Err(failed(format!(
                    "cannot create the folder '{path}': {error}"
                )));
            }
        }
    }
}
