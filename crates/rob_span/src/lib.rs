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
}
