use rob_ast::{Block, Catch, Expr, ExprKind, Name, Stmt, StmtKind, Type};
use rob_lexer::Token;

use crate::{ParseErrorKind, Parser, Result};

/// What comes out of parsing one item of a block.
enum Item {
    Stmt(Stmt),
    /// The names of the parts of a tuple.
    Parts(Vec<Stmt>),
    /// An expression without a semicolon, right before the closing brace.
    Value(Expr),
}

impl Parser<'_> {
    pub(crate) fn block(&mut self) -> Result<Block> {
        self.nested(Self::block_inner)
    }

    fn block_inner(&mut self) -> Result<Block> {
        let start = self.span().start;
        self.expect(&Token::LBrace, "'{'")?;
        let mut statements = Vec::new();
        let mut value = None;
        while !self.eat(&Token::RBrace) {
            if self.eat(&Token::Semi) {
                continue; // empty statement
            }
            if self.at_declaration() && self.is_inside(start) {
                self.report(ParseErrorKind::LocalDeclaration, self.span());
                self.recovering(Self::member_decl);
                continue;
            }
            if self.peek().is_none() || self.at_declaration() {
                // Never closed. What follows belongs to the enclosing construct.
                let error = self.expected("'}'");
                self.record(error);
                break;
            }
            match self.recovering(Self::item) {
                Some(Item::Stmt(stmt)) => statements.push(stmt),
                Some(Item::Parts(variables)) => statements.extend(variables),
                Some(Item::Value(expr)) => value = Some(Box::new(expr)),
                None => {}
            }
        }
        let span = self.span_from(start);
        Ok(Block {
            statements,
            value,
            span,
        })
    }

    fn item(&mut self) -> Result<Item> {
        self.foreign_final();
        let start = self.span().start;
        if let Some(kind) = self.foreign_declaration()? {
            let span = self.span_from(start);
            return Ok(Item::Stmt(Stmt { kind, span }));
        }
        if let Some(kind) = self.foreign_do_while()? {
            let span = self.span_from(start);
            return Ok(Item::Stmt(Stmt { kind, span }));
        }
        if self.at_parts() {
            return Ok(Item::Parts(self.named_parts(start)?));
        }
        let kind = match (self.peek(), self.peek_at(1)) {
            (Some(Token::Ident(_)), Some(Token::Colon)) | (Some(Token::Mut), _) => {
                self.declaration()?
            }
            _ if self.keyword_before_colon().is_some() => self.declaration()?,
            (Some(Token::While), _) => self.while_loop()?,
            (Some(Token::For), _) => self.for_loop(false)?,
            // It is only a word of the language there.
            (Some(Token::Ident(word)), Some(Token::For)) if word == "parallel" => {
                self.pos += 1;
                self.for_loop(true)?
            }
            (Some(Token::Try), Some(Token::LBrace)) => self.try_catch()?,
            (token, _)
                if matches!(token, Some(Token::If | Token::Match | Token::LBrace))
                    || self.at_switch() =>
            {
                // These end with a brace and need no semicolon.
                let expr = self.block_like()?;
                if self.at(&Token::RBrace) {
                    return Ok(Item::Value(expr));
                }
                StmtKind::Expr(expr)
            }
            _ => {
                let expr = self.expr()?;
                if self.at(&Token::RBrace) {
                    return Ok(Item::Value(expr));
                }
                self.semicolon()?;
                StmtKind::Expr(expr)
            }
        };
        let span = self.span_from(start);
        Ok(Item::Stmt(Stmt { kind, span }))
    }

    /// `if`, `match` or a block, in statement position.
    fn block_like(&mut self) -> Result<Expr> {
        match self.peek() {
            Some(Token::If) => self.if_expr(false),
            Some(Token::Match) => self.match_expr(),
            Some(Token::Ident(_)) => self.foreign_switch(),
            _ => self.block_expr(),
        }
    }

    pub(crate) fn block_expr(&mut self) -> Result<Expr> {
        let block = self.block()?;
        let span = block.span;
        let kind = ExprKind::Block(block);
        Ok(Expr { kind, span })
    }

    /// `'mut'? IDENT ':' type ('=' expr)? ';'`
    pub(crate) fn declaration(&mut self) -> Result<StmtKind> {
        let mutable = self.eat(&Token::Mut);
        let (name, ty) = self.typed_name("a variable name")?;
        let value = if self.eat(&Token::Eq) {
            Some(self.expr()?)
        } else {
            None
        };
        self.semicolon()?;
        Ok(StmtKind::Let {
            mutable,
            name,
            ty,
            value,
        })
    }

    /// `parts '=' expr ';'`
    fn named_parts(&mut self, start: usize) -> Result<Vec<Stmt>> {
        let parts = self.parts(false)?;
        self.expect(&Token::Eq, "'='")?;
        let value = Some(self.expr()?);
        self.semicolon()?;
        let kind = StmtKind::Let {
            mutable: false,
            name: parts.name.clone(),
            ty: parts.ty.clone(),
            value,
        };
        let span = self.span_from(start);
        let mut statements = vec![Stmt { kind, span }];
        statements.extend(parts.variables(None));
        Ok(statements)
    }

    fn while_loop(&mut self) -> Result<StmtKind> {
        self.expect(&Token::While, "'while'")?;
        let condition = self.parenthesized()?;
        let body = self.block()?;
        Ok(StmtKind::While { condition, body })
    }

    fn for_loop(&mut self, is_parallel: bool) -> Result<StmtKind> {
        self.expect(&Token::For, "'for'")?;
        self.expect(&Token::LParen, "'('")?;
        if let Some(kind) = self.c_style_for()? {
            return Ok(kind);
        }
        let mut mode = self.mode();
        let mut parts = None;
        let (name, ty) = if self.at(&Token::LParen) {
            let found = parts.insert(self.parts(true)?);
            (found.name.clone(), found.ty.clone())
        } else {
            self.turn_name()?
        };
        if !self.java_for_colon() {
            self.expect(&Token::In, "'in'")?;
        }
        if !self.at_lambda() {
            self.second_marker(&mut mode, name.span.start);
        }
        let iterable = self.expr()?;
        self.expect(&Token::RParen, "')'")?;
        let mut body = self.block()?;
        if let Some(parts) = parts {
            body.statements.splice(..0, parts.variables(Some(mode)));
        }
        Ok(StmtKind::For {
            is_parallel,
            mode,
            name,
            ty,
            each: None,
            iterable,
            body,
        })
    }

    /// `(IDENT | '_') ':' type`. No code can use the name `_`.
    fn turn_name(&mut self) -> Result<(Name, Type)> {
        let span = self.span();
        if !self.eat(&Token::Underscore) {
            return self.typed_name("a variable name");
        }
        let text = "_".to_owned();
        self.expect(&Token::Colon, "':' and a type")?;
        Ok((Name { text, span }, self.ty()?))
    }

    fn try_catch(&mut self) -> Result<StmtKind> {
        let keyword = self.span();
        self.expect(&Token::Try, "'try'")?;
        let body = self.block()?;
        let mut catches = Vec::new();
        while self.eat(&Token::Catch) {
            self.expect(&Token::LParen, "'('")?;
            let (name, ty) = self.typed_name("a variable name")?;
            self.expect(&Token::RParen, "')'")?;
            let body = self.block()?;
            catches.push(Catch { name, ty, body });
        }
        let finally = if self.eat(&Token::Finally) {
            Some(self.without_yield(Self::block)?)
        } else {
            None
        };
        if catches.is_empty() && finally.is_none() {
            self.report(ParseErrorKind::TryWithoutHandler, keyword);
        }
        Ok(StmtKind::Try {
            body,
            catches,
            finally,
        })
    }
}
