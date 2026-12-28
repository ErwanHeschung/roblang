//! Changes of the source that solve an error.
//!
//! Only a missing or useless marker has a safe fix. The others, such as a `.clone()`, change what
//! the program does or costs, so they are suggestions.

use std::collections::{HashMap, HashSet};

use rob_ast::{
    walk_block, walk_expr, Block, DeclKind, Expr, ExprKind, File, Function, Mode, Node, StmtKind,
    Type, TypeKind,
};
use rob_diagnostics::{Edit, Fix};
use rob_span::Span;
use rob_types::Ty;

use crate::graph::{Place, Root};
use crate::Checker;

/// `name: view T = value`
struct View {
    /// From `view` to the type that it lends.
    prefix: Span,
    value: Span,
}

/// `for (name: T in iterable)`, when it only reads.
#[derive(Clone, Copy)]
struct Loop {
    name: Span,
    iterable: Span,
    /// The iterable is a variable or a field, so a change needs a marker.
    is_named: bool,
}

/// Where the fixes can write.
#[derive(Default)]
pub(crate) struct Syntax {
    /// The expressions that can be followed by `.clone()`.
    postfix: HashSet<Span>,
    /// The `get` in `list.get(0)` or `list.get(0).name`.
    getters: HashMap<Span, Span>,
    /// By the position of their name.
    views: HashMap<Span, View>,
    loops: Vec<Loop>,
    /// The type of the result of the function, for each value that it returns.
    results: HashMap<Span, Span>,
    /// From `view` to the type that is lent, for each value returned as a view.
    returned_views: HashMap<Span, Span>,
}

/// The part to delete to make a view owned.
fn view_prefix(ty: &Type) -> Option<Span> {
    match &ty.kind {
        TypeKind::View { inner, .. } => Some(Span::new(ty.span.start, inner.span.start)),
        TypeKind::Optional(inner) => view_prefix(inner),
        _ => None,
    }
}

impl Syntax {
    pub(crate) fn new(file: &File) -> Self {
        let mut syntax = Self::default();
        for decl in &file.declarations {
            let members = match &decl.kind {
                DeclKind::Function(function) => {
                    syntax.function(function);
                    continue;
                }
                DeclKind::Class(item) => {
                    let args = item.supertypes.iter().filter_map(|ty| ty.args.as_ref());
                    syntax.values(args.flatten().map(|arg| &arg.value));
                    &item.members
                }
                DeclKind::Interface(item) => &item.members,
                DeclKind::Enum(item) => &item.members,
                DeclKind::Field(field) => {
                    syntax.values(&field.value);
                    continue;
                }
                DeclKind::Alias(_) | DeclKind::Init(_) => continue,
            };
            for member in members {
                match &member.kind {
                    DeclKind::Function(function) => syntax.function(function),
                    DeclKind::Init(block) => syntax.block(block),
                    DeclKind::Field(field) => syntax.values(&field.value),
                    _ => {}
                }
            }
        }
        syntax
    }

    fn function(&mut self, function: &Function) {
        let Some(body) = &function.body else {
            return;
        };
        self.block(body);
        let Some(result) = &function.result else {
            return;
        };
        let value = body.value.as_deref().filter(|_| !function.yields);
        let mut returned: Vec<&Expr> = value.into_iter().collect();
        walk_block(body, &mut |node| match node {
            Node::Expr(Expr {
                kind: ExprKind::Return(value),
                ..
            }) => {
                returned.extend(value.as_deref());
                true
            }
            Node::Expr(Expr {
                kind:
                    ExprKind::Yield {
                        value,
                        is_each: false,
                    },
                ..
            }) => {
                returned.push(value);
                true
            }
            // It returns its own values.
            Node::Expr(Expr {
                kind: ExprKind::Lambda { .. },
                ..
            }) => false,
            _ => true,
        });
        while let Some(value) = returned.pop() {
            match view_prefix(result) {
                Some(prefix) => self.returned_views.insert(value.span, prefix),
                None => self.results.insert(value.span, result.span),
            };
            match &value.kind {
                ExprKind::If {
                    then, otherwise, ..
                } => returned.extend(
                    then.value
                        .as_deref()
                        .into_iter()
                        .chain(otherwise.as_deref()),
                ),
                ExprKind::Match { arms, .. } => returned.extend(arms.iter().map(|arm| &arm.body)),
                ExprKind::Block(block) => returned.extend(block.value.as_deref()),
                _ => {}
            }
        }
    }

    fn block(&mut self, block: &Block) {
        walk_block(block, &mut |node| self.node(node));
    }

    fn values<'e>(&mut self, values: impl IntoIterator<Item = &'e Expr>) {
        for value in values {
            walk_expr(value, &mut |node| self.node(node));
        }
    }

    fn node(&mut self, node: Node) -> bool {
        match node {
            Node::Expr(expr) => self.expr(expr),
            Node::Statement(statement) => self.statement(statement),
        }
        true
    }

    fn statement(&mut self, statement: &StmtKind) {
        match statement {
            StmtKind::Let {
                mutable: false,
                name,
                ty,
                value: Some(value),
            } if matches!(ty.view_parts(), Some((false, _))) => {
                if let Some(prefix) = view_prefix(ty) {
                    let value = value.span;
                    self.views.insert(name.span, View { prefix, value });
                }
            }
            StmtKind::For {
                mode: Mode::Read,
                iterable_mode: Mode::Read,
                name,
                iterable,
                ..
            } => self.loops.push(Loop {
                name: name.span,
                iterable: iterable.span,
                is_named: matches!(iterable.kind, ExprKind::Ident(_) | ExprKind::Member { .. }),
            }),
            _ => {}
        }
    }

    fn expr(&mut self, expr: &Expr) {
        let is_postfix = matches!(
            expr.kind,
            ExprKind::Ident(_)
                | ExprKind::This
                | ExprKind::Member { .. }
                | ExprKind::TupleIndex { .. }
                | ExprKind::Call { .. }
        );
        if is_postfix {
            self.postfix.insert(expr.span);
        }
        let mut inner = expr;
        loop {
            inner = match &inner.kind {
                ExprKind::Member { object, .. } => object,
                ExprKind::Call { callee, .. } => {
                    if let ExprKind::Member { name, .. } = &callee.kind {
                        if name.text == "get" {
                            self.getters.insert(expr.span, name.span);
                        }
                    }
                    return;
                }
                _ => return,
            };
        }
    }

    fn loop_of(&self, holder: Root) -> Option<&Loop> {
        self.loops.iter().find(|item| match holder {
            Root::Local(name) => item.name == name,
            Root::Loop(iterable) => item.iterable == iterable,
            _ => false,
        })
    }
}

impl Checker<'_> {
    pub(crate) fn written(&self, span: Span) -> &str {
        &self.source[span.start..span.end]
    }

    /// The marker is replaced: `send(move x)` becomes `send(x.clone())`.
    fn clone_edits(&self, span: Span) -> Option<Vec<Edit>> {
        let is_clonable = self.checked.clonable.contains(&span);
        if !is_clonable || !self.syntax.postfix.contains(&span) {
            return None;
        }
        let mut edits = Vec::new();
        let before = self.source[..span.start].trim_end();
        for marker in ["move", "mut"] {
            let rest = before.strip_suffix(marker);
            if rest.is_some_and(|rest| rest.ends_with(|c: char| !c.is_alphanumeric() && c != '_')) {
                let start = before.len() - marker.len();
                edits.push(Edit::delete(Span::new(start, span.start)));
            }
        }
        edits.push(Edit::insert(span.end, self.clone_call(span)));
        Some(edits)
    }

    fn clone_call(&self, span: Span) -> &'static str {
        match self.checked.types.get(&span) {
            Some(Ty::Option(_)) => "?.clone()",
            _ => ".clone()",
        }
    }

    /// What to do when a value is needed in two places.
    pub(crate) fn keep_help(&self, span: Span) -> &'static str {
        if let Some(Ty::Function { .. }) = self.checked.types.get(&span) {
            return match self.syntax.postfix.contains(&span) {
                true => "a lambda cannot be copied: write it again, or only lend it",
                false => {
                    "the lambda owns it: put a '.clone()' in a variable, and use it in the lambda"
                }
            };
        }
        match self.checked.clonable.contains(&span) {
            true => "to keep it in several places without a copy, make it 'shared': its users are counted",
            false => {
                "make its type 'Clonable' to give a copy, or make it 'shared' to keep it in several \
                 places: its users are counted"
            }
        }
    }

    /// Gives a copy of the value at `span`.
    pub(crate) fn clone_fix(&self, span: Span) -> Option<Fix> {
        let title = format!(
            "give a copy: '{}{}'",
            self.written(span),
            self.clone_call(span)
        );
        Some(Fix::suggestion(title, self.clone_edits(span)?))
    }

    /// Makes what reads the value own a copy: a variable, or a loop.
    pub(crate) fn owned_holder(&self, holder: Root) -> Option<Fix> {
        if let Some(item) = self.syntax.loop_of(holder) {
            let title = format!("loop on '{}.clone()'", self.written(item.iterable));
            return Some(Fix::suggestion(title, self.clone_edits(item.iterable)?));
        }
        let Root::Local(name) = holder else {
            return None;
        };
        let view = self.syntax.views.get(&name)?;
        let mut edits = vec![Edit::delete(view.prefix)];
        edits.extend(self.clone_edits(view.value)?);
        let title = format!("make '{}' own a copy", self.written(name));
        Some(Fix::suggestion(title, edits))
    }

    fn result_verb(&self) -> &'static str {
        match self.function.is_some_and(|function| function.yields) {
            true => "yield",
            false => "return",
        }
    }

    /// Lends the value that a method returns.
    pub(crate) fn lend_result(&self, value: Span) -> Option<Fix> {
        let result = self.syntax.results.get(&value)?;
        let verb = self.result_verb();
        let title = format!("{verb} 'view {}'", self.written(*result));
        let edits = vec![Edit::insert(result.start, "view ")];
        Some(Fix::suggestion(title, edits))
    }

    /// Returns a value that the function owns, instead of a view.
    pub(crate) fn own_result(&self, value: Span, place: &Place) -> Option<Fix> {
        let is_whole = match place.root {
            Root::Local(name) => {
                place.fields.is_empty() && self.written(name) == self.written(value)
            }
            Root::Temporary(temporary) => temporary == value,
            _ => false,
        };
        let prefix = self.syntax.returned_views.get(&value)?;
        let title = format!("{} an owned value", self.result_verb());
        is_whole.then(|| Fix::suggestion(title, vec![Edit::delete(*prefix)]))
    }

    /// Declares the method `mut fun`.
    pub(crate) fn changing_method(&self) -> Option<Fix> {
        let name = &self.function?.name;
        let keyword = self.source[..name.span.start].rfind("fun")?;
        let title = format!("declare 'mut fun {}'", name.text);
        let edits = vec![Edit::insert(keyword, "mut ")];
        Some(Fix::safe_if(!self.is_inherited, title, edits))
    }

    /// Changes the elements of a loop.
    pub(crate) fn changing_loop(&self, name: Span) -> Option<Fix> {
        let item = self.syntax.loop_of(Root::Local(name))?;
        let mut edits = vec![Edit::insert(name.start, "mut ")];
        if item.is_named {
            edits.push(Edit::insert(item.iterable.start, "mut "));
        }
        let marker = if item.is_named { "mut " } else { "" };
        let title = format!(
            "write 'for (mut {}: ... in {marker}{})'",
            self.written(name),
            self.written(item.iterable)
        );
        // Others, such as a map or a function that yields, may not allow it.
        let from = self.checked.types.get(&item.iterable);
        let is_list = item.is_named && from.is_some_and(|ty| ty.is_std(&["List"]));
        Some(Fix::safe_if(is_list && !self.is_plain(name), title, edits))
    }

    /// `list.get(0)` becomes `list.getMut(0)`.
    pub(crate) fn changing_getter(&self, span: Span) -> Option<Fix> {
        let name = self.syntax.getters.get(&span)?;
        let edits = vec![Edit::replace(*name, "getMut")];
        Some(Fix::suggestion("use 'getMut'", edits))
    }

    /// Adds `source` to those of the returned view.
    pub(crate) fn add_source(&self, source: &str) -> Option<Fix> {
        let function = self.function?;
        let result = function.result.as_ref()?;
        let (_, sources) = result.view_parts()?;
        let mut names: Vec<&str> = sources.iter().map(|name| &name.text[..]).collect();
        if names.is_empty() {
            let lenders = self.checked.lenders.get(&function.name.span)?;
            names.extend(lenders.this.then_some("this"));
            let params = lenders.params.iter();
            names.extend(params.map(|index| &function.params[*index].name.text[..]));
        }
        if !names.contains(&source) {
            names.push(source);
        }
        self.name_sources(result, &names)
    }

    /// Writes the sources of a view.
    pub(crate) fn name_sources(&self, result: &Type, names: &[&str]) -> Option<Fix> {
        let prefix = view_prefix(result)?;
        let keyword = prefix.start + self.written(prefix).find("view")?;
        let edit = Span::new(keyword, prefix.end);
        let text = format!("view({})", names.join(", "));
        let title = format!("write '{text}'");
        Some(Fix::suggestion(
            title,
            vec![Edit::replace(edit, format!("{text} "))],
        ))
    }

    /// Borrows a parameter that is declared `move`.
    pub(crate) fn borrow_param(&self, name: &str) -> Option<Fix> {
        let mut params = self.function?.params.iter();
        let param = params.find(|param| param.name.text == name)?;
        let marker = self.marker(param.name.span, "move");
        let title = format!("borrow '{name}'");
        Some(Fix::suggestion(title, vec![Edit::delete(marker)]))
    }
}
