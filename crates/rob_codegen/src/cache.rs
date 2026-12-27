//! Keeps the C code of `rob` once it is compiled: it is the same for each program, and it takes
//! longer than the program itself.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, fs, process};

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
    let folder = folder(env::var_os("XDG_CACHE_HOME"), env::var_os("HOME"))?;
    Some(folder.join(format!("{:016x}.o", hasher.finish())))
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
    let mut paths = env::split_paths(&folders).map(|folder| folder.join(command));
    paths.find(|path| path.is_file())
}

/// Copies a file there. The program works without it, so an error is not a problem.
pub(crate) fn keep(file: &Path, place: &Path) {
    let Some(folder) = place.parent() else { return };
    if fs::create_dir_all(folder).is_err() {
        return;
    }
    // Another `rob` can read it at any time: it must appear whole.
    let part = place.with_extension(format!("{}.part", process::id()));
    if fs::copy(file, &part).is_err() || fs::rename(&part, place).is_err() {
        let _ = fs::remove_file(&part);
    }
    clean(folder, SystemTime::now());
}

/// Removes what is too old.
fn clean(folder: &Path, now: SystemTime) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_own = path
            .extension()
            .is_some_and(|name| name == "o" || name == "part");
        let written = entry.metadata().and_then(|about| about.modified());
        let age = written.ok().and_then(|time| now.duration_since(time).ok());
        if is_own && age.is_some_and(|age| age > KEPT) {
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
        assert_eq!(place(Some("/c"), Some("/h")), Some("/c/rob".into()));
        assert_eq!(place(none, Some("/h")), Some("/h/.cache/rob".into()));
        assert_eq!(place(Some("c"), Some("/h")), Some("/h/.cache/rob".into()));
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
        keep(&other, &file);
        assert!(file.exists());
        clean(&folder, SystemTime::now() + KEPT * 2);
        assert!(!file.exists());
        assert!(other.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
