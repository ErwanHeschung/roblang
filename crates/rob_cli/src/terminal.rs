//! What a person sees in a terminal. Another program, or a file, receives simple text.

use std::io::{self, IsTerminal};
use std::path::Path;

use cliclack::{input, intro, log, outro, outro_cancel, select};
use console::{style, StyledObject};

use crate::project::Project;
use crate::run::Outcome;

/// Whether someone reads the output.
pub fn is_used() -> bool {
    let is_simple = std::env::var_os("TERM").is_some_and(|name| name == "dumb");
    io::stdout().is_terminal() && io::stderr().is_terminal() && !is_simple
}

/// Whether someone can answer. A script must never wait for an answer.
pub fn can_ask() -> bool {
    is_used() && io::stdin().is_terminal() && std::env::var_os("CI").is_none()
}

// Ignore write errors, like `print`.

pub fn title(text: &str) {
    let _ = intro(style(format!(" {text} ")).for_stderr().black().on_cyan());
}

pub fn success(text: &str) {
    let _ = log::success(text);
}

pub fn end(text: &str) {
    let _ = outro(text);
}

pub fn cancel(text: &str) {
    let _ = outro_cancel(text);
}

/// What a person wants in a new project.
pub struct NewProject {
    pub folder: String,
    pub has_example: bool,
}

/// Fails if the person stops with Esc or Ctrl+C.
pub fn ask_new_project() -> io::Result<NewProject> {
    let folder: String = input("What is the name of the project?")
        .placeholder("hello")
        .validate_on_enter(|text: &String| Project::new_name(Path::new(text)).map(|_| ()))
        .interact()?;
    let has_example = select("What should it contain?")
        .item(true, "An example", "a function and its test")
        .item(false, "An empty program", "")
        .interact()?;
    Ok(NewProject {
        folder,
        has_example,
    })
}

/// `name` is `test "..."`.
pub fn test(name: &str, outcome: &Outcome) {
    let name = name.strip_prefix("test ").unwrap_or(name).trim_matches('"');
    let _ = match outcome {
        Ok(()) => log::success(name),
        Err(written) => log::error(format!("{name}\n{}", written.trim_end())),
    };
}

pub fn end_tests(passed: usize, failed: usize) {
    let good = style(format!("{passed} passed")).for_stderr().green();
    let bad = style(format!("{failed} failed")).for_stderr();
    let bad = if failed > 0 { bad.red() } else { bad.dim() };
    let _ = outro(format!("{good}, {bad}"));
}

/// Adds colors to an error written by `to_text`, if a terminal shows it.
pub fn color_error(text: &str) -> String {
    let color = |text| style(text).for_stderr();
    let mut lines = text.lines();
    let mut out = String::new();
    if let Some((place, rest)) = lines.next().and_then(|line| line.split_once(": error[")) {
        let (code, message) = rest.split_once("]: ").unwrap_or((rest, ""));
        let kind = color(format!("error[{code}]")).red().bold();
        out += &format!("{}: {kind}: {}\n", place, color(message.to_owned()).bold());
    } else {
        return text.to_owned();
    }
    for (index, line) in lines.enumerate() {
        // The code, the mark under it, then the advice.
        let separator = if index < 2 { " | " } else { " = " };
        let Some((gutter, rest)) = line.split_once(separator) else {
            out += &format!("{line}\n");
            continue;
        };
        let gutter = color(format!("{gutter}{separator}")).dim();
        let rest = color(rest.to_owned());
        let rest: StyledObject<String> = match index {
            0 => rest,
            1 => rest.red().bold(),
            _ => rest.cyan(),
        };
        out += &format!("{gutter}{rest}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::color_error;

    #[test]
    fn colors_do_not_change_the_text() {
        console::set_colors_enabled_stderr(false);
        let error =
            "a.rob:1:5: error[E0201]: unknown: name\n 1 | x | y = 2;\n   | ^\n   = help: a = b\n";
        assert_eq!(color_error(error), error);
        assert_eq!(color_error("something else\n"), "something else\n");
        console::set_colors_enabled_stderr(true);
        assert!(color_error(error).contains("\u{1b}[31m"));
    }
}
