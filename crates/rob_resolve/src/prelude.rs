//! Names that need no import.
//!
//! A placeholder until the signatures of the standard library exist (#70).

pub(crate) const TYPES: [&str; 31] = [
    "Any",
    "Bool",
    "Byte",
    "Cell",
    "Char",
    "Clonable",
    "Comparable",
    "Copy",
    "Double",
    "Equatable",
    "Error",
    "File",
    "Float",
    "Hashable",
    "Http",
    "Int",
    "IoError",
    "List",
    "Long",
    "Map",
    "Mutex",
    "Nothing",
    "Numeric",
    "Option",
    "Range",
    "Set",
    "Short",
    "String",
    "Task",
    "Unit",
    "Addable",
];

pub(crate) const FUNCTIONS: [&str; 5] = ["assert", "panic", "print", "println", "spawn"];

/// Methods that a type gets from a standard interface.
pub(crate) const INHERITED: [(&str, &[&str]); 5] = [
    ("Clonable", &["clone"]),
    ("Comparable", &["compareTo"]),
    ("Copy", &["clone"]),
    ("Error", &["message"]),
    ("Any", &["toString"]),
];

/// The variants of `Option`.
pub(crate) const VARIANTS: [&str; 2] = ["None", "Some"];

/// Types from other languages, and their Rob equivalent.
pub(crate) const FOREIGN_TYPES: [(&str, &str); 20] = [
    ("ArrayList", "List"),
    ("Boolean", "Bool"),
    ("Character", "Char"),
    ("HashMap", "Map"),
    ("HashSet", "Set"),
    ("Integer", "Int"),
    ("Optional", "Option"),
    ("Vec", "List"),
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
