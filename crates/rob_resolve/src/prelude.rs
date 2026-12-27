//! Names that need no import: the standard library.

use std::collections::HashMap;
use std::sync::LazyLock;

use rob_ast::DeclKind;
use rob_span::Span;

use crate::{decl_name, resolve, Resolved, Target};

pub(crate) struct Prelude {
    /// The declarations by name. With overloads, the first one.
    pub names: HashMap<&'static str, StdDecl>,
    /// `Some` and `None`, which can be written without `Option`.
    pub variants: HashMap<&'static str, Target>,
}

#[derive(Clone, Copy)]
pub(crate) struct StdDecl {
    pub kind: &'static DeclKind,
    pub name: Span,
    /// The index of its file in `rob_std::files()`.
    pub file: usize,
}

impl StdDecl {
    pub fn target(self) -> Target {
        let (file, span) = (self.file, self.name);
        Target::Std { file, span }
    }

    pub fn is_type(self) -> bool {
        !matches!(self.kind, DeclKind::Function(_) | DeclKind::Field(_))
    }
}

pub(crate) static PRELUDE: LazyLock<Prelude> = LazyLock::new(|| {
    let mut names = HashMap::new();
    let mut variants = HashMap::new();
    for (file, std_file) in rob_std::files().iter().enumerate() {
        for decl in &std_file.file.declarations {
            let Some((name, _)) = decl_name(&decl.kind) else {
                continue;
            };
            let kind = &decl.kind;
            let std_decl = StdDecl {
                kind,
                name: name.span,
                file,
            };
            names.entry(&name.text[..]).or_insert(std_decl);
            if let DeclKind::Enum(item) = kind {
                if item.name.text == "Option" {
                    for variant in &item.variants {
                        let span = variant.name.span;
                        variants.insert(&variant.name.text[..], Target::Std { file, span });
                    }
                }
            }
        }
    }
    Prelude { names, variants }
});

/// Types from other languages, and their Rob equivalent.
pub(crate) const FOREIGN_TYPES: [(&str, &str); 25] = [
    ("ArrayDeque", "Queue"),
    ("ArrayList", "List"),
    ("Boolean", "Bool"),
    ("Character", "Char"),
    ("Deque", "Queue"),
    ("HashMap", "Map"),
    ("HashSet", "Set"),
    ("Integer", "Int"),
    ("MutableList", "List"),
    ("MutableMap", "Map"),
    ("Optional", "Option"),
    ("Vec", "List"),
    ("VecDeque", "Queue"),
    ("Void", "Unit"),
    ("bool", "Bool"),
    ("boolean", "Bool"),
    ("byte", "Byte"),
    ("char", "Char"),
    ("double", "Double"),
    ("float", "Float"),
    ("int", "Int"),
    ("long", "Long"),
    ("short", "Short"),
    ("string", "String"),
    ("void", "Unit"),
];

/// Values from other languages, and what to write in Rob.
pub(crate) const FOREIGN_VALUES: [(&str, &str); 13] = [
    ("Console", "write 'println(\"...\")'"),
    (
        "Integer",
        "'text.toIntOrNone()' reads a number, and '\"${n}\"' writes it",
    ),
    ("Logger", "write 'Log.info(\"...\")'"),
    (
        "Math",
        "a number has these methods: 'a.max(b)', 'n.abs()', 'x.sqrt()'",
    ),
    ("Objects", "write 'a == b'"),
    ("Thread", "write 'spawn(() -> ...)'"),
    ("console", "write 'println(\"...\")'"),
    ("eprintln", "write 'printError(\"...\")'"),
    ("len", "write 'items.size()', or 'text.length()'"),
    ("logger", "write 'Log.info(\"...\")'"),
    ("printf", "write 'println(\"${value}\")'"),
    ("self", "write 'this'"),
    (
        "std",
        "the standard library needs no 'std': write 'List', 'println'...",
    ),
];

static RESOLVED: LazyLock<Vec<Resolved>> = LazyLock::new(|| {
    let files = rob_std::files().iter();
    files
        .map(|std_file| resolve(std_file.source, &std_file.file))
        .collect()
});

/// The names of the standard library, in the order of `rob_std::files()`.
pub fn std_resolved() -> &'static [Resolved] {
    &RESOLVED
}

/// A type of the standard library.
pub fn std_type(name: &str) -> Option<Target> {
    let decl = PRELUDE.names.get(name).filter(|decl| decl.is_type());
    decl.map(|decl| decl.target())
}
