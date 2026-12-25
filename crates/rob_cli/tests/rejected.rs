//! Programs that `rob check` must refuse.
//!
//! `rejected/E0301.rob` has the programs that give the error E0301. Each one starts with
//! `//// title`, and has a comment `// error` on the line of the error. Where a comment is not
//! possible, the title ends with `(line 2)`.

use std::fs;
use std::path::Path;
use std::process::Command;

use rob_diagnostics::Code;

struct Program {
    title: String,
    source: String,
    line: usize,
}

fn programs(text: &str) -> Vec<Program> {
    let parts = text.split("//// ").skip(1);
    let program = |part: &str| {
        let (title, source) = part.split_once('\n').unwrap();
        let written = title
            .strip_suffix(')')
            .and_then(|title| title.rsplit_once("(line "));
        let line = match written {
            Some((_, line)) => line.parse().unwrap(),
            None => {
                let mut lines = source.lines();
                let index = lines.position(|line| line.ends_with("// error"));
                index.unwrap_or_else(|| panic!("no '// error' in: {title}")) + 1
            }
        };
        Program {
            title: title.to_owned(),
            source: source.to_owned(),
            line,
        }
    };
    parts.map(program).collect()
}

/// The code and the line of each error that the real command gives.
fn errors(file: &Path) -> Vec<(String, usize)> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
    let output = command
        .args(["check", "--json"])
        .arg(file)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let errors = text.lines().map(|line| {
        let error: serde_json::Value = serde_json::from_str(line).unwrap();
        let line = error["span"]["line"].as_u64().unwrap();
        (error["code"].as_str().unwrap().to_owned(), line as usize)
    });
    errors.collect()
}

#[test]
fn rejected_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rejected");
    let mut count = 0;
    let mut wrong = Vec::new();
    for code in Code::ALL {
        let code = code.as_str();
        // Every code needs an example, so that a new one cannot be forgotten.
        let text = fs::read_to_string(dir.join(format!("{code}.rob")));
        let text = text.unwrap_or_else(|_| panic!("no program for {code}"));
        for program in programs(&text) {
            count += 1;
            let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{code}.rob"));
            fs::write(&file, &program.source).unwrap();
            let found = errors(&file);
            let expected = [(code.to_owned(), program.line)];
            if found != expected {
                let title = program.title;
                wrong.push(format!(
                    "{code} {title}: expected {expected:?}, found {found:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert!(count >= 100, "only {count} programs");
    let files = fs::read_dir(&dir).unwrap().count();
    assert_eq!(files, Code::ALL.len(), "a file has the name of no code");
}
