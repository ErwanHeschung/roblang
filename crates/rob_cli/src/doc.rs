//! `rob doc`: what the standard library has, from its files. `rob guide`: how to write Rob.

use std::fmt::Write as _;

use rob_ast::{Decl, DeclKind};
use rob_std::StdFile;

const GUIDE: &str = include_str!("../../../skills/rob/SKILL.md");

/// How many functions with the same name are shown with their type.
const MAX_OVERLOADS: usize = 3;

/// The guide, without what is only for the tools that load it.
pub fn guide() -> &'static str {
    let text = GUIDE.splitn(3, "---\n").nth(2);
    text.expect("the guide has a header").trim_start()
}

/// `None` if nothing has this name.
pub fn doc(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    match name.split_once('.') {
        Some((owner, member)) => {
            let owner = if owner == "T?" { "Option" } else { owner };
            for (file, _, item) in declarations().filter(|(_, name, _)| *name == owner) {
                let found = find(file, item, member);
                if !found.is_empty() {
                    parts.push(found.join("\n"));
                }
            }
        }
        None => {
            let name = if name == "T?" { "Option" } else { name };
            for (file, _, decl) in declarations().filter(|(_, known, _)| *known == name) {
                parts.push(whole(file, decl));
            }
            if parts.is_empty() {
                for (file, owner, decl) in declarations() {
                    let found = find(file, decl, name);
                    if !found.is_empty() {
                        parts.push(format!("// {owner}\n{}", found.join("\n")));
                    }
                }
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n") + "\n")
}

/// The names of the standard library, with a line for each file.
pub fn names() -> String {
    let mut out = String::new();
    for file in rob_std::files() {
        let title = file.name.trim_end_matches(".rob");
        let mut names: Vec<&str> = Vec::new();
        for name in file.file.declarations.iter().filter_map(name) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let _ = writeln!(out, "{title:<12} {}", names.join(", "));
    }
    out
}

fn declarations() -> impl Iterator<Item = (&'static StdFile, &'static str, &'static Decl)> {
    let files = rob_std::files().iter();
    files.flat_map(|file| {
        let all = file.file.declarations.iter();
        all.filter_map(move |decl| Some((file, name(decl)?, decl)))
    })
}

fn name(decl: &Decl) -> Option<&str> {
    let name = match &decl.kind {
        DeclKind::Class(item) => &item.name,
        DeclKind::Interface(item) => &item.name,
        DeclKind::Enum(item) => &item.name,
        DeclKind::Function(item) => &item.name,
        DeclKind::Alias(item) => &item.name,
        DeclKind::Field(item) => &item.name,
        DeclKind::Init(_) => return None,
    };
    Some(&name.text)
}

fn members(decl: &Decl) -> &[Decl] {
    match &decl.kind {
        DeclKind::Class(item) => &item.members,
        DeclKind::Interface(item) => &item.members,
        DeclKind::Enum(item) => &item.members,
        _ => &[],
    }
}

/// A declaration with the comments before it.
fn whole(file: &StdFile, decl: &Decl) -> String {
    let source = file.source;
    let start = comment(source, decl.span.start);
    let mut out = source[start..end_of_line(source, decl.span.end)].to_owned();
    // `List.of` has ten forms, which say the same thing.
    let members = members(decl);
    let mut index = 0;
    while let Some(first) = members.get(index) {
        let same = members[index..].iter();
        let count = same.take_while(|other| name(other) == name(first)).count();
        if count > MAX_OVERLOADS {
            let from = members[index + MAX_OVERLOADS - 1].span.end;
            let to = members[index + count - 1].span.end;
            let text = format!("\n    {}", others(count - MAX_OVERLOADS));
            out = out.replacen(&source[from..to], &text, 1);
        }
        index += count;
    }
    out
}

/// The members with this name, each one on its lines.
fn find(file: &StdFile, decl: &Decl, wanted: &str) -> Vec<String> {
    let source = file.source;
    let mut found: Vec<String> = Vec::new();
    let mut shown = None;
    let wanted: Vec<&Decl> = members(decl)
        .iter()
        .filter(|member| name(member) == Some(wanted))
        .collect();
    for member in wanted.iter().take(MAX_OVERLOADS) {
        let line = start_of_line(source, member.span.start);
        let mut start = comment(source, line);
        if start == line {
            // The comment at the start of a group is for all of it.
            let group = source[..line].rfind("\n\n").map_or(0, |at| at + 2);
            let end = source[group..line].lines().take_while(is_comment);
            let end = group + end.map(|line| line.len() + 1).sum::<usize>();
            if end > group && shown != Some(group) {
                shown = Some(group);
                found.push(without_margin(&source[group..end]));
            }
            start = line;
        }
        let end = end_of_line(source, member.span.end);
        found.push(without_margin(&source[start..end]));
    }
    if wanted.len() > MAX_OVERLOADS {
        found.push(others(wanted.len() - MAX_OVERLOADS));
    }
    found
}

fn others(count: usize) -> String {
    format!("// And {count} others, with more parameters.")
}

fn is_comment(line: &&str) -> bool {
    line.trim_start().starts_with("//")
}

/// Where the comments just before a line start.
fn comment(source: &str, line: usize) -> usize {
    let mut start = start_of_line(source, line);
    while start > 0 {
        let before = start_of_line(source, start - 1);
        if !is_comment(&&source[before..start]) {
            break;
        }
        start = before;
    }
    start
}

fn start_of_line(source: &str, at: usize) -> usize {
    source[..at].rfind('\n').map_or(0, |end| end + 1)
}

/// With the comment that follows.
fn end_of_line(source: &str, at: usize) -> usize {
    source[at..].find('\n').map_or(source.len(), |end| at + end)
}

fn without_margin(text: &str) -> String {
    let margin = text.len() - text.trim_start_matches(' ').len();
    let lines = text.trim_end().lines();
    let lines: Vec<&str> = lines.map(|line| line.get(margin..).unwrap_or("")).collect();
    lines.join("\n")
}
