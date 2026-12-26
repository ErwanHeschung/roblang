//! Makes an executable from machine code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use crate::{failed, Error};

/// The C compiler knows where the system keeps what every executable needs.
const LINKER: &str = "cc";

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
    fs::write(&file, object).map_err(|error| failed(format!("cannot write the code: {error}")))?;
    let mut files = vec![file];
    for (name, code) in [("runtime.c", Some(RUNTIME)), ("unicode.c", more)] {
        let Some(code) = code else { continue };
        let file = folder.0.join(name);
        fs::write(&file, code)
            .map_err(|error| failed(format!("cannot write the code: {error}")))?;
        files.push(file);
    }
    // A name that starts with '-' would be read as an option.
    let executable = match executable.is_relative() {
        true => Path::new(".").join(executable),
        false => executable.to_owned(),
    };
    let output = Command::new(LINKER)
        .args(["-std=c11", "-O2"])
        .args(parts.iter().flat_map(|part| part.args()))
        .args(&files)
        .arg("-o")
        .arg(&executable)
        .arg("-lm")
        .args(parts.iter().filter_map(|part| part.library()))
        .output()
        .map_err(|error| {
            failed(format!(
                "cannot run '{LINKER}', which links programs: {error}"
            ))
        })?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stderr);
    Err(failed(format!(
        "'{LINKER}' cannot link the program:\n{}",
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
