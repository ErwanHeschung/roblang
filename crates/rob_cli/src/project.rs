//! A folder with a `rob.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const MANIFEST: &str = "rob.toml";
const FOLDER: &str = "src";

const MAIN: &str = r#"fun main(): Unit {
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
}

pub struct Project {
    root: PathBuf,
    name: String,
}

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

    fn read(root: PathBuf) -> Result<Self, String> {
        let path = root.join(MANIFEST);
        let shown = path.display();
        let text =
            fs::read_to_string(&path).map_err(|error| format!("cannot read {shown}: {error}"))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|error| format!("{shown} is not valid\n{error}"))?;
        let name = manifest.name;
        check_name(&name).map_err(|error| format!("{shown} is not valid\n{error}"))?;
        Ok(Self { root, name })
    }

    /// Makes a project that can already run. The name of its folder is its name.
    pub fn create(root: &Path) -> Result<(), String> {
        let shown = root.display();
        let Some(name) = root.file_name() else {
            return Err(format!("'{shown}' has no name for the project"));
        };
        let name = name.to_string_lossy();
        check_name(&name)?;
        let failed = |error| format!("cannot create {shown}: {error}");
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        // Fails if there is already something, so nothing is lost.
        fs::create_dir(root).map_err(failed)?;
        let project = Self {
            root: root.to_owned(),
            name: name.into_owned(),
        };
        fs::create_dir(project.folder()).map_err(failed)?;
        let manifest = format!("name = \"{}\"\nversion = \"0.1.0\"\n", project.name);
        fs::write(root.join(MANIFEST), manifest).map_err(failed)?;
        fs::write(root.join(".gitignore"), "/target\n").map_err(failed)?;
        fs::write(project.source(), MAIN).map_err(failed)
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
            .map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
        Ok(folder.join(&self.name))
    }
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
