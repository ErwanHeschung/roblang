//! Turns parse errors into diagnostics.

use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_lexer::LexErrorKind;
use rob_span::Span;

use crate::{ParseError, ParseErrorKind};

impl ParseError {
    pub fn to_diagnostic(&self, source: &str) -> Diagnostic {
        let span = self.span;
        let mut help = None;
        let mut fix = None;
        let code = match &self.kind {
            ParseErrorKind::Lex(kind) => {
                match kind {
                    LexErrorKind::UnexpectedCharacter => {
                        help = character_help(&source[span.start..span.end]);
                    }
                    LexErrorKind::LoneDollar => {
                        let edits = vec![Edit::insert(span.start, "\\")];
                        fix = Some(Fix::safe("write '\\$'", edits));
                    }
                    LexErrorKind::BareInterpolation => {
                        let name = &source[span.start + 1..span.end];
                        let text = format!("${{{name}}}");
                        let title = format!("write '{text}'");
                        fix = Some(Fix::safe(title, vec![Edit::replace(span, text)]));
                    }
                    _ => {}
                }
                lexical_code(*kind)
            }
            ParseErrorKind::MissingSemicolon { .. } => {
                fix = Some(Fix::safe("add ';'", vec![Edit::insert(span.start, ";")]));
                Code::Expected
            }
            ParseErrorKind::MissingComma { .. } => {
                fix = Some(Fix::safe("add ','", vec![Edit::insert(span.start, ",")]));
                Code::Expected
            }
            ParseErrorKind::Expected { .. } => Code::Expected,
            ParseErrorKind::KeywordAsName { .. } => {
                help = Some("choose another name".to_owned());
                Code::Expected
            }
            ParseErrorKind::NeedlessMove => {
                let text = "a variable, a tuple or 'return' takes the value without this word";
                help = Some(text.to_owned());
                let edits = vec![Edit::delete(with_space_after(source, span))];
                fix = Some(Fix::safe("remove 'move'", edits));
                Code::Expected
            }
            ParseErrorKind::InvalidAssignmentTarget => Code::InvalidAssignmentTarget,
            ParseErrorKind::NotChainable(_) => Code::NotChainable,
            ParseErrorKind::MissingElse => Code::MissingElse,
            ParseErrorKind::TryWithoutHandler => Code::TryWithoutHandler,
            ParseErrorKind::TryBlockAsValue => {
                help = Some("assign a variable inside the 'try' block instead".to_owned());
                Code::TryBlockAsValue
            }
            ParseErrorKind::InterpolatedPattern => {
                help = Some("use a guard: 'text if text == ... -> ...'".to_owned());
                Code::InterpolatedPattern
            }
            ParseErrorKind::EmptyRange => Code::EmptyRange,
            ParseErrorKind::ConflictingModifiers(first, second) => {
                if first == second {
                    let edits = vec![Edit::delete(with_space_after(source, span))];
                    fix = Some(Fix::safe(format!("remove '{}'", second.symbol()), edits));
                }
                Code::ConflictingModifiers
            }
            ParseErrorKind::ReceiverModeOutsideType => {
                help = Some("mark the parameter instead: 'fun f(mut x: Type)'".to_owned());
                Code::ReceiverModeOutsideType
            }
            ParseErrorKind::ConstantWithoutValue => Code::ConstantWithoutValue,
            ParseErrorKind::NestedType => Code::NestedType,
            ParseErrorKind::ImportAfterDeclaration => Code::ImportAfterDeclaration,
            ParseErrorKind::LocalDeclaration => {
                help = Some("move it out, or use a lambda: 'f: (Int) -> Int = ...'".to_owned());
                Code::LocalDeclaration
            }
            ParseErrorKind::MisplacedYield => {
                let text =
                    "write 'fun name(): yields Type'; a lambda or a 'finally' cannot 'yield'";
                help = Some(text.to_owned());
                Code::MisplacedYield
            }
            ParseErrorKind::TooDeep => Code::TooDeep,
            ParseErrorKind::OtherSpelling(advice) => {
                help.clone_from(&advice.help);
                fix.clone_from(&advice.fix);
                Code::OtherSpelling
            }
            ParseErrorKind::Foreign(foreign) => {
                help.clone_from(&foreign.help);
                fix.clone_from(&foreign.fix);
                Code::ForeignSyntax
            }
        };
        Diagnostic {
            code,
            message: self.kind.to_string(),
            span,
            help,
            fixes: fix.into_iter().collect(),
        }
    }
}

fn lexical_code(kind: LexErrorKind) -> Code {
    match kind {
        LexErrorKind::UnexpectedCharacter => Code::UnexpectedCharacter,
        LexErrorKind::InvalidNumber => Code::InvalidNumber,
        LexErrorKind::NumberTooLarge => Code::NumberTooLarge,
        LexErrorKind::InvalidCharLiteral => Code::InvalidCharLiteral,
        LexErrorKind::InvalidEscape => Code::InvalidEscape,
        LexErrorKind::LoneDollar => Code::LoneDollar,
        LexErrorKind::BareInterpolation => Code::OtherSpelling,
        LexErrorKind::UnterminatedString => Code::UnterminatedString,
        LexErrorKind::UnterminatedInterpolation => Code::UnterminatedInterpolation,
        LexErrorKind::UnterminatedComment => Code::UnterminatedComment,
        LexErrorKind::InterpolationTooDeep => Code::InterpolationTooDeep,
    }
}

fn character_help(text: &str) -> Option<String> {
    let help = match text {
        "@" => "Rob has no annotations; 'override' is a keyword",
        "#" => "comments start with '//'",
        _ => return None,
    };
    Some(help.to_owned())
}

/// Extends `span` over the spaces that follow it.
pub(crate) fn with_space_after(source: &str, span: Span) -> Span {
    let rest = &source[span.end..];
    let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    Span::new(span.start, span.end + spaces)
}
