//! Keeps what is compiled: the C code of `rob`, which is the same for each program, and the parts of
//! each program, because most of them are the same in the next build.

use std::collections::HashSet;
use std::env::consts::EXE_SUFFIX;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use std::{env, fs, io, process};

use inkwell::module::Module;

use crate::Error;

/// After this time, a file is probably the one of an old version.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Where the file for this code is, even if it does not exist yet. `None` if the system has no
/// place for it: then nothing is kept.
///
/// Another code, other options or another compiler give another file.
pub(crate) fn place(compiler: &str, args: &[&str], code: &str) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    let program = find(compiler)?;
    let about = fs::metadata(&program).ok()?;
    (program, about.len(), about.modified().ok()?).hash(&mut hasher);
    (args, code).hash(&mut hasher);
    Some(root()?.join(format!("{:016x}.o", hasher.finish())))
}

/// The parts of a program, from its last build.
pub(crate) struct Kept {
    folder: Option<PathBuf>,
    can_reuse: bool,
    /// The files of this build.
    used: Mutex<HashSet<PathBuf>>,
}

impl Kept {
    /// `name` is the one of its first file.
    pub(crate) fn new(name: &str, is_test: bool, can_reuse: bool) -> Self {
        let mut hasher = DefaultHasher::new();
        (env::current_dir().ok(), name, is_test).hash(&mut hasher);
        let folder = root().map(|root| root.join(format!("{:016x}", hasher.finish())));
        Self {
            folder,
            can_reuse,
            used: Mutex::default(),
        }
    }

    /// The machine code of a module. `make` writes it if the last build did not have the same one.
    pub(crate) fn object(
        &self,
        module: &Module,
        make: impl FnOnce() -> Result<Vec<u8>, Error>,
    ) -> Result<Vec<u8>, Error> {
        let Some(folder) = &self.folder else {
            return make();
        };
        let mut hasher = DefaultHasher::new();
        // Another version could make something else from the same module.
        env!("CARGO_PKG_VERSION").hash(&mut hasher);
        inkwell::support::get_llvm_version().hash(&mut hasher);
        module
            .write_bitcode_to_memory()
            .as_slice()
            .hash(&mut hasher);
        let place = folder.join(format!("{:016x}.o", hasher.finish()));
        if let Ok(mut used) = self.used.lock() {
            used.insert(place.clone());
        }
        if self.can_reuse {
            if let Ok(object) = fs::read(&place) {
                return Ok(object);
            }
        }
        let object = make()?;
        keep(&place, |part| fs::write(part, &object));
        Ok(object)
    }

    /// Removes the parts that only the builds before had.
    pub(crate) fn clean(&self) {
        let (Some(folder), Ok(used)) = (&self.folder, self.used.lock()) else {
            return;
        };
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            // Another build can be writing one that does not end with `.o`.
            if path.extension().is_some_and(|name| name == "o") && !used.contains(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// The folder of `rob` for what it can make again. `None` if the system has no place for it.
pub fn root() -> Option<PathBuf> {
    let home = env::var_os("HOME");
    let cache = env::var_os("XDG_CACHE_HOME");
    match cfg!(windows) {
        true => folder(cache.or(env::var_os("LOCALAPPDATA")), home),
        false => folder(cache, home),
    }
}

fn folder(cache: Option<impl Into<PathBuf>>, home: Option<impl Into<PathBuf>>) -> Option<PathBuf> {
    // The rules of the system refuse a path that depends on the current folder.
    let valid = |path: PathBuf| path.is_absolute().then_some(path);
    let cache = cache.map(Into::into).and_then(valid);
    let home = home.map(Into::into).and_then(valid);
    Some(cache.or(home.map(|home| home.join(".cache")))?.join("rob"))
}

/// The program that a command runs.
fn find(command: &str) -> Option<PathBuf> {
    let folders = env::var_os("PATH")?;
    let mut paths =
        env::split_paths(&folders).map(|folder| folder.join(format!("{command}{EXE_SUFFIX}")));
    paths.find(|path| path.is_file())
}

/// Puts a file there, once `write` has written it. The program works without it, so an error is not
/// a problem.
pub(crate) fn keep<T>(place: &Path, write: impl FnOnce(&Path) -> io::Result<T>) {
    let Some(folder) = place.parent() else { return };
    if !folder.is_dir() {
        if fs::create_dir_all(folder).is_err() {
            return;
        }
        if let Some(root) = root() {
            clean(&root, SystemTime::now());
        }
    }
    // Another `rob` can read it at any time: it must appear whole.
    let part = place.with_extension(format!("{}.part", process::id()));
    if write(&part).is_err() || fs::rename(&part, place).is_err() {
        let _ = fs::remove_file(&part);
    }
}

/// Removes what is too old: the compiled C code, and the programs that nobody builds any more.
fn clean(folder: &Path, now: SystemTime) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let written = entry.metadata().and_then(|about| about.modified());
        let age = written.ok().and_then(|time| now.duration_since(time).ok());
        if age.is_none_or(|age| age <= KEPT) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_program = name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
        if is_program {
            let _ = fs::remove_dir_all(path);
        } else if name.ends_with(".o") || name.ends_with(".part") {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        let none = None::<&str>;
        let place = |cache, home| folder(cache, home);
        // On Windows, a whole path starts with a letter.
        let start = if cfg!(windows) { "C:/" } else { "/" };
        let [cache, home] = ["c", "h"].map(|name| format!("{start}{name}"));
        let (cache, home) = (Some(&cache[..]), Some(&home[..]));
        let expected = |path: &str| Some(PathBuf::from(format!("{start}{path}")));
        assert_eq!(place(cache, home), expected("c/rob"));
        assert_eq!(place(none, home), expected("h/.cache/rob"));
        assert_eq!(place(Some("c"), home), expected("h/.cache/rob"));
        assert_eq!(place(Some(""), none), None);
    }

    #[test]
    fn each_code_has_its_place() {
        let place = |args: &[&str], code| place("sh", args, code);
        assert_eq!(place(&["-a"], "x"), place(&["-a"], "x"));
        assert_ne!(place(&["-a"], "x"), place(&["-b"], "x"));
        assert_ne!(place(&["-a"], "x"), place(&["-a"], "y"));
        assert_eq!(super::place("no-such-command", &[], "x"), None);
    }

    #[test]
    fn old_files_go_away() {
        let folder = env::temp_dir().join(format!("rob-cache-{}", process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (file, other) = (folder.join("a.o"), folder.join("notes.txt"));
        fs::write(&other, "").unwrap();
        keep(&file, |part| fs::copy(&other, part));
        let program = folder.join("0123456789abcdef");
        fs::create_dir(&program).unwrap();
        assert!(file.exists());
        clean(&folder, SystemTime::now() + KEPT * 2);
        assert!(!file.exists());
        assert!(!program.exists());
        assert!(other.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
