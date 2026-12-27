//! What the turns of a `parallel for` use together.
//!
//! A turn can change what it declares. From outside, it can only change the element of a list that has
//! the number of the turn: no other turn uses it.

use rob_ast::{Arg, Expr, ExprKind};
use rob_diagnostics::Code;
use rob_resolve::Target;
use rob_span::Span;
use rob_types::Ty;

use super::Lowering;
use crate::graph::{Place, Root, UseKind};

/// The part of a list that a call uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Part {
    /// The element whose number is this variable.
    At(Span),
    /// How many elements it has, which `set` and `getMut` do not change.
    Size,
}

/// A use of a value from outside.
struct Use {
    place: Place,
    kind: UseKind,
    span: Span,
    part: Option<Part>,
}

pub(super) struct Parallel {
    /// The variable of the loop.
    name: Span,
    /// From this variable to the end of the body.
    inside: Span,
    /// Whether its variable is the number of the turn.
    counts: bool,
    uses: Vec<Use>,
}

impl Lowering<'_, '_> {
    pub(super) fn open_parallel(&mut self, name: Span, inside: Span, iterable: &Expr) {
        let ty = self.checker.checked.types.get(&iterable.span);
        let counts = matches!(ty, Some(Ty::Named { name, decl: Target::Std { .. }, .. })
            if name == "Range");
        self.parallel.push(Parallel {
            name,
            inside,
            counts,
            uses: Vec::new(),
        });
    }

    /// Notes which part of `object` this call uses.
    pub(super) fn note_part(
        &mut self,
        object: &Expr,
        method: &str,
        args: &[Arg],
        params: &[usize],
    ) {
        if self.parallel.is_empty() || !self.is_list(object) {
            return;
        }
        let part = match method {
            "size" | "isEmpty" => Part::Size,
            "get" | "getMut" | "set" if params.first() == Some(&0) => {
                let Some(ExprKind::Ident(_)) = args.first().map(|arg| &arg.value.kind) else {
                    return;
                };
                match self.checker.resolved.targets.get(&args[0].value.span) {
                    Some(Target::Local(name)) => Part::At(*name),
                    _ => return,
                }
            }
            _ => return,
        };
        self.parts.insert(object.span, part);
    }

    fn is_list(&self, expr: &Expr) -> bool {
        matches!(self.checker.checked.types.get(&expr.span),
            Some(Ty::Named { name, decl: Target::Std { .. }, .. }) if name == "List" || name == "Array")
    }

    pub(super) fn note_use(&mut self, place: &Place, kind: UseKind, span: Span) {
        let part = self.parts.get(&span).copied();
        for parallel in &mut self.parallel {
            let inside = parallel.inside;
            let is_inside = match place.root {
                Root::This => false,
                Root::Local(at) | Root::Temporary(at) | Root::Loop(at) | Root::Value(at) => {
                    inside.start <= at.start && at.end <= inside.end
                }
            };
            if !is_inside {
                parallel.uses.push(Use {
                    place: place.clone(),
                    kind,
                    span,
                    part,
                });
            }
        }
    }

    pub(super) fn close_parallel(&mut self) {
        let Some(Parallel {
            name, counts, uses, ..
        }) = self.parallel.pop()
        else {
            return;
        };
        let is_own = |found: &Use| counts && found.part == Some(Part::At(name));
        let turn = self.checker.source[name.start..name.end].to_owned();
        let mut reported = Vec::new();
        for change in uses.iter().filter(|found| found.kind != UseKind::Read) {
            if reported.contains(&change.place) {
                continue;
            }
            let text = self.checker.text(&change.place);
            if change.kind != UseKind::Change || !is_own(change) {
                reported.push(change.place.clone());
                let message = format!("several turns could change '{text}' at the same time");
                let help = match counts {
                    true => format!(
                        "a turn can only change its own element of a list: write the result there \
                         with 'set({turn}, ...)', and use it after the loop"
                    ),
                    false => "change the element of the turn, with 'mut', or count the turns with \
                              '0..n' and write each result in a list"
                        .to_owned(),
                };
                self.checker
                    .error(Code::TurnConflict, change.span, message)
                    .help = Some(help);
                continue;
            }
            // Another turn changes the element that this one reads.
            let other = uses.iter().find(|other| {
                let is_same =
                    other.place.is_inside(&change.place) || change.place.is_inside(&other.place);
                is_same && !is_own(other) && other.part != Some(Part::Size)
            });
            if let Some(other) = other {
                reported.push(change.place.clone());
                let message = format!("another turn could change '{text}' at the same time");
                let help = format!(
                    "a turn that changes '{text}' can only use its element '{turn}': write the \
                     results in another list"
                );
                self.checker
                    .error(Code::TurnConflict, other.span, message)
                    .help = Some(help);
            }
        }
    }
}
