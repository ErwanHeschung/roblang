//! Cuts a program into parts, which are compiled at the same time. The next build only compiles
//! those that changed.

use std::hash::{DefaultHasher, Hash, Hasher};

use rob_mir::{Function, Program};
use rob_span::Files;

/// How many statements a part has, more or less. LLVM compiles them in a few milliseconds.
const SIZE: usize = 400;

/// The functions of each part.
///
/// A line that is added moves what follows in its file, so each file has its own parts, in the
/// order of the source.
pub(crate) fn split<'p>(program: &'p Program, files: &Files) -> Vec<Vec<&'p Function>> {
    let mut parts = Vec::new();
    let mut written: Vec<(usize, &Function)> = Vec::new();
    let mut others = Vec::new();
    for function in &program.functions {
        match function.at {
            Some(at) => written.push((at, function)),
            None => others.push(function),
        }
    }
    // One function for each type of a generic one: they have the same place.
    written.sort_by_key(|(at, function)| (*at, &function.name));
    let (mut file, mut size) = (None, 0);
    for (at, function) in written {
        let here = Some(files.index(at));
        if here != file || size >= SIZE {
            parts.push(Vec::new());
            (file, size) = (here, 0);
        }
        size += weight(function);
        parts.last_mut().expect("it was just added").push(function);
    }
    // Those of the standard library have no place. A new one must not move the others.
    let size: usize = others.iter().map(|function| weight(function)).sum();
    let mut groups = vec![Vec::new(); size.div_ceil(SIZE).next_power_of_two()];
    for function in others {
        let mut hasher = DefaultHasher::new();
        function.name.hash(&mut hasher);
        let group = hasher.finish() % groups.len() as u64;
        groups[usize::try_from(group).expect("it is small")].push(function);
    }
    parts.extend(groups.into_iter().filter(|group| !group.is_empty()));
    parts
}

fn weight(function: &Function) -> usize {
    let blocks = function.blocks.iter();
    1 + blocks
        .map(|block| 1 + block.statements.len())
        .sum::<usize>()
}
