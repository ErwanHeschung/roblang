//! How long views last.
//!
//! A variable that contains a view holds loans: the places that it reads. They matter as long as
//! the variable can still be used on the path that is followed, not until the end of its block.

use std::collections::{BTreeMap, BTreeSet};

use rob_span::Span;

use crate::graph::{Event, Graph, Place, Problem, Root, UseKind};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Loan {
    place: Place,
    changes: bool,
    /// The expression that borrowed the place.
    from: Span,
}

/// What each variable can borrow at a point of the code.
type Loans = BTreeMap<Root, BTreeSet<Loan>>;

/// The variables whose value can still be used.
type Live = BTreeSet<Root>;

fn before(event: &Event, live: &mut Live) {
    match event {
        Event::Declare(root) => {
            live.remove(root);
        }
        Event::Bind { root, inherits, .. } => {
            live.remove(root);
            live.extend(inherits);
        }
        Event::Use { place, .. } | Event::Move { place, .. } => {
            live.insert(place.root);
        }
        Event::Access { place, kind, .. } => {
            if !matches!(kind, UseKind::Replace | UseKind::Drop) {
                live.insert(place.root);
            }
        }
        Event::Touch(root) | Event::Lend { root, .. } => {
            live.insert(*root);
        }
        Event::Fill { .. }
        | Event::Exit(_)
        | Event::Keep { .. }
        | Event::Unset { .. }
        | Event::Leave { .. } => {}
    }
}

fn after(event: &Event, loans: &mut Loans) {
    match event {
        Event::Declare(root) => {
            loans.remove(root);
        }
        Event::Bind {
            root,
            borrows,
            inherits,
            span,
        } => {
            let own = borrows.iter().map(|borrow| Loan {
                place: borrow.place.clone(),
                changes: borrow.changes,
                from: *span,
            });
            let mut all: BTreeSet<Loan> = own.collect();
            for source in inherits {
                all.extend(loans.get(source).into_iter().flatten().cloned());
            }
            loans.insert(*root, all);
        }
        _ => {}
    }
}

fn check(event: &Event, loans: &Loans, live: &Live, problems: &mut Vec<Problem>) {
    match event {
        Event::Access { place, kind, span } => {
            for (holder, loans) in loans.iter().filter(|(holder, _)| live.contains(holder)) {
                let conflict = loans.iter().find(|loan| {
                    let is_same = loan.place.is_inside(place) || place.is_inside(&loan.place);
                    is_same && (*kind != UseKind::Read || loan.changes)
                });
                if let Some(loan) = conflict {
                    problems.push(Problem::BrokenView {
                        holder: *holder,
                        place: place.clone(),
                        kind: *kind,
                        span: match kind {
                            UseKind::Drop => loan.from,
                            _ => *span,
                        },
                    });
                }
            }
        }
        Event::Lend { root, forbidden } => {
            for loan in loans.get(root).into_iter().flatten() {
                if forbidden.contains(&loan.place.root) {
                    problems.push(Problem::WrongSource {
                        place: Place::new(loan.place.root),
                        span: loan.from,
                    });
                }
            }
        }
        Event::Keep { root, span } => {
            if let Some(loan) = loans.get(root).and_then(|loans| loans.first()) {
                problems.push(Problem::KeptLambda {
                    place: loan.place.clone(),
                    span: *span,
                });
            }
        }
        _ => {}
    }
}

impl Graph {
    /// The changes that break a view, in source order.
    pub(crate) fn view_problems(&self) -> Vec<Problem> {
        let mut events = self.nodes().flat_map(|(events, _)| events);
        if !events.any(|event| matches!(event, Event::Bind { .. })) {
            return Vec::new();
        }
        let live = self.live_at_end();
        let starts = self.loans_at_start(&live);
        let mut problems = Vec::new();
        for (node, (events, _)) in self.nodes().enumerate() {
            let Some(mut loans) = starts[node].clone() else {
                continue; // never runs
            };
            // What is live after each event.
            let mut live = live[node].clone();
            let mut lives = Vec::with_capacity(events.len());
            for event in events.iter().rev() {
                lives.push(live.clone());
                before(event, &mut live);
            }
            for (event, live) in events.iter().zip(lives.iter().rev()) {
                check(event, &loans, live, &mut problems);
                after(event, &mut loans);
            }
        }
        // A change says more than the read of the same value.
        problems.sort_by_key(|problem| {
            let kind = match problem {
                Problem::BrokenView { kind, .. } => Some(*kind),
                _ => None,
            };
            (problem.span(), kind == Some(UseKind::Read))
        });
        problems
    }

    fn live_at_end(&self) -> Vec<Live> {
        let nodes: Vec<_> = self.nodes().collect();
        let mut previous = vec![Vec::new(); nodes.len()];
        for (node, (_, next)) in nodes.iter().enumerate() {
            next.iter().for_each(|next| previous[*next].push(node));
        }
        let mut ends = vec![Live::new(); nodes.len()];
        let mut todo: BTreeSet<usize> = (0..nodes.len()).collect();
        while let Some(node) = todo.pop_last() {
            let mut live = ends[node].clone();
            nodes[node]
                .0
                .iter()
                .rev()
                .for_each(|e| before(e, &mut live));
            for &from in &previous[node] {
                let count = ends[from].len();
                ends[from].extend(&live);
                if ends[from].len() > count {
                    todo.insert(from);
                }
            }
        }
        ends
    }

    fn loans_at_start(&self, ends: &[Live]) -> Vec<Option<Loans>> {
        let nodes: Vec<_> = self.nodes().collect();
        let mut starts: Vec<Option<Loans>> = vec![None; nodes.len()];
        starts[0] = Some(Loans::new());
        let mut todo = BTreeSet::from([0]);
        while let Some(node) = todo.pop_first() {
            let Some(mut loans) = starts[node].clone() else {
                continue;
            };
            nodes[node].0.iter().for_each(|e| after(e, &mut loans));
            // The other views are never used again.
            loans.retain(|root, _| ends[node].contains(root));
            for &next in nodes[node].1 {
                let mut has_changed = starts[next].is_none();
                let start = starts[next].get_or_insert_with(Loans::new);
                for (root, new) in &loans {
                    let known = start.entry(*root).or_default();
                    let count = known.len();
                    known.extend(new.iter().cloned());
                    has_changed |= known.len() > count;
                }
                if has_changed {
                    todo.insert(next);
                }
            }
        }
        starts
    }
}
