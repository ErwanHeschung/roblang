//! `rob add`, `rob remove` and `rob update`: they change `rob.toml`, and keep its comments.

use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rob_ast::ModifierKind;
use rob_packages::{at_once, versions, Store, Version};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::project::{downloaded, real, Origin, Project, MANIFEST};
use crate::sources::{is_name, read_saved, shown, Sources};

/// The text of `rob.toml`, to change it.
struct Manifest {
    project: Project,
    path: PathBuf,
    text: DocumentMut,
}

impl Manifest {
    fn find() -> Result<Self, String> {
        let project = Project::find()?;
        let path = project.root().join(MANIFEST);
        let text = fs::read_to_string(&path);
        let text = text.map_err(|error| format!("cannot read {}: {error}", shown(&path)))?;
        let text = text.parse::<DocumentMut>();
        let text = text.map_err(|error| format!("{} is not valid\n{error}", shown(&path)))?;
        Ok(Self {
            project,
            path,
            text,
        })
    }

    fn dependencies(&mut self) -> Result<&mut dyn TableLike, String> {
        let table = self.text.entry("dependencies");
        let table = table.or_insert_with(|| Item::Table(Table::new()));
        let table = table.as_table_like_mut();
        table.ok_or_else(|| format!("{} is not valid", shown(&self.path)))
    }

    /// Downloads what the new text needs, then writes it with `rob.lock`. If something is wrong,
    /// nothing changes.
    fn save(
        &self,
        check: impl FnOnce(&Project, &[Project]) -> Result<(), String>,
    ) -> Result<(), String> {
        let text = self.text.to_string();
        let mut project = Project::parse(self.project.root().to_owned(), &text)?;
        project.can_download = true;
        let (packages, locked) = project.find_packages()?;
        check(&project, &packages)?;
        let failed = |error| format!("cannot write {}: {error}", shown(&self.path));
        fs::write(&self.path, text).map_err(failed)?;
        project.lock(locked)
    }
}

/// Adds a folder, or the last version of a git address. Returns what to tell.
pub fn add(place: &str) -> Result<String, String> {
    let mut manifest = Manifest::find()?;
    let folder = Path::new(place);
    let is_folder = folder.exists() || folder.is_absolute() || place.starts_with('.');
    let (name, value, about) = if is_folder {
        let name = Project::read(folder.to_owned())?.name().to_owned();
        let path = shown(&way(manifest.project.root(), folder)?);
        let value = InlineTable::from_iter([("path", &path)]);
        (name, value, format!("in {path}"))
    } else {
        let mut versions = versions(place)?;
        let Some((version, commit)) = versions.pop_last() else {
            return Err(format!(
                "{place} has no version: a version is a tag, such as 'v1.0.0'"
            ));
        };
        let tell = |text: &str| eprintln!("{text}");
        let store = Store {
            folder: downloaded()
                .ok_or("there is no folder to keep the dependencies: set 'HOME'")?,
            tell: Some(&tell),
        };
        let code = store.get(place, version, &commit)?;
        let name = Project::shared(code, place)?.name().to_owned();
        let version = version.to_string();
        let value = InlineTable::from_iter([("git", place), ("version", &version)]);
        (name, value, version)
    };
    if !is_name(&name) {
        return Err(format!(
            "'{name}' cannot be a dependency: its name must be one that an import can have"
        ));
    }
    let dependencies = manifest.dependencies()?;
    if dependencies.contains_key(&name) {
        return Err(format!(
            "'{name}' is already a dependency: 'rob update {name}' looks for a newer version"
        ));
    }
    dependencies.insert(&name, Item::Value(value.into()));
    let mut text = format!("added {name} {about}\n");
    manifest.save(|project, packages| {
        let sources = Sources::with(project, packages, &read_saved)?;
        let native = native(&sources, &name);
        if !native.is_empty() {
            let native = native.join(", ");
            let _ = writeln!(
                text,
                "note: it calls C code, which Rob cannot check: {native}"
            );
        }
        Ok(())
    })?;
    Ok(text)
}

/// The dependencies with `native` functions, among this one and those that it needs.
fn native(sources: &Sources, name: &str) -> Vec<String> {
    let all = &sources.projects.all;
    let mut names = vec![name.to_owned()];
    let mut index = 0;
    while let Some(name) = names.get(index).cloned() {
        index += 1;
        let project = all.iter().skip(1).find(|project| project.name == name);
        for other in project.iter().flat_map(|project| &project.dependencies) {
            if !names.contains(other) {
                names.push(other.clone());
            }
        }
    }
    let (files, _) = sources.parse_all();
    let mut found = Vec::new();
    for (file, project) in files.iter().zip(&sources.projects.files) {
        let mut modifiers = file.declarations.iter().flat_map(|decl| &decl.modifiers);
        let name = &all[*project].name;
        let is_native = modifiers.any(|modifier| modifier.kind == ModifierKind::Native);
        if *project > 0 && is_native && names.contains(name) && !found.contains(name) {
            found.push(name.clone());
        }
    }
    found
}

pub fn remove(name: &str) -> Result<String, String> {
    let mut manifest = Manifest::find()?;
    manifest.known(name)?;
    let dependencies = manifest.dependencies()?;
    dependencies.remove(name);
    if dependencies.is_empty() {
        manifest.text.remove("dependencies");
    }
    manifest.save(|_, _| Ok(()))?;
    Ok(format!("removed {name}\n"))
}

/// Takes the last version of each dependency, or of one, that is compatible with the current one.
pub fn update(name: Option<&str>) -> Result<String, String> {
    let mut manifest = Manifest::find()?;
    if let Some(name) = name {
        if let Origin::Folder(folder) = manifest.known(name)? {
            let folder = shown(folder);
            return Err(format!(
                "'{name}' is in the folder {folder}: its code is always the current one"
            ));
        }
    }
    let dependencies = manifest.project.dependencies().iter();
    let dependencies = dependencies.filter(|(own, _)| name.is_none_or(|name| name == *own));
    let wanted = dependencies.filter_map(|(name, origin)| match origin {
        Origin::Folder(_) => None,
        Origin::Git(git, version) => Some((name.clone(), git.clone(), *version)),
    });
    let wanted: Vec<(String, String, Version)> = wanted.collect();
    if wanted.is_empty() {
        return Ok("no dependency comes from git\n".to_owned());
    }
    let locked = manifest.project.locked()?;
    let mut text = String::new();
    let found = at_once(&wanted, |(_, git, _)| versions(git));
    for ((name, _, version), found) in wanted.iter().zip(found) {
        let found = found?;
        let mut newer = found.keys().rev();
        let last = newer.find(|other| other.is_compatible(*version) && *other > version);
        let _ = match last {
            Some(last) => writeln!(text, "{name} {version} -> {last}"),
            None => writeln!(text, "{name} {version} is up to date"),
        };
        if let Some(last) = last {
            let dependency = manifest.dependencies()?.get_mut(name);
            let old = dependency.and_then(|dependency| dependency.get_mut("version"));
            if let Some(old) = old.and_then(Item::as_value_mut) {
                let space = old.decor().clone();
                *old = Value::from(last.to_string());
                *old.decor_mut() = space;
            }
        }
        let next = found.keys().next_back();
        if let Some(next) = next.filter(|next| *next > version && !next.is_compatible(*version)) {
            let _ = writeln!(
                text,
                "note: {name} {next} exists, and can break your code: write it in '{MANIFEST}' to \
                 use it"
            );
        }
        let mut locked = locked.iter();
        let own = locked.find(|own| own.name == *name && own.version == *version);
        let commit = found.get(version);
        if own.is_some_and(|own| commit.is_some_and(|commit| *commit != own.commit)) {
            let _ = writeln!(
                text,
                "note: the tag of {name} {version} has changed since 'rob.lock': its code stays \
                 the same here"
            );
        }
    }
    manifest.save(|_, _| Ok(()))?;
    Ok(text)
}

impl Manifest {
    /// Where a dependency is, or an error with the names of those that exist.
    fn known(&self, name: &str) -> Result<&Origin, String> {
        let all = self.project.dependencies();
        all.get(name).ok_or_else(|| {
            let names: Vec<&str> = all.keys().map(|name| &name[..]).collect();
            match names.is_empty() {
                true => format!("'{name}' is not a dependency: the project has none"),
                false => format!(
                    "'{name}' is not a dependency. The project has: {}",
                    names.join(", ")
                ),
            }
        })
    }
}

/// The path from a folder to another one, as `rob.toml` writes it.
fn way(from: &Path, to: &Path) -> Result<PathBuf, String> {
    let read =
        |path: &Path| real(path).map_err(|error| format!("cannot read {}: {error}", shown(path)));
    let (from, to) = (read(from)?, read(to)?);
    let parts = from.components().zip(to.components());
    let same = parts.take_while(|(a, b)| a == b).count();
    // Two disks have no path between them.
    if same == 0 {
        return Ok(to);
    }
    let up = from.components().skip(same).map(|_| Component::ParentDir);
    let way: PathBuf = up.chain(to.components().skip(same)).collect();
    Ok(match way.as_os_str().is_empty() {
        true => PathBuf::from("."),
        false => way,
    })
}
