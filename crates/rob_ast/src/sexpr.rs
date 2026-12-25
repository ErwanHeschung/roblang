//! Renders the tree as S-expressions, for readable snapshot tests.

use std::fmt;

use crate::*;

/// The widest line that [`Sexpr::pretty`] keeps in one piece.
const MAX_WIDTH: usize = 90;

/// An S-expression. `Display` writes it on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sexpr {
    Atom(String),
    List(Vec<Sexpr>),
}

impl fmt::Display for Sexpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Atom(text) => f.write_str(text),
            Self::List(items) => {
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str(")")
            }
        }
    }
}

impl Sexpr {
    /// Writes blocks and long lists on several indented lines.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write_pretty(&mut out, 0);
        out
    }

    fn is_block(&self) -> bool {
        matches!(self, Self::List(items) if items.len() > 1 && items[0] == atom("block"))
    }

    fn write_pretty(&self, out: &mut String, indent: usize) {
        let flat = self.to_string();
        let items = match self {
            Self::List(items) if self.is_block() || indent + flat.len() > MAX_WIDTH => items,
            _ => return out.push_str(&flat),
        };
        out.push('(');
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push('\n');
                out.push_str(&" ".repeat(indent + 2));
            }
            item.write_pretty(out, indent + 2);
        }
        out.push(')');
    }
}

fn atom(text: impl Into<String>) -> Sexpr {
    Sexpr::Atom(text.into())
}

/// `(head item...)`
fn list(head: &str, items: impl IntoIterator<Item = Sexpr>) -> Sexpr {
    Sexpr::List(std::iter::once(atom(head)).chain(items).collect())
}

fn path(names: &[Name]) -> String {
    let names: Vec<&str> = names.iter().map(|n| n.text.as_str()).collect();
    names.join(".")
}

/// Wraps `inner` as `(mut inner)` or `(move inner)`.
fn with_mode(mode: Mode, inner: Sexpr) -> Sexpr {
    match mode {
        Mode::Read => inner,
        Mode::Mut => list("mut", [inner]),
        Mode::Move => list("move", [inner]),
    }
}

/// Wraps `inner` as `(= name inner)` if there is a name.
fn with_name(name: &Option<Name>, inner: Sexpr) -> Sexpr {
    match name {
        Some(name) => list("=", [atom(&name.text), inner]),
        None => inner,
    }
}

/// `(: name type)`
fn typed(name: &Name, ty: &Type) -> Sexpr {
    list(":", [atom(&name.text), ty.to_sexpr()])
}

impl Type {
    pub fn to_sexpr(&self) -> Sexpr {
        match &self.kind {
            TypeKind::Named { path: names, args } if args.is_empty() => atom(path(names)),
            TypeKind::Named { path: names, args } => {
                list(&path(names), args.iter().map(Type::to_sexpr))
            }
            TypeKind::Function { params, result } => {
                let params = params.iter().map(|(m, t)| with_mode(*m, t.to_sexpr()));
                list("->", [Sexpr::List(params.collect()), result.to_sexpr()])
            }
            TypeKind::Tuple(items) => list("tuple", items.iter().map(Type::to_sexpr)),
            TypeKind::Optional(inner) => list("?", [inner.to_sexpr()]),
            TypeKind::Shared(inner) => list("shared", [inner.to_sexpr()]),
            TypeKind::Weak(inner) => list("weak", [inner.to_sexpr()]),
            TypeKind::View { source, inner } => match source {
                Some(name) => list("view-of", [atom(&name.text), inner.to_sexpr()]),
                None => list("view", [inner.to_sexpr()]),
            },
        }
    }
}

impl Literal {
    pub fn to_sexpr(&self) -> Sexpr {
        atom(match self {
            Self::Int(value) => value.to_string(),
            Self::Float(value) => format!("{value:?}"),
            Self::Char(value) => format!("{value:?}"),
            Self::Bool(value) => value.to_string(),
            Self::Null => "null".to_owned(),
            Self::Unit => "()".to_owned(),
        })
    }
}

impl Expr {
    pub fn to_sexpr(&self) -> Sexpr {
        match &self.kind {
            ExprKind::Literal(literal) => literal.to_sexpr(),
            ExprKind::Str(parts) => match parts.as_slice() {
                [] => atom("\"\""),
                [StrPart::Text(text)] => atom(format!("{text:?}")),
                parts => list(
                    "str",
                    parts.iter().map(|part| match part {
                        StrPart::Text(text) => atom(format!("{text:?}")),
                        StrPart::Interpolation(expr) => expr.to_sexpr(),
                    }),
                ),
            },
            ExprKind::Ident(name) => atom(name),
            ExprKind::This => atom("this"),
            ExprKind::Super => atom("super"),
            ExprKind::Unary { op, operand } => list(op.symbol(), [operand.to_sexpr()]),
            ExprKind::Binary { op, left, right } => {
                list(op.symbol(), [left.to_sexpr(), right.to_sexpr()])
            }
            ExprKind::Assign { op, target, value } => {
                let symbol = format!("{}=", op.map_or("", BinOp::symbol));
                list(&symbol, [target.to_sexpr(), value.to_sexpr()])
            }
            ExprKind::Is { value, ty } => list("is", [value.to_sexpr(), ty.to_sexpr()]),
            ExprKind::Cast { value, ty } => list("as", [value.to_sexpr(), ty.to_sexpr()]),
            ExprKind::Member { object, name, safe } => {
                let symbol = if *safe { "?." } else { "." };
                list(symbol, [object.to_sexpr(), atom(&name.text)])
            }
            ExprKind::TupleIndex { tuple, index } => {
                list(".", [tuple.to_sexpr(), atom(index.to_string())])
            }
            ExprKind::Index { object, index } => {
                list("index", [object.to_sexpr(), index.to_sexpr()])
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                let mut items = vec![callee.to_sexpr()];
                if !type_args.is_empty() {
                    items.push(list("types", type_args.iter().map(Type::to_sexpr)));
                }
                items.extend(
                    args.iter()
                        .map(|a| with_name(&a.name, with_mode(a.mode, a.value.to_sexpr()))),
                );
                list("call", items)
            }
            ExprKind::NonNull(value) => list("!!", [value.to_sexpr()]),
            ExprKind::Weak(value) => list("weak", [value.to_sexpr()]),
            ExprKind::Lambda {
                captures_by_move,
                params,
                body,
            } => {
                let head = if *captures_by_move {
                    "move-lambda"
                } else {
                    "lambda"
                };
                let params = params
                    .iter()
                    .map(|p| with_mode(p.mode, typed(&p.name, &p.ty)));
                list(head, [Sexpr::List(params.collect()), body.to_sexpr()])
            }
            ExprKind::Tuple(items) => list("tuple", items.iter().map(Expr::to_sexpr)),
            ExprKind::If {
                condition,
                then,
                otherwise,
            } => {
                let mut items = vec![condition.to_sexpr(), then.to_sexpr()];
                items.extend(otherwise.iter().map(|e| e.to_sexpr()));
                list("if", items)
            }
            ExprKind::Match { subject, arms } => {
                let mut items = vec![subject.to_sexpr()];
                items.extend(arms.iter().map(|arm| {
                    let mut items = vec![arm.pattern.to_sexpr()];
                    items.extend(arm.guard.iter().map(|g| list("if", [g.to_sexpr()])));
                    items.push(arm.body.to_sexpr());
                    list("->", items)
                }));
                list("match", items)
            }
            ExprKind::Block(block) => block.to_sexpr(),
            ExprKind::Return(value) => list("return", value.iter().map(|v| v.to_sexpr())),
            ExprKind::Throw(value) => list("throw", [value.to_sexpr()]),
            ExprKind::Break => atom("break"),
            ExprKind::Continue => atom("continue"),
        }
    }
}

impl Pattern {
    pub fn to_sexpr(&self) -> Sexpr {
        match &self.kind {
            PatternKind::Wildcard => atom("_"),
            PatternKind::Literal(literal) => literal.to_sexpr(),
            PatternKind::Str(text) => atom(format!("{text:?}")),
            PatternKind::Name(name) => atom(&name.text),
            PatternKind::Variant {
                path: names,
                fields,
            } => list(
                &path(names),
                fields
                    .iter()
                    .map(|(name, pattern)| with_name(name, pattern.to_sexpr())),
            ),
            PatternKind::Tuple(items) => list("tuple", items.iter().map(Pattern::to_sexpr)),
        }
    }
}

impl Block {
    pub fn to_sexpr(&self) -> Sexpr {
        let mut items: Vec<Sexpr> = self.statements.iter().map(Stmt::to_sexpr).collect();
        items.extend(self.value.iter().map(|v| list("value", [v.to_sexpr()])));
        list("block", items)
    }
}

impl Stmt {
    pub fn to_sexpr(&self) -> Sexpr {
        match &self.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let head = if *mutable { "let-mut" } else { "let" };
                let mut items = vec![typed(name, ty)];
                items.extend(value.iter().map(Expr::to_sexpr));
                list(head, items)
            }
            StmtKind::Expr(expr) => expr.to_sexpr(),
            StmtKind::While { condition, body } => {
                list("while", [condition.to_sexpr(), body.to_sexpr()])
            }
            StmtKind::For {
                mode,
                name,
                ty,
                iterable_mode,
                iterable,
                body,
            } => list(
                "for",
                [
                    with_mode(*mode, typed(name, ty)),
                    with_mode(*iterable_mode, iterable.to_sexpr()),
                    body.to_sexpr(),
                ],
            ),
            StmtKind::Try {
                body,
                catches,
                finally,
            } => {
                let mut items = vec![body.to_sexpr()];
                items.extend(
                    catches
                        .iter()
                        .map(|c| list("catch", [typed(&c.name, &c.ty), c.body.to_sexpr()])),
                );
                items.extend(finally.iter().map(|f| list("finally", [f.to_sexpr()])));
                list("try-catch", items)
            }
        }
    }
}
