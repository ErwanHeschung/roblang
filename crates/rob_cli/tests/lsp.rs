//! `rob lsp`, with an editor played by the test.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct Editor {
    server: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    requests: u64,
}

impl Editor {
    fn new() -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rob"));
        let command = command.arg("lsp").stdin(Stdio::piped());
        let mut server = command.stdout(Stdio::piped()).spawn().unwrap();
        let input = server.stdin.take().unwrap();
        let output = BufReader::new(server.stdout.take().unwrap());
        let mut editor = Self {
            server,
            input,
            output,
            requests: 0,
        };
        let abilities = editor.ask("initialize", json!({ "capabilities": {} }));
        assert_eq!(abilities["capabilities"]["textDocumentSync"]["change"], 1);
        editor.tell("initialized", json!({}));
        editor
    }

    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let text = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(self.output.read_line(&mut line).unwrap() > 0, "it stopped");
            if let Some(number) = line.strip_prefix("Content-Length: ") {
                length = number.trim().parse().unwrap();
            } else if line == "\r\n" {
                break;
            }
        }
        let mut text = vec![0; length];
        self.output.read_exact(&mut text).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    fn tell(&mut self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    /// The answer to a request. The errors that come before it are ignored.
    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.requests += 1;
        let id = self.requests;
        self.send(json!({ "id": id, "method": method, "params": params }));
        loop {
            let message = self.receive();
            if message["id"] == id {
                return message["result"].clone();
            }
        }
    }

    fn open(&mut self, file: &Path, text: &str) {
        let file = json!({ "uri": uri(file), "languageId": "rob", "version": 1, "text": text });
        self.tell("textDocument/didOpen", json!({ "textDocument": file }));
    }

    fn change(&mut self, file: &Path, text: &str) {
        let file = json!({ "uri": uri(file), "version": 2 });
        let changes = json!([{ "text": text }]);
        let params = json!({ "textDocument": file, "contentChanges": changes });
        self.tell("textDocument/didChange", params);
    }

    /// The next file whose errors change, as `name line:start-end message`.
    fn errors(&mut self) -> (String, Vec<String>) {
        let message = self.receive();
        assert_eq!(message["method"], "textDocument/publishDiagnostics");
        let params = &message["params"];
        let name = params["uri"].as_str().unwrap().rsplit('/').next();
        let errors = params["diagnostics"].as_array().unwrap().iter();
        let errors = errors.map(|error| {
            let (start, end) = (&error["range"]["start"], &error["range"]["end"]);
            let (line, from, to) = (&start["line"], &start["character"], &end["character"]);
            format!("{line}:{from}-{to} {}", error["message"].as_str().unwrap())
        });
        (name.unwrap().to_owned(), errors.collect())
    }

    fn close(mut self) {
        assert_eq!(self.ask("shutdown", Value::Null), Value::Null);
        self.tell("exit", Value::Null);
        assert_eq!(self.server.wait().unwrap().code(), Some(0));
    }
}

fn uri(file: &Path) -> String {
    format!("file://{}", file.display())
}

fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("lsp")
        .join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(folder.join("src/app")).unwrap();
    folder
}

fn found(name: &str, errors: &[&str]) -> (String, Vec<String>) {
    let errors = errors.iter().map(|error| error.to_string());
    (name.to_owned(), errors.collect())
}

#[test]
fn errors_and_fixes_in_a_text_that_is_not_saved() {
    let file = folder("file").join("a.rob");
    fs::write(&file, "fun main(): Unit {}\n").unwrap();
    let mut editor = Editor::new();
    editor.open(
        &file,
        "fun main(): Unit {\n    s: String = \"😀\"; printn(s);\n}\n",
    );
    let unknown = "1:22-28 unknown name 'printn'";
    assert_eq!(editor.errors(), found("a.rob", &[unknown]));

    let place = |character: u64| {
        let place = json!({ "line": 1, "character": character });
        json!({
            "textDocument": { "uri": uri(&file) },
            "range": { "start": place, "end": place },
            "context": { "diagnostics": [] },
        })
    };
    let fixes = editor.ask("textDocument/codeAction", place(25));
    assert_eq!(fixes[0]["title"], "write 'print'");
    let edit = &fixes[0]["edit"]["changes"][uri(&file)][0];
    assert_eq!(edit["newText"], "print");
    assert_eq!(edit["range"]["start"]["character"], 22);
    let elsewhere = editor.ask("textDocument/codeAction", place(3));
    assert_eq!(elsewhere, json!([]));

    editor.change(&file, "fun main(): Unit {}\n");
    assert_eq!(editor.errors(), found("a.rob", &[]));
    // The start of a program, as someone types it.
    editor.change(&file, "fun main(): Unit { x: Int = ");
    let (_, errors) = editor.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    editor.tell(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": uri(&file) } }),
    );
    assert_eq!(editor.errors(), found("a.rob", &[]));
    editor.close();
}

#[test]
fn errors_in_the_other_files_of_a_project() {
    let folder = folder("project");
    let (main, other) = (folder.join("src/main.rob"), folder.join("src/app/a.rob"));
    let good = "package app;\n\npublic fun one(): Int { return 1; }\n";
    let program = "import app.one;\n\nfun main(): Unit { x: Int = one(); }\n";
    fs::write(folder.join("rob.toml"), "name = \"a\"\n").unwrap();
    fs::write(&main, program).unwrap();
    fs::write(&other, good).unwrap();
    let mut editor = Editor::new();
    editor.open(
        &other,
        &good.replace("Int { return 1", "Bool { return true"),
    );
    let (name, errors) = editor.errors();
    assert_eq!((&name[..], errors.len()), ("main.rob", 1), "{errors:?}");
    // Another program changes the file that uses it.
    fs::write(&main, program.replace("x: Int", "x: Bool")).unwrap();
    editor.tell("workspace/didChangeWatchedFiles", json!({ "changes": [] }));
    assert_eq!(editor.errors(), found("main.rob", &[]));
    fs::write(folder.join("rob.toml"), "nam = 1\n").unwrap();
    editor.tell("workspace/didChangeWatchedFiles", json!({ "changes": [] }));
    let (name, errors) = editor.errors();
    assert_eq!(name, "a.rob");
    assert!(errors[0].contains("rob.toml is not valid"), "{errors:?}");
    editor.close();
}

#[test]
fn format() {
    let file = folder("format").join("a.rob");
    let mut editor = Editor::new();
    let ask = json!({ "textDocument": { "uri": uri(&file) }, "options": {} });
    editor.open(&file, "fun main( ):Unit{}");
    let edits = editor.ask("textDocument/formatting", ask.clone());
    assert_eq!(edits[0]["newText"], "fun main(): Unit {}\n");
    assert_eq!(
        edits[0]["range"]["end"],
        json!({ "line": 0, "character": 18 })
    );
    editor.change(&file, "fun main(): Unit {}\n");
    let edits = editor.ask("textDocument/formatting", ask.clone());
    assert_eq!(edits, json!([]));
    editor.change(&file, "fun main(");
    let edits = editor.ask("textDocument/formatting", ask);
    assert_eq!(edits, Value::Null);
    editor.close();
}
