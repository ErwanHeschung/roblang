//! The rule behind an error code, from `docs/errors.md`.

const ERRORS: &str = include_str!("../../../docs/errors.md");

/// `None` if no error has this code.
pub fn explain(code: &str) -> Option<String> {
    let title = format!("{}: ", code.to_ascii_uppercase());
    let mut sections = ERRORS.split("\n## ").skip(1);
    let section = sections.find(|section| section.starts_with(&title))?;
    let mut names = ["Refused:", "Accepted:"].iter();
    let mut is_code = false;
    let mut out = String::new();
    for line in section.trim_end().lines() {
        match line {
            "```rob" => {
                is_code = true;
                out += names.next().expect("a section has two examples");
                out.push('\n');
            }
            "```" => {
                is_code = false;
                continue;
            }
            _ if is_code && !line.is_empty() => out += &format!("    {line}"),
            _ => out += line,
        }
        out.push('\n');
    }
    Some(out)
}
