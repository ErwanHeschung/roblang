//! Running the programs that the compiler makes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::{env, fs, thread};

/// A new folder, removed at the end.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Result<Self, String> {
        let mut number = 0;
        loop {
            // It is never one that exists already, which could belong to someone else.
            let path = env::temp_dir().join(format!("rob-run-{}-{number}", process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
                Err(error) => return Err(format!("cannot create {}: {error}", path.display())),
            }
        }
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The name of a program on this system: Windows only runs a file that ends with `.exe`.
pub fn executable(path: &Path) -> PathBuf {
    let is_right = path.to_string_lossy().ends_with(env::consts::EXE_SUFFIX);
    let mut name = path.as_os_str().to_owned();
    if !is_right {
        name.push(env::consts::EXE_SUFFIX);
    }
    name.into()
}

/// The code that a terminal gives: 128 and the signal, if one stopped the program.
fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

/// Runs a program with these arguments, and gives its exit code.
pub fn run(program: &Path, args: &[OsString]) -> Result<i32, String> {
    // Without a folder, the system would look for a command that has this name.
    let program = match program.is_relative() {
        true => Path::new(".").join(program),
        false => program.to_owned(),
    };
    let status = Command::new(&program).args(args).status();
    let status = status.map_err(|error| format!("cannot run {}: {error}", program.display()))?;
    Ok(exit_code(status))
}

/// What a test wrote, if it failed.
pub type Outcome = Result<(), String>;

/// Runs each test in its own process, so one that stops does not stop the others. Several run at
/// the same time, but `show` receives them in their order.
pub fn run_tests(program: &Path, count: usize, mut show: impl FnMut(usize, &Outcome)) {
    let next = AtomicUsize::new(0);
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let (send, receive) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..threads.min(count) {
            let (next, send) = (&next, send.clone());
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count || send.send((index, run_test(program, index))).is_err() {
                    return;
                }
            });
        }
        drop(send);
        let mut waiting: Vec<Option<Outcome>> = vec![None; count];
        let mut shown = 0;
        for (index, outcome) in receive {
            waiting[index] = Some(outcome);
            while let Some(outcome) = waiting.get_mut(shown).and_then(Option::take) {
                show(shown, &outcome);
                shown += 1;
            }
        }
    });
}

fn run_test(program: &Path, index: usize) -> Outcome {
    let output = Command::new(program)
        .arg(index.to_string())
        .stdin(process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run the test: {error}\n"))?;
    if output.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text += &String::from_utf8_lossy(&output.stderr);
    let code = exit_code(output.status);
    // A panic explains itself.
    if code != 101 {
        text += &format!("the test stopped with the code {code}\n");
    }
    Err(text)
}
