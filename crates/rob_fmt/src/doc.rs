//! A text whose lines are not cut yet, and how to cut them.

/// The longest line, unless a part of it cannot be cut.
const WIDTH: usize = 100;
const INDENT: usize = 4;

#[derive(Debug)]
pub enum Doc<'a> {
    Text(&'a str),
    /// A space, or a new line if the group is cut.
    Line,
    /// Nothing, or a new line if the group is cut.
    Soft,
    /// Always a new line. `blank` leaves an empty one before it.
    Hard {
        blank: bool,
    },
    Indent(Vec<Doc<'a>>),
    /// On one line if it fits. Otherwise, all its own `Line` and `Soft` are new lines.
    Group {
        docs: Vec<Doc<'a>>,
        /// A comment inside needs a new line.
        is_cut: bool,
    },
    /// Code with braces. It can be cut without cutting the group around it:
    /// `items.each((x: Int) -> {`.
    Braces {
        docs: Vec<Doc<'a>>,
        is_cut: bool,
    },
    /// A comment for the end of the current line.
    Suffix(&'a str),
    /// A comment on its own line, or at the end of the line if there is already something on it.
    Comment {
        text: &'a str,
        blank_after: bool,
    },
}

#[derive(Clone, Copy)]
struct Item<'d, 'a> {
    indent: usize,
    is_flat: bool,
    doc: &'d Doc<'a>,
}

struct Printer<'d, 'a> {
    out: String,
    column: usize,
    /// Nothing is written on the line, not even its indentation.
    is_line_start: bool,
    indent: usize,
    suffixes: Vec<&'a str>,
    /// What is left to write, the next one last.
    rest: Vec<Item<'d, 'a>>,
}

pub fn print(docs: &[Doc<'_>]) -> String {
    let mut printer = Printer {
        out: String::new(),
        column: 0,
        is_line_start: true,
        indent: 0,
        suffixes: Vec::new(),
        rest: Vec::new(),
    };
    printer.push(docs, 0, false);
    while let Some(item) = printer.rest.pop() {
        printer.item(item);
    }
    printer.new_line(0, false);
    let end = printer.out.trim_end().len();
    printer.out.truncate(end);
    if end > 0 {
        printer.out.push('\n');
    }
    printer.out
}

impl<'d, 'a> Printer<'d, 'a> {
    fn push(&mut self, docs: &'d [Doc<'a>], indent: usize, is_flat: bool) {
        self.rest.extend(docs.iter().rev().map(|doc| Item {
            indent,
            is_flat,
            doc,
        }));
    }

    fn item(&mut self, item: Item<'d, 'a>) {
        let Item {
            indent,
            is_flat,
            doc,
        } = item;
        match doc {
            Doc::Text(text) => self.text(text),
            Doc::Line if is_flat => self.text(" "),
            Doc::Soft if is_flat => {}
            Doc::Line | Doc::Soft => self.new_line(indent, false),
            Doc::Hard { blank } => self.new_line(indent, *blank),
            // On one line, the braces inside do not have more spaces.
            Doc::Indent(docs) if is_flat => self.push(docs, indent, true),
            Doc::Indent(docs) => self.push(docs, indent + INDENT, false),
            Doc::Group { docs, is_cut } => {
                let is_flat = !is_cut && self.fits(docs, false);
                self.push(docs, indent, is_flat);
            }
            Doc::Braces { docs, is_cut } => {
                let is_flat = !is_cut && self.fits(docs, true);
                self.push(docs, indent, is_flat);
            }
            Doc::Suffix(text) => self.suffixes.push(text),
            Doc::Comment { text, blank_after } => {
                if self.is_line_start && self.suffixes.is_empty() {
                    self.comment(text);
                    self.new_line(indent, *blank_after);
                } else {
                    self.suffixes.push(text);
                }
            }
        }
    }

    fn text(&mut self, text: &str) {
        if self.is_line_start {
            self.out.extend(std::iter::repeat_n(' ', self.indent));
            self.column = self.indent;
            self.is_line_start = false;
        }
        self.out.push_str(text);
        match text.rfind('\n') {
            Some(end) => self.column = text[end + 1..].chars().count(),
            None => self.column += text.chars().count(),
        }
    }

    /// Ends the line, unless nothing is on it.
    fn new_line(&mut self, indent: usize, blank: bool) {
        let mut has_own_line = false;
        for (index, text) in std::mem::take(&mut self.suffixes).into_iter().enumerate() {
            // After a `//`, more lines would not be in a comment.
            has_own_line |= index > 0 && text.contains('\n');
            if has_own_line {
                self.out.push('\n');
                self.is_line_start = true;
            } else if !self.is_line_start {
                self.text(" ");
            }
            self.comment(text);
        }
        if !self.is_line_start {
            let end = self.out.trim_end_matches(' ').len();
            self.out.truncate(end);
            self.out.push('\n');
        }
        if blank && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
        self.is_line_start = true;
        self.indent = indent;
    }

    /// The lines that begin with a `*` follow the first one. The others do not move.
    fn comment(&mut self, text: &str) {
        let mut lines = text.lines();
        self.text(lines.next().unwrap_or("").trim_end());
        let has_stars = lines.clone().all(|line| line.trim_start().starts_with('*'));
        for line in lines {
            self.out.push('\n');
            if has_stars {
                self.is_line_start = true;
                self.text(" ");
                self.text(line.trim());
            } else {
                self.text(line.trim_end());
            }
        }
    }

    /// Whether `docs` fit on the line, with what follows up to the next place where the text can
    /// be cut. `is_strict` when the braces inside cannot be cut.
    fn fits(&self, docs: &'d [Doc<'a>], is_strict: bool) -> bool {
        let used = match self.is_line_start {
            true => self.indent,
            false => self.column,
        };
        let Some(mut left) = WIDTH.checked_sub(used) else {
            return false;
        };
        let mut rest = self.rest.iter().rev();
        let mut inside: Vec<(bool, &Doc)> = docs.iter().rev().map(|doc| (true, doc)).collect();
        let mut is_after = false;
        loop {
            let (is_flat, doc) = match inside.pop() {
                Some(next) => next,
                None => match rest.next() {
                    Some(item) => {
                        is_after = true;
                        (item.is_flat, item.doc)
                    }
                    None => return true,
                },
            };
            let width = match doc {
                Doc::Text(text) => {
                    let line = text.lines().next().unwrap_or("").chars().count();
                    if text.contains('\n') {
                        return line <= left;
                    }
                    line
                }
                Doc::Line if is_flat => 1,
                Doc::Soft if is_flat => 0,
                Doc::Line | Doc::Soft | Doc::Hard { .. } => return true,
                Doc::Indent(docs) => {
                    inside.extend(docs.iter().rev().map(|doc| (is_flat, doc)));
                    0
                }
                Doc::Group { docs, .. } => {
                    inside.extend(docs.iter().rev().map(|doc| (!is_after, doc)));
                    0
                }
                Doc::Braces { docs, .. } => {
                    let is_flat = is_strict && !is_after;
                    inside.extend(docs.iter().rev().map(|doc| (is_flat, doc)));
                    0
                }
                Doc::Suffix(_) | Doc::Comment { .. } => 0,
            };
            match left.checked_sub(width) {
                Some(rest) => left = rest,
                None => return false,
            }
        }
    }
}
