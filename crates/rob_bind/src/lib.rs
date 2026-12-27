//! Writes the `native` functions of Rob from a header of C.
//!
//! The C compiler, which makes every Rob program, first opens the files that the header includes and
//! replaces its macros. What remains is simple enough to be read here, without another tool.

mod declaration;
mod token;
mod value;
mod write;

use std::path::Path;
use std::process::{Command, Stdio};

use declaration::Header;

const COMPILER: &str = if cfg!(windows) { "gcc" } else { "cc" };

/// The Rob code for a header, such as `sqlite3.h` or `./mine.h`.
///
/// With `names`, only for these functions and constants, which can also come from the files that it
/// includes. A name that cannot be written is then an error.
pub fn bind(header: &str, names: &[String]) -> Result<String, String> {
    let code = preprocess(header)?;
    let header = Header::read(&code, header);
    write::write(&header, names)
}

/// What the C compiler reads after `#include`. The macros stay in it.
fn preprocess(header: &str) -> Result<String, String> {
    // For C, `\\` has another meaning in a text.
    let header = &match cfg!(windows) {
        true => header.replace('\\', "/"),
        false => header.to_owned(),
    };
    // It becomes a line of C.
    if header.is_empty() || header.contains(['"', '<', '>', '\\', '\n', '\r', '\0']) {
        return Err(format!("'{header}' is not the name of a header"));
    }
    let path = Path::new(header);
    let include = match path.is_file() {
        true => {
            let path = std::path::absolute(path).map_err(|error| error.to_string())?;
            let path = path.to_str().unwrap_or_default();
            let path = match cfg!(windows) {
                true => path.replace('\\', "/"),
                false => path.to_owned(),
            };
            if path.is_empty() || path.contains(['"', '\\', '\n', '\r']) {
                return Err(format!(
                    "the folder of '{header}' has a name that C cannot read"
                ));
            }
            format!("#include \"{path}\"\n")
        }
        false => format!("#include <{header}>\n"),
    };
    let args = ["-E", "-dD", "-x", "c", "-"];
    let mut command = Command::new(COMPILER);
    command.args(args).env("LC_ALL", "C");
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let failed = |error| format!("cannot run '{COMPILER}', which reads the header: {error}");
    let mut child = command.spawn().map_err(failed)?;
    if let Some(mut input) = child.stdin.take() {
        use std::io::Write as _;
        input.write_all(include.as_bytes()).map_err(failed)?;
    }
    let output = child.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        let errors = String::from_utf8_lossy(&output.stderr);
        let reason = errors.lines().find_map(|line| line.split_once("error: "));
        let reason = reason.map_or(errors.trim(), |(_, reason)| reason);
        return Err(format!("cannot read '{header}': {reason}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
