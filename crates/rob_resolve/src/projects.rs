//! The project of each file, to know which packages it can use.

/// The program, then each of its dependencies. A file alone has none.
#[derive(Debug, Clone, Default)]
pub struct Projects {
    pub all: Vec<Project>,
    /// The number of the project of each file.
    pub files: Vec<usize>,
}

/// What the `rob.toml` of a project says.
#[derive(Debug, Clone)]
pub struct Project {
    /// A dependency only gives the package that has its name, with those inside.
    pub name: String,
    /// The names of its own dependencies.
    pub dependencies: Vec<String>,
}

impl Projects {
    /// The dependency that has this package. Nothing if it belongs to the program.
    fn owner(&self, package: &str) -> Option<usize> {
        let first = package.split('.').next();
        let mut dependencies = self.all.iter().skip(1);
        let index = dependencies.position(|project| Some(&project.name[..]) == first);
        index.map(|index| index + 1)
    }

    pub(crate) fn is_same(&self, file: usize, other: usize) -> bool {
        self.files.get(file) == self.files.get(other)
    }

    /// Whether a file can use a package.
    pub(crate) fn can_use(&self, file: usize, package: &str) -> bool {
        let Some(own) = self.files.get(file) else {
            return true;
        };
        let owner = self.owner(package).unwrap_or(0);
        let mut wanted = self.all[*own].dependencies.iter();
        owner == *own || owner > 0 && wanted.any(|name| *name == self.all[owner].name)
    }

    /// What to do if a file cannot use a package because it belongs to a dependency of others.
    pub(crate) fn advice(&self, file: usize, package: &str) -> Option<String> {
        let owner = self
            .owner(package)
            .filter(|_| !self.can_use(file, package))?;
        let name = &self.all[owner].name;
        let users = self.all.iter().filter(|p| p.dependencies.contains(name));
        let users: Vec<_> = users.map(|project| format!("'{}'", project.name)).collect();
        let own = &self.all[self.files[file]].name;
        Some(format!(
            "'{name}' is a dependency of {}: add it to the 'rob.toml' of '{own}' too",
            users.join(", ")
        ))
    }
}
