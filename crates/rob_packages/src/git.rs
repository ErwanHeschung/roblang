//! The `git` command of the computer, so that private projects need nothing more.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, process};

use crate::Version;

/// Refuses the addresses that `git` could read as an option or as a command.
pub fn check_address(address: &str) -> Result<(), String> {
    let refuse = |why: &str| {
        Err(format!(
            "'{address}' is not the address of a project: {why}"
        ))
    };
    let is_plain = |c: char| c.is_ascii_graphic() && !"\"'\\`$<>|;".contains(c);
    if !address.chars().all(is_plain) {
        return refuse("it has a character that an address cannot have");
    }
    if let Some((kind, rest)) = address.split_once("://") {
        let host = rest.split('/').next().unwrap_or_default();
        return match kind {
            // `rob.toml` is shared with everybody.
            "https" if host.contains('@') => refuse("it cannot have a name or a password"),
            "https" | "ssh" if host.starts_with(|c: char| c.is_ascii_alphanumeric()) => Ok(()),
            "file" if rest.starts_with('/') => Ok(()),
            _ => refuse("it starts with 'https://' or 'ssh://'"),
        };
    }
    // `git@github.com:ada/json`
    let is_word = |text: &str| {
        let is_letter = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        text.starts_with(|c: char| c.is_ascii_alphanumeric()) && text.chars().all(is_letter)
    };
    let place = address.split_once(':').filter(|(_, path)| {
        let is_command = path.starts_with(['-', ':']);
        !path.is_empty() && !is_command
    });
    match place.and_then(|(host, _)| host.split_once('@')) {
        Some((user, host)) if is_word(user) && is_word(host) => Ok(()),
        _ => refuse("it is written as in 'https://github.com/ada/json'"),
    }
}

/// Two ways to write the same address.
pub(crate) fn is_same(one: &str, other: &str) -> bool {
    let short = |address: &str| {
        let address = address.trim_end_matches('/');
        address.strip_suffix(".git").unwrap_or(address).to_owned()
    };
    short(one) == short(other)
}

/// The commit of each version. No code is downloaded.
pub fn versions(address: &str) -> Result<BTreeMap<Version, String>, String> {
    check_address(address)?;
    let failed = |error| format!("cannot read the versions of {address}: {error}");
    let text = run(None, &["ls-remote", "--tags", "--", address]).map_err(failed)?;
    let mut versions = BTreeMap::new();
    // With a message, a tag has its own number: the one of its commit comes on the next line, with
    // `^{}`, and takes its place.
    for line in text.lines() {
        let Some((commit, tag)) = line.split_once("\trefs/tags/") else {
            continue;
        };
        let version = Version::of_tag(tag.strip_suffix("^{}").unwrap_or(tag));
        if let Some(version) = version.filter(|_| is_commit(commit)) {
            versions.insert(version, commit.to_owned());
        }
    }
    Ok(versions)
}

/// Whether a text is the number of a commit. It is also the name of a folder.
pub(crate) fn is_commit(text: &str) -> bool {
    let is_digit = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    text.len() == 40 && text.bytes().all(is_digit)
}

/// Puts the files of a commit in `place`, without the history. Nothing of the project runs.
pub(crate) fn download(
    address: &str,
    version: Version,
    commit: &str,
    place: &Path,
) -> Result<(), String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    check_address(address)?;
    let folder = place.parent().unwrap_or(place);
    let failed = |error| format!("cannot write in {}: {error}", folder.display());
    fs::create_dir_all(folder).map_err(failed)?;
    // Another `rob` can want the same code now: it must appear whole.
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let part = folder.join(format!(".{}-{count}", process::id()));
    remove(&part);
    let done = fill(address, version, commit, &part)
        .map_err(|error| format!("cannot download {address}: {error}"))
        .and_then(|()| match fs::rename(part.join("files"), place) {
            Err(_) if place.is_dir() => Ok(()),
            result => result.map_err(failed),
        });
    remove(&part);
    done
}

fn fill(address: &str, version: Version, commit: &str, part: &Path) -> Result<(), String> {
    let files = part.join("files");
    fs::create_dir_all(&files).map_err(|error| error.to_string())?;
    let history = part.join("history");
    let run = |args: &[&str]| run(Some((&history, &files)), args);
    // Without a template, which could have commands to run.
    run(&["init", "-q", "--template="])?;
    let fetch = |wanted: &str| {
        let depth = ["fetch", "-q", "--depth", "1", "--no-tags"];
        let rest = ["--no-recurse-submodules", "--", address, wanted];
        run(&[&depth[..], &rest].concat())
    };
    // Some servers only give what has a name.
    if let Err(error) = fetch(commit) {
        fetch(&format!("refs/tags/v{version}")).map_err(|_| error)?;
    }
    let found = run(&["rev-parse", "FETCH_HEAD^{commit}"])?;
    if found.trim() != commit {
        return Err(format!(
            "the tag 'v{version}' has changed, and the commit {commit} of 'rob.lock' is not there \
             any more"
        ));
    }
    run(&["checkout", "-q", "--detach", commit])?;
    Ok(())
}

/// Runs `git`. `place` has the folders of its history and of its files.
fn run(place: Option<(&PathBuf, &PathBuf)>, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    // Those of a project that runs `rob` in one of its hooks.
    for (name, _) in env::vars_os() {
        let text = name.to_string_lossy();
        let is_place = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ];
        if is_place.contains(&&*text) || text.starts_with("GIT_OBJECT") {
            command.env_remove(name);
        }
    }
    if let Some((history, files)) = place {
        command.current_dir(files);
        command.env("GIT_DIR", history).env("GIT_WORK_TREE", files);
        // A link could lead out of the folder: it is written as a text. The files are the same on
        // each system.
        for option in [
            "core.symlinks=false",
            "core.autocrlf=false",
            "core.eol=lf",
            "core.fsmonitor=false",
            "core.longpaths=true",
            "submodule.recurse=false",
        ] {
            command.args(["-c", option]);
        }
        // It does not exist, so nothing runs.
        let mut hooks = std::ffi::OsString::from("core.hooksPath=");
        hooks.push(history.join("none"));
        command.arg("-c").arg(hooks);
    }
    command.args(args);
    // The other kinds can run a program.
    command.env("GIT_ALLOW_PROTOCOL", "https:ssh:file");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.stdin(process::Stdio::null());
    let output = command.output().map_err(|error| match error.kind() {
        ErrorKind::NotFound => "the command 'git' is missing: install it".to_owned(),
        _ => format!("cannot start 'git': {error}"),
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    Err(match errors.trim() {
        "" => "'git' failed".to_owned(),
        errors => errors.to_owned(),
    })
}

/// Windows does not remove the files that cannot change, which `git` makes.
fn remove(folder: &Path) {
    #[cfg(windows)]
    fn unlock(folder: &Path) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                unlock(&path);
            } else if let Ok(about) = entry.metadata() {
                let mut rights = about.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                rights.set_readonly(false);
                let _ = fs::set_permissions(&path, rights);
            }
        }
    }
    #[cfg(windows)]
    unlock(folder);
    let _ = fs::remove_dir_all(folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for right in [
            "https://github.com/ada/json",
            "https://example.com:8443/a.git",
            "ssh://git@example.com:22/a",
            "git@github.com:ada/json.git",
            "file:///home/ada/json",
            "file:///C:/ada/json",
        ] {
            assert_eq!(check_address(right), Ok(()), "{right}");
        }
        for wrong in [
            "",
            "-u",
            "--upload-pack=touch a",
            "ext::sh -c touch",
            "ext::sh",
            "http://example.com/a",
            "git://example.com/a",
            "https://ada:secret@example.com/a",
            "https://-a/b",
            "ssh://-oProxyCommand=a/b",
            "-a@example.com:b",
            "git@-oProxyCommand=a:b",
            "git@example.com:-a",
            "git@example.com::a",
            "https://example.com/a b",
            "https://example.com/a\nb",
            "file://server/a",
            "../json",
        ] {
            assert!(check_address(wrong).is_err(), "{wrong}");
        }
        assert!(is_same("https://a.b/c", "https://a.b/c.git"));
        assert!(is_same("https://a.b/c/", "https://a.b/c"));
        assert!(!is_same("https://a.b/c", "https://a.b/d"));
    }
}
