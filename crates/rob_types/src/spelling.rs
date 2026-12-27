//! Refuses the second way to write something, when it depends on a type.

use rob_ast::{Arg, Block, Expr, ExprKind, Name};
use rob_diagnostics::{Code, Edit, Fix};
use rob_span::Span;

use crate::{Checker, Ty};

impl Checker<'_> {
    fn spelling(&mut self, span: Span, message: &str, title: &str, edits: Vec<Edit>) {
        // A lambda can be read twice.
        let is_same = |code, at| code == Code::OtherSpelling && at == span;
        if !self
            .errors
            .iter()
            .any(|error| is_same(error.code, error.span))
        {
            let error = self.error(Code::OtherSpelling, span, message.to_owned());
            error.fixes = vec![Fix::safe(title, edits)];
        }
    }

    /// `items.getMut(0) = 1`, where the standard type has `set`.
    pub(crate) fn assigned_get_mut(&mut self, target: &Expr, value: &Expr) {
        let ExprKind::Call { callee, args, .. } = &target.kind else {
            return;
        };
        let ExprKind::Member { object, name, .. } = &callee.kind else {
            return;
        };
        let has_set = match self.types.get(&object.span) {
            Some(Ty::Named { name, decl, .. }) => {
                rob_resolve::std_type(name) == Some(*decl)
                    && ["List", "Array", "Cell", "Mutex"].contains(&name.as_str())
            }
            _ => false,
        };
        if name.text != "getMut" || !has_set {
            return;
        }
        let comma = if args.is_empty() { "" } else { ", " };
        let edits = vec![
            Edit::replace(name.span, "set"),
            Edit::replace(Span::new(target.span.end - 1, value.span.start), comma),
            Edit::insert(value.span.end, ")"),
        ];
        let message = "a value is replaced with 'set'";
        self.spelling(name.span, message, "write 'set'", edits);
    }

    /// `{ 1 }` as the body of a function or a lambda, which gives its value with `return`.
    pub(crate) fn body_value(&mut self, body: &Block, result: &Ty) {
        let Some(value) = &body.value else {
            return;
        };
        let is_block = matches!(
            value.kind,
            ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_)
        );
        let found = self.types.get(&value.span);
        let gives = found.is_some_and(|ty| *ty != Ty::NOTHING && *ty != Ty::UNIT);
        let end = Edit::insert(value.span.end, ";");
        let is_wrong = |at: Span| at.start >= value.span.start && at.end <= value.span.end;
        if self.errors.iter().any(|error| is_wrong(error.span)) {
            return;
        }
        if gives && *result != Ty::UNIT {
            let edits = vec![Edit::insert(value.span.start, "return "), end];
            let message = "a function gives its value with 'return'";
            self.spelling(value.span, message, "write 'return'", edits);
        } else if !is_block {
            let message = "the last statement ends with ';' too";
            self.spelling(value.span, message, "add ';'", vec![end]);
        }
    }

    /// `a.equals(b)`, which is `a == b`.
    pub(crate) fn equals_call(&mut self, object: &Expr, name: &Name, args: &[Arg], ty: &Ty) {
        let [arg] = args else {
            return;
        };
        let is_super = matches!(object.kind, ExprKind::Super);
        let has_operator = self.has_interface(ty, "Equatable");
        // With another parameter, it is an overload of the author.
        let is_same = self.types.get(&arg.value.span) == Some(ty);
        if name.text != "equals" || is_super || !has_operator || !is_same {
            return;
        }
        let is_simple = matches!(
            arg.value.kind,
            ExprKind::Ident(_)
                | ExprKind::Literal(_)
                | ExprKind::Str(_)
                | ExprKind::This
                | ExprKind::Member { .. }
                | ExprKind::Call { .. }
        );
        let Some(close) = self.source[arg.value.span.end..].find(')') else {
            return;
        };
        let close = arg.value.span.end + close;
        let (left, right) = if is_simple { ("", "") } else { ("(", ")") };
        let edits = vec![
            Edit::insert(object.span.start, "("),
            Edit::replace(
                Span::new(object.span.end, arg.value.span.start),
                format!(" == {left}"),
            ),
            Edit::replace(
                Span::new(arg.value.span.end, close + 1),
                format!("{right})"),
            ),
        ];
        self.spelling(
            name.span,
            "two values are compared with '=='",
            "write '=='",
            edits,
        );
    }

    /// `xs.each()` in a loop, which already reads `xs` with it.
    pub(crate) fn each_call(&mut self, iterable: &Expr) {
        let ExprKind::Call { callee, args, .. } = &iterable.kind else {
            return;
        };
        let ExprKind::Member { object, name, safe } = &callee.kind else {
            return;
        };
        let is_each = name.text == "each" && args.is_empty() && !safe;
        let ty = self.types.get(&object.span).cloned();
        if is_each && ty.is_some_and(|ty| self.declares(&ty, "Iterable")) {
            let edits = vec![Edit::delete(Span::new(object.span.end, iterable.span.end))];
            let message = "a loop already calls 'each'";
            self.spelling(name.span, message, "remove '.each()'", edits);
        }
    }
}
