//! Errors reported by every stage of the compiler.
//!
//! The same [`Diagnostic`] is written as text for people, and as JSON for tools and AI
//! agents. `docs/diagnostics.md` documents both.

mod code;
mod json;
mod text;

use rob_span::Span;

pub use code::Code;
pub use json::{to_json, JSON_SCHEMA};
pub use text::to_text;

/// A problem in the source code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    /// What is wrong, in one line.
    pub message: String,
    pub span: Span,
    /// How to solve it, in words.
    pub help: Option<String>,
    /// Each one is enough. The best comes first.
    pub fixes: Vec<Fix>,
}

/// A change to the source that solves a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub title: String,
    pub applicability: Applicability,
    /// In source order, without overlap.
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applicability {
    /// Preserves the intent of the program, so a tool can apply it alone.
    Safe,
    /// Must be reviewed.
    Suggestion,
}

/// Replaces the text at `span`. An empty span is an insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub span: Span,
    pub text: String,
}

impl Fix {
    pub fn safe(title: impl Into<String>, edits: Vec<Edit>) -> Self {
        Self {
            title: title.into(),
            applicability: Applicability::Safe,
            edits,
        }
    }

    pub fn safe_if(is_safe: bool, title: impl Into<String>, edits: Vec<Edit>) -> Self {
        match is_safe {
            true => Self::safe(title, edits),
            false => Self::suggestion(title, edits),
        }
    }

    pub fn suggestion(title: impl Into<String>, edits: Vec<Edit>) -> Self {
        Self {
            title: title.into(),
            applicability: Applicability::Suggestion,
            edits,
        }
    }
}

impl Edit {
    pub fn replace(span: Span, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { span, text }
    }

    pub fn insert(offset: usize, text: impl Into<String>) -> Self {
        Self::replace(Span::new(offset, offset), text)
    }

    pub fn delete(span: Span) -> Self {
        Self::replace(span, "")
    }
}
