//! `rob doc` and `rob guide`.

use std::path::Path;
use std::process::Command;
use std::{fs, thread};

fn rob(args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command.args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let code = output.status.code().unwrap();
    (code, text(output.stdout), text(output.stderr))
}

/// Each example of the guide is a program with a test, in the style of the language.
#[test]
fn the_guide_is_right() {
    let (code, guide, _) = rob(&["guide"]);
    assert_eq!(code, 0);
    assert!(guide.starts_with("# Writing Rob\n"), "{guide}");
    // An agent reads all of it.
    assert!(guide.len() < 10_000, "{}", guide.len());
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("guide");
    fs::create_dir_all(&folder).unwrap();
    let snippets: Vec<&str> = guide.split("```rob\n").skip(1).collect();
    assert!(snippets.len() >= 5);
    thread::scope(|scope| {
        for (index, snippet) in snippets.iter().enumerate() {
            let file = folder.join(format!("{index}.rob"));
            scope.spawn(move || {
                let code = snippet.split("```").next().unwrap();
                fs::write(&file, code).unwrap();
                let file = file.to_str().unwrap();
                let (status, out, errors) = rob(&["test", file]);
                assert!(status == 0 && out.contains("passed"), "{out}{errors}");
                let (status, out, _) = rob(&["fmt", "--check", file]);
                assert_eq!(status, 0, "{out}");
            });
        }
    });
}

#[test]
fn the_names_of_the_guide_exist() {
    let (_, guide, _) = rob(&["guide"]);
    for name in ["List.get", "System.arguments", "Map.getOrPut"] {
        assert!(guide.contains(name.split('.').next_back().unwrap()));
        assert_eq!(rob(&["doc", name]).0, 0, "{name}");
    }
}

#[test]
fn doc() {
    let mut out = String::new();
    for name in [
        "List",
        "List.of",
        "List.set",
        "List.swap",
        "File.lines",
        "HttpRequest.param",
        "T?",
        "assert",
        "contains",
    ] {
        let (code, text, errors) = rob(&["doc", name]);
        assert_eq!((code, &errors[..]), (0, ""), "{name}");
        out += &format!("$ rob doc {name}\n{text}\n");
    }
    let (code, text, _) = rob(&["doc"]);
    assert_eq!(code, 0);
    out += &format!("$ rob doc\n{text}");
    insta::assert_snapshot!(out);

    for name in ["Lisst", "List.nope", "nope.get", ""] {
        let (code, out, errors) = rob(&["doc", name]);
        assert_eq!((code, &out[..]), (2, ""), "{name}");
        assert!(
            errors.contains("'rob doc' writes all its names"),
            "{errors}"
        );
    }
    for args in [&["doc", "a", "b"][..], &["guide", "a"], &["doc", "--x"]] {
        assert_eq!(rob(args).0, 2);
    }
}
