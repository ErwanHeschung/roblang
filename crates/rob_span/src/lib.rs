//! Source positions, shared by every stage of the compiler.

/// A half-open byte range `[start, end)` into the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    /// Creates a span from a start and end byte offset.
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// A position as shown to people. Both numbers start at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineColumn {
    pub line: usize,
    /// Counted in characters, not in bytes.
    pub column: usize,
}

impl LineColumn {
    /// Finds the position of a byte offset, which must be on a character boundary.
    pub fn new(source: &str, offset: usize) -> Self {
        let before = &source[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        Self {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }
}

/// The files of a program, which the compiler reads as a single text. Each one starts on a new line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    /// The name of each file, and where it starts.
    files: Vec<(String, usize)>,
}

impl Files {
    /// A program in a single file.
    pub fn one(name: impl Into<String>) -> Self {
        Self {
            files: vec![(name.into(), 0)],
        }
    }

    /// Adds a file after the others, and returns its place in the text.
    pub fn add(&mut self, text: &mut String, name: impl Into<String>, source: &str) -> Span {
        if !self.files.is_empty() {
            text.push('\n');
        }
        let start = text.len();
        text.push_str(source);
        self.files.push((name.into(), start));
        Span::new(start, text.len())
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The number of the file that contains this offset.
    pub fn index(&self, offset: usize) -> usize {
        let after = self.files.partition_point(|(_, start)| *start <= offset);
        after.saturating_sub(1)
    }

    pub fn name(&self, index: usize) -> &str {
        self.files.get(index).map_or("", |(name, _)| name)
    }

    /// Where a file is in the text.
    pub fn span(&self, source: &str, index: usize) -> Span {
        let start = |index: usize| self.files.get(index).map(|(_, start)| *start);
        // The line break before the next file belongs to nobody.
        let end = start(index + 1).map_or(source.len(), |next| next - 1);
        Span::new(start(index).unwrap_or(0), end)
    }

    /// The line and the column in the file that contains this offset.
    pub fn position(&self, source: &str, offset: usize) -> LineColumn {
        let start = self.span(source, self.index(offset)).start;
        LineColumn::new(&source[start..], offset - start)
    }

    /// Where a declaration is, for a message at `from`: `line 3`, or `line 3 of 'src/a.rob'`.
    pub fn line(&self, source: &str, offset: usize, from: usize) -> String {
        let line = self.position(source, offset).line;
        let file = self.index(offset);
        match file == self.index(from) {
            true => format!("line {line}"),
            false => format!("line {line} of '{}'", self.name(file)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column() {
        let at = |offset| {
            let position = LineColumn::new("ab\né = 1\n", offset);
            (position.line, position.column)
        };
        assert_eq!(at(0), (1, 1));
        assert_eq!(at(2), (1, 3)); // the line break belongs to its line
        assert_eq!(at(3), (2, 1));
        assert_eq!(at(5), (2, 2)); // after 'é', which takes two bytes
        assert_eq!(at(10), (3, 1));
    }

    #[test]
    fn several_files() {
        let mut files = Files::default();
        let mut text = String::new();
        assert_eq!(files.add(&mut text, "a", "one\ntwo"), Span::new(0, 7));
        assert_eq!(files.add(&mut text, "empty", ""), Span::new(8, 8));
        assert_eq!(files.add(&mut text, "b", "x\nyz"), Span::new(9, 13));
        assert_eq!(text, "one\ntwo\n\nx\nyz");
        let names = [0, 7, 8, 9, 13].map(|offset| files.name(files.index(offset)));
        assert_eq!(names, ["a", "a", "empty", "b", "b"]);
        assert_eq!(files.span(&text, 0), Span::new(0, 7));
        assert_eq!(files.span(&text, 2), Span::new(9, 13));
        assert_eq!(files.position(&text, 12), LineColumn { line: 2, column: 2 });
        assert_eq!(files.line(&text, 11, 9), "line 2");
        assert_eq!(files.line(&text, 11, 0), "line 2 of 'b'");
    }
}
