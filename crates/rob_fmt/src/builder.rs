use rob_ast::{Mode, Name, Type, TypeKind};
use rob_lexer::{Spanned, Token};

use crate::doc::Doc;
use crate::gaps::{gaps, Gap};

/// Reads the tokens in order, and writes each one in the group that is open.
pub struct Builder<'a> {
    pub source: &'a str,
    tokens: &'a [Spanned],
    gaps: Vec<Gap<'a>>,
    /// The next token.
    pos: usize,
    /// The groups that are open, with the file around them.
    frames: Vec<Frame<'a>>,
    /// The comments after the last token. They go in the group of what comes next.
    trailing: Vec<&'a str>,
}

#[derive(Default)]
struct Frame<'a> {
    docs: Vec<Doc<'a>>,
    has_comment: bool,
    has_new_line: bool,
}

impl<'a> Builder<'a> {
    pub fn new(source: &'a str, tokens: &'a [Spanned]) -> Self {
        Self {
            source,
            tokens,
            gaps: gaps(source, tokens),
            pos: 0,
            frames: vec![Frame::default()],
            trailing: Vec::new(),
        }
    }

    pub fn finish(mut self) -> Vec<Doc<'a>> {
        self.flush();
        std::mem::take(&mut self.frame().docs)
    }

    // What to write

    fn frame(&mut self) -> &mut Frame<'a> {
        self.frames.last_mut().expect("the file is always open")
    }

    fn flush(&mut self) {
        for text in std::mem::take(&mut self.trailing) {
            self.add(Doc::Suffix(text));
        }
    }

    fn add(&mut self, doc: Doc<'a>) {
        let frame = self.frame();
        let is_comment = matches!(doc, Doc::Suffix(_) | Doc::Comment { .. });
        frame.has_comment |= is_comment;
        frame.has_new_line |= is_comment || matches!(doc, Doc::Hard { .. });
        frame.docs.push(doc);
    }

    fn push(&mut self, doc: Doc<'a>) {
        self.flush();
        self.add(doc);
    }

    pub fn text(&mut self, text: &'static str) {
        self.push(Doc::Text(text));
    }

    pub fn line(&mut self) {
        self.push(Doc::Line);
    }

    pub fn soft(&mut self) {
        self.push(Doc::Soft);
    }

    /// A new line, after an empty one if the source has one here.
    pub fn new_line(&mut self) {
        let blank = self.gaps[self.pos].has_blank;
        self.push(Doc::Hard { blank });
    }

    pub fn first_line(&mut self) {
        self.push(Doc::Hard { blank: false });
    }

    pub fn empty_line(&mut self) {
        self.push(Doc::Hard { blank: true });
    }

    pub fn open(&mut self) {
        self.flush();
        self.frames.push(Frame::default());
    }

    fn close(&mut self) -> Frame<'a> {
        self.frames.pop().unwrap_or_default()
    }

    /// `is_cut` is about the group itself. The comments and new lines inside count in the group
    /// around it.
    fn close_as(&mut self, doc: Doc<'a>, has_comment: bool, has_new_line: bool) {
        let frame = self.frame();
        frame.docs.push(doc);
        frame.has_comment |= has_comment;
        frame.has_new_line |= has_new_line;
    }

    pub fn close_indent(&mut self) {
        let frame = self.close();
        self.close_as(
            Doc::Indent(frame.docs),
            frame.has_comment,
            frame.has_new_line,
        );
    }

    pub fn close_group(&mut self) {
        let Frame {
            docs,
            has_comment,
            has_new_line,
        } = self.close();
        let is_cut = has_comment;
        self.close_as(Doc::Group { docs, is_cut }, has_comment, has_new_line);
    }

    pub fn close_braces(&mut self) {
        let Frame {
            docs, has_new_line, ..
        } = self.close();
        let is_cut = has_new_line;
        self.close_as(Doc::Braces { docs, is_cut }, false, has_new_line);
    }

    // What to read

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos).map(|t| &t.token)
    }

    pub fn at(&self, token: &Token) -> bool {
        self.peek() == Some(token)
    }

    /// Where the next token starts.
    pub fn start(&self) -> usize {
        self.tokens
            .get(self.pos)
            .map_or(self.source.len(), |t| t.span.start)
    }

    pub fn has_comments(&self) -> bool {
        !self.trailing.is_empty() || !self.gaps[self.pos].leading.is_empty()
    }

    /// The comments before the next token. Called before a group, it leaves them out of it.
    pub fn comments(&mut self) {
        self.write_comments(false);
    }

    fn write_comments(&mut self, is_end: bool) {
        // No space before these tokens.
        let is_tight = matches!(
            self.peek(),
            Some(
                Token::Comma
                    | Token::Semi
                    | Token::Colon
                    | Token::Dot
                    | Token::QuestionDot
                    | Token::RParen
                    | Token::RBracket
            )
        );
        let leading = std::mem::take(&mut self.gaps[self.pos].leading);
        let count = leading.len();
        for (index, comment) in leading.into_iter().enumerate() {
            let text = comment.text;
            if !comment.is_inline {
                let blank_after = comment.has_blank_after && !(is_end && index + 1 == count);
                self.push(Doc::Comment { text, blank_after });
                continue;
            }
            if is_tight {
                self.text(" ");
            }
            self.push(Doc::Text(text));
            self.frame().has_new_line |= text.contains('\n');
            if !is_tight {
                self.text(" ");
            }
        }
    }

    /// The comments before a `}`, on their own lines, or the end of the file.
    pub fn last_comments(&mut self) {
        if self.has_comments() {
            self.new_line();
            self.write_comments(true);
        }
    }

    /// Writes the next token.
    pub fn token(&mut self) {
        self.comments();
        if let Some(token) = self.tokens.get(self.pos) {
            let source = self.source;
            self.push(Doc::Text(&source[token.span.start..token.span.end]));
        }
        self.next();
    }

    pub fn token_and_space(&mut self) {
        self.token();
        self.text(" ");
    }

    /// Goes past the next token without writing it.
    pub fn skip(&mut self) {
        self.comments();
        self.next();
    }

    fn next(&mut self) {
        if self.pos < self.tokens.len() {
            self.pos += 1;
            self.trailing.append(&mut self.gaps[self.pos].trailing);
        }
    }

    // The parts that are everywhere

    /// Items with a comma between them, and what is around them: `(a, b)`.
    pub fn list<T>(&mut self, items: &'a [T], mut item: impl FnMut(&mut Self, &'a T)) {
        self.open();
        self.token();
        self.open();
        for (index, value) in items.iter().enumerate() {
            match index {
                0 => self.soft(),
                _ => {
                    self.token();
                    self.line();
                }
            }
            self.comments();
            item(self, value);
        }
        let has_lines = self.gaps[self.pos].leading.iter().any(|c| !c.is_inline);
        if has_lines {
            self.soft();
        }
        self.write_comments(true);
        self.close_indent();
        if has_lines || !items.is_empty() {
            self.soft();
        }
        self.token();
        self.close_group();
    }

    /// Like `list`, for what is never cut: `<A, B>`.
    pub fn short_list<T>(&mut self, items: &'a [T], mut item: impl FnMut(&mut Self, &'a T)) {
        self.token();
        for (index, value) in items.iter().enumerate() {
            if index > 0 {
                self.token_and_space();
            }
            item(self, value);
        }
        self.token();
    }

    pub fn path(&mut self, path: &[Name]) {
        for _ in 1..path.len() {
            self.token();
            self.token();
        }
        self.token();
    }

    pub fn mode(&mut self, mode: Mode) {
        if mode != Mode::Read {
            self.token_and_space();
        }
    }

    /// `name: T`
    pub fn typed_name(&mut self, ty: &'a Type) {
        // The names of the parts of a tuple. In Rob, a name has no parenthesis.
        if let (true, TypeKind::Tuple(items)) = (self.at(&Token::LParen), &ty.kind) {
            return self.short_list(items, |b, ty| match ty.kind {
                TypeKind::Inferred => b.token(),
                _ => {
                    if b.at(&Token::Mut) {
                        b.token_and_space();
                    }
                    b.typed_name(ty);
                }
            });
        }
        self.token();
        self.token_and_space();
        self.ty(ty);
    }

    /// Writes the parentheses that the tree does not have, around what starts at `start`.
    pub fn in_parentheses(&mut self, start: usize, write: impl FnOnce(&mut Self)) {
        let mut count = 0;
        while self.at(&Token::LParen) && self.start() < start {
            self.token();
            count += 1;
        }
        write(self);
        for _ in 0..count {
            self.token();
        }
    }

    pub fn ty(&mut self, ty: &'a Type) {
        self.in_parentheses(ty.span.start, |b| b.bare_type(ty));
    }

    fn bare_type(&mut self, ty: &'a Type) {
        match &ty.kind {
            TypeKind::Named { path, args } => {
                self.path(path);
                if !args.is_empty() {
                    self.short_list(args, Self::ty);
                }
            }
            TypeKind::Function {
                params,
                result,
                throws,
            } => {
                self.short_list(params, |b, (mode, ty)| {
                    b.mode(*mode);
                    b.ty(ty);
                });
                self.text(" ");
                self.token_and_space();
                self.ty(result);
                if let Some(throws) = throws {
                    self.text(" ");
                    self.token_and_space();
                    self.ty(throws);
                }
            }
            TypeKind::Tuple(items) => self.short_list(items, Self::ty),
            TypeKind::Size(_) | TypeKind::Inferred => self.token(),
            TypeKind::Optional(inner) => {
                self.ty(inner);
                self.token();
            }
            TypeKind::Shared(inner) | TypeKind::Weak(inner) => {
                self.token_and_space();
                self.ty(inner);
            }
            TypeKind::View {
                mutable,
                sources,
                inner,
            } => {
                if *mutable {
                    self.token_and_space();
                }
                self.token();
                if !sources.is_empty() {
                    self.short_list(sources, |b, _| b.token());
                }
                self.text(" ");
                self.ty(inner);
            }
        }
    }
}
