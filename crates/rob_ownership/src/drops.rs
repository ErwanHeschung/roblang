//! What to destroy, and where.
//!
//! `docs/memory-model.md` § 6 has the rules. Each way to leave a block has the list of the values
//! that end there. A value that was moved on some paths only is tested when the program runs.
//!
//! The values without a name that no view reads are not here: they end with their statement.

use std::collections::{BTreeMap, BTreeSet};

use rob_span::Span;

use crate::graph::{Event, Graph, Place, Root};

/// A value that a function owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owned {
    /// The object of a `move fun`.
    This,
    /// A variable or a parameter, by the position of its name in its declaration.
    Variable(Span),
    /// A value without a name that a view reads.
    Temporary(Span),
    /// The elements that a `for (move ...)` did not reach.
    Elements(Span),
}

/// How the code leaves a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exit {
    /// The end of a block, at the position of the block.
    End,
    /// Just after it, the end of what is declared around the block: the parameters of a function,
    /// the names of a pattern or of a `catch`, the element of a loop. For a loop that moves its
    /// elements, at the position of the list, those that remain.
    Around,
    /// `return`, `break` or `continue`, at its position.
    Jump,
    /// The error of a `try` or of a `throw`, at its position.
    Error,
    /// An assignment destroys the old value of its target, once the new one is ready. A target
    /// that starts with a call, as in `list.getMut(0).name`, is not there: its old value is always
    /// destroyed.
    Assign,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Drop(Drop),
    /// For an error, looks for a `catch` of the `try` whose block is here. What follows is only
    /// for an error that it does not catch.
    Catch(Span),
    /// Runs this `finally` block.
    Finally(Span),
}

/// Destroys a value, then its fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drop {
    pub value: Owned,
    /// For an assignment, the part of the value that is replaced.
    pub fields: Vec<String>,
    /// The value itself can be absent, so this is tested when the program runs.
    pub is_tested: bool,
    /// The parts of the value that are not there.
    pub missing: Vec<Missing>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// From the variable: `["name"]` for `user.name`. The parts of a variant have their position.
    pub fields: Vec<String>,
    /// Only on some paths, so this is tested when the program runs.
    pub is_tested: bool,
}

/// The steps of each exit, in order. A block that destroys nothing is not there.
pub type Drops = BTreeMap<(Span, Exit), Vec<Step>>;

/// A step whose missing values are not known yet.
#[derive(Debug, Clone)]
pub(crate) enum Plan {
    Drop(Place),
    Catch(Span),
    Finally(Span),
}

/// The places without a value.
#[derive(Debug, Clone, Default, PartialEq)]
struct Absent {
    /// On at least one path.
    sometimes: BTreeSet<Place>,
    /// On every path.
    always: BTreeSet<Place>,
}

fn is_covered(places: &BTreeSet<Place>, place: &Place) -> bool {
    places.iter().any(|other| place.is_inside(other))
}

impl Absent {
    fn remove(&mut self, place: &Place) {
        self.sometimes.retain(|other| !other.is_inside(place));
        self.always.retain(|other| !other.is_inside(place));
    }

    fn insert(&mut self, place: &Place, always: bool) {
        self.sometimes.insert(place.clone());
        if always {
            self.always.insert(place.clone());
        }
    }

    /// Adds another path. Returns whether this changes something.
    fn join(&mut self, other: &Absent) -> bool {
        let before = (self.sometimes.len(), self.always.clone());
        self.sometimes.extend(other.sometimes.iter().cloned());
        let mine = self.always.iter();
        let mut both: BTreeSet<Place> = mine
            .filter(|place| is_covered(&other.always, place))
            .cloned()
            .collect();
        let theirs = other.always.iter();
        both.extend(
            theirs
                .filter(|place| is_covered(&self.always, place))
                .cloned(),
        );
        self.always = both;
        before != (self.sometimes.len(), self.always.clone())
    }

    fn apply(&mut self, event: &Event) {
        match event {
            Event::Declare(root) => self.remove(&Place::new(*root)),
            Event::Unset { place, always } => self.insert(place, *always),
            Event::Move { place, .. } => {
                self.remove(place);
                self.insert(place, true);
            }
            Event::Fill { place, .. } => self.remove(place),
            _ => {}
        }
    }

    /// What concerns one value.
    fn of(&self, place: &Place) -> Absent {
        let keep = |places: &BTreeSet<Place>| {
            let places = places.iter();
            let places = places.filter(|o| o.is_inside(place) || place.is_inside(o));
            places.cloned().collect()
        };
        Absent {
            sometimes: keep(&self.sometimes),
            always: keep(&self.always),
        }
    }
}

fn owned(root: Root) -> Option<Owned> {
    match root {
        Root::This => Some(Owned::This),
        Root::Local(name) => Some(Owned::Variable(name)),
        Root::Temporary(span) => Some(Owned::Temporary(span)),
        Root::Loop(list) => Some(Owned::Elements(list)),
        Root::Value(_) => None,
    }
}

fn drop_of(place: &Place, absent: &Absent) -> Option<Step> {
    if is_covered(&absent.always, place) {
        return None;
    }
    let parts = absent.sometimes.iter();
    // The parts of a part that is missing add nothing, except if this part can be there.
    let parts = parts.filter(|part| {
        let mut around = absent.always.iter();
        let is_known = around.any(|other| part.is_inside(other) && other != *part);
        part.is_inside(place) && *part != place && !is_known
    });
    let missing = parts.map(|part| Missing {
        fields: part.fields.clone(),
        is_tested: !absent.always.contains(part),
    });
    Some(Step::Drop(Drop {
        value: owned(place.root)?,
        fields: place.fields.clone(),
        is_tested: is_covered(&absent.sometimes, place),
        missing: missing.collect(),
    }))
}

/// `finals` has the places that each `finally` moves or fills.
pub(crate) fn drops(graph: &Graph, finals: &BTreeMap<Span, Vec<Place>>) -> Drops {
    let nodes: Vec<_> = graph.nodes().collect();
    let mut starts: Vec<Option<Absent>> = vec![None; nodes.len()];
    let mut first = Absent::default();
    for (events, _) in &nodes {
        for event in *events {
            if let Event::Leave { plan, .. } = event {
                for step in plan {
                    // It only exists where its code ran.
                    if let Plan::Drop(place) = step {
                        if matches!(place.root, Root::Temporary(_)) {
                            first.insert(place, true);
                        }
                    }
                }
            }
        }
    }
    starts[0] = Some(first);
    let mut todo = BTreeSet::from([0]);
    while let Some(node) = todo.pop_first() {
        let Some(mut absent) = starts[node].clone() else {
            continue;
        };
        let (events, next) = nodes[node];
        events.iter().for_each(|event| absent.apply(event));
        for &next in next {
            let has_changed = match &mut starts[next] {
                Some(start) => start.join(&absent),
                start @ None => {
                    *start = Some(absent.clone());
                    true
                }
            };
            if has_changed {
                todo.insert(next);
            }
        }
    }

    // The code of a `finally` is there twice, so its exits can be found twice.
    let mut found: BTreeMap<(Span, Exit), Vec<(&Plan, Absent)>> = BTreeMap::new();
    for ((events, _), start) in nodes.iter().zip(starts) {
        let Some(mut absent) = start else {
            continue; // never runs
        };
        for event in *events {
            if let Event::Leave { span, exit, plan } = event {
                let steps = plan.iter().map(|step| {
                    let absent = match step {
                        Plan::Drop(place) => absent.of(place),
                        _ => Absent::default(),
                    };
                    (step, absent)
                });
                match found.get_mut(&(*span, *exit)) {
                    Some(known) => {
                        for ((_, known), (_, new)) in known.iter_mut().zip(steps) {
                            known.join(&new);
                        }
                    }
                    None => {
                        found.insert((*span, *exit), steps.collect());
                    }
                }
            }
            absent.apply(event);
        }
    }

    let mut drops = Drops::new();
    for (exit, plan) in found {
        let mut steps = Vec::new();
        // The `finally` blocks that already ran.
        let mut done: Vec<&Place> = Vec::new();
        for (step, mut absent) in plan {
            match step {
                Plan::Catch(span) => steps.push(Step::Catch(*span)),
                Plan::Finally(span) => {
                    done.extend(finals.get(span).into_iter().flatten());
                    steps.push(Step::Finally(*span));
                }
                Plan::Drop(place) => {
                    let changed = done.iter().filter(|other| other.root == place.root);
                    for other in changed {
                        absent.always.retain(|known| !known.is_inside(other));
                        absent.sometimes.insert((*other).clone());
                    }
                    steps.extend(drop_of(place, &absent));
                }
            }
        }
        if steps.iter().any(|step| !matches!(step, Step::Catch(_))) {
            drops.insert(exit, steps);
        }
    }
    drops
}
