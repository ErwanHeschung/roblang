use rob_ast::{Block, Expr, ExprKind, Stmt, StmtKind};
use rob_lexer::Token;

use crate::builder::Builder;

/// `if`, `match` or a block, which need no semicolon. In parentheses, they need one.
fn ends_with_brace(statement: &Stmt) -> bool {
    match &statement.kind {
        StmtKind::Expr(expr) => {
            let is_brace = matches!(
                expr.kind,
                ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
            );
            is_brace && expr.span.start == statement.span.start
        }
        _ => false,
    }
}

/// The statements of the source: the names of the parts of a tuple are in another one.
fn written(block: &Block) -> Vec<&Stmt> {
    let statements = block.statements.iter();
    statements
        .filter(|statement| !statement.kind.is_part())
        .collect()
}

impl<'a> Builder<'a> {
    /// Whether the author wrote what is in the next braces on their line. `first` is where it
    /// starts.
    pub fn is_on_same_line(&self, first: Option<usize>) -> bool {
        first.is_some_and(|first| !self.source[self.start()..first].contains('\n'))
    }

    /// Whether a block can stay on one line: `{ return x; }`.
    pub fn is_short(&self, block: &Block) -> bool {
        let first = match (&written(block)[..], &block.value) {
            ([], None) => return true,
            ([], Some(value)) => value.span.start,
            ([only], None) => {
                let is_long = matches!(
                    only.kind,
                    StmtKind::While { .. } | StmtKind::For { .. } | StmtKind::Try { .. }
                );
                if is_long {
                    return false;
                }
                only.span.start
            }
            _ => return false,
        };
        !self.source[block.span.start..first].contains('\n')
    }

    pub fn is_short_if(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::If {
                then, otherwise, ..
            } => {
                let otherwise = otherwise.as_deref();
                self.is_short(then) && otherwise.is_none_or(|expr| self.is_short_if(expr))
            }
            ExprKind::Block(block) => self.is_short(block),
            _ => true,
        }
    }

    /// All the braces are on one line, or none.
    pub fn if_expr(&mut self, expr: &'a Expr, is_short: bool) {
        let ExprKind::If {
            condition,
            then,
            otherwise,
        } = &expr.kind
        else {
            if let ExprKind::Block(block) = &expr.kind {
                self.block(block, is_short);
            }
            return;
        };
        self.token_and_space();
        self.condition(condition);
        self.text(" ");
        self.block(then, is_short);
        if let Some(otherwise) = otherwise {
            self.text(" ");
            self.token_and_space();
            self.if_expr(otherwise, is_short);
        }
    }

    /// Before an item between braces.
    pub fn separate(&mut self, index: usize, is_short: bool) {
        match (is_short, index) {
            (true, _) => self.line(),
            (false, 0) => self.first_line(),
            (false, _) => self.new_line(),
        }
    }

    /// After the last item: the indentation ends, then there is the `}`.
    pub fn end_braces(&mut self, is_short: bool) {
        self.last_comments();
        self.close_indent();
        self.separate(0, is_short);
        self.token();
    }

    pub fn block(&mut self, block: &'a Block, is_short: bool) {
        self.token();
        self.open();
        self.empty_statements(false);
        let statements = written(block);
        let is_empty = statements.is_empty() && block.value.is_none();
        if is_empty && !self.has_comments() {
            self.close_indent();
            return self.token();
        }
        let count = statements.len();
        for (index, statement) in statements.into_iter().enumerate() {
            self.separate(index, is_short);
            self.statement(statement);
            // Without it, `if` would be the value of the block.
            let is_last = index + 1 == count && block.value.is_none();
            self.empty_statements(is_last && ends_with_brace(statement));
        }
        if let Some(value) = &block.value {
            self.separate(count, is_short);
            self.expr(value);
        }
        self.end_braces(is_short && !is_empty);
    }

    /// Leaves out the semicolons that do nothing.
    fn empty_statements(&mut self, mut is_first_needed: bool) {
        while self.at(&Token::Semi) {
            match is_first_needed {
                true => self.token(),
                false => self.skip(),
            }
            is_first_needed = false;
        }
    }

    fn statement(&mut self, statement: &'a Stmt) {
        self.comments();
        match &statement.kind {
            StmtKind::Let {
                mutable, ty, value, ..
            } => {
                if *mutable {
                    self.token_and_space();
                }
                self.typed_name(ty);
                self.value(value.as_ref());
                self.token();
            }
            StmtKind::Expr(expr) => {
                self.expr(expr);
                if !ends_with_brace(statement) {
                    self.token();
                }
            }
            StmtKind::While { condition, body } => {
                self.open();
                self.token_and_space();
                self.condition(condition);
                self.text(" ");
                self.block(body, self.is_short(body));
                self.close_braces();
            }
            StmtKind::For {
                is_parallel,
                mode,
                ty,
                iterable_mode,
                iterable,
                body,
                ..
            } => {
                self.open();
                if *is_parallel {
                    self.token_and_space();
                }
                self.token_and_space();
                self.token();
                self.mode(*mode);
                self.typed_name(ty);
                self.text(" ");
                self.token_and_space();
                self.mode(*iterable_mode);
                self.expr(iterable);
                self.token();
                self.text(" ");
                self.block(body, self.is_short(body));
                self.close_braces();
            }
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                let mut blocks = catches.iter().map(|catch| &catch.body).chain(finally);
                let is_short = self.is_short(body) && blocks.all(|block| self.is_short(block));
                self.open();
                self.token_and_space();
                self.block(body, is_short);
                for catch in catches {
                    self.text(" ");
                    self.token_and_space();
                    self.token();
                    self.typed_name(&catch.ty);
                    self.token();
                    self.text(" ");
                    self.block(&catch.body, is_short);
                }
                if let Some(finally) = finally {
                    self.text(" ");
                    self.token_and_space();
                    self.block(finally, is_short);
                }
                self.close_braces();
            }
        }
    }

    /// `= value`, or nothing.
    pub fn value(&mut self, value: Option<&'a Expr>) {
        if let Some(value) = value {
            self.text(" ");
            self.token_and_space();
            self.expr(value);
        }
    }
}
