//! Where the values end, and in which order.

mod common;

use std::fmt::Write;

use common::TYPES;
use rob_ownership::{Exit, Owned, Step};
use rob_parser::parse_file;
use rob_resolve::resolve;

/// One line for each exit. `a?` can be absent, and `user - name` has lost its field.
fn drops(code: &str) -> String {
    let source = format!("{code}\n{TYPES}");
    let parsed = parse_file(&source);
    assert_eq!(parsed.errors, [], "{code}");
    let resolved = resolve(&source, &parsed.file);
    assert_eq!(resolved.errors, [], "{code}");
    let checked = rob_types::check(&source, &parsed.file, &resolved);
    assert_eq!(checked.errors, [], "{code}");
    let ownership = rob_ownership::check(&source, &parsed.file, &resolved, &checked);
    assert_eq!(ownership.errors, [], "{code}");

    let line_of = |offset: usize| source[..offset].matches('\n').count() + 1;
    let show_step = |step: &Step| {
        let drop = match step {
            Step::Drop(drop) => drop,
            Step::Catch(_) => return "[catch]".to_owned(),
            Step::Finally(_) => return "[finally]".to_owned(),
        };
        let mut text = match drop.value {
            Owned::This => "this".to_owned(),
            Owned::Variable(name) => source[name.start..name.end].to_owned(),
            Owned::Temporary(span) => format!("({})", &source[span.start..span.end]),
            Owned::Elements(list) => format!("rest of {}", &source[list.start..list.end]),
        };
        for field in &drop.fields {
            write!(text, ".{field}").unwrap();
        }
        if drop.is_tested {
            text += "?";
        }
        for part in &drop.missing {
            let mark = if part.is_tested { "?" } else { "" };
            write!(text, " - {}{mark}", part.fields.join(".")).unwrap();
        }
        text
    };
    let mut lines: Vec<(usize, Exit, String)> = Vec::new();
    for ((span, exit), steps) in &ownership.drops {
        if span.start >= code.len() {
            continue; // the common types
        }
        let place = match exit {
            Exit::End | Exit::Around => span.end - 1,
            _ => span.start,
        };
        let first = source[span.start..span.end].lines().next().unwrap();
        let name = match exit {
            Exit::End => "end".to_owned(),
            Exit::Around => "around".to_owned(),
            Exit::Jump => first.to_owned(),
            Exit::Error => format!("error of {first}"),
            Exit::Assign => format!("{first} ="),
        };
        let steps: Vec<String> = steps.iter().map(show_step).collect();
        let text = format!("{:>4} {name}: {}", line_of(place), steps.join(", "));
        lines.push((place, *exit, text));
    }
    lines.sort();
    let lines: Vec<String> = lines.into_iter().map(|(_, _, text)| text).collect();
    lines.join("\n")
}

#[test]
fn drop_order() {
    let mut table = String::new();
    for program in include_str!("drops/order.rob").split("//// ").skip(1) {
        let (title, code) = program.split_once('\n').unwrap();
        writeln!(table, "{title}").unwrap();
        for (index, line) in code.trim_end().lines().enumerate() {
            writeln!(table, "{:>4} | {line}", index + 1).unwrap();
        }
        writeln!(table, "destroyed:\n{}\n", drops(code)).unwrap();
    }
    insta::assert_snapshot!(table);
}
