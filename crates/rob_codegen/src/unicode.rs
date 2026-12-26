//! What Unicode says about letters, for the programs that need it.
//!
//! Rust knows it, so the tables come from there. They are large, so a program that does not use
//! them does not have them.

use std::fmt::Write;

/// The functions of the file that `source` writes.
pub(crate) const FUNCTIONS: [&str; 5] = [
    "rob_text_lower",
    "rob_text_upper",
    "rob_char_lower",
    "rob_char_upper",
    "rob_char_is_letter",
];

const CODE: &str = include_str!("../runtime/unicode.c");

/// A C file with the tables and the functions.
pub(crate) fn source() -> String {
    let mut out = String::new();
    // A `String` accepts everything.
    let _ = write_tables(&mut out);
    // The code declares the types that the tables have.
    CODE.replace("// TABLES\n", &out)
}

fn write_tables(out: &mut String) -> std::fmt::Result {
    write_cases(out, "lower", |c| c.to_lowercase().collect())?;
    write_cases(out, "upper", |c| c.to_uppercase().collect())?;
    writeln!(out, "static const Range letters[] = {{")?;
    let mut first = None;
    // One more, to end the last range.
    for number in 0..=0x0011_0000_u32 {
        let is_letter = char::from_u32(number).is_some_and(char::is_alphabetic);
        match (first, is_letter) {
            (None, true) => first = Some(number),
            (Some(start), false) => {
                writeln!(out, "{{{start}, {}}},", number - 1)?;
                first = None;
            }
            _ => {}
        }
    }
    writeln!(out, "}};")
}

/// The characters that change, in order, with what they become: up to three characters.
fn write_cases(
    out: &mut String,
    name: &str,
    change: impl Fn(char) -> Vec<char>,
) -> std::fmt::Result {
    writeln!(out, "static const Case {name}[] = {{")?;
    for c in '\0'..=char::MAX {
        let result = change(c);
        if result != [c] {
            let result = result.iter().map(|c| u32::from(*c).to_string());
            let result = result.collect::<Vec<_>>().join(", ");
            writeln!(out, "{{{}, {{{result}}}}},", u32::from(c))?;
        }
    }
    writeln!(out, "}};")
}
