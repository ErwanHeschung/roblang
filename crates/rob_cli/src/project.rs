//! A folder with a `rob.toml`.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

pub const MANIFEST: &str = "rob.toml";
const FOLDER: &str = "src";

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
        // It is also the name of the program, so it must stay in its folder.
        let is_letter = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || !name.chars().all(is_letter) {
            return Err(format!(
                "{shown} is not valid\nthe name '{name}' can only have letters, digits, '-' and \
                 '_', and must start with a letter or a digit"
            ));
        }
        Ok(Self { root, name })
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
