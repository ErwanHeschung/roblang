use std::fmt::Write;

use rob_span::{Files, LineColumn};

use crate::Diagnostic;

/// Writes the message, the line of code with the problem underlined, then the advice.
pub fn to_text(files: &Files, source: &str, diagnostic: &Diagnostic) -> String {
    let span = diagnostic.span;
    let index = files.index(span.start);
    let file = files.name(index);
    let LineColumn { line, column } = files.position(source, span.start);
    let own = files.span(source, index);
    let text = source[own.start..own.end]
        .lines()
        .nth(line - 1)
        .unwrap_or("");
    // Tabs are kept, so that the marker lines up whatever their width.
    let padding: String = text
        .chars()
        .take(column - 1)
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let left = text.chars().count().saturating_sub(column - 1);
    let width = source[span.start..span.end].chars().count();
    let marker = "^".repeat(width.min(left).max(1));
    let number = line.to_string();
    let gutter = " ".repeat(number.len());

    let mut out = format!(
        "{file}:{line}:{column}: error[{}]: {}\n {number} | {text}\n {gutter} | {padding}{marker}\n",
        diagnostic.code.as_str(),
        diagnostic.message
    );
    if let Some(help) = &diagnostic.help {
        let _ = writeln!(out, " {gutter} = help: {help}");
    }
    for fix in &diagnostic.fixes {
        let _ = writeln!(out, " {gutter} = fix: {}", fix.title);
    }
    out
}
