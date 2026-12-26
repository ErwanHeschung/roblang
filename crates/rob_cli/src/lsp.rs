//! `rob lsp`: an editor sends the text while a person types, and receives the errors.
//!
//! This follows the language server protocol:
//! <https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/>.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Duration;

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rob_diagnostics::{Applicability, Diagnostic, Edit};
use rob_span::Span;
use serde_json::{json, Value};

use crate::project::Project;
use crate::sources::{read_saved, Sources};

/// The errors wait for a pause of this time in the typing.
const PAUSE: Duration = Duration::from_millis(150);

/// Answers the editor until it closes.
pub fn serve() -> Result<(), String> {
    let (connection, threads) = Connection::stdio();
    let abilities = json!({
        // The editor sends the whole text after each change.
        "textDocumentSync": { "openClose": true, "change": 1 },
        "codeActionProvider": { "codeActionKinds": ["quickfix"] },
        "documentFormattingProvider": true,
    });
    let started = connection.initialize(abilities);
    started.map_err(|error| error.to_string())?;
    let mut server = Server {
        connection,
        documents: BTreeMap::new(),
        found: BTreeMap::new(),
        must_check: false,
    };
    let result = server.listen();
    // The thread that writes only stops once nobody can send.
    drop(server);
    result?;
    threads.join().map_err(|error| error.to_string())
}

/// A file that the editor shows.
struct Document {
    /// As the editor wrote it: there are several ways to write the same one.
    uri: String,
    text: String,
}

/// An error as the editor wants it.
#[derive(Clone, PartialEq)]
struct Found {
    diagnostic: Value,
    /// The actions that correct it.
    fixes: Vec<Value>,
}

struct Server {
    connection: Connection,
    documents: BTreeMap<PathBuf, Document>,
    /// The files that have errors on the screen.
    found: BTreeMap<PathBuf, Vec<Found>>,
    must_check: bool,
}

impl Server {
    fn listen(&mut self) -> Result<(), String> {
        loop {
            let received = match self.must_check {
                true => self.connection.receiver.recv_timeout(PAUSE).ok(),
                false => match self.connection.receiver.recv() {
                    Ok(message) => Some(message),
                    // The editor is gone.
                    Err(_) => return Ok(()),
                },
            };
            match received {
                None => self.check()?,
                Some(Message::Request(request)) => {
                    let is_end = self.connection.handle_shutdown(&request);
                    if is_end.map_err(|error| error.to_string())? {
                        return Ok(());
                    }
                    let response = self.answer(request)?;
                    self.send(Message::Response(response))?;
                }
                Some(Message::Notification(notification)) => self.update(notification),
                Some(Message::Response(_)) => {}
            }
        }
    }

    fn send(&self, message: Message) -> Result<(), String> {
        let sent = self.connection.sender.send(message);
        sent.map_err(|error| error.to_string())
    }

    /// Follows what happens in the editor.
    fn update(&mut self, Notification { method, params }: Notification) {
        let file = &params["textDocument"];
        let uri = file["uri"].as_str().unwrap_or_default();
        let text = match &method[..] {
            "textDocument/didOpen" => &file["text"],
            "textDocument/didChange" => match params["contentChanges"].as_array() {
                Some(changes) if !changes.is_empty() => &changes[changes.len() - 1]["text"],
                _ => return,
            },
            "textDocument/didClose" => &Value::Null,
            // Another program changed the files.
            "workspace/didChangeWatchedFiles" => {
                self.must_check = true;
                return;
            }
            _ => return,
        };
        // A file that was never saved has no path.
        let Some(path) = to_path(uri) else { return };
        match text.as_str() {
            Some(text) => {
                let (uri, text) = (uri.to_owned(), text.to_owned());
                self.documents.insert(path, Document { uri, text });
            }
            None => {
                self.documents.remove(&path);
            }
        }
        self.must_check = true;
    }

    fn answer(&mut self, Request { id, method, params }: Request) -> Result<Response, String> {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        let path = to_path(uri).unwrap_or_default();
        let result = match &method[..] {
            "textDocument/codeAction" => {
                // The places must be those of the text that the person sees.
                if self.must_check {
                    self.check()?;
                }
                let found = self.found.get(&path).into_iter().flatten();
                let found = found.filter(|found| {
                    let own = &found.diagnostic["range"];
                    let asked = &params["range"];
                    place(&own["start"]) <= place(&asked["end"])
                        && place(&asked["start"]) <= place(&own["end"])
                });
                Value::Array(found.flat_map(|found| found.fixes.clone()).collect())
            }
            "textDocument/formatting" => match self.documents.get(&path) {
                Some(document) => format(&document.text),
                None => Value::Null,
            },
            _ => {
                let message = format!("'{method}' is not supported");
                let code = ErrorCode::MethodNotFound as i32;
                return Ok(Response::new_err(id, code, message));
            }
        };
        Ok(Response::new_ok(id, result))
    }

    /// Looks for errors in the open files and in their projects, and sends what changed.
    fn check(&mut self) -> Result<(), String> {
        self.must_check = false;
        let mut found = BTreeMap::new();
        let mut done = BTreeSet::new();
        for path in self.documents.keys() {
            let project = match Project::of(path) {
                Some(Ok(project)) => Some(project),
                Some(Err(error)) => {
                    found.insert(path.clone(), vec![at_the_top(&error)]);
                    continue;
                }
                None => None,
            };
            let root = project.as_ref().map_or(&**path, Project::root);
            if !done.insert(root.to_owned()) {
                continue;
            }
            // Half of a program can surprise the compiler. The server must go on.
            let checked = catch_unwind(AssertUnwindSafe(|| self.errors(path, project.as_ref())));
            match checked {
                Ok(Ok(errors)) => found.extend(errors),
                Ok(Err(error)) => {
                    found.insert(path.clone(), vec![at_the_top(&error)]);
                }
                // What is on the screen stays. The panic is in the log of the editor.
                Err(_) => {
                    let old = self.found.iter();
                    let old = old.filter(|(path, _)| path.starts_with(root));
                    found.extend(old.map(|(path, errors)| (path.clone(), errors.clone())));
                }
            }
        }
        let paths: BTreeSet<_> = self.found.keys().chain(found.keys()).collect();
        for path in paths {
            let errors = found.get(path);
            if errors == self.found.get(path) {
                continue;
            }
            let errors = errors.into_iter().flatten();
            let errors: Vec<_> = errors.map(|found| &found.diagnostic).collect();
            let params = json!({ "uri": self.uri(path), "diagnostics": errors });
            let method = "textDocument/publishDiagnostics".to_owned();
            self.send(Message::Notification(Notification { method, params }))?;
        }
        self.found = found;
        Ok(())
    }

    /// The errors of a file, or of its project.
    fn errors(
        &self,
        path: &Path,
        project: Option<&Project>,
    ) -> Result<BTreeMap<PathBuf, Vec<Found>>, String> {
        let read = |path: &Path| match self.documents.get(path) {
            Some(document) => Ok(document.text.clone()),
            None => read_saved(path),
        };
        let sources = match project {
            Some(project) => Sources::project(project, &read)?,
            None => Sources::file(path, &read)?,
        };
        let root = project.map_or(path.parent(), |project| Some(project.root()));
        let root = root.map_or(String::new(), |root| format!("{}/", root.display()));
        let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for error in crate::analyze(&sources).err().unwrap_or_default() {
            let (path, _) = locate(&sources, error.span);
            let error = self.found(&sources, &root, &error);
            found.entry(path).or_default().push(error);
        }
        Ok(found)
    }

    fn found(&self, sources: &Sources, root: &str, error: &Diagnostic) -> Found {
        let mut message = error.message.clone();
        if let Some(help) = &error.help {
            message += &format!("\nhelp: {help}");
        }
        let diagnostic = json!({
            "range": locate(sources, error.span).1,
            "severity": 1,
            "code": error.code.as_str(),
            "source": "rob",
            // The name of another file is easier to read from the folder of the project.
            "message": message.replace(root, ""),
        });
        let fixes = error.fixes.iter().map(|fix| {
            let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for Edit { span, text } in &fix.edits {
                let (path, range) = locate(sources, *span);
                let edits = changes.entry(self.uri(&path)).or_default();
                edits.push(json!({ "range": range, "newText": text }));
            }
            json!({
                "title": fix.title,
                "kind": "quickfix",
                "diagnostics": [diagnostic],
                "isPreferred": fix.applicability == Applicability::Safe,
                "edit": { "changes": changes },
            })
        });
        let fixes = fixes.collect();
        Found { diagnostic, fixes }
    }

    fn uri(&self, path: &Path) -> String {
        let document = self.documents.get(path);
        document.map_or_else(|| to_uri(path), |document| document.uri.clone())
    }
}

/// An error that has no place in the code.
fn at_the_top(message: &str) -> Found {
    let start = json!({ "line": 0, "character": 0 });
    let diagnostic = json!({
        "range": { "start": start, "end": start },
        "severity": 1,
        "source": "rob",
        "message": message,
    });
    let fixes = Vec::new();
    Found { diagnostic, fixes }
}

/// The change that puts a text in the style of the language. Nothing if it has an error, which is
/// already on the screen.
fn format(text: &str) -> Value {
    let formatted = catch_unwind(|| rob_fmt::format(text));
    match formatted {
        Ok(Ok(new)) if new == text => json!([]),
        Ok(Ok(new)) => json!([{ "range": range(text, 0, text.len()), "newText": new }]),
        _ => Value::Null,
    }
}

/// The file of a span, and its place there.
fn locate(sources: &Sources, span: Span) -> (PathBuf, Value) {
    let files = &sources.files;
    let index = files.index(span.start);
    let own = files.span(&sources.text, index);
    let text = &sources.text[own.start..own.end];
    let range = range(text, span.start - own.start, span.end - own.start);
    (files.name(index).into(), range)
}

fn range(text: &str, start: usize, end: usize) -> Value {
    json!({ "start": position(text, start), "end": position(text, end) })
}

/// The protocol counts from 0, and in units of UTF-16.
fn position(text: &str, offset: usize) -> Value {
    // An error at the end can point after the last character.
    let before = &text[..offset.min(text.len())];
    let start = before.rfind('\n').map_or(0, |index| index + 1);
    let character = before[start..].encode_utf16().count();
    json!({ "line": before.matches('\n').count(), "character": character })
}

/// To compare two positions of the protocol.
fn place(position: &Value) -> (u64, u64) {
    let number = |name: &str| position[name].as_u64().unwrap_or(0);
    (number("line"), number("character"))
}

fn to_path(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    let path = percent_decode_str(path).decode_utf8().ok()?;
    path.starts_with('/').then(|| PathBuf::from(&path[..]))
}

fn to_uri(path: &Path) -> String {
    const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let path = path.to_string_lossy();
    format!("file://{}", utf8_percent_encode(&path, ESCAPED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16() {
        let text = "é\n😀x = 1";
        let at = |offset| place(&position(text, offset));
        assert_eq!(at(0), (0, 0));
        assert_eq!(at(2), (0, 1));
        assert_eq!(at(3), (1, 0));
        assert_eq!(at(7), (1, 2));
        assert_eq!(at(100), (1, 7));
    }

    #[test]
    fn paths_and_uris() {
        let path = Path::new("/a b/é#.rob");
        assert_eq!(to_uri(path), "file:///a%20b/%C3%A9%23.rob");
        assert_eq!(to_path(&to_uri(path)).unwrap(), path);
        assert_eq!(to_path("untitled:Untitled-1"), None);
    }
}
