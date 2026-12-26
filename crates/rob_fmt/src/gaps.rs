//! The comments and the empty lines between the tokens.

use rob_lexer::Spanned;

/// What is before a token.
#[derive(Debug, Default)]
pub struct Gap<'a> {
    /// At the end of the line of the previous token.
    pub trailing: Vec<&'a str>,
    /// There is an empty line after the previous token and its comments.
    pub has_blank: bool,
    pub leading: Vec<Leading<'a>>,
}

#[derive(Debug)]
pub struct Leading<'a> {
    pub text: &'a str,
    /// Something else follows on its line.
    pub is_inline: bool,
    pub has_blank_after: bool,
}

/// The gap before each token, then the one at the end.
pub fn gaps<'a>(source: &'a str, tokens: &[Spanned]) -> Vec<Gap<'a>> {
    let starts = std::iter::once(0).chain(tokens.iter().map(|token| token.span.end));
    let ends = tokens.iter().map(|token| token.span.start);
    let ends = ends.chain(std::iter::once(source.len()));
    let count = tokens.len();
    let gaps = starts.zip(ends).enumerate();
    gaps.map(|(index, (start, end))| gap(&source[start..end], index == 0, index == count))
        .collect()
}

fn gap(text: &str, is_first: bool, is_last: bool) -> Gap<'_> {
    let mut comments = Vec::new();
    let (lines, mut rest) = new_lines(text);
    while !rest.is_empty() {
        let (comment, after) = rest.split_at(comment_length(rest));
        let (lines, after) = new_lines(after);
        comments.push((comment.trim_end(), lines));
        rest = after;
    }
    // Up to the first one that has a new line after it.
    let on_first_line = 1 + comments.iter().take_while(|(_, lines)| *lines == 0).count();
    // Those that only have comments after them on their line.
    let mut ends_line = is_last;
    let mut leading: Vec<Leading> = Vec::new();
    for (text, lines) in comments.into_iter().rev() {
        ends_line |= lines > 0;
        leading.push(Leading {
            text,
            is_inline: !ends_line,
            has_blank_after: lines > 1,
        });
    }
    leading.reverse();
    let mut has_blank = lines > 1 && !is_first;
    let mut trailing = Vec::new();
    if lines == 0 && !is_first && leading.first().is_some_and(|first| !first.is_inline) {
        let last = on_first_line.min(leading.len());
        has_blank = leading[last - 1].has_blank_after;
        trailing.extend(leading.drain(..last).map(|comment| comment.text));
    }
    Gap {
        trailing,
        has_blank,
        leading,
    }
}

/// The number of new lines at the start of `text`, and what follows the spaces.
fn new_lines(text: &str) -> (usize, &str) {
    let rest = text.trim_start();
    let spaces = &text[..text.len() - rest.len()];
    (spaces.matches('\n').count(), rest)
}

/// The length of the comment at the start of `text`. Those with `/*` can contain others.
fn comment_length(text: &str) -> usize {
    if text.starts_with("//") {
        return text.find('\n').unwrap_or(text.len());
    }
    let bytes = text.as_bytes();
    let (mut at, mut depth) = (0, 0usize);
    while at < bytes.len() {
        match &bytes[at..bytes.len().min(at + 2)] {
            b"/*" => {
                depth += 1;
                at += 2;
            }
            b"*/" => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return at;
                }
            }
            _ => at += 1,
        }
    }
    text.len()
}
