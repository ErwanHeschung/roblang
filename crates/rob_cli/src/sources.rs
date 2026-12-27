//! The files of a program.

use std::path::{Path, PathBuf};
use std::{fs, io};

use rob_ast::{DeclKind, File};
use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_lexer::{tokenize, Token};
use rob_parser::parse_file_from;
use rob_resolve::Projects;
use rob_span::{Files, Span};

use crate::project::Project;

/// What the compiler reads: one file, or all those of a project.
pub struct Sources {
    /// What the messages are about.
    pub name: String,
    /// All the files, one after the other.
    pub text: String,
    pub files: Files,
    spans: Vec<Span>,
    /// The folders between `src` and each file of a project. Nothing for a file alone.
    folders: Vec<Vec<String>>,
    /// The project of each file, which can be a dependency.
    pub projects: Projects,
    /// The C libraries that the program needs.
    pub libraries: Vec<String>,
}

/// How to get the text of a file. An editor has texts that are not saved yet.
pub type Read<'a> = &'a dyn Fn(&Path) -> io::Result<String>;

pub fn read_saved(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

impl Sources {
    pub fn file(path: &Path, read: Read) -> Result<Self, String> {
        let mut sources = Self::new(path);
        sources.add(path, read)?;
        Ok(sources)
    }

    /// The files of a project, then those of its dependencies.
    pub fn project(project: &Project, read: Read) -> Result<Self, String> {
        Self::with(project, &project.packages()?, read)
    }

    pub fn with(project: &Project, packages: &[Project], read: Read) -> Result<Self, String> {
        let mut sources = Self::own(project, read)?;
        for package in packages {
            let name = package.name();
            let mut own = sources.folders.iter();
            if own.any(|folders| folders.first().is_some_and(|first| first == name)) {
                let folder = shown(&project.folder().join(name));
                return Err(format!(
                    "the folder '{folder}' has the name of the dependency '{name}': rename it"
                ));
            }
            // The rest is only for this package: its own program, or more tests.
            let folder = package.folder().join(name);
            let mut paths = Vec::new();
            if folder.is_dir() {
                find(&folder, &mut paths)?;
            }
            if paths.is_empty() {
                let folder = shown(&folder);
                return Err(format!(
                    "the dependency '{name}' has no code to share: it goes in '{folder}'"
                ));
            }
            paths.sort();
            sources.add_project(package, &paths, read)?;
        }
        Ok(sources)
    }

    /// `src/main.rob`, then the other files. The code that they import is missing.
    pub fn own(project: &Project, read: Read) -> Result<Self, String> {
        let (main, folder) = (project.source(), project.folder());
        let mut paths = Vec::new();
        find(&folder, &mut paths)?;
        paths.retain(|path| *path != main);
        paths.sort();
        let mut sources = Self::new(if paths.is_empty() { &main } else { &folder });
        // A project that only shares its code has no program. An editor can know a file that is not
        // saved yet.
        if paths.is_empty() || main.is_file() || read(&main).is_ok() {
            paths.insert(0, main);
        }
        sources.add_project(project, &paths, read)?;
        Ok(sources)
    }

    fn add_project(
        &mut self,
        project: &Project,
        paths: &[PathBuf],
        read: Read,
    ) -> Result<(), String> {
        let folder = project.folder();
        for path in paths {
            self.add(path, read)?;
            let folders = path
                .parent()
                .and_then(|path| path.strip_prefix(&folder).ok());
            let folders = folders.into_iter().flatten();
            let folders = folders.map(|folder| folder.to_string_lossy().into_owned());
            self.folders.push(folders.collect());
            self.projects.files.push(self.projects.all.len());
        }
        self.projects.all.push(rob_resolve::Project {
            name: project.name().to_owned(),
            dependencies: project.dependencies().keys().cloned().collect(),
        });
        for library in project.libraries() {
            if !self.libraries.contains(library) {
                self.libraries.push(library.clone());
            }
        }
        Ok(())
    }

    /// The name of the dependency that has this place. Its files must not change.
    pub fn dependency(&self, offset: usize) -> Option<&str> {
        let project = *self.projects.files.get(self.files.index(offset))?;
        (project > 0).then(|| &self.projects.all[project].name[..])
    }

    fn new(path: &Path) -> Self {
        Self {
            name: shown(path),
            text: String::new(),
            files: Files::default(),
            spans: Vec::new(),
            folders: Vec::new(),
            projects: Projects::default(),
            libraries: Vec::new(),
        }
    }

    fn add(&mut self, path: &Path, read: Read) -> Result<(), String> {
        let name = shown(path);
        let source = read(path).map_err(|error| format!("cannot read {name}: {error}"))?;
        self.spans
            .push(self.files.add(&mut self.text, name, &source));
        Ok(())
    }

    /// The name and the text of each file.
    pub fn each(&self) -> impl Iterator<Item = (&str, &str)> {
        self.spans.iter().map(|span| {
            let name = self.files.name(self.files.index(span.start));
            (name, &self.text[span.start..span.end])
        })
    }

    /// The path and the new text of each file that these edits change. They do not overlap.
    pub fn edited(&self, edits: &[&Edit]) -> Vec<(PathBuf, String)> {
        let mut edits = edits.to_vec();
        edits.sort_by_key(|edit| edit.span.start);
        let mut changed = Vec::new();
        for span in &self.spans {
            let index = self.files.index(span.start);
            let own = edits
                .iter()
                .filter(|edit| self.files.index(edit.span.start) == index);
            let mut text = self.text[span.start..span.end].to_owned();
            // From the end, so that the positions stay right.
            for edit in own.rev() {
                let range = edit.span.start - span.start..edit.span.end - span.start;
                text.replace_range(range, &edit.text);
            }
            if text != self.text[span.start..span.end] {
                changed.push((PathBuf::from(self.files.name(index)), text));
            }
        }
        changed
    }

    /// Reads the declarations of each file. The package of a file must be its folder, so that an
    /// import says where to find a name.
    pub fn parse(&self) -> Result<Vec<File>, Vec<Diagnostic>> {
        let (parsed, mut errors) = self.parse_all();
        if errors.is_empty() {
            let files = parsed.iter().zip(&self.spans).zip(&self.folders);
            errors.extend(
                files.filter_map(|((file, span), folders)| self.package(file, *span, folders)),
            );
        }
        match errors.is_empty() {
            true => Ok(parsed),
            false => Err(errors),
        }
    }

    /// Where a file is in the text.
    pub fn span_of(&self, path: &Path) -> Option<Span> {
        let mut spans = self.spans.iter();
        let is_it = |span: &&Span| {
            let name = self.files.name(self.files.index(span.start));
            Path::new(name) == path
        };
        spans.find(is_it).copied()
    }

    /// What could be understood in each file, and the syntax errors.
    pub fn parse_all(&self) -> (Vec<File>, Vec<Diagnostic>) {
        let mut parsed = Vec::new();
        let mut errors = Vec::new();
        for span in &self.spans {
            // The positions are those in the whole text.
            let source = &self.text[..span.end];
            let mut file = parse_file_from(source, span.start);
            // The tests of a dependency are for those who write it.
            if self.dependency(span.start).is_some() {
                let is_test = |kind: &DeclKind| matches!(kind, DeclKind::Function(f) if f.is_test);
                file.file.declarations.retain(|decl| !is_test(&decl.kind));
            }
            let found = file.errors.iter();
            errors.extend(found.map(|error| error.to_diagnostic(source)));
            parsed.push(file.file);
        }
        (parsed, errors)
    }

    fn package(&self, file: &File, own: Span, folders: &[String]) -> Option<Diagnostic> {
        let names = file.package.as_deref().unwrap_or_default();
        if names.iter().map(|name| &name.text).eq(folders) {
            return None;
        }
        let wanted = folders.join(".");
        let start = own.start;
        let mut span = Span::new(start, start);
        if let (Some(first), Some(last)) = (names.first(), names.last()) {
            span = Span::new(first.span.start, last.span.end);
        }
        let (message, fix) = if let Some(wrong) = folders.iter().find(|name| !is_name(name)) {
            let message = format!("the folder '{wrong}' cannot be a package: rename it");
            (message, None)
        } else if folders.is_empty() {
            // From `package` to the end of its line.
            let keyword = self.text[start..span.start].rfind("package");
            let end = self.text[span.end..own.end].find(';');
            let fix = keyword.zip(end).map(|(keyword, end)| {
                let end = span.end + end + 1;
                let line = self.text[end..own.end].starts_with('\n');
                let span = Span::new(start + keyword, end + usize::from(line));
                Fix::safe("remove this line", vec![Edit::delete(span)])
            });
            let message = "a file directly in 'src' has no package".to_owned();
            (message, fix)
        } else {
            let line = format!("package {wanted};");
            let (edit, title) = match names.is_empty() {
                true => (
                    Edit::insert(start, format!("{line}\n\n")),
                    format!("add '{line}'"),
                ),
                false => (
                    Edit::replace(span, &wanted[..]),
                    format!("write '{wanted}'"),
                ),
            };
            let message = format!("the package of this file must be its folder, '{wanted}'");
            (message, Some(Fix::safe(title, vec![edit])))
        };
        Some(Diagnostic {
            code: Code::WrongImport,
            message,
            span,
            help: None,
            fixes: fix.into_iter().collect(),
        })
    }
}

/// Whether a declaration or a package can have this name.
pub fn is_name(text: &str) -> bool {
    let tokens = tokenize(text);
    let is_ident = |token: &Token| matches!(token, Token::Ident(name) if name == text);
    tokens.errors.is_empty()
        && matches!(&tokens.tokens[..], [only] if is_ident(&only.token))
        && text != "std"
}

/// A path in a message. It is written in the same way on each system: Windows also reads `/`.
pub fn shown(path: &Path) -> String {
    let path = path.display().to_string();
    match cfg!(windows) {
        true => path.replace('\\', "/"),
        false => path,
    }
}

/// Adds the `.rob` files of a folder, and of those inside.
fn find(folder: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    let failed = |error| format!("cannot read {}: {error}", shown(folder));
    for entry in fs::read_dir(folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        // A link to a folder could lead to itself.
        if entry.file_type().map_err(failed)?.is_dir() {
            find(&path, paths)?;
        } else if path.extension().is_some_and(|name| name == "rob") && path.is_file() {
            paths.push(path);
        }
    }
    Ok(())
}
