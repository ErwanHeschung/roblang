//! Methods of other languages, and what Rob has instead.

use crate::Ty;

pub(crate) enum Instead {
    /// The same method, with another name.
    Method(&'static str),
    /// What to write.
    Help(&'static str),
}

use Instead::{Help, Method};

/// The names that several languages use, and what to write instead.
type Table = &'static [(&'static [&'static str], Instead)];

const LIST: Table = &[
    (&["length", "len", "count"], Method("size")),
    (&["push", "pushBack", "push_back", "addLast"], Method("add")),
    (&["pop", "popBack", "pop_back"], Method("removeLast")),
    (&["fold"], Method("reduce")),
    (&["includes", "has"], Method("contains")),
    (&["skip"], Method("drop")),
    (
        &["first", "getFirst", "front"],
        Help("write 'get(0)', which panics if the list is empty"),
    ),
    (
        &["last", "getLast", "back"],
        Help("write 'get(items.size() - 1)', which panics if the list is empty"),
    ),
    (
        &["stream", "iter", "into_iter", "iterator", "asSequence"],
        Help("remove it: 'map', 'filter' and 'reduce' are methods of the list"),
    ),
    (
        &["collect", "toList", "to_vec"],
        Help("remove it: 'map' and 'filter' already give a list"),
    ),
    (&["forEach", "for_each"], Help(FOR)),
    (INDEXED, Help(FOR_INDEXED)),
    (&["remove"], Help("'removeAt(index)' removes by position")),
    (
        &["sort", "sortBy", "sort_by", "sortWith"],
        Help("'sorted()' and 'sortedBy(...)' give a new list"),
    ),
    (&["extend", "pushAll"], Method("addAll")),
    (&["concat"], Method("appendAll")),
    (&["subList"], Method("slice")),
    (
        &["take", "limit"],
        Help("write 'slice(0, count)', which panics if the list has fewer elements"),
    ),
    (
        &[
            "find",
            "firstOrNull",
            "indexOf",
            "any",
            "all",
            "none",
            "anyMatch",
            "allMatch",
            "some",
            "every",
            "max",
            "min",
            "flatMap",
            "zip",
            "reversed",
            "reverse",
        ],
        Help("the standard library does not have it: write a 'for' loop"),
    ),
];

const MAP: Table = &[
    (&["length", "len", "count"], Method("size")),
    (&["containsKey", "contains_key", "has"], Method("contains")),
    (&["insert", "set"], Method("put")),
    (&["delete"], Method("remove")),
    (&["keySet"], Method("keys")),
    (
        &["getOrDefault", "get_or_default", "getOrElse"],
        Help("write 'get(key) ?: value'"),
    ),
    (
        &["computeIfAbsent", "putIfAbsent", "entry", "setdefault"],
        Help("write 'getOrPut(key, () -> value)'"),
    ),
    (
        &["entrySet", "items", "forEach", "iter", "stream"],
        Help("a loop reads it in place: 'for (entry: (Key, Value) in map)'"),
    ),
];

const SET: Table = &[
    (&["length", "len", "count"], Method("size")),
    (&["includes", "has"], Method("contains")),
    (&["insert", "push"], Method("add")),
    (&["delete"], Method("remove")),
    (&["forEach", "iter", "stream"], Help(FOR)),
];

const QUEUE: Table = &[
    (&["length", "len", "count"], Method("size")),
    (
        &["add", "push", "offer", "enqueue", "pushBack", "push_back"],
        Method("addLast"),
    ),
    (
        &[
            "remove",
            "poll",
            "pop",
            "dequeue",
            "shift",
            "popFront",
            "pop_front",
        ],
        Method("removeFirst"),
    ),
    (&["peek", "front", "element"], Method("first")),
    (&["pushFront", "push_front", "unshift"], Method("addFirst")),
    (&["popBack", "pop_back", "pollLast"], Method("removeLast")),
    (&["forEach", "iter", "stream"], Help(FOR)),
];

const ARRAY: Table = &[
    (&["length", "len", "count"], Method("size")),
    (&["includes", "has"], Method("contains")),
    (&["fold"], Method("reduce")),
    (&["forEach", "iter", "stream"], Help(FOR)),
    (INDEXED, Help(FOR_INDEXED)),
    (
        &["add", "push", "removeAt", "removeLast"],
        Help("the size of an 'Array' never changes: use a 'List'"),
    ),
];

const STRING: Table = &[
    (&["size", "len", "count"], Method("length")),
    (&["uppercase", "toUpper", "upper"], Method("toUpperCase")),
    (&["lowercase", "toLower", "lower"], Method("toLowerCase")),
    (&["strip"], Method("trim")),
    (&["includes"], Method("contains")),
    (&["replaceAll"], Method("replace")),
    (&["isBlank"], Help("write 'trim().isEmpty()'")),
    (
        &["charAt", "get", "codePointAt"],
        Help("read its characters in a loop: 'for (c: Char in text)', or by position in the list of 'toChars()'"),
    ),
    (&["chars", "toCharArray"], Method("toChars")),
    (&["valueOf", "format"], Help("write '\"${value}\"'")),
    (&["lines"], Help("write 'split(\"\\n\")'")),
    (
        &["concat", "append", "push", "push_str"],
        Help("write 'a + b', or 'text += b'"),
    ),
    (
        &["equalsIgnoreCase"],
        Help("compare the results of 'toLowerCase()'"),
    ),
];

const FILE: Table = &[
    (
        &["read", "readText", "readString", "read_to_string"],
        Method("readAll"),
    ),
    (&["readLines", "readAllLines"], Method("lines")),
    (&["println"], Method("writeLine")),
    (&["print", "writeText", "writeString"], Method("write")),
    (
        &["close"],
        Help("remove it: the file closes when its owner goes out of scope"),
    ),
];

const SYSTEM: Table = &[
    (&["getenv", "getProperty"], Method("env")),
    (&["args", "getArgs"], Method("arguments")),
    (&["out"], Help("write 'println(\"...\")'")),
    (&["err"], Help("write 'printError(\"...\")'")),
    (
        &["exit"],
        Help("return the exit code from 'main', whose result can be an 'Int'"),
    ),
];

const LOG: Table = &[
    (&["trace", "verbose", "fine"], Method("debug")),
    (&["log", "notice"], Method("info")),
    (&["warning"], Method("warn")),
    (&["fatal", "critical", "severe"], Method("error")),
];

const CELL: Table = &[
    (&["borrow"], Method("get")),
    (
        &["borrow_mut", "borrowMut", "lock", "synchronized"],
        Method("getMut"),
    ),
    (
        &["unlock"],
        Help("remove it: the lock ends with the statement"),
    ),
];

const ATOMIC: Table = &[
    (&["load"], Method("get")),
    (&["store"], Method("set")),
    (&["addAndGet"], Method("add")),
    (
        &[
            "incrementAndGet",
            "getAndIncrement",
            "fetch_add",
            "increment",
        ],
        Help("write 'add(1)', which gives the new value"),
    ),
];

const INDEXED: &[&str] = &["enumerate", "withIndex", "forEachIndexed", "eachWithIndex"];
const FOR_INDEXED: &str = "write a loop: 'for ((i: Int, item: Type) in items.indexed())'";
const FOR: &str = "write a loop: 'for (item: Type in items)'";

/// By type.
const ALL: [(&str, Table); 12] = [
    ("Array", ARRAY),
    ("Atomic", ATOMIC),
    ("Cell", CELL),
    ("File", FILE),
    ("List", LIST),
    ("Log", LOG),
    ("Map", MAP),
    ("Mutex", CELL),
    ("Queue", QUEUE),
    ("Set", SET),
    ("String", STRING),
    ("System", SYSTEM),
];

/// What to write instead of this member, if the type does not have it.
pub(crate) fn instead(ty: &Ty, name: &str) -> Option<&'static Instead> {
    let text = ty.to_string();
    let class = text.split('<').next()?;
    if !ty.is_std(&[class]) && !matches!(ty, Ty::Prim(_)) {
        return None;
    }
    let (_, members) = ALL.iter().find(|(known, _)| *known == class)?;
    let found = members.iter().find(|(names, _)| names.contains(&name));
    found.map(|(_, instead)| instead)
}

#[cfg(test)]
mod tests {
    use rob_ast::DeclKind;

    use super::*;

    /// The methods that a class of the standard library has.
    fn members(class: &str) -> Vec<&'static str> {
        let declarations = rob_std::files().iter().flat_map(|f| &f.file.declarations);
        let mut classes = declarations.filter_map(|decl| match &decl.kind {
            DeclKind::Class(item) if item.name.text == class => Some(&item.members),
            _ => None,
        });
        let members = classes.next().expect("the class exists").iter();
        let methods = members.filter_map(|member| match &member.kind {
            DeclKind::Function(function) => Some(&function.name.text[..]),
            _ => None,
        });
        methods.collect()
    }

    /// The table must follow the changes of the standard library.
    #[test]
    fn the_advice_exists() {
        for (class, table) in ALL {
            let known = members(class);
            let mut seen = Vec::new();
            for (names, instead) in table {
                for name in *names {
                    assert!(!known.contains(name), "'{class}.{name}' exists");
                    assert!(!seen.contains(name), "'{class}.{name}' is there twice");
                    seen.push(name);
                }
                if let Method(name) = instead {
                    assert!(known.contains(name), "'{class}.{name}' does not exist");
                }
            }
        }
    }
}
