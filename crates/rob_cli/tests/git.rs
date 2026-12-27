//! Dependencies that come from `git`. The servers are folders of the test.

use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

struct Place(PathBuf);

impl Place {
    /// A new folder, with its own cache.
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("git")
            .join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn git(&self, project: &str, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(self.0.join(project))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.0.join("none"))
            .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
            .args(args)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {errors}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn address(&self, project: &str) -> String {
        let path = self
            .0
            .join(project)
            .display()
            .to_string()
            .replace('\\', "/");
        match path.starts_with('/') {
            true => format!("file://{path}"),
            false => format!("file:///{path}"),
        }
    }

    /// `{ git = "...", version = "..." }`
    fn wanted(&self, name: &str, version: &str) -> String {
        let address = self.address(name);
        format!("{name} = {{ git = \"{address}\", version = \"{version}\" }}\n")
    }

    /// A version of a project, whose function `value` gives this text.
    fn publish(&self, name: &str, version: &str, wanted: &str, value: &str) {
        let manifest = format!("name = \"{name}\"\n[dependencies]\n{wanted}");
        self.write(&format!("{name}/rob.toml"), &manifest);
        let code = format!("package {name};\n\nfun value(): String {{ return {value}; }}\n");
        self.write(&format!("{name}/src/{name}/value.rob"), &code);
        self.tag(name, version);
    }

    fn tag(&self, name: &str, version: &str) {
        if !self.0.join(name).join(".git").exists() {
            self.git(name, &["init", "-q"]);
        }
        self.git(name, &["add", "-A"]);
        self.git(name, &["commit", "-q", "--allow-empty", "-m", version]);
        self.git(name, &["tag", "-f", &format!("v{version}")]);
    }

    /// A program that writes the value of these dependencies.
    fn app(&self, wanted: &str, names: &[&str]) {
        self.write(
            "app/rob.toml",
            &format!("name = \"app\"\n\n[dependencies]\n{wanted}"),
        );
        let imports = names
            .iter()
            .map(|name| format!("import {name}.value as {name}Value;\n"));
        let imports: String = imports.collect();
        let values: Vec<_> = names
            .iter()
            .map(|name| format!("${{{name}Value()}}"))
            .collect();
        let code = format!(
            "{imports}\nfun main(): Unit {{ println(\"{}\"); }}\n",
            values.join(" ")
        );
        self.write("app/src/main.rob", &code);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        command.current_dir(self.0.join("app")).args(args);
        command.env("XDG_CACHE_HOME", self.0.join("cache"));
        command
    }

    fn rob(&self, args: &[&str]) -> (i32, String, String) {
        output(self.command(args))
    }

    /// `rob check`, on a computer without `git`.
    fn check_alone(&self) -> (i32, String, String) {
        let mut command = self.command(&["check"]);
        // Windows also looks there for the libraries of `rob`, so the other folders stay.
        let folders = env::var_os("PATH").unwrap();
        let folders = env::split_paths(&folders);
        let folders = folders.filter(|path| !path.join(format!("git{EXE_SUFFIX}")).exists());
        command.env("PATH", env::join_paths(folders).unwrap());
        output(command)
    }

    /// The end of the errors, with short addresses.
    fn refused(&self, args: &[&str], message: &str) {
        let (code, _, errors) = self.rob(args);
        assert_eq!(code, 2, "{errors}");
        let start = self.address("");
        let errors = errors.replace(&start, "");
        assert!(errors.contains(message), "{errors}");
    }

    /// The names and the versions of `rob.lock`.
    fn locked(&self) -> Vec<String> {
        let text = self.read("app/rob.lock");
        let value = |line: &str, name: &str| {
            let value = line.strip_prefix(name)?.strip_prefix(" = \"")?;
            Some(value.trim_end_matches('"').to_owned())
        };
        let names = text.lines().filter_map(|line| value(line, "name"));
        let versions = text.lines().filter_map(|line| value(line, "version"));
        names
            .zip(versions)
            .map(|(name, version)| format!("{name} {version}"))
            .collect()
    }
}

fn output(mut command: Command) -> (i32, String, String) {
    let output = command.output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

fn ok(text: &str) -> (i32, String, String) {
    (0, text.to_owned(), String::new())
}

#[test]
fn one_download_then_no_server() {
    let place = Place::new("once");
    place.publish("json", "1.0.0", "", "\"one\"");
    place.publish("json", "1.1.0", "", "\"two\"");
    place.app(&place.wanted("json", "1.0.0"), &["json"]);
    let (code, text, errors) = place.rob(&["run"]);
    // A newer version exists, but nobody asked for it.
    assert_eq!((code, &text[..]), (0, "one\n"), "{errors}");
    assert_eq!(
        errors,
        format!("downloading {} 1.0.0\n", place.address("json"))
    );
    assert_eq!(place.rob(&["run"]), ok("one\n"));

    let commit = place.git("json", &["rev-parse", "v1.0.0"]);
    let address = place.address("json");
    let lock = format!(
        "# Written by 'rob'. Keep it with the project.\n\n[[package]]\nname = \"json\"\n\
         git = \"{address}\"\nversion = \"1.0.0\"\ncommit = \"{commit}\"\n"
    );
    assert_eq!(place.read("app/rob.lock"), lock);
    assert_eq!(place.check_alone(), ok("src/main.rob: no errors found\n"));
    assert_eq!(place.read("app/rob.lock"), lock);

    // The history and the parts of the download do not stay.
    let packages = place.0.join("cache/rob/packages");
    let names = fs::read_dir(&packages)
        .unwrap()
        .map(|entry| entry.unwrap().file_name());
    let names: Vec<_> = names.collect();
    assert_eq!(names, [format!("json-{commit}").as_str()]);
    assert!(!packages.join(&names[0]).join(".git").exists());

    // On another computer, the same code comes even if the tag has changed.
    place.publish("json", "1.0.0", "", "\"changed\"");
    fs::remove_dir_all(&packages).unwrap();
    let (code, _, errors) = place.check_alone();
    assert_eq!(code, 2);
    assert!(errors.contains("the command 'git' is missing"), "{errors}");
    assert_eq!(place.rob(&["run"]).1, "one\n");
    let (code, text, _) = place.rob(&["update", "json"]);
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "json 1.0.0 -> 1.1.0\nnote: the tag of json 1.0.0 has changed since 'rob.lock': its code \
         stays the same here\n"
    );
    assert_eq!(place.rob(&["run"]).1, "two\n");
}

/// The highest version that is asked for, and not the last one.
#[test]
fn one_version_of_each() {
    let place = Place::new("versions");
    for version in ["1.1.0", "1.3.0", "1.9.0", "2.0.0"] {
        place.publish("low", version, "", &format!("\"{version}\""));
    }
    let import = "lowValue()";
    let publish = |name: &str, version: &str, low: &str| {
        place.publish(name, version, &place.wanted("low", low), import);
        let path = format!("{name}/src/{name}/value.rob");
        let code = place
            .read(&path)
            .replace(";\n\nfun", ";\n\nimport low.value as lowValue;\n\nfun");
        place.write(&path, &code);
        place.tag(name, version);
    };
    publish("left", "1.0.0", "1.1.0");
    publish("right", "0.2.0", "1.3.0");
    publish("right", "0.3.0", "2.0.0");
    let left = place.wanted("left", "1.0.0");
    place.app(
        &(left.clone() + &place.wanted("right", "0.2.0")),
        &["left", "right"],
    );
    let (code, text, errors) = place.rob(&["run"]);
    assert_eq!((code, &text[..]), (0, "1.3.0 1.3.0\n"), "{errors}");
    assert_eq!(place.locked(), ["left 1.0.0", "low 1.3.0", "right 0.2.0"]);
    assert_eq!(place.rob(&["run"]), ok("1.3.0 1.3.0\n"));

    place.app(
        &(left.clone() + &place.wanted("right", "0.3.0")),
        &["left", "right"],
    );
    place.refused(
        &["check"],
        "'left' needs 'low' 1.1.0 and 'right' needs 2.0.0: these versions are too different",
    );
    // What nobody needs any more leaves `rob.lock`.
    place.app(&left, &["left"]);
    assert_eq!(place.rob(&["run"]).1, "1.1.0\n");
    assert_eq!(place.locked(), ["left 1.0.0", "low 1.1.0"]);
    place.app(&place.wanted("left", "3.0.0"), &["left"]);
    place.refused(
        &["check"],
        "left has no version 3.0.0: the last one is 1.0.0",
    );
    // A dependency of another one is not a dependency of the program.
    place.app(&left, &["low"]);
    let (code, _, errors) = place.rob(&["check"]);
    assert_eq!(code, 1);
    assert!(
        errors.contains("'low' is a dependency of 'left'"),
        "{errors}"
    );
}

#[test]
fn commands() {
    let place = Place::new("commands");
    place.publish("json", "1.2.0", "", "\"json 1.2.0\"");
    place.publish("json", "1.10.0", "", "\"json 1.10.0\"");
    place.write(
        "app/rob.toml",
        "name = \"app\" # mine\nversion = \"0.1.0\"\n",
    );
    place.write("app/src/main.rob", "fun main(): Unit {}\n");
    let address = place.address("json");
    let (code, text, _) = place.rob(&["add", &address]);
    assert_eq!((code, &text[..]), (0, "added json 1.10.0\n"));
    let expected = format!(
        "name = \"app\" # mine\nversion = \"0.1.0\"\n\n[dependencies]\n\
         json = {{ git = \"{address}\", version = \"1.10.0\" }}\n"
    );
    assert_eq!(place.read("app/rob.toml"), expected);
    assert_eq!(place.locked(), ["json 1.10.0"]);
    place.refused(
        &["add", &address],
        "'json' is already a dependency: 'rob update json'",
    );

    // A folder, from a folder inside the project.
    place.write("tools/rob.toml", "name = \"tools\"\n");
    let code = "package tools;\n\nprivate native fun abs(x: CInt): CInt;\n";
    place.write("tools/src/tools/a.rob", code);
    let mut command = place.command(&["add", "../../tools"]);
    command.current_dir(place.0.join("app/src"));
    let (code, text, errors) = output(command);
    assert_eq!((code, &errors[..]), (0, ""), "{text}");
    let note = "note: it calls C code, which Rob cannot check: tools\n";
    assert_eq!(text, format!("added tools in ../tools\n{note}"));
    let tools = "tools = { path = \"../tools\" }\n";
    assert_eq!(place.read("app/rob.toml"), expected.clone() + tools);
    place.refused(&["update", "tools"], "its code is always the current one");
    place.refused(&["update", "none"], "The project has: json, tools");

    // The comments and the rest of the line stay.
    let old = expected.replace("1.10.0\" }", "1.2.0\" } # good") + tools;
    place.write("app/rob.toml", &old);
    place.publish("json", "2.0.0", "", "\"json 2.0.0\"");
    let (code, text, _) = place.rob(&["update"]);
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "json 1.2.0 -> 1.10.0\nnote: json 2.0.0 exists, and can break your code: write it in \
         'rob.toml' to use it\n"
    );
    assert_eq!(place.read("app/rob.toml"), old.replace("1.2.0", "1.10.0"));
    assert!(place
        .rob(&["update", "json"])
        .1
        .starts_with("json 1.10.0 is up to date\n"));

    assert_eq!(place.rob(&["remove", "json"]), ok("removed json\n"));
    assert!(!place.0.join("app/rob.lock").exists());
    assert_eq!(place.rob(&["remove", "tools"]), ok("removed tools\n"));
    assert_eq!(
        place.read("app/rob.toml").trim_end(),
        "name = \"app\" # mine\nversion = \"0.1.0\""
    );
    place.refused(
        &["remove", "json"],
        "'json' is not a dependency: the project has none",
    );

    // If something is wrong, nothing changes.
    let before = place.read("app/rob.toml");
    place.write("app/src/json/a.rob", "package json;\n");
    place.refused(
        &["add", &address],
        "the folder 'src/json' has the name of the dependency",
    );
    place.write("empty/a.txt", "");
    place.git("empty", &["init", "-q"]);
    place.refused(
        &["add", &place.address("empty")],
        "empty has no version: a version is a tag",
    );
    place.tag("empty", "1.0.0");
    place.refused(
        &["add", &place.address("empty")],
        "empty is not a Rob project: it has no",
    );
    place.refused(&["add", "../none"], "cannot read ../none/rob.toml");
    assert_eq!(place.read("app/rob.toml"), before);
    assert!(!place.0.join("app/rob.lock").exists());
    assert_eq!(place.rob(&["add"]).0, 2);
}

/// The code of someone else cannot run a command, nor lead out of its folder.
#[test]
fn unsafe_projects() {
    let place = Place::new("unsafe");
    for address in [
        "ext::touch made",
        "--upload-pack=touch made",
        "http://example.com/a",
    ] {
        place.app(
            &format!("json = {{ git = \"{address}\", version = \"1.0.0\" }}\n"),
            &[],
        );
        place.refused(&["check"], "is not the address of a project");
        // What starts with `-` is an option, which does not exist.
        if !address.starts_with('-') {
            place.refused(&["add", address], "is not the address of a project");
        }
    }
    assert!(!place.0.join("app/made").exists());

    place.write("other/rob.toml", "name = \"other\"\n");
    place.publish("json", "1.0.0", "other = { path = \"../other\" }\n", "\"\"");
    place.app(&place.wanted("json", "1.0.0"), &["json"]);
    place.refused(
        &["check"],
        "'json' cannot be used: it needs 'other' in a folder of its own",
    );

    // Two projects that need each other.
    place.publish("one", "1.0.0", &place.wanted("two", "1.0.0"), "\"\"");
    place.publish("two", "1.0.0", &place.wanted("one", "1.0.0"), "\"\"");
    place.app(&place.wanted("one", "1.0.0"), &["one"]);
    place.refused(
        &["check"],
        "a project cannot depend on itself: one -> two -> one",
    );

    // Someone wrote another folder instead of a commit.
    place.app(&place.wanted("two", "1.0.0"), &["two"]);
    let lock = format!(
        "[[package]]\nname = \"two\"\ngit = \"{}\"\nversion = \"1.0.0\"\ncommit = \"../../a\"\n",
        place.address("two")
    );
    place.write("app/rob.lock", &lock);
    place.refused(&["check"], "'../../a' is not a commit");
    let commit = "0123456789012345678901234567890123456789";
    place.write("app/rob.lock", &lock.replace("../../a", commit));
    place.refused(&["check"], "cannot download two: ");
}

#[cfg(unix)]
#[test]
fn a_link_is_a_text() {
    let place = Place::new("link");
    place.write(
        "secret.rob",
        "package json;\n\nfun secret(): Int { return 1; }\n",
    );
    place.publish("json", "1.0.0", "", "\"\"");
    let link = place.0.join("json/src/json/link.rob");
    std::os::unix::fs::symlink(place.0.join("secret.rob"), link).unwrap();
    place.tag("json", "1.1.0");
    place.app(&place.wanted("json", "1.1.0"), &["json"]);
    let (code, _, errors) = place.rob(&["check"]);
    assert_eq!(code, 1, "{errors}");
    assert!(errors.contains("link.rob:1:1: error"), "{errors}");
}

/// Several commands at the same time, that all need the same code.
#[test]
fn downloads_at_the_same_time() {
    let place = Place::new("same");
    let names = ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "b1"];
    for name in names {
        place.publish(name, "1.0.0", "", &format!("\"{name}\""));
    }
    let wanted: String = names
        .iter()
        .map(|name| place.wanted(name, "1.0.0"))
        .collect();
    place.app(&wanted, &names);
    let start = |_| {
        let mut command = place.command(&["check"]);
        command
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let started: Vec<_> = (0..4).map(start).collect();
    for command in started {
        let output = command.wait_with_output().unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{errors}");
    }
    assert_eq!(place.rob(&["run"]), ok("a1 a2 a3 a4 a5 a6 a7 a8 a9 b1\n"));
    let packages = fs::read_dir(place.0.join("cache/rob/packages")).unwrap();
    assert_eq!(packages.count(), names.len());
}
