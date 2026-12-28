//! Error messages.

use rob_ast::{Mode, Type};
use rob_diagnostics::{Code, Diagnostic, Edit, Fix};
use rob_resolve::StoredView;
use rob_span::Span;
use rob_types::Ty;

use crate::cells::CellProblem;
use crate::graph::{Access, Place, Problem, Root, UseKind};
use crate::reach::Content;
use crate::Checker;

/// Who owns a value, seen from the current function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The function itself, so it can give the value away.
    Function,
    /// The caller, who lets the function change the value. It can be taken if another one
    /// replaces it.
    Caller,
    /// The caller. The parameter is declared here.
    Param(Span),
    /// The object of the method.
    Object,
    /// The collection of the loop.
    Collection,
    /// The value that a pattern reads.
    Matched,
    /// The same, but the pattern could take it: it reads a variable of the function.
    MatchedVariable,
    /// The source of a view.
    Source,
    /// Every handle of a `shared` object.
    Handles,
    /// An object whose `drop` needs all of its fields.
    Droppable,
    /// The whole program.
    Program,
    /// The code around the lambda.
    Outside,
}

/// Why a value cannot change in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A variable or a field without `mut`, with its name if it is in this file.
    Fixed(Option<Span>),
    /// Owned by the function, by a parameter or a name that cannot be `mut`.
    Taken,
    /// A borrowed parameter without `mut`.
    Param(Span),
    /// `this`, in a `fun`.
    Method,
    /// The element of a loop, with its name.
    Element(Span),
    Matched,
    View,
    Shared,
}

impl Checker<'_> {
    pub(crate) fn error(&mut self, code: Code, span: Span, message: String) -> &mut Diagnostic {
        self.errors.push(Diagnostic {
            code,
            message,
            span,
            help: None,
            fixes: Vec::new(),
        });
        self.errors.last_mut().expect("just added")
    }

    /// `x = 7`, where `x` is a `mut view`.
    pub(crate) fn lost_value(&mut self, view: Root, span: Span) {
        let text = self.text(&Place::new(view));
        let message = format!("this new value is lost: '{text}' is only a view");
        let error = self.error(Code::ViewTooLong, span, message);
        error.help = Some("give the value to its owner, as in 'items.set(0, value)'".to_owned());
    }

    /// A place, as it is written.
    pub(crate) fn text(&self, place: &Place) -> String {
        let root = match place.root {
            Root::Local(name) => Some(&self.source[name.start..name.end]),
            Root::This if place.fields.is_empty() => Some("this"),
            Root::This => None,
            Root::Temporary(value) | Root::Loop(value) | Root::Value(value) => {
                Some(&self.source[value.start..value.end])
            }
        };
        let fields = place.fields.iter().map(String::as_str);
        root.into_iter().chain(fields).collect::<Vec<_>>().join(".")
    }

    pub(crate) fn report(&mut self, problems: Vec<Problem>) {
        // One error for each move is enough.
        let mut reported = Vec::new();
        for problem in problems {
            let cause = match &problem {
                Problem::UseAfterMove { moved_at, .. } | Problem::NotRefilled { moved_at, .. } => {
                    *moved_at
                }
                Problem::BrokenView { span, .. }
                | Problem::WrongSource { span, .. }
                | Problem::KeptLambda { span, .. } => *span,
            };
            if reported.contains(&cause) {
                continue;
            }
            reported.push(cause);
            match problem {
                Problem::UseAfterMove {
                    used,
                    span,
                    moved,
                    moved_at,
                    during_call,
                } => {
                    let text = self.text(&moved);
                    let line = self
                        .resolved
                        .files
                        .position(self.source, moved_at.start)
                        .line;
                    let mut message = if during_call {
                        format!("'{text}' is given away by another argument of this call")
                    } else if moved_at.start >= span.start {
                        format!("'{text}' was moved in the previous turn of the loop")
                    } else {
                        format!("'{text}' was moved on line {line}")
                    };
                    if moved != used && moved.is_inside(&used) {
                        message += &format!(", so '{}' is not complete", self.text(&used));
                    }
                    let help = self.keep_help(moved_at);
                    let fix = self.clone_fix(moved_at);
                    let error = self.error(Code::UseAfterMove, span, message);
                    error.help = Some(help.to_owned());
                    error.fixes.extend(fix);
                }
                Problem::NotRefilled { place, moved_at } => {
                    let text = self.text(&place);
                    let message = format!("'{text}' is moved, and has no value at the end");
                    let help = "give it another value on every path";
                    let fix = self.clone_fix(moved_at);
                    let error = self.error(Code::NotRefilled, moved_at, message);
                    error.help = Some(help.to_owned());
                    error.fixes.extend(fix);
                }
                Problem::BrokenView {
                    holder,
                    place,
                    kind: UseKind::Drop,
                    span,
                } => self.too_long(holder, &place, span),
                Problem::BrokenView {
                    holder,
                    place,
                    kind,
                    span,
                } => self.broken_view(holder, &place, kind, span),
                Problem::WrongSource { place, span } => {
                    let text = self.text(&place);
                    let message = format!(
                        "the result can come from '{text}', but the signature does not say it"
                    );
                    let fix = self.add_source(&text);
                    self.error(Code::WrongSource, span, message)
                        .fixes
                        .extend(fix);
                }
                Problem::KeptLambda { place, span } => {
                    let message = match place.root {
                        Root::Temporary(_) => "this lambda is kept, but it borrows".to_owned(),
                        _ => format!(
                            "this lambda is kept, but it borrows '{}'",
                            self.text(&place)
                        ),
                    };
                    let error = self.error(Code::LambdaWithoutMove, span, message);
                    error.help = Some(
                        "write the lambda where it is given away, with 'move' before it".to_owned(),
                    );
                }
            }
        }
    }

    /// Reports a change of `place` while `holder` still uses it.
    fn broken_view(&mut self, holder: Root, place: &Place, kind: UseKind, span: Span) {
        let text = self.text(place);
        let action = match kind {
            UseKind::Read => "is read here",
            UseKind::Move => "is moved here",
            _ => "changes here",
        };
        let (user, help) = match holder {
            Root::Local(name) => {
                let name = &self.source[name.start..name.end];
                (
                    format!("'{name}' still uses it after"),
                    format!("use '{name}' for the last time before"),
                )
            }
            _ => (
                "the loop still reads it".to_owned(),
                "do it after the loop".to_owned(),
            ),
        };
        let message = format!("'{text}' {action}, but {user}");
        let fix = self.owned_holder(holder);
        let error = self.error(Code::BrokenView, span, message);
        error.help = Some(help);
        error.fixes.extend(fix);
    }

    /// Reports a signature with several possible sources, and no name.
    pub(crate) fn missing_source(&mut self, names: Vec<&str>, result: Option<&Type>) {
        let Some(result) = result else {
            return;
        };
        let [others @ .., last] = &names[..] else {
            return;
        };
        let message = format!(
            "this view can come from '{}' or '{last}'",
            others.join("', '")
        );
        let help = "only name what it really comes from";
        let fix = self.name_sources(result, &names);
        let error = self.error(Code::WrongSource, result.span, message);
        error.help = Some(help.to_owned());
        error.fixes.extend(fix);
    }

    /// Reports a source that belongs to the function.
    pub(crate) fn moved_source(&mut self, span: Span) {
        let text = &self.source[span.start..span.end];
        let message = format!("'{text}' ends with the function, so it cannot be lent");
        let fix = self.borrow_param(text);
        let error = self.error(Code::WrongSource, span, message);
        error.help = Some("borrow it, or return an owned value".to_owned());
        error.fixes.extend(fix);
    }

    /// Reports a view in a type that keeps its value.
    pub(crate) fn stored_view(&mut self, place: StoredView, span: Span) {
        let (message, help) = match place {
            StoredView::Parameter => (
                "a parameter is already borrowed, so it is never a 'view'",
                "remove 'view', or write 'mut' before the name to change the value",
            ),
            StoredView::Value => (
                "a view cannot be stored",
                "store an owned value, a 'shared' object, or an index",
            ),
        };
        let keyword = Span::new(span.start, span.start + "view ".len());
        let fix = (self.source[keyword.start..].starts_with("view ")).then(|| match place {
            StoredView::Parameter => Fix::safe("remove 'view'", vec![Edit::delete(keyword)]),
            StoredView::Value => {
                let title = "store a 'shared' handle: its users are counted";
                Fix::suggestion(title, vec![Edit::replace(keyword, "shared ")])
            }
        });
        let error = self.error(Code::StoredView, span, message.to_owned());
        error.help = Some(help.to_owned());
        error.fixes.extend(fix);
    }

    /// Reports a content lent by `Cell.getMut` that is not safe.
    pub(crate) fn cell_problem(&mut self, problem: CellProblem, span: Span) {
        let text = &self.source[span.start..span.end];
        match problem {
            CellProblem::Kept { is_lock } => {
                let kind = kind_of(is_lock);
                let message = format!("the content of a '{kind}' is only lent for one statement");
                let help = "use it in this statement, or take a copy with 'get'";
                self.error(Code::KeptContent, span, message).help = Some(help.to_owned());
            }
            CellProblem::Used {
                content,
                by: Some(by),
            } if text == "get" => {
                let uses = show(&content);
                let message = format!("'get' copies the content, and '{by}' can {uses} meanwhile");
                let help = format!("do not use one in '{by}'");
                self.error(Code::CellConflict, span, message).help = Some(help);
            }
            CellProblem::Used { content, by } => {
                let through = match by {
                    Some(by) if by != text => format!(" through '{by}'"),
                    _ => String::new(),
                };
                let uses = show(&content);
                let (meanwhile, help) = match content.is_lock {
                    true => (
                        "a 'Mutex' is locked",
                        "a lock lasts until the end of its statement: write two of them",
                    ),
                    false => (
                        "such a content is lent",
                        "read what you need in a variable before 'getMut'",
                    ),
                };
                let what = match text.contains('\n') {
                    true => "this code",
                    false => &format!("'{text}'"),
                };
                let message = format!("{what} can {uses}{through} while {meanwhile}");
                self.error(Code::CellConflict, span, message).help = Some(help.to_owned());
            }
            CellProblem::Global { name, by } => {
                let Some((reason, help)) = self.checked.of_one_thread.get(&name) else {
                    return;
                };
                let through = by.map_or(String::new(), |by| format!(" through '{by}'"));
                let name = &self.source[name.start..name.end];
                let message = format!("this thread can use '{name}'{through}: {reason}");
                self.error(Code::ThreadConflict, span, message).help = Some(help.clone());
            }
            CellProblem::Unknown { is_lock } => {
                let kind = kind_of(is_lock);
                let message = format!(
                    "'{text}' runs code that is not known while the content of a '{kind}' is lent"
                );
                let help = "write the lambda here, or call it before 'getMut'";
                self.error(Code::CellConflict, span, message).help = Some(help.to_owned());
            }
        }
    }

    /// Reports a view that is used after the end of the value that it reads.
    fn too_long(&mut self, holder: Root, place: &Place, span: Span) {
        let value = match place.root {
            Root::Temporary(_) => "the new value that it reads".to_owned(),
            _ => format!("'{}'", self.text(place)),
        };
        let view = match holder {
            Root::Local(name) => format!("'{}'", &self.source[name.start..name.end]),
            _ => "this view".to_owned(),
        };
        let message = format!("{view} would last longer than {value}");
        let help = "give an owned value, or declare the source where the view is declared";
        let fix = self.own_result(span, place);
        let error = self.error(Code::ViewTooLong, span, message);
        error.help = Some(help.to_owned());
        error.fixes.extend(fix);
    }

    /// Reports a value that the function wants to give away, but does not own. `name` is `None`
    /// for the result of a call.
    pub(crate) fn not_owned(&mut self, name: Option<&Place>, owner: Owner, span: Span) {
        let text = match name {
            Some(place) => format!("'{}'", self.text(place)),
            None => "this value".to_owned(),
        };
        let (reason, help) = match owner {
            Owner::Function | Owner::Caller => return,
            Owner::Param(_) => ("it belongs to the caller", None),
            Owner::Object => ("it belongs to the object", None),
            Owner::Collection => (
                "it belongs to the collection",
                Some("write 'for (move ...)' to empty the collection"),
            ),
            Owner::Matched => ("a pattern only reads the value", None),
            Owner::MatchedVariable => (
                "a pattern only reads the value",
                Some("write 'match (move ...)' to take its parts"),
            ),
            Owner::Source => ("it is a view", None),
            Owner::Handles => ("the object is 'shared'", None),
            Owner::Droppable => ("the 'drop()' of its object needs it", None),
            Owner::Program => ("it belongs to the whole program", None),
            Owner::Outside => ("the lambda can run several times", None),
        };
        let message = format!("{text} cannot be given away: {reason}");
        let mut fixes = Vec::new();
        match (owner, name) {
            (Owner::Param(declaration), Some(place))
                if place.fields.is_empty() && !self.lambda_params.contains(&declaration) =>
            {
                let edits = vec![Edit::insert(declaration.start, "move ")];
                let title = format!("declare 'move {}'", self.text(place));
                fixes.push(Fix::suggestion(title, edits));
            }
            (
                Owner::Object,
                Some(Place {
                    root: Root::Local(param),
                    fields,
                }),
            ) if fields.is_empty() && self.can_give.contains(param) => {
                let title = format!(
                    "write 'move {}': it stops being a field",
                    self.written(span)
                );
                let edits = vec![Edit::insert(span.start, "move ")];
                fixes.push(Fix::suggestion(title, edits));
            }
            (Owner::Object, _) => fixes.extend(self.lend_result(span)),
            _ => {}
        }
        fixes.extend(self.clone_fix(span));
        let has_copy = self.checked.clonable.contains(&span);
        let help = help.or((!has_copy).then(|| self.keep_help(span)));
        let error = self.error(Code::NotOwned, span, message);
        error.help = help.map(str::to_owned);
        error.fixes = fixes;
    }

    /// Reports `f(x)` where `f` takes ownership.
    pub(crate) fn missing_move(&mut self, written: Mode, span: Span) {
        let text = self.source[span.start..span.end].to_owned();
        let message = format!("'{text}' is given away here, so it needs 'move'");
        let fix = match written {
            Mode::Read => Edit::insert(span.start, "move "),
            _ => Edit::replace(self.marker(span, "mut"), "move "),
        };
        let fix = Fix::safe(format!("write 'move {text}'"), vec![fix]);
        self.error(Code::WrongMove, span, message).fixes = vec![fix];
    }

    /// Reports `f(move x)` where `f` does not take ownership.
    pub(crate) fn useless_move(&mut self, expected: Mode, span: Span) {
        let marker = self.marker(span, "move");
        let (action, title, text) = match expected {
            Mode::Mut => ("changes", "write 'mut'", "mut "),
            _ => ("reads", "remove 'move'", ""),
        };
        let message = format!("'move' is not allowed: this only {action} the value");
        let fix = Fix::safe(title, vec![Edit::replace(marker, text)]);
        let marker = Span::new(marker.start, marker.start + "move".len());
        self.error(Code::WrongMove, marker, message).fixes = vec![fix];
    }

    /// Reports `f(move 1)`, where no variable becomes empty.
    pub(crate) fn move_of_nothing(&mut self, is_named: bool, span: Span) {
        let marker = self.marker(span, "move");
        let text = &self.source[span.start..span.end];
        let message = match is_named {
            true => format!("'move' is useless: '{text}' is copied, so it can still be used"),
            false => "'move' is useless: no variable becomes empty".to_owned(),
        };
        let fix = Fix::safe("remove 'move'", vec![Edit::replace(marker, "")]);
        let marker = Span::new(marker.start, marker.start + "move".len());
        self.error(Code::WrongMove, marker, message).fixes = vec![fix];
    }

    /// Reports a change of a value that cannot change.
    pub(crate) fn not_mutable(&mut self, refusal: Refusal, span: Span) {
        let (reason, help) = match refusal {
            Refusal::Fixed(_) => ("it is not declared 'mut'", None),
            Refusal::Taken => (
                "it is not declared 'mut'",
                Some("move it into a variable first: 'mut other: ... = ...'"),
            ),
            Refusal::Param(_) => (
                "this parameter only reads it",
                Some("the code that runs this lambda only lends it: change a copy"),
            ),
            Refusal::Method => ("a 'fun' only reads its object", None),
            Refusal::Element(_) => ("the loop only reads the elements", None),
            Refusal::Matched => (
                "a pattern only reads the value",
                Some("change the value itself, or lend it with 'getMut'"),
            ),
            Refusal::View => (
                "this view only reads it",
                Some("a 'mut view' can change it, as the one of 'getMut'"),
            ),
            Refusal::Shared => (
                "a 'shared' object is read-only",
                Some("put what changes in a 'Cell'"),
            ),
        };
        let fix = match refusal {
            Refusal::Param(name) if self.lambda_params.contains(&name) => None,
            Refusal::Fixed(Some(name)) | Refusal::Param(name) => {
                let title = format!("declare 'mut {}'", self.written(name));
                let edits = vec![Edit::insert(name.start, "mut ")];
                let is_safe = match refusal {
                    Refusal::Param(_) => !self.is_inherited && !self.is_plain(name),
                    _ => self.checked.without_mut.contains(&name),
                };
                Some(Fix::safe_if(is_safe, title, edits))
            }
            Refusal::Method => self.changing_method(),
            Refusal::Element(name) => self.changing_loop(name),
            Refusal::View => self.changing_getter(span),
            _ => None,
        };
        let text = &self.source[span.start..span.end];
        let message = format!("'{text}' cannot change: {reason}");
        let error = self.error(Code::NotMutable, span, message);
        error.help = help.filter(|_| fix.is_none()).map(str::to_owned);
        error.fixes.extend(fix);
    }

    /// Reports `f(x)` where `f` changes its parameter.
    pub(crate) fn missing_mut(&mut self, span: Span) {
        let text = self.source[span.start..span.end].to_owned();
        let message = format!("'{text}' is changed here, so it needs 'mut'");
        let edits = vec![Edit::insert(span.start, "mut ")];
        let fix = Fix::safe(format!("write 'mut {text}'"), edits);
        self.error(Code::WrongMut, span, message).fixes = vec![fix];
    }

    /// Reports `f(mut x)` where `f` does not change its parameter.
    pub(crate) fn useless_mut(&mut self, span: Span) {
        let marker = self.marker(span, "mut");
        let message = "'mut' is not allowed: the value is not changed".to_owned();
        let fix = Fix::safe("remove 'mut'", vec![Edit::delete(marker)]);
        let marker = Span::new(marker.start, marker.start + "mut".len());
        self.error(Code::WrongMut, marker, message).fixes = vec![fix];
    }

    /// Reports two uses at the same time, when one of them changes the value.
    pub(crate) fn conflict(&mut self, first: &Access, second: &Access, span: Span) {
        let (changed, used) = match first.changes {
            true => (first, second),
            false => (second, first),
        };
        let (text, other) = (self.text(&changed.place), self.text(&used.place));
        let message = match (text == other, used.changes) {
            (true, true) => format!("'{text}' is changed twice at the same time"),
            (true, false) => format!("'{text}' is changed and read at the same time"),
            (false, _) => format!("'{text}' is changed while '{other}' is used"),
        };
        // The value at `span` is the second one.
        let fix = match second.changes {
            true => None,
            false => self.clone_fix(span),
        };
        let error = self.error(Code::Conflict, span, message);
        error.help = Some("do it in two steps".to_owned());
        error.fixes.extend(fix);
    }

    /// The marker written before a value, with the space that follows.
    pub(crate) fn marker(&self, value: Span, marker: &str) -> Span {
        // A comment can be between them.
        let start = self.source[..value.start].rfind(marker);
        let start = start.unwrap_or(value.start);
        let after = &self.source[start + marker.len()..value.start];
        let end = match after.trim().is_empty() {
            true => value.start,
            false => start + marker.len(),
        };
        Span::new(start, end)
    }
}

fn kind_of(is_lock: bool) -> &'static str {
    match is_lock {
        true => "Mutex",
        false => "Cell",
    }
}

/// Such as `use a 'Cell<Int>'`.
fn show(content: &Content) -> String {
    let ty = &content.ty;
    match (content.is_lock, ty) {
        // `join` waits for a thread that can need any lock.
        (true, Ty::Unknown) => "wait for a thread".to_owned(),
        (true, ty) => format!("lock a 'Mutex<{ty}>'"),
        (false, ty) => format!("use a 'Cell<{ty}>'"),
    }
}
