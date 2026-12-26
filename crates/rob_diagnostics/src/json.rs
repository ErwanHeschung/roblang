use rob_span::{Files, LineColumn, Span};
use serde::Serialize;

use crate::{Applicability, Diagnostic};

/// The version of the JSON format. Increased when a field changes or disappears.
pub const JSON_SCHEMA: u32 = 1;

#[derive(Serialize)]
struct JsonDiagnostic<'a> {
    schema: u32,
    code: &'a str,
    severity: &'a str,
    message: &'a str,
    file: &'a str,
    span: JsonSpan,
    help: Option<&'a str>,
    fixes: Vec<JsonFix<'a>>,
}

#[derive(Serialize)]
struct JsonSpan {
    start: usize,
    end: usize,
    line: usize,
    column: usize,
}

#[derive(Serialize)]
struct JsonFix<'a> {
    title: &'a str,
    applicability: &'a str,
    edits: Vec<JsonEdit<'a>>,
}

#[derive(Serialize)]
struct JsonEdit<'a> {
    file: &'a str,
    start: usize,
    end: usize,
    text: &'a str,
}

/// Writes a diagnostic as one line of JSON, without the line break.
pub fn to_json(files: &Files, source: &str, diagnostic: &Diagnostic) -> String {
    // The offsets are those of the file, which is one of several.
    let place = |span: Span| {
        let index = files.index(span.start);
        let first = files.span(source, index).start;
        (files.name(index), span.start - first, span.end - first)
    };
    let (file, start, end) = place(diagnostic.span);
    let LineColumn { line, column } = files.position(source, diagnostic.span.start);
    let fixes = diagnostic.fixes.iter().map(|fix| JsonFix {
        title: &fix.title,
        applicability: match fix.applicability {
            Applicability::Safe => "safe",
            Applicability::Suggestion => "suggestion",
        },
        edits: fix
            .edits
            .iter()
            .map(|edit| {
                let (file, start, end) = place(edit.span);
                let text = &edit.text;
                JsonEdit {
                    file,
                    start,
                    end,
                    text,
                }
            })
            .collect(),
    });
    let json = JsonDiagnostic {
        schema: JSON_SCHEMA,
        code: diagnostic.code.as_str(),
        severity: "error",
        message: &diagnostic.message,
        file,
        span: JsonSpan {
            start,
            end,
            line,
            column,
        },
        help: diagnostic.help.as_deref(),
        fixes: fixes.collect(),
    };
    serde_json::to_string(&json).expect("strings and numbers can always be written")
}
