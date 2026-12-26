use rob_span::{LineColumn, Span};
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
    start: usize,
    end: usize,
    text: &'a str,
}

/// Writes a diagnostic as one line of JSON, without the line break.
pub fn to_json(file: &str, source: &str, diagnostic: &Diagnostic) -> String {
    let Span { start, end } = diagnostic.span;
    let LineColumn { line, column } = LineColumn::new(source, start);
    let fixes = diagnostic.fixes.iter().map(|fix| JsonFix {
        title: &fix.title,
        applicability: match fix.applicability {
            Applicability::Safe => "safe",
            Applicability::Suggestion => "suggestion",
        },
        edits: fix
            .edits
            .iter()
            .map(|edit| JsonEdit {
                start: edit.span.start,
                end: edit.span.end,
                text: &edit.text,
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
