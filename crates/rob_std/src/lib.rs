//! The signatures of the standard library, written in Rob in the `std` directory.

use std::sync::LazyLock;

use rob_ast::File;
use rob_parser::parse_file;

pub struct StdFile {
    /// Such as `io.rob`.
    pub name: &'static str,
    pub source: &'static str,
    pub file: File,
}

macro_rules! sources {
    ($($name:literal)*) => {
        [$(($name, include_str!(concat!("../../../std/", $name))),)*]
    };
}

const SOURCES: [(&str, &str); 16] = sources! {
    "array.rob"
    "async.rob"
    "cell.rob"
    "collections.rob"
    "interfaces.rob"
    "io.rob"
    "log.rob"
    "native.rob"
    "option.rob"
    "panic.rob"
    "primitives.rob"
    "server.rob"
    "string.rob"
    "system.rob"
    "thread.rob"
    "weak.rob"
};

static FILES: LazyLock<Vec<StdFile>> = LazyLock::new(|| {
    let parse = |(name, source)| {
        let parsed = parse_file(source);
        assert!(parsed.errors.is_empty(), "{name}: {:?}", parsed.errors);
        let file = parsed.file;
        StdFile { name, source, file }
    };
    SOURCES.into_iter().map(parse).collect()
});

/// The files of the standard library, which are part of the compiler.
pub fn files() -> &'static [StdFile] {
    &FILES
}
