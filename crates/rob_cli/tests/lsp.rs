//! `rob lsp`, with an editor played by the test.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

/// Before a path, which starts with a letter on Windows.
const FILE: &str = if cfg!(windows) { "file:///" } else { "file://" };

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
    let path = file.display().to_string();
    match cfg!(windows) {
        true => format!("{FILE}{}", path.replace('\\', "/")),
        false => format!("{FILE}{path}"),
    }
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
    let good = "package app;\n\nfun one(): Int { return 1; }\n";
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
fn a_dependency() {
    let folder = folder("dependency");
    let (main, other) = (
        folder.join("src/main.rob"),
        folder.join("libs/one/src/one/a.rob"),
    );
    let good =
        "package one;\n\ndata class One(size: Int);\n\ntest \"size\" { assert(One(1).size == 1); }\n";
    let program = "import one.One;\n\nfun main(): Unit { x: Int = One(1).size; }\n";
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    let manifest = "name = \"a\"\n[dependencies]\none = { path = \"src/../libs/one\" }\n";
    fs::write(folder.join("rob.toml"), manifest).unwrap();
    fs::write(folder.join("libs/one/rob.toml"), "name = \"one\"\n").unwrap();
    fs::write(&main, program).unwrap();
    fs::write(&other, good).unwrap();
    let mut editor = Editor::new();
    editor.open(&main, program);

    let ask = |file: &Path, line: u64, character: u64| {
        json!({
            "textDocument": { "uri": uri(file) },
            "position": { "line": line, "character": character },
            "newName": "Two",
        })
    };
    let place = editor.ask("textDocument/definition", ask(&main, 2, 30));
    // The letter of a disk can be written `D:` or `D%3A`.
    let found = place["uri"].as_str().unwrap().replace("%3A", ":");
    assert_eq!(found, uri(&other));
    assert_eq!(
        place["range"]["start"],
        json!({ "line": 2, "character": 11 })
    );
    // Its other users would not follow.
    let renamed = editor.ask("textDocument/rename", ask(&main, 2, 30));
    assert_eq!(renamed, Value::Null);

    editor.change(&main, "import on;\n");
    let list = editor.ask("textDocument/completion", ask(&main, 0, 9));
    assert!(list.to_string().contains("\"one\""), "{list}");
    editor.change(&main, "import one.O;\n");
    let list = editor.ask("textDocument/completion", ask(&main, 0, 12));
    assert!(list.to_string().contains("\"One\""), "{list}");
    editor.change(&main, program);

    // Its errors are shown once, and its own project can rename.
    editor.open(&other, &good.replace("size: Int", "size: Bool"));
    editor.ask("textDocument/documentHighlight", ask(&main, 2, 30));
    editor.change(&other, good);
    let renamed = editor.ask("textDocument/rename", ask(&other, 2, 11));
    assert_eq!(
        renamed["changes"].as_object().unwrap().len(),
        1,
        "{renamed}"
    );
    fs::write(
        folder.join("rob.toml"),
        manifest.replace("libs/one", "none"),
    )
    .unwrap();
    editor.tell("workspace/didChangeWatchedFiles", json!({ "changes": [] }));
    loop {
        let (name, errors) = editor.errors();
        if name == "main.rob"
            && errors
                .iter()
                .any(|e| e.contains("cannot find the dependency"))
        {
            break;
        }
    }
    editor.close();
}

/// An editor never waits for a server.
#[test]
fn a_dependency_that_is_not_downloaded() {
    let folder = folder("offline");
    let main = folder.join("src/main.rob");
    let manifest = "name = \"a\"\n[dependencies]\n\
                    one = { git = \"https://example.com/one\", version = \"1.0.0\" }\n";
    fs::write(folder.join("rob.toml"), manifest).unwrap();
    fs::write(&main, "fun main(): Unit {}\n").unwrap();
    let mut editor = Editor::new();
    editor.open(&main, "fun main(): Unit {}\n");
    let missing =
        "0:0-0 'rob.lock' does not have https://example.com/one 1.0.0 yet: run 'rob build'";
    assert_eq!(editor.errors(), found("main.rob", &[missing]));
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

const SHAPES: &str = "\
package app;

/// Something with a size.
interface Shape {
    /// In square meters.
    fun area(scale: Double): Double;
}

class Square : Shape {
    side: Double;

    Square(side: Double) {
        this.side = side;
    }

    override fun area(scale: Double): Double {
        return this.side * side * scale;
    }
}

data class Point(x: Int, y: Int) {
    fun plus(other: Point): Point {
        return Point(x = x + other.x, y = y + other.y);
    }
}

enum Color {
    Red,
    Mixed(first: Int, second: Int),
}

fun twice(value: Int): Int {
    return value * 2;
}

fun twice(value: String): String {
    return \"${value}${value}\";
}
";

const MAIN: &str = "\
import app.Shape;
import app.Square;
import app.Point as Place;
import app.Color;
import app.twice;

fun main(): Unit {
    square: Square = Square(2.0);
    shape: shared Shape = shared Square(3.0);
    println(\"${square.area(1.0)} ${shape.area(scale = 1.0)}\");
    place: Place = Place(1, y = 2);
    println(\"${place.plus(place).x}\");
    color: Color = Color.Mixed(1, second = twice(2));
    match (color) {
        Color.Red -> println(\"red\"),
        Color.Mixed(first = a, second = b) -> println(\"${a + b}\"),
    }
    println(twice(\"a\"));
    names: List<String> = List.of(\"b\");
    println(\"${names.size()}\");
}
";

struct Program {
    editor: Editor,
    root: PathBuf,
}

impl Program {
    fn new(name: &str, main: &str) -> Self {
        let root = folder(name);
        fs::write(root.join("rob.toml"), "name = \"demo\"\n").unwrap();
        fs::write(root.join("src/app/shapes.rob"), SHAPES).unwrap();
        fs::write(root.join("src/main.rob"), main).unwrap();
        let mut editor = Editor::new();
        editor.open(&root.join("src/main.rob"), main);
        Self { editor, root }
    }

    /// The parameters for the place of `|` in `line`, which is in one of the files.
    fn at(&self, line: &str) -> Value {
        let wanted = line.replace('|', "");
        for name in ["src/main.rob", "src/app/shapes.rob"] {
            let path = self.root.join(name);
            let text = fs::read_to_string(&path).unwrap();
            if let Some(start) = text.find(&wanted) {
                let at = start + line.find('|').unwrap();
                let number = text[..at].matches('\n').count();
                let from = text[..at].rfind('\n').map_or(0, |end| end + 1);
                return json!({
                    "textDocument": { "uri": uri(&path) },
                    "position": { "line": number, "character": at - from },
                    "context": { "includeDeclaration": true },
                });
            }
        }
        panic!("no '{wanted}'");
    }

    /// `file line:character`
    fn place(location: &Value) -> String {
        let name = location["uri"].as_str().unwrap().rsplit('/').next();
        let start = &location["range"]["start"];
        let (line, character) = (&start["line"], &start["character"]);
        format!("{} {line}:{character}", name.unwrap())
    }

    fn definition(&mut self, line: &str) -> String {
        let params = self.at(line);
        let found = self.editor.ask("textDocument/definition", params);
        assert!(!found.is_null(), "nothing for {line}");
        Self::place(&found)
    }

    fn hover(&mut self, line: &str) -> String {
        let params = self.at(line);
        let found = self.editor.ask("textDocument/hover", params);
        let text = found["contents"]["value"].as_str();
        text.unwrap_or("nothing").to_owned()
    }

    fn references(&mut self, line: &str) -> Vec<String> {
        let params = self.at(line);
        let found = self.editor.ask("textDocument/references", params);
        found.as_array().unwrap().iter().map(Self::place).collect()
    }

    /// The files after the change, or why it is refused.
    fn rename(&mut self, line: &str, new: &str) -> Result<Vec<String>, String> {
        let mut params = self.at(line);
        params["newName"] = json!(new);
        self.editor.requests += 1;
        let id = self.editor.requests;
        let method = "textDocument/rename";
        self.editor
            .send(json!({ "id": id, "method": method, "params": params }));
        let answer = loop {
            let message = self.editor.receive();
            if message["id"] == id {
                break message;
            }
        };
        if let Some(message) = answer["error"]["message"].as_str() {
            return Err(message.to_owned());
        }
        let mut files = Vec::new();
        for (uri, edits) in answer["result"]["changes"].as_object().unwrap() {
            // The letter of a disk, on Windows.
            let path = uri.strip_prefix(FILE).unwrap().replace("%3A", ":");
            let text = fs::read_to_string(path).unwrap();
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            for edit in edits.as_array().unwrap().iter().rev() {
                let (start, end) = (&edit["range"]["start"], &edit["range"]["end"]);
                let at = |place: &Value| place["character"].as_u64().unwrap() as usize;
                let line = &mut lines[start["line"].as_u64().unwrap() as usize];
                line.replace_range(at(start)..at(end), edit["newText"].as_str().unwrap());
            }
            files.push(lines.join("\n"));
        }
        Ok(files)
    }
}

#[test]
fn definitions_of_names() {
    let mut program = Program::new("definitions", MAIN);
    for (line, wanted) in [
        ("import app.Sq|uare", "shapes.rob 8:6"),
        ("= Squ|are(2.0)", "shapes.rob 8:6"),
        ("${squ|are.area", "main.rob 7:4"),
        // The object says which method it is.
        ("${square.ar|ea(1.0)", "shapes.rob 15:17"),
        ("${shape.ar|ea(", "shapes.rob 5:8"),
        ("area(sc|ale = 1.0)", "shapes.rob 5:13"),
        ("= Pl|ace(1, y = 2)", "shapes.rob 20:11"),
        ("Place(1, |y = 2)", "shapes.rob 20:25"),
        ("plus(place).|x", "shapes.rob 20:17"),
        ("this.si|de", "shapes.rob 9:4"),
        ("* si|de *", "shapes.rob 9:4"),
        ("x = x + other.|x", "shapes.rob 20:17"),
        ("Color.Mi|xed(1", "shapes.rob 28:4"),
        ("sec|ond = twice", "shapes.rob 28:22"),
        ("Mixed(fi|rst = a", "shapes.rob 28:10"),
        ("{a + |b}", "main.rob 15:40"),
        // Each call has its overload.
        ("tw|ice(2)", "shapes.rob 31:4"),
        ("twi|ce(\"a\")", "shapes.rob 35:4"),
        // A place just after the name is still on it.
        ("twice|(2)", "shapes.rob 31:4"),
    ] {
        assert_eq!(program.definition(line), wanted, "{line}");
    }
    let params = program.at("names.si|ze()");
    let found = program.editor.ask("textDocument/definition", params);
    assert_eq!(found, Value::Null);
    program.editor.close();
}

#[test]
fn information_about_names() {
    let mut program = Program::new("hover", MAIN);
    let code = |code: &str| format!("```rob\n{code}\n```");
    assert_eq!(program.hover("na|mes: List"), code("names: List<String>"));
    assert_eq!(program.hover("{|a + b"), code("a: Int"));
    assert_eq!(
        program.hover("${shape.ar|ea("),
        code("fun area(scale: Double): Double") + "\n\nIn square meters."
    );
    assert_eq!(
        program.hover("import app.Sha|pe"),
        code("interface Shape") + "\n\nSomething with a size."
    );
    assert_eq!(
        program.hover("= Pl|ace(1"),
        code("data class Point(x: Int, y: Int)")
    );
    assert_eq!(
        program.hover("Color.Mi|xed(1"),
        code("Mixed(first: Int, second: Int)")
    );
    let size = program.hover("names.si|ze()");
    assert!(size.contains("fun size(): Int"), "{size}");
    for nothing in [
        "|import app.Shape",
        "\"re|d\"",
        "Square(2|.0)",
        "app.Point |as",
    ] {
        assert_eq!(program.hover(nothing), "nothing", "{nothing}");
    }
    program.editor.close();
}

#[test]
fn uses_of_names() {
    let mut program = Program::new("references", MAIN);
    // The call through the interface can run the method of the class.
    let area = [
        "main.rob 9:22",
        "main.rob 9:41",
        "shapes.rob 5:8",
        "shapes.rob 15:17",
    ];
    assert_eq!(
        program.references("fun ar|ea(scale: Double): Double;"),
        area
    );
    assert_eq!(program.references("square.ar|ea"), area);
    assert_eq!(
        program.references("fun tw|ice(value: String)"),
        ["main.rob 17:12", "shapes.rob 35:4"]
    );
    let mut params = program.at("fun tw|ice(value: String)");
    params["context"]["includeDeclaration"] = json!(false);
    let found = program.editor.ask("textDocument/references", params);
    assert_eq!(found.as_array().unwrap().len(), 1);
    let params = program.at("pla|ce: Place");
    let found = program.editor.ask("textDocument/documentHighlight", params);
    assert_eq!(found.as_array().unwrap().len(), 3);
    program.editor.close();
}

#[test]
fn renamed_name_of_several_patterns() {
    let more = "    n: Int = match ((1, 2)) { (1, top) | (top, _) -> top };\n    names:";
    let mut program = Program::new("rename_patterns", &MAIN.replacen("    names:", more, 1));
    for line in ["-> to|p", "(1, to|p", "(to|p, _)"] {
        let files = program.rename(line, "best").unwrap();
        let line = "match ((1, 2)) { (1, best) | (best, _) -> best };";
        assert!(files.join("\n").contains(line), "{files:?}");
    }
    program.editor.close();
}

#[test]
fn renamed_names() {
    let mut program = Program::new("rename", MAIN);
    let only = |files: Vec<String>, name: &str| {
        let file = files.into_iter().find(|text| text.contains(name));
        file.unwrap()
    };
    let files = program.rename("shape.ar|ea(", "surface").unwrap();
    assert_eq!(files.len(), 2);
    let all = files.join("\n");
    assert_eq!(all.matches("surface").count(), 4);
    assert_eq!(all.matches("area").count(), 0);

    // The import gives another name, so only the declaration and the import change.
    let files = program.rename("data class Po|int", "Spot").unwrap();
    let main = only(files.clone(), "import");
    assert!(main.contains("import app.Spot as Place;"));
    assert!(main.contains("place: Place = Place(1, y = 2);"));
    let shapes = only(files, "package");
    assert!(shapes.contains("fun plus(other: Spot): Spot {\n        return Spot("));

    // The import brings both functions.
    let files = program.rename("tw|ice(\"a\")", "double").unwrap();
    assert_eq!(files.join("\n").matches("double").count(), 5);

    let files = program.rename("Point(|x: Int", "left").unwrap();
    let shapes = only(files.clone(), "package");
    assert!(shapes.contains("Point(left = left + other.left, y = y + other.y)"));
    assert!(only(files, "import").contains("plus(place).left"));

    let mut refused = |line: &str, new: &str| program.rename(line, new).unwrap_err();
    assert_eq!(
        refused("names.si|ze()", "count"),
        "'size' comes from the standard library"
    );
    assert_eq!(
        refused("fun ma|in", "start"),
        "a program starts with 'main'"
    );
    assert_eq!(
        refused("sq|uare: Square", "class"),
        "'class' is not a valid name"
    );
    assert_eq!(
        refused("= Pl|ace(1", "Spot"),
        "an import gives this name to 'Point'"
    );
    assert_eq!(
        refused("sq|uare: Square", "shape"),
        "'shape' cannot be used: 'shape' is already declared"
    );
    program.editor.close();
}

#[test]
fn a_new_name_cannot_change_what_another_one_means() {
    let main = "\
fun main(): Unit {
    outer: Int = 1;
    if (outer > 0) {
        inner: Int = 2;
        println(outer + inner);
    }
}
";
    let mut program = Program::new("capture", main);
    let error = program.rename("in|ner: Int", "outer").unwrap_err();
    assert_eq!(error, "'outer' already means something else here");
    assert!(program.rename("in|ner: Int", "other").is_ok());
    program.editor.close();
}

#[test]
fn names_in_a_text_with_errors() {
    let main = "\
import app.Point;

fun main(): Unit {
    point: Point = Point(1, 2);
    wrong: Int = \"text\";
    println(\"${point.y}\");
    println(missing);
    println(point.
}
";
    let mut program = Program::new("broken", main);
    assert_eq!(program.definition("{po|int.y}"), "main.rob 3:4");
    assert_eq!(program.definition("{point.|y}"), "shapes.rob 20:25");
    assert_eq!(program.hover("println(mis|sing)"), "nothing");
    let error = program.rename("po|int: Point", "p").unwrap_err();
    assert_eq!(error, "correct the syntax errors first");

    // The answers follow what is typed.
    let main = main
        .replace("    println(point.\n", "")
        .replace("point", "spot");
    let path = program.root.join("src/main.rob");
    program.editor.change(&path, &main);
    fs::write(&path, &main).unwrap();
    assert_eq!(program.definition("{sp|ot.y}"), "main.rob 3:4");
    let files = program.rename("sp|ot: Point", "p").unwrap();
    assert_eq!(files[0].matches("p.y").count(), 1);
    program.editor.close();
}

#[test]
fn outline_of_a_file() {
    let mut program = Program::new("outline", MAIN);
    let path = program.root.join("src/app/shapes.rob");
    program.editor.open(&path, SHAPES);
    let params = json!({ "textDocument": { "uri": uri(&path) } });
    let found = program.editor.ask("textDocument/documentSymbol", params);
    let line = |entry: &Value| {
        let names = entry["children"].as_array().unwrap().iter();
        let names: Vec<_> = names.map(|child| child["name"].as_str().unwrap()).collect();
        let name = entry["name"].as_str().unwrap();
        format!("{} {name}({})", entry["kind"], names.join(", "))
    };
    let lines: Vec<_> = found.as_array().unwrap().iter().map(line).collect();
    assert_eq!(
        lines,
        [
            "11 Shape(area)",
            "5 Square(side, Square, area)",
            "5 Point(x, y, plus)",
            "10 Color(Red, Mixed)",
            "12 twice()",
            "12 twice()",
        ]
    );
    program.editor.close();
}

/// Types a program. `|` is the cursor.
struct Typing {
    program: Program,
}

impl Typing {
    fn new(name: &str) -> Self {
        let program = Program::new(name, "fun main(): Unit {}\n");
        Self { program }
    }

    fn ask(&mut self, method: &str, text: &str) -> Value {
        let path = self.program.root.join("src/main.rob");
        let at = text.find('|').unwrap();
        self.program.editor.change(&path, &text.replace('|', ""));
        let line = text[..at].matches('\n').count();
        let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
        let place = json!({ "line": line, "character": at - start });
        let params = json!({ "textDocument": { "uri": uri(&path) }, "position": place });
        self.program.editor.ask(method, params)
    }

    fn items(&mut self, text: &str) -> Vec<Value> {
        let found = self.ask("textDocument/completion", text);
        let mut items = found.as_array().cloned().unwrap_or_default();
        items.sort_by_key(|item| item["sortText"].as_str().unwrap().to_owned());
        items
    }

    /// Inside `main`, after some variables.
    fn inside(&mut self, code: &str) -> Vec<Value> {
        self.items(&format!(
            "import app.*;\n\nfun main(): Unit {{\n    \
             point: Point = Point(1, 2);\n    \
             maybe: Point? = None;\n    \
             {code}\n    \
             later: Int = 3;\n}}\n"
        ))
    }

    fn names(&mut self, code: &str) -> Vec<String> {
        names(&self.inside(code))
    }

    fn help(&mut self, code: &str) -> Value {
        let text = format!("import app.*;\n\nfun main(): Unit {{\n    {code}\n}}\n");
        self.ask("textDocument/signatureHelp", &text)
    }
}

fn names(items: &[Value]) -> Vec<String> {
    let names = items.iter().map(|item| item["label"].as_str().unwrap());
    names.map(str::to_owned).collect()
}

#[test]
fn members_after_a_dot() {
    let mut typing = Typing::new("members");
    for code in [
        "point.|",
        "point.|;",
        "a: Int = point.|",
        "println(\"${point.|}\");",
        "println(point.|",
        "println(point.|);",
        "if (point.| > 2) {}",
        "while (point.|",
        "if (point.|)",
        "for (i: Int in point.|)",
        "point.pl|",
        "f: (Int) -> Int = (x: Int) -> point.|",
        "Point(1, 2).|",
        "maybe?.|",
        "point.pl|us(point);",
    ] {
        let names = typing.names(code);
        assert_eq!(
            names.get(..3).unwrap_or(&names),
            ["plus", "x", "y"],
            "{code}"
        );
        assert!(!names.contains(&"println".to_owned()), "{code}");
    }
    let items = typing.inside("point.|");
    assert_eq!(items[0]["detail"], "plus(other: Point): Point");
    assert_eq!(items[1]["detail"], "Int");
    // The type parameters have their value.
    let items = typing.inside("List.of(\"a\").|");
    let push = items.iter().find(|item| item["label"] == "get").unwrap();
    assert!(
        push["detail"].as_str().unwrap().contains("String"),
        "{push}"
    );
    // Without `?.`, there is only what an optional value has.
    let names = typing.names("maybe.|");
    assert!(!names.contains(&"x".to_owned()), "{names:?}");

    assert_eq!(typing.names("c: Color = Color.|")[..2], ["Mixed", "Red"]);
    let code = "match (Color.Red) {\n        Color.|\n    }";
    assert_eq!(typing.names(code)[..2], ["Mixed", "Red"]);
    let names = typing.names("l: List<Int> = List.|");
    assert!(names.contains(&"of".to_owned()), "{names:?}");
    assert!(!names.contains(&"push".to_owned()), "{names:?}");
    typing.program.editor.close();
}

#[test]
fn names_at_a_place() {
    let mut typing = Typing::new("names");
    for code in [
        "|",
        "p|",
        "x: Int = p|",
        "println(|",
        "return |;",
        "if (|) {}",
    ] {
        let names = typing.names(code);
        for name in [
            "point", "maybe", "println", "twice", "Point", "return", "List",
        ] {
            assert!(
                names.contains(&name.to_owned()),
                "{name} in {code}: {names:?}"
            );
        }
        // It does not exist yet.
        assert!(!names.contains(&"later".to_owned()), "{code}");
    }
    let names = typing.names("x: |");
    assert!(names.contains(&"Point".to_owned()), "{names:?}");
    assert!(!names.contains(&"point".to_owned()), "{names:?}");
    let names = typing.names("x: List<|>");
    assert!(names.contains(&"Point".to_owned()), "{names:?}");
    for code in ["// p|", "/* p| */", "println(\"p|\");", "x: Int = 1|;"] {
        assert_eq!(typing.names(code), [""; 0], "{code}");
    }

    let names = self::names(&typing.items("import app.|\n\nfun main(): Unit {}\n"));
    assert_eq!(names, ["Color", "Point", "Shape", "Square", "twice"]);
    let names = self::names(&typing.items("import a|;\n\nfun main(): Unit {}\n"));
    assert_eq!(names, ["app"]);

    let class = "class A { size: Int; A(size: Int) { this.size = size; } fun f(other: Int): Int {\n        return |\n    }\n }\n\nfun main(): Unit {}\n";
    let names = self::names(&typing.items(class));
    for name in ["size", "f", "other", "this"] {
        assert!(names.contains(&name.to_owned()), "{name}: {names:?}");
    }
    typing.program.editor.close();
}

#[test]
fn what_is_inserted() {
    let mut typing = Typing::new("inserted");
    let mut inserted = |code: &str, name: &str| {
        let items = typing.inside(code);
        let item = items.iter().find(|item| item["label"] == name).unwrap();
        item["textEdit"].clone()
    };
    // The whole name changes, also after the cursor.
    let edit = inserted("point.pl|ux", "plus");
    let range = json!({
        "start": { "line": 5, "character": 10 },
        "end": { "line": 5, "character": 14 },
    });
    assert_eq!(edit, json!({ "newText": "plus", "range": range }));
    assert_eq!(inserted("\"a\".le|", "length")["newText"], "length()");
    assert_eq!(inserted("\"a\".le|()", "length")["newText"], "length");
    // The names of the parameters that have no value yet.
    assert_eq!(inserted("Point(1, |)", "y =")["newText"], "y =");
    assert!(!typing.names("Point(1, |)").contains(&"x =".to_owned()));
    assert!(!typing.names("Point(y = 1, |)").contains(&"y =".to_owned()));
    typing.program.editor.close();
}

#[test]
fn parameters_of_a_call() {
    let mut typing = Typing::new("parameters");
    let mut shown = |code: &str| {
        let help = typing.help(code);
        assert!(!help.is_null(), "{code}");
        let index = help["activeSignature"].as_u64().unwrap() as usize;
        let signature = &help["signatures"][index];
        let label = signature["label"].as_str().unwrap();
        let active = help["activeParameter"].as_u64().unwrap() as usize;
        let place = &signature["parameters"][active]["label"];
        let part = match place[0].as_u64() {
            Some(start) => &label[start as usize..place[1].as_u64().unwrap() as usize],
            None => "nothing",
        };
        format!("{label} / {part}")
    };
    let point = "Point(x: Int, y: Int): Point";
    for (code, wanted) in [
        ("p: Point = Point(|", "x: Int"),
        ("p: Point = Point(|);", "x: Int"),
        ("p: Point = Point(1, |", "y: Int"),
        ("p: Point = Point(1, 2 + |);", "y: Int"),
        ("p: Point = Point(1|, 2);", "x: Int"),
        ("p: Point = Point(y = |", "y: Int"),
        ("p: Point = Point(y = 1, x = |);", "x: Int"),
        ("p: Point = Point(twice(2), |);", "y: Int"),
        ("p: Point = Point(1, 2, |);", "nothing"),
    ] {
        assert_eq!(shown(code), format!("{point} / {wanted}"), "{code}");
    }
    assert_eq!(
        shown("p: Point = Point(twice(|), 2);"),
        "twice(value: Int): Int / value: Int"
    );
    assert_eq!(
        shown("Point(1, 2).plus(|"),
        "plus(other: Point): Point / other: Point"
    );
    assert_eq!(
        shown("println(\"${Point(1, 2).plus(|)}\");"),
        "plus(other: Point): Point / other: Point"
    );
    assert_eq!(
        shown("twice(\"a, (|\");"),
        "twice(value: Int): Int / value: Int"
    );
    let help = typing.help("twice(|");
    assert_eq!(help["signatures"].as_array().unwrap().len(), 2);
    for code in ["|", "if (|) {}", "x: Int = (|", "twice(2)|;"] {
        assert_eq!(typing.help(code), Value::Null, "{code}");
    }
    typing.program.editor.close();
}
