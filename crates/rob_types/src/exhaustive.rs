//! The cases that a `match` forgets.
//!
//! The arms are the rows of a table, with one column for each value still to compare. Each
//! step compares the first column.

use rob_ast::{Literal, MatchArm, Pattern, PatternKind};
use rob_resolve::Target;

use crate::{Checker, DeclKind};

/// More would not help the reader, and could take too long to find.
const MAX_CASES: usize = 4;

/// A pattern, without the names it declares.
#[derive(Clone)]
enum Case {
    Any,
    Exact(Head, Vec<Case>),
    Or(Vec<Case>),
}

/// What a pattern compares first.
#[derive(Clone, PartialEq)]
enum Head {
    Bool(bool),
    Unit,
    Tuple,
    /// A variant of an enum, with its position in the declaration.
    Variant {
        decl: Target,
        index: usize,
    },
    /// A number, a text or a character: they cannot all be listed.
    Value(String),
}

/// The same rows, with a row for each pattern of the first column.
fn one_by_one(rows: &[Vec<Case>]) -> Vec<Vec<Case>> {
    let mut result = Vec::new();
    for row in rows {
        match &row[0] {
            Case::Or(cases) => {
                let rows = cases
                    .iter()
                    .map(|case| [std::slice::from_ref(case), &row[1..]].concat());
                result.extend(one_by_one(&rows.collect::<Vec<_>>()));
            }
            _ => result.push(row.clone()),
        }
    }
    result
}

impl Checker<'_> {
    /// The cases that no arm covers, as patterns. An arm with a condition covers nothing.
    pub(crate) fn missing_cases(&self, arms: &[MatchArm]) -> Vec<String> {
        let arms = arms.iter().filter(|arm| arm.guard.is_none());
        let rows: Vec<_> = arms.map(|arm| vec![self.case(&arm.pattern)]).collect();
        let missing = self.missing(&rows, 1);
        missing.into_iter().map(|mut row| row.remove(0)).collect()
    }

    fn case(&self, pattern: &Pattern) -> Case {
        match &pattern.kind {
            PatternKind::Wildcard => Case::Any,
            PatternKind::Literal(Literal::Bool(value)) => Case::Exact(Head::Bool(*value), vec![]),
            PatternKind::Literal(Literal::Unit) => Case::Exact(Head::Unit, vec![]),
            PatternKind::Literal(literal) => {
                Case::Exact(Head::Value(format!("{literal:?}")), vec![])
            }
            PatternKind::Negative(_) | PatternKind::Range(..) => {
                Case::Exact(Head::Value(format!("{:?}", pattern.kind)), vec![])
            }
            PatternKind::Str(text) => Case::Exact(Head::Value(format!("{text:?}")), vec![]),
            PatternKind::Name(name) => match self.variant_head(name.span) {
                Some((head, _)) => Case::Exact(head, vec![]),
                None => Case::Any,
            },
            PatternKind::Variant { path, fields } => {
                let head = path.last().and_then(|name| self.variant_head(name.span));
                let Some((head, names)) = head else {
                    return Case::Any;
                };
                let mut cases = vec![Case::Any; names.len()];
                for (i, (name, field)) in fields.iter().enumerate() {
                    let index = match name {
                        Some(name) => names.iter().position(|other| *other == name.text),
                        None => Some(i),
                    };
                    if let Some(case) = index.and_then(|index| cases.get_mut(index)) {
                        *case = self.case(field);
                    }
                }
                Case::Exact(head, cases)
            }
            PatternKind::Tuple(items) => {
                let items = items.iter().map(|item| self.case(item));
                Case::Exact(Head::Tuple, items.collect())
            }
            PatternKind::Or(items) => Case::Or(items.iter().map(|item| self.case(item)).collect()),
        }
    }

    /// A variant, with the names of its fields.
    fn variant_head(&self, name: rob_span::Span) -> Option<(Head, Vec<&str>)> {
        let shape = self.shape(name)?;
        let decl = shape.decl;
        let index = match self.find_variant(name) {
            Some((_, _, variant)) => {
                let variants = self.variants(decl);
                let mut names = variants.iter().map(|(name, _)| name);
                names.position(|name| *name == variant.name.text)?
            }
            None => 0,
        };
        let fields = shape.fields.iter().map(|(name, _)| &name.text[..]);
        Some((Head::Variant { decl, index }, fields.collect()))
    }

    /// The name of each variant, and its number of fields.
    fn variants(&self, decl: Target) -> Vec<(&str, usize)> {
        let item = match self.declaration(decl) {
            Some((DeclKind::Enum(item), _)) => item,
            // It has only one form.
            Some((DeclKind::Class(class), _)) => {
                let fields = class.constructor.as_ref().map_or(0, Vec::len);
                return vec![(&class.name.text, fields)];
            }
            _ => return Vec::new(),
        };
        let variants = item.variants.iter();
        variants
            .map(|v| (&v.name.text[..], v.fields.len()))
            .collect()
    }

    /// The rows of `count` patterns that are not in `rows`.
    fn missing(&self, rows: &[Vec<Case>], count: usize) -> Vec<Vec<String>> {
        if count == 0 {
            return match rows.is_empty() {
                true => vec![Vec::new()],
                false => Vec::new(),
            };
        }
        let rows = &one_by_one(rows);
        // Each different value of the first column, with its number of fields.
        let mut heads: Vec<(Head, usize)> = Vec::new();
        for row in rows {
            if let Case::Exact(head, fields) = &row[0] {
                if !heads.iter().any(|(other, _)| other == head) {
                    heads.push((head.clone(), fields.len()));
                }
            }
        }
        let absent = self.absent_heads(&heads);
        let mut missing = Vec::new();
        if absent.as_ref().is_none_or(|absent| !absent.is_empty()) {
            let others = rows.iter().filter(|row| matches!(row[0], Case::Any));
            let others: Vec<_> = others.map(|row| row[1..].to_vec()).collect();
            let rest = self.missing(&others, count - 1);
            if rest.is_empty() {
                return rest; // they cover the values of `heads` too
            }
            let names = absent.map_or(vec!["_".to_owned()], |absent| {
                let names = absent
                    .iter()
                    .map(|(head, fields)| self.show(head, &vec!["_".to_owned(); *fields]));
                names.collect()
            });
            for name in names {
                for rest in &rest {
                    missing.push([vec![name.clone()], rest.clone()].concat());
                }
            }
        }
        for (head, fields) in &heads {
            if missing.len() >= MAX_CASES {
                break;
            }
            let same = rows.iter().filter_map(|row| match &row[0] {
                Case::Exact(other, fields) if other == head => {
                    Some([&fields[..], &row[1..]].concat())
                }
                Case::Any => Some([&vec![Case::Any; *fields][..], &row[1..]].concat()),
                Case::Exact(..) | Case::Or(_) => None,
            });
            let same: Vec<_> = same.collect();
            for row in self.missing(&same, fields + count - 1) {
                let (inner, rest) = row.split_at(*fields);
                missing.push([&[self.show(head, inner)], rest].concat());
            }
        }
        missing.truncate(MAX_CASES);
        missing
    }

    /// The other values that can take the place of `heads`. `None` if they cannot be listed.
    fn absent_heads(&self, heads: &[(Head, usize)]) -> Option<Vec<(Head, usize)>> {
        let all = match heads.first()?.0 {
            Head::Bool(_) => vec![(Head::Bool(true), 0), (Head::Bool(false), 0)],
            Head::Unit | Head::Tuple => return Some(Vec::new()),
            Head::Variant { decl, .. } => {
                let variants = self.variants(decl).into_iter().enumerate();
                let head = |(index, (_, fields))| (Head::Variant { decl, index }, fields);
                variants.map(head).collect()
            }
            Head::Value(_) => return None,
        };
        let is_absent = |(head, _): &(Head, usize)| !heads.iter().any(|(other, _)| other == head);
        Some(all.into_iter().filter(is_absent).collect())
    }

    fn show(&self, head: &Head, fields: &[String]) -> String {
        let fields = fields.join(", ");
        match head {
            Head::Bool(value) => value.to_string(),
            Head::Unit => "()".to_owned(),
            Head::Tuple => format!("({fields})"),
            // `missing` never shows the values of an arm, but a value can be next to a case.
            Head::Value(text) => text.clone(),
            Head::Variant { decl, index } => {
                let variants = self.variants(*decl);
                let name = variants.get(*index).map_or("_", |(name, _)| name);
                let mut text = match self.declaration(*decl) {
                    // Outside its enum, a variant needs the name of the enum.
                    Some((DeclKind::Enum(item), None))
                        if !(self.decl.start <= item.name.span.start
                            && item.name.span.end <= self.decl.end) =>
                    {
                        format!("{}.{name}", item.name.text)
                    }
                    _ => name.to_owned(),
                };
                if !fields.is_empty() {
                    text += &format!("({fields})");
                }
                text
            }
        }
    }
}
