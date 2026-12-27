//! A folder with a `rob.toml`.

use std::collections::BTreeMap;
use std::env::consts::EXE_SUFFIX;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use serde::Deserialize;

use crate::sources::{is_name, shown};

pub const MANIFEST: &str = "rob.toml";
const FOLDER: &str = "src";

const EMPTY: &str = "fun main(): Unit {}\n";

/// For the AI agents that work on the project.
const AGENTS: &str = "\
# Instructions for agents

This project is written in Rob, a language that you may not know. Do not guess:

- `rob guide` teaches the language. Read it before you write some.
- `rob doc List` shows what a type of the standard library has, and `rob doc` all the names.
- `rob check` finds the errors, and says what to write. `rob explain E0312` explains one.

After a change, `rob check`, `rob test` and `rob fmt` must pass.
";

const EXAMPLE: &str = r#"fun main(): Unit {
    println(greeting("world"));
}

fun greeting(name: String): String {
    return "Hello, ${name}!";
}

test "greeting" {
    assert(greeting("Ada") == "Hello, Ada!");
}
"#;

/// What `rob.toml` contains.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    #[serde(rename = "version")]
    _version: Option<String>,
    #[serde(default)]
    native: Native,
    #[serde(default)]
    dependencies: BTreeMap<String, Dependency>,
}

/// Where the code of a dependency is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    /// From the folder of the `rob.toml`.
    path: PathBuf,
}

/// What the `native` functions need.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Native {
    #[serde(default)]
    libraries: Vec<String>,
}

pub struct Project {
    root: PathBuf,
    name: String,
    libraries: Vec<String>,
    dependencies: BTreeMap<String, Dependency>,
}

/// A project that others depend on, and its folder without links.
type Found = (Project, PathBuf);

impl Project {
    /// The project of the current folder, which can be inside it.
    pub fn find() -> Result<Self, String> {
        let current = std::env::current_dir()
            .map_err(|error| format!("cannot read the current folder: {error}"))?;
        // Short paths, such as `../src/main.rob`, are easier to read in the errors.
        let mut root = PathBuf::new();
        for _ in current.ancestors() {
            if root.join(MANIFEST).is_file() {
                return Self::read(root);
            }
            root.push("..");
        }
        Err(format!(
            "there is no '{MANIFEST}' here or in the folders above: give a file, such as 'main.rob'"
        ))
    }

    /// The project that has this file in its sources. The path must be absolute.
    pub fn of(file: &Path) -> Option<Result<Self, String>> {
        let root = Self::root_of(file)?;
        let is_source = file.starts_with(root.join(FOLDER));
        is_source.then(|| Self::read(root.to_owned()))
    }

    /// The closest folder that is a project.
    pub fn root_of(file: &Path) -> Option<&Path> {
        let mut roots = file.ancestors().skip(1);
        roots.find(|root| root.join(MANIFEST).is_file())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read(root: PathBuf) -> Result<Self, String> {
        let path = root.join(MANIFEST);
        let shown = shown(&path);
        let text =
            fs::read_to_string(&path).map_err(|error| format!("cannot read {shown}: {error}"))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|error| format!("{shown} is not valid\n{error}"))?;
        let name = manifest.name;
        check_name(&name).map_err(|error| format!("{shown} is not valid\n{error}"))?;
        for name in manifest.dependencies.keys() {
            if !is_name(name) {
                let error = format!("the dependency '{name}' cannot be a package: rename it");
                return Err(format!("{shown} is not valid\n{error}"));
            }
        }
        let libraries = manifest.native.libraries;
        for library in &libraries {
            check_library(library).map_err(|error| format!("{shown} is not valid\n{error}"))?;
        }
        Ok(Self {
            root,
            name,
            libraries,
            dependencies: manifest.dependencies,
        })
    }

    /// The name of a new project, which is the one of its folder.
    pub fn new_name(root: &Path) -> Result<String, String> {
        let shown = shown(root);
        let Some(name) = root.file_name() else {
            return Err(format!("'{shown}' has no name for the project"));
        };
        let name = name.to_string_lossy();
        check_name(&name)?;
        // Nothing is ever replaced.
        if root.symlink_metadata().is_ok() {
            return Err(format!("'{shown}' already exists"));
        }
        Ok(name.into_owned())
    }

    /// Makes a project that can already run.
    pub fn create(root: &Path, has_example: bool) -> Result<(), String> {
        let name = Self::new_name(root)?;
        let failed = |error| format!("cannot create {}: {error}", shown(root));
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        fs::create_dir(root).map_err(failed)?;
        let manifest = format!("name = \"{name}\"\nversion = \"0.1.0\"\n");
        let project = Self {
            root: root.to_owned(),
            name,
            libraries: Vec::new(),
            dependencies: BTreeMap::new(),
        };
        fs::create_dir(project.folder()).map_err(failed)?;
        fs::write(root.join(MANIFEST), manifest).map_err(failed)?;
        fs::write(root.join(".gitignore"), "/target\n").map_err(failed)?;
        fs::write(root.join("AGENTS.md"), AGENTS).map_err(failed)?;
        let main = if has_example { EXAMPLE } else { EMPTY };
        fs::write(project.source(), main).map_err(failed)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The names of its own dependencies.
    pub fn dependencies(&self) -> impl Iterator<Item = &String> {
        self.dependencies.keys()
    }

    /// Its dependencies, with those that they need. Each one is there once.
    pub fn packages(&self) -> Result<Vec<Self>, String> {
        let mut found = Vec::new();
        if !self.dependencies.is_empty() {
            let failed = |error| format!("cannot read {}: {error}", shown(&self.root));
            let mut above = vec![(self.name.clone(), real(&self.root).map_err(failed)?)];
            self.add_packages(&mut above, &mut found)?;
        }
        Ok(found.into_iter().map(|(project, _)| project).collect())
    }

    /// `above` has this project, and those that depend on it.
    fn add_packages(
        &self,
        above: &mut Vec<(String, PathBuf)>,
        found: &mut Vec<Found>,
    ) -> Result<(), String> {
        let manifest = shown(&self.root.join(MANIFEST));
        for (name, Dependency { path }) in &self.dependencies {
            let root = without_dots(&self.root.join(path));
            let place = real(&root).map_err(|error| {
                let root = shown(&root);
                format!("cannot find the dependency '{name}' of {manifest}: {root}: {error}")
            })?;
            if let Some(start) = above.iter().position(|(_, other)| *other == place) {
                let names = above[start..].iter().map(|(name, _)| &name[..]);
                let names: Vec<&str> = names.chain([&name[..]]).collect();
                let names = names.join(" -> ");
                return Err(format!("a project cannot depend on itself: {names}"));
            }
            let mut known = found.iter();
            if let Some((known, other)) = known.find(|(project, _)| project.name == *name) {
                if *other == place {
                    continue;
                }
                let (one, two) = (shown(&known.root), shown(&root));
                return Err(format!(
                    "two dependencies have the name '{name}': {one} and {two}"
                ));
            }
            let project = Self::read(root)?;
            if project.name != *name {
                let own = &project.name;
                return Err(format!(
                    "{manifest} is not valid\nthe dependency '{name}' must have the name that its \
                     'rob.toml' gives: '{own}'"
                ));
            }
            above.push((name.clone(), place.clone()));
            project.add_packages(above, found)?;
            above.pop();
            found.push((project, place));
        }
        Ok(())
    }

    /// The C libraries of the program.
    pub fn libraries(&self) -> &[String] {
        &self.libraries
    }

    pub fn source(&self) -> PathBuf {
        self.folder().join("main.rob")
    }

    /// Where all the files of the program are.
    pub fn folder(&self) -> PathBuf {
        self.root.join(FOLDER)
    }

    /// Where the program goes. Creates its folder.
    pub fn program(&self, is_release: bool) -> Result<PathBuf, String> {
        let mode = if is_release { "release" } else { "debug" };
        let folder = self.root.join("target").join(mode);
        fs::create_dir_all(&folder)
            .map_err(|error| format!("cannot create {}: {error}", shown(&folder)))?;
        Ok(folder.join(format!("{}{EXE_SUFFIX}", self.name)))
    }
}

/// The folder that a path leads to, to compare two of them.
fn real(path: &Path) -> io::Result<PathBuf> {
    let is_here = path.as_os_str().is_empty();
    fs::canonicalize(if is_here { Path::new(".") } else { path })
}

/// `a/../b` is `b`. An editor gives the paths in this way, and it is easier to read.
fn without_dots(path: &Path) -> PathBuf {
    let mut short = PathBuf::new();
    for part in path.components() {
        let last = short.components().next_back();
        match part {
            Component::CurDir => {}
            Component::ParentDir if matches!(last, Some(Component::Normal(_))) => {
                short.pop();
            }
            _ => short.push(part),
        }
    }
    short
}

/// The linker finds the file of a library from its name, which must not be read as something else.
fn check_library(name: &str) -> Result<(), String> {
    let is_letter = |c: char| c.is_ascii_alphanumeric() || "-_.+".contains(c);
    if name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(is_letter) {
        return Ok(());
    }
    Err(format!(
        "'{name}' is not the name of a library: write 'sqlite3' for the file 'libsqlite3.so'"
    ))
}

/// The name of a project is also the name of its program, so it must stay in its folder.
fn check_name(name: &str) -> Result<(), String> {
    let is_letter = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(is_letter) {
        return Ok(());
    }
    Err(format!(
        "the name '{name}' can only have letters, digits, '-' and '_', and must start with a letter \
         or a digit"
    ))
}
