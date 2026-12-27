//! What can be written at a place, for the completion of an editor.
//!
//! The editor writes `HOLE` there: when a stage reads this name, it notes what it knows.

use std::collections::BTreeMap;

use rob_ast::{Enum, Import, Name};

use crate::prelude::PRELUDE;
use crate::scope::package_name;
use crate::{Resolver, Target};

/// The name that marks the place.
pub const HOLE: &str = "__hole";

/// The names that can be there, and what they refer to. A package refers to nothing.
pub type HoleNames = BTreeMap<String, Option<Target>>;

impl<'a> Resolver<'a> {
    fn can_be(&mut self, name: &str, target: Target) {
        // The closest one is added first.
        let known = self.hole.entry(name.to_owned());
        known.or_insert(Some(target));
    }

    /// Everything that has a meaning here, or only the types.
    pub(crate) fn names_here(&mut self, only_types: bool) {
        let mut names: Vec<(&str, Target)> = Vec::new();
        if !only_types {
            let locals = self.locals.iter().rev();
            names.extend(locals.map(|name| (&name.text[..], Target::Local(name.span))));
            names.extend(
                self.constructor
                    .iter()
                    .map(|(name, target)| (*name, *target)),
            );
            if let Some(owner) = &self.owner {
                for members in [&owner.fields, &owner.methods, &owner.variants] {
                    names.extend(members.iter().map(|(name, target)| (*name, *target)));
                }
            }
        }
        let params = self.type_params.iter().rev();
        names.extend(params.map(|name| (&name.text[..], Target::TypeParam(name.span))));
        let known = self.known().into_iter();
        let known = known.filter(|(_, entry)| !only_types || entry.is_type());
        names.extend(known.map(|(name, entry)| (name, entry.target)));
        let std = PRELUDE.names.iter();
        let std = std.filter(|(_, decl)| !only_types || decl.is_type());
        names.extend(std.map(|(name, decl)| (*name, decl.target())));
        if !only_types {
            let variants = PRELUDE.variants.iter();
            names.extend(variants.map(|(name, target)| (*name, *target)));
        }
        for (name, target) in names {
            // A test has a name that cannot be written.
            if !name.contains('"') {
                self.can_be(name, target);
            }
        }
    }

    /// `Color.|`
    pub(crate) fn variants_here(&mut self, item: &Enum, std_file: Option<usize>) {
        for variant in &item.variants {
            let span = variant.name.span;
            let target = match std_file {
                Some(file) => Target::Std { file, span },
                None => Target::Variant(span),
            };
            self.can_be(&variant.name.text, target);
        }
    }

    /// `import app.|`: the names of this package, and the packages inside.
    pub(crate) fn imports_here(&mut self, import: &Import, file: usize) {
        let Some((_, path)) = import.path.split_last() else {
            return;
        };
        let path: Vec<&str> = path.iter().map(|name| &name.text[..]).collect();
        let path = path.join(".");
        let start = match path.is_empty() {
            true => String::new(),
            false => format!("{path}."),
        };
        let own = package_name(&self.files[file]);
        let mut inside = Vec::new();
        for package in self.packages_for(file).filter(|package| *package != own) {
            let next = package.strip_prefix(&start[..]);
            let next = next.and_then(|rest| rest.split('.').next());
            inside.extend(next.filter(|next| !next.is_empty()).map(str::to_owned));
        }
        self.hole
            .extend(inside.into_iter().map(|name| (name, None)));
        if path.is_empty() {
            return;
        }
        let names = self.package(&path, file).into_iter().flatten();
        let names = names.filter_map(|(name, items)| {
            let mut items = items.iter();
            let item = items.find(|item| !item.is_private || item.file == file)?;
            Some((*name, item.target))
        });
        for (name, target) in names.collect::<Vec<_>>() {
            if !name.contains('"') {
                self.can_be(name, target);
            }
        }
    }

    /// `app.|` in a type: the types of this package.
    pub(crate) fn types_of_package(&mut self, package: &[Name]) {
        let names: Vec<_> = self
            .packages
            .values()
            .flat_map(|names| names.keys())
            .collect();
        let names: Vec<&str> = names.into_iter().copied().collect();
        for name in names {
            let entry = self.find_in(package, name, self.file);
            if let Some(entry) = entry.filter(|entry| entry.is_type()) {
                self.can_be(name, entry.target);
            }
        }
    }
}
