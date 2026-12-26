//! Writes the programs of the repository with strange spaces and comments, then formats them.

use std::fs;
use std::path::{Path, PathBuf};

use rob_fmt::format;
use rob_lexer::tokenize;

/// Numbers that look random, and are the same each time.
struct Random(u64);

impl Random {
    fn below(&mut self, max: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % max as u64) as usize
    }
}

fn programs() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = ["examples", "crates/rob_cli/tests/run"];
    let entries = folders.map(|folder| fs::read_dir(root.join(folder)).unwrap());
    let paths = entries
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().path());
    let mut paths: Vec<_> = paths
        .filter(|path| path.extension().is_some_and(|end| end == "rob"))
        .collect();
    paths.sort();
    paths
}

/// The same words with other things between them.
fn mix(source: &str, random: &mut Random, comments: usize) -> String {
    let tokens = tokenize(source).tokens;
    let mut out = String::new();
    for (index, token) in tokens.iter().enumerate() {
        // Two signs that become one, or the opposite, would be another program.
        let start = token.span.start;
        let is_joined = index > 0 && tokens[index - 1].span.end == start;
        // Something between the two signs of `>>` would be another program too.
        let is_sign = |index: usize| {
            matches!(
                &source[tokens[index].span.start..tokens[index].span.end],
                ">" | ">="
            )
        };
        let is_shift = is_joined && is_sign(index - 1) && is_sign(index);
        let gap = match random.below(12) {
            _ if is_shift => "",
            0..=1 => "\n",
            2 => "\n\n\n",
            3 => " ",
            4 if comments > 0 && random.below(comments) == 0 => match random.below(6) {
                0 => " // end\n",
                1 => "\n// own  \n",
                2 => "\n\n  // two\n// lines\n\n",
                3 => " /* in */ ",
                4 => "\n/* a\n * b */\n",
                _ => " /* x\n y */ // z\n",
            },
            _ if is_joined => "",
            _ => " ",
        };
        out.push_str(gap);
        out.push_str(&source[start..token.span.end]);
    }
    out + "\n// last"
}

fn check(source: &str, name: &str) -> String {
    let once = format(source).unwrap_or_else(|error| panic!("{name}: {error:?}\n{source}"));
    let twice = format(&once).unwrap();
    assert!(
        once == twice,
        "{name}\n--- once\n{once}\n--- twice\n{twice}"
    );
    once
}

#[test]
fn programs_do_not_change_twice() {
    for path in programs() {
        let source = fs::read_to_string(&path).unwrap();
        check(&source, &path.display().to_string());
    }
}

#[test]
fn strange_programs() {
    let mut random = Random(88172645463325252);
    for path in programs() {
        let source = fs::read_to_string(&path).unwrap();
        for comments in [0, 1, 4, 30] {
            let mixed = mix(&source, &mut random, comments);
            check(&mixed, &path.display().to_string());
        }
    }
}
