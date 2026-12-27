//! Makes an executable from machine code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use crate::{cache, failed, Error};

/// The C compiler knows where the system keeps what every executable needs.
const COMPILER: &str = "cc";

const OPTIONS: [&str; 2] = ["-std=c11", "-O2"];

const RUNTIME: &str = include_str!("../runtime/runtime.c");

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
        // Before version 2.34 of the C library, `dlopen` was in its own file.
        matches!(self, Part::Http).then_some("-ldl")
    }
}

/// `more` is C code that this program needs.
pub(crate) fn link(
    object: &[u8],
    more: Option<&str>,
    parts: &[Part],
    executable: &Path,
) -> Result<(), Error> {
    let folder = folder()?;
    let file = folder.0.join("program.o");
    write(&file, object)?;
    let args: Vec<&str> = parts.iter().flat_map(|part| part.args()).copied().collect();
    let codes = [("runtime", Some(RUNTIME)), ("unicode", more)];
    let codes = codes.into_iter();
    let codes: Vec<_> = codes
        .filter_map(|(name, code)| Some((name, code?)))
        .collect();
    let mut kept = Vec::new();
    let mut files = vec![file];
    for (name, code) in &codes {
        let (object, is_kept) = compile(&folder.0, name, &args, code, true)?;
        if is_kept {
            kept.push(object.clone());
        }
        files.push(object);
    }
    let linked = executable_from(&files, &args, parts, executable);
    if linked.is_ok() || kept.is_empty() {
        return linked;
    }
    // Something else could have damaged what was kept.
    files.truncate(1);
    for (name, code) in &codes {
        files.push(compile(&folder.0, name, &args, code, false)?.0);
    }
    executable_from(&files, &args, parts, executable)
}

fn write(file: &Path, content: &[u8]) -> Result<(), Error> {
    fs::write(file, content).map_err(|error| failed(format!("cannot write the code: {error}")))
}

/// The machine code of a C file, and whether it comes from an earlier program.
fn compile(
    folder: &Path,
    name: &str,
    args: &[&str],
    code: &str,
    can_reuse: bool,
) -> Result<(PathBuf, bool), Error> {
    let mut all = OPTIONS.to_vec();
    all.extend(args);
    let place = cache::place(COMPILER, &all, code);
    if let Some(place) = place.iter().find(|place| can_reuse && place.is_file()) {
        return Ok((place.clone(), true));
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
        cache::keep(&object, &place);
    }
    Ok((object, false))
}

fn executable_from(
    files: &[PathBuf],
    args: &[&str],
    parts: &[Part],
    executable: &Path,
) -> Result<(), Error> {
    // A name that starts with '-' would be read as an option.
    let executable = match executable.is_relative() {
        true => Path::new(".").join(executable),
        false => executable.to_owned(),
    };
    let mut command = Command::new(COMPILER);
    command.args(args).args(files).arg("-o").arg(&executable);
    command.arg("-lm");
    command.args(parts.iter().filter_map(|part| part.library()));
    run(&mut command, "link")
}

fn run(command: &mut Command, action: &str) -> Result<(), Error> {
    let output = command.output().map_err(|error| {
        failed(format!(
            "cannot run '{COMPILER}', which links programs: {error}"
        ))
    })?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stderr);
    Err(failed(format!(
        "'{COMPILER}' cannot {action} the program:\n{}",
        reason.trim_end()
    )))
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
