//! The packages that a project takes from `git`.
//!
//! A version is a tag, such as `v1.2.0`. The code of each one is once on the computer, for all the
//! projects. `rob.lock` has the commits, so that everybody has the same code. When it is right and
//! the code is there, nothing here starts `git`.

mod git;
mod version;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::{fs, thread};

use serde::{Deserialize, Serialize};

pub use git::{check_address, versions};
pub use version::Version;

/// More would not be faster, and a server could refuse them.
const AT_ONCE: usize = 8;

/// The versions of a project can ask for others, but not forever.
const MAX_ROUNDS: usize = 100;

/// What a `rob.toml` asks for.
#[derive(Debug, Clone)]
pub struct Request {
    pub name: String,
    pub git: String,
    pub version: Version,
    /// The project of this `rob.toml`.
    pub by: String,
}

/// A line of `rob.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locked {
    pub name: String,
    pub git: String,
    #[serde(serialize_with = "write_version", deserialize_with = "read_version")]
    pub version: Version,
    pub commit: String,
}

fn write_version<S: serde::Serializer>(version: &Version, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(version)
}

fn read_version<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Version, D::Error> {
    let text = String::deserialize(from)?;
    text.parse().map_err(serde::de::Error::custom)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    #[serde(default)]
    package: Vec<Locked>,
}

/// Reads a `rob.lock`. Nothing if there is no file.
pub fn read_lock(path: &Path) -> Result<Vec<Locked>, String> {
    let shown = path.display();
    let text = match fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result.map_err(|error| format!("cannot read {shown}: {error}"))?,
    };
    let refuse = |error: String| {
        format!("{shown} is not valid: delete it, and 'rob build' makes it again\n{error}")
    };
    let lock: Lock = toml::from_str(&text).map_err(|error| refuse(error.to_string()))?;
    for package in &lock.package {
        if !git::is_commit(&package.commit) {
            return Err(refuse(format!("'{}' is not a commit", package.commit)));
        }
    }
    Ok(lock.package)
}

/// Writes a `rob.lock`, or removes it if there is no package.
pub fn write_lock(path: &Path, package: Vec<Locked>) -> Result<(), String> {
    let failed = |error| format!("cannot write {}: {error}", path.display());
    if package.is_empty() {
        return match path.exists() {
            true => fs::remove_file(path).map_err(failed),
            false => Ok(()),
        };
    }
    let text = toml::to_string(&Lock { package }).expect("it only has texts");
    let text = format!("# Written by 'rob'. Keep it with the project.\n\n{text}");
    fs::write(path, text).map_err(failed)
}

/// The code of the packages on this computer.
pub struct Store<'a> {
    /// The folder that has them all.
    pub folder: PathBuf,
    /// Says that a package is downloaded. Without it, nothing is: an editor cannot wait.
    pub tell: Option<&'a (dyn Fn(&str) + Sync)>,
}

impl Store<'_> {
    fn place(&self, git: &str, commit: &str) -> PathBuf {
        // The name of the project makes the errors in its files easier to read.
        let name = git.trim_end_matches('/').rsplit(['/', ':']).next();
        let name = name.unwrap_or_default();
        let name = name.strip_suffix(".git").unwrap_or(name);
        let is_letter = |c: &char| c.is_ascii_alphanumeric() || "-_".contains(*c);
        let name: String = name.chars().filter(is_letter).take(40).collect();
        self.folder.join(format!("{name}-{commit}"))
    }

    /// The folder with the code of a commit.
    pub fn get(&self, git: &str, version: Version, commit: &str) -> Result<PathBuf, String> {
        let place = self.place(git, commit);
        if !place.is_dir() {
            let Some(tell) = self.tell else {
                return Err(format!(
                    "{git} {version} is not on this computer yet: run 'rob build'"
                ));
            };
            tell(&format!("downloading {git} {version}"));
            git::download(git, version, commit, &place)?;
        }
        Ok(place)
    }

    /// The commit of a version, from its tag.
    fn commit(&self, git: &str, version: Version) -> Result<String, String> {
        if self.tell.is_none() {
            return Err(format!(
                "'rob.lock' does not have {git} {version} yet: run 'rob build'"
            ));
        }
        let mut versions = versions(git)?;
        versions.remove(&version).ok_or_else(|| {
            let last = match versions.last_key_value() {
                Some((last, _)) => format!("the last one is {last}"),
                None => format!("a version is a tag, such as 'v{version}'"),
            };
            format!("{git} has no version {version}: {last}")
        })
    }
}

/// A package with its code.
#[derive(Debug, Clone)]
pub struct Package {
    pub locked: Locked,
    pub folder: PathBuf,
}

/// What the `rob.toml` of a package asks for, from its name and its folder.
pub type Read<'a> = dyn Fn(&str, &Path) -> Result<Vec<Request>, String> + Sync + 'a;

/// Finds one version of each package: the highest of those that are asked for, so the answer
/// does not depend on the day.
pub fn choose(
    requests: &[Request],
    lock: &[Locked],
    store: &Store,
    read: &Read,
) -> Result<Vec<Package>, String> {
    let mut chosen: BTreeMap<String, Request> = BTreeMap::new();
    // Each version is only looked for once.
    let mut known: BTreeMap<(String, Version), (Package, Vec<Request>)> = BTreeMap::new();
    for _ in 0..MAX_ROUNDS {
        let mut asked: BTreeMap<String, Request> = BTreeMap::new();
        let mut done = BTreeSet::new();
        let mut packages = Vec::new();
        let mut next = requests.to_vec();
        while !next.is_empty() {
            let mut names = Vec::new();
            for request in next {
                if done.insert(request.name.clone()) {
                    names.push(request.name.clone());
                }
                add(&mut asked, request)?;
            }
            // The last round knows the versions. The first one goes on with what it has seen.
            let wanted = names
                .iter()
                .map(|name| chosen.get(name).unwrap_or(&asked[name]));
            let wanted: Vec<Request> = wanted.cloned().collect();
            let key = |request: &Request| (request.name.clone(), request.version);
            let missing: Vec<&Request> = wanted
                .iter()
                .filter(|request| !known.contains_key(&key(request)))
                .collect();
            let found: Vec<Result<_, String>> = at_once(&missing, |request| {
                let package = find(request, lock, store)?;
                let requests = read(&request.name, &package.folder)?;
                Ok((package, requests))
            });
            for (request, found) in missing.iter().zip(found) {
                known.insert(key(request), found?);
            }
            next = Vec::new();
            for request in &wanted {
                let (package, requests) = &known[&key(request)];
                packages.push(package.clone());
                next.extend(requests.iter().cloned());
            }
        }
        let versions = |all: &BTreeMap<String, Request>| -> Vec<(String, Version)> {
            let all = all.values();
            all.map(|r| (r.name.clone(), r.version)).collect()
        };
        if versions(&asked) == versions(&chosen) {
            packages.sort_by(|a, b| a.locked.name.cmp(&b.locked.name));
            return Ok(packages);
        }
        chosen = asked;
    }
    let names: Vec<&str> = chosen.keys().map(|name| &name[..]).collect();
    let names = names.join(", ");
    Err(format!(
        "no versions of these packages work together: {names}"
    ))
}

fn add(asked: &mut BTreeMap<String, Request>, request: Request) -> Result<(), String> {
    let Some(known) = asked.get_mut(&request.name) else {
        asked.insert(request.name.clone(), request);
        return Ok(());
    };
    let name = &request.name;
    if !git::is_same(&known.git, &request.git) {
        return Err(format!(
            "two dependencies have the name '{name}': {} for '{}', and {} for '{}'",
            known.git, known.by, request.git, request.by
        ));
    }
    if !known.version.is_compatible(request.version) {
        return Err(format!(
            "'{}' needs '{name}' {} and '{}' needs {}: these versions are too different, and a \
             program only has one",
            known.by, known.version, request.by, request.version
        ));
    }
    if request.version > known.version {
        *known = request;
    }
    Ok(())
}

fn find(request: &Request, lock: &[Locked], store: &Store) -> Result<Package, String> {
    let Request {
        name, git, version, ..
    } = request;
    let mut lock = lock.iter();
    let locked = lock.find(|l| l.version == *version && git::is_same(&l.git, git));
    let commit = match locked {
        Some(locked) => locked.commit.clone(),
        None => store.commit(git, *version)?,
    };
    let folder = store.get(git, *version, &commit)?;
    let locked = Locked {
        name: name.clone(),
        git: git.clone(),
        version: *version,
        commit,
    };
    Ok(Package { locked, folder })
}

/// Does a work that waits for a server, for several things at once. The results keep their order.
pub fn at_once<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if let [item] = items {
        return vec![work(item)];
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..items.len().min(AT_ONCE) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { break };
                let result = work(item);
                results.lock().expect("no panic").push((index, result));
            });
        }
    });
    let mut results = results.into_inner().expect("no panic");
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}
