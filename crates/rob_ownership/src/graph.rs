//! The paths that a function can take, and what is moved on each one.
//!
//! A [`Graph`] has one node for each piece of code that runs without a choice. The code inside a
//! loop leads back to its start, and a `return` leads nowhere.

use std::collections::{BTreeMap, BTreeSet};

use rob_span::Span;

use crate::drops::{Exit, Plan};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Root {
    This,
    /// A variable or a parameter, by the position of its name in its declaration.
    Local(Span),
    /// A value without a name that a view reads. It lasts until the end of the block.
    Temporary(Span),
    /// What a loop reads.
    Loop(Span),
    /// The value that a block or a function gives.
    Value(Span),
}

/// A variable, or a part of it: `user.name`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub root: Root,
    pub fields: Vec<String>,
}

impl Place {
    pub(crate) fn new(root: Root) -> Self {
        let fields = Vec::new();
        Self { root, fields }
    }

    pub(crate) fn field(mut self, name: impl Into<String>) -> Self {
        self.fields.push(name.into());
        self
    }

    /// Whether `self` is `other`, or a part of it.
    pub(crate) fn is_inside(&self, other: &Place) -> bool {
        self.root == other.root && self.fields.starts_with(&other.fields)
    }
}

/// The use of a place.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Access {
    pub place: Place,
    pub changes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UseKind {
    Read,
    Change,
    /// Receives another value.
    Replace,
    Move,
    /// Its block ends.
    Drop,
}

/// Something that matters for the moves or for the views.
#[derive(Debug)]
pub(crate) enum Event {
    /// The variable starts to exist, again at each turn of a loop.
    Declare(Root),
    /// The place has no value yet. In a second `init` block, the first one can have given it.
    Unset {
        place: Place,
        always: bool,
    },
    Use {
        place: Place,
        span: Span,
        /// The value is still lent when the last argument of the call is ready.
        during_call: bool,
    },
    Move {
        place: Place,
        span: Span,
    },
    /// The place receives a new value.
    Fill {
        place: Place,
        span: Span,
    },
    /// The use of a place, for the views.
    Access {
        place: Place,
        kind: UseKind,
        span: Span,
    },
    /// The variable receives a value that borrows.
    Bind {
        root: Root,
        borrows: Vec<Access>,
        /// The variables whose loans it takes too.
        inherits: Vec<Root>,
        span: Span,
    },
    /// The view is still used here.
    Touch(Root),
    /// The function gives this view, which cannot come from these values.
    Lend {
        root: Root,
        forbidden: Vec<Root>,
    },
    /// The value goes to a place that can last longer than the function.
    Keep {
        root: Root,
        span: Span,
    },
    /// The function ends. These values belong to its caller, so nothing can be missing.
    Exit(Vec<Root>),
    /// These values end, in this order.
    Leave {
        span: Span,
        exit: Exit,
        plan: Vec<Plan>,
    },
}

pub(crate) type NodeId = usize;

#[derive(Debug, Default)]
struct Node {
    events: Vec<Event>,
    next: Vec<NodeId>,
}

/// The first node is the start of the function.
#[derive(Debug)]
pub(crate) struct Graph(Vec<Node>);

/// What is moved on at least one of the paths that lead here, and where. With several moves, the
/// first one of the source.
#[derive(Debug, Clone, Default, PartialEq)]
struct Moved(BTreeMap<Root, BTreeMap<Vec<String>, Span>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    UseAfterMove {
        used: Place,
        span: Span,
        moved: Place,
        moved_at: Span,
        during_call: bool,
    },
    /// Still missing when the function ends.
    NotRefilled { place: Place, moved_at: Span },
    /// `place` changes, or ends, while `holder` still reads it.
    BrokenView {
        holder: Root,
        place: Place,
        kind: UseKind,
        span: Span,
    },
    /// The function lends `place`, and its signature does not say it.
    WrongSource { place: Place, span: Span },
    /// A lambda that borrows `place` is given away.
    KeptLambda { place: Place, span: Span },
}

impl Problem {
    pub(crate) fn span(&self) -> Span {
        match self {
            Problem::UseAfterMove { span, .. }
            | Problem::BrokenView { span, .. }
            | Problem::WrongSource { span, .. }
            | Problem::KeptLambda { span, .. } => *span,
            Problem::NotRefilled { moved_at, .. } => *moved_at,
        }
    }
}

impl Moved {
    /// The part of `place`, or the value that contains it, that is moved.
    fn conflict(&self, place: &Place) -> Option<(Place, Span)> {
        let moved = self.0.get(&place.root)?;
        let is_it = |fields: &&Vec<String>| {
            fields.starts_with(&place.fields) || place.fields.starts_with(fields)
        };
        let fields = moved.keys().find(is_it)?;
        let found = Place {
            root: place.root,
            fields: fields.clone(),
        };
        Some((found, moved[fields]))
    }

    /// Adds what is moved on another path. Returns whether this changes something.
    fn add(&mut self, other: &Moved) -> bool {
        let mut has_changed = false;
        for (root, places) in &other.0 {
            let known = self.0.entry(*root).or_default();
            for (fields, span) in places {
                let is_known = known.get(fields).is_some_and(|known| known <= span);
                if !is_known {
                    known.insert(fields.clone(), *span);
                    has_changed = true;
                }
            }
        }
        has_changed
    }

    fn apply(&mut self, event: &Event, problems: &mut Vec<Problem>) {
        let mut check = |moved: &Moved, used: &Place, span: Span, during_call: bool| {
            if let Some((found, moved_at)) = moved.conflict(used) {
                problems.push(Problem::UseAfterMove {
                    used: used.clone(),
                    span,
                    moved: found,
                    moved_at,
                    during_call,
                });
            }
        };
        match event {
            Event::Declare(root) => {
                self.0.remove(root);
            }
            Event::Use {
                place,
                span,
                during_call,
            } => check(self, place, *span, *during_call),
            Event::Move { place, span } => {
                check(self, place, *span, false);
                let places = self.0.entry(place.root).or_default();
                places.insert(place.fields.clone(), *span);
            }
            Event::Fill { place, span } => {
                if let Some(places) = self.0.get_mut(&place.root) {
                    places.retain(|fields, _| !fields.starts_with(&place.fields));
                }
                // What remains is a value that contains this place.
                let around = self.conflict(place);
                if around.is_some() {
                    check(self, place, *span, false);
                }
            }
            Event::Access { .. }
            | Event::Bind { .. }
            | Event::Touch(_)
            | Event::Lend { .. }
            | Event::Keep { .. }
            | Event::Unset { .. }
            | Event::Leave { .. } => {}
            Event::Exit(roots) => {
                for root in roots {
                    for (fields, moved_at) in self.0.get(root).into_iter().flatten() {
                        problems.push(Problem::NotRefilled {
                            place: Place {
                                root: *root,
                                fields: fields.clone(),
                            },
                            moved_at: *moved_at,
                        });
                    }
                }
            }
        }
    }
}

impl Graph {
    pub(crate) fn new() -> Self {
        Self(vec![Node::default()])
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn add_node(&mut self) -> NodeId {
        self.0.push(Node::default());
        self.0.len() - 1
    }

    pub(crate) fn add_event(&mut self, node: NodeId, event: Event) {
        self.0[node].events.push(event);
    }

    /// The places that the code read since this node moves or fills.
    pub(crate) fn changed_since(&self, node: NodeId) -> Vec<Place> {
        let events = self.0[node..].iter().flat_map(|node| &node.events);
        let places = events.filter_map(|event| match event {
            Event::Move { place, .. } | Event::Fill { place, .. } => Some(place.clone()),
            _ => None,
        });
        places.collect()
    }

    /// The events of each node, and the nodes that follow it.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = (&[Event], &[NodeId])> {
        self.0.iter().map(|node| (&node.events[..], &node.next[..]))
    }

    pub(crate) fn link(&mut self, from: NodeId, to: NodeId) {
        self.0[from].next.push(to);
    }

    /// Everything that is wrong, in source order. A path that cannot be taken gives nothing.
    pub(crate) fn problems(&self) -> Vec<Problem> {
        let mut starts: Vec<Option<Moved>> = vec![None; self.0.len()];
        starts[0] = Some(Moved::default());
        let mut todo = BTreeSet::from([0]);
        while let Some(node) = todo.pop_first() {
            let Some(mut moved) = starts[node].clone() else {
                continue;
            };
            for event in &self.0[node].events {
                moved.apply(event, &mut Vec::new());
            }
            for &next in &self.0[node].next {
                let has_changed = match &mut starts[next] {
                    Some(start) => start.add(&moved),
                    start @ None => {
                        *start = Some(moved.clone());
                        true
                    }
                };
                if has_changed {
                    todo.insert(next);
                }
            }
        }
        let mut problems = Vec::new();
        for (node, start) in self.0.iter().zip(starts) {
            if let Some(mut moved) = start {
                for event in &node.events {
                    moved.apply(event, &mut problems);
                }
            }
        }
        problems.sort_by_key(Problem::span);
        problems
    }
}
