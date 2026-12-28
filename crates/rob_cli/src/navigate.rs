//! What the names of a program refer to, for an editor: also when the program has errors.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rob_ast::{Decl, DeclKind, File, Name, Type, TypeKind, TypeParam};
use rob_diagnostics::{Diagnostic, Edit};
use rob_lexer::{tokenize, Token};
use rob_resolve::{resolve_files, HoleNames, Target};
use rob_span::Span;
use rob_types::{check, Checked, Hole, Ty};

use crate::doc::{comment, without_margin};
use crate::sources::{is_name, Sources};

/// The name in a declaration. It comes with the file if it is in the standard library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Symbol {
    std_file: Option<usize>,
    span: Span,
}

pub struct Index {
    pub sources: Sources,
    file: File,
    checked: Checked,
    /// By the position of each name that refers to something.
    uses: BTreeMap<Span, Symbol>,
    /// The functions outside the types, with their package.
    functions: Vec<(String, Name)>,
    has_syntax_errors: bool,
    errors: Vec<Diagnostic>,
    /// What can be written instead of `HOLE`.
    pub names: HoleNames,
    pub hole: Hole,
}

/// A type with its members.
struct Members<'a> {
    symbol: Symbol,
    supertypes: Vec<Symbol>,
    /// The name of each one, and how many parameters it has. A field has none, as the method of an
    /// interface that it can stand for.
    members: Vec<(Symbol, &'a str, usize)>,
}

impl Index {
    pub fn new(sources: Sources) -> Self {
        let (parsed, syntax) = sources.parse_all();
        let mut functions = Vec::new();
        for file in &parsed {
            let package = file.package.iter().flatten();
            let package: Vec<&str> = package.map(|name| &name.text[..]).collect();
            let package = package.join(".");
            for decl in &file.declarations {
                if let DeclKind::Function(function) = &decl.kind {
                    functions.push((package.clone(), function.name.clone()));
                }
            }
        }
        let source = &sources.text;
        let (file, mut resolved) =
            resolve_files(source, sources.files.clone(), parsed, &sources.projects);
        let mut checked = check(source, &file, &resolved);
        let mut errors = std::mem::take(&mut resolved.errors);
        errors.append(&mut checked.errors);
        let hole = std::mem::take(&mut checked.hole);
        // Only the types say which member or which overload it is.
        let symbols = |targets: &BTreeMap<Span, Target>| -> BTreeMap<Span, Symbol> {
            let targets = targets.iter();
            let symbols = targets.filter_map(|(span, target)| Some((*span, symbol(*target)?)));
            symbols.collect()
        };
        let again = resolved.again.iter();
        let again = again.map(|(name, first)| (*name, Target::Local(*first)));
        resolved.targets.extend(again);
        let mut uses = symbols(&resolved.targets);
        for (span, symbol) in symbols(&checked.members) {
            // A loop calls the 'each' of `tree` where only `tree` is written.
            let written = match uses.get(&span) {
                Some(first) => text(source, *first),
                None => &source[span.start..span.end],
            };
            if written == text(source, symbol) {
                uses.insert(span, symbol);
            }
        }
        // `yield each items` also calls it, from the place of `yield`.
        uses.retain(|span, _| is_name(&source[span.start..span.end]));
        Self {
            uses,
            has_syntax_errors: !syntax.is_empty(),
            sources,
            file,
            checked,
            functions,
            errors,
            names: resolved.hole,
            hole,
        }
    }

    /// The name at this place, and what it refers to.
    pub fn at(&self, path: &Path, offset: usize) -> Option<(Span, Symbol)> {
        let own = self.sources.span_of(path)?;
        let text = &self.sources.text[own.start..own.end];
        let (before, after) = text.split_at_checked(offset)?;
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        let start = before.trim_end_matches(is_part).len();
        let end = text.len() - after.trim_start_matches(is_part).len();
        let span = Span::new(own.start + start, own.start + end);
        if let Some(symbol) = self.uses.get(&span) {
            return Some((span, *symbol));
        }
        if !is_name(&text[start..end]) {
            return None;
        }
        // The declaration itself, which can be unused.
        let symbol = Symbol {
            std_file: None,
            span,
        };
        let is_typed = matches!(self.checked.types.get(&span), Some(ty) if *ty != Ty::Unknown);
        let is_declared = is_typed || self.shown(symbol).is_some();
        is_declared.then_some((span, symbol))
    }

    /// The place of a declaration. The standard library has no file on the disk.
    pub fn definition(&self, symbol: Symbol) -> Option<Span> {
        symbol.std_file.is_none().then_some(symbol.span)
    }

    fn text(&self, symbol: Symbol) -> &str {
        text(&self.sources.text, symbol)
    }

    // Information

    /// The declaration, and the comments before it.
    pub fn describe(&self, symbol: Symbol) -> Option<(String, String)> {
        if let Some(shown) = self.shown(symbol) {
            return Some(shown);
        }
        let ty = self.checked.types.get(&symbol.span)?;
        let is_known = symbol.std_file.is_none() && *ty != Ty::Unknown;
        is_known.then(|| (format!("{}: {ty}", self.text(symbol)), String::new()))
    }

    /// `None` for a local, which only has a type.
    fn shown(&self, symbol: Symbol) -> Option<(String, String)> {
        let (source, file) = match symbol.std_file {
            Some(file) => {
                let file = &rob_std::files()[file];
                (file.source, &file.file)
            }
            None => (&self.sources.text[..], &self.file),
        };
        let decls = file.declarations.iter();
        decls
            .filter(|decl| decl.span.start <= symbol.span.start && symbol.span.end <= decl.span.end)
            .find_map(|decl| show(source, decl, symbol.span))
    }

    // Uses

    /// Every place with one of these names, declarations included.
    fn places(&self, symbols: &BTreeSet<Symbol>) -> BTreeSet<Span> {
        let uses = self.uses.iter();
        let uses = uses.filter(|(_, symbol)| symbols.contains(symbol));
        let own = symbols.iter().filter_map(|symbol| self.definition(*symbol));
        own.chain(uses.map(|(span, _)| *span)).collect()
    }

    /// Where a name is used. A call to the method of an interface can run any of its versions.
    pub fn references(&self, symbol: Symbol, with_declaration: bool) -> Vec<Span> {
        let family = self.family(symbol);
        let mut places = self.places(&family);
        if !with_declaration {
            places.retain(|span| !family.iter().any(|s| self.definition(*s) == Some(*span)));
        }
        places.into_iter().collect()
    }

    /// The method, those that it redefines and those that redefine it.
    fn family(&self, symbol: Symbol) -> BTreeSet<Symbol> {
        let mut family = BTreeSet::from([symbol]);
        let types = self.types();
        let find = |wanted: Symbol| {
            let mut members = types.iter().flat_map(|ty| &ty.members);
            members.find(|(symbol, ..)| *symbol == wanted)
        };
        let Some((_, name, count)) = find(symbol) else {
            return family;
        };
        // The versions that each type has, with those that it inherits.
        let mut groups: Vec<BTreeSet<Symbol>> = Vec::new();
        for ty in types.iter().filter(|ty| ty.symbol.std_file.is_none()) {
            let mut seen = vec![ty.symbol];
            let mut group = BTreeSet::new();
            let mut index = 0;
            while let Some(current) = seen.get(index).copied() {
                index += 1;
                let Some(ty) = types.iter().find(|ty| ty.symbol == current) else {
                    continue;
                };
                let same = ty.members.iter();
                let same = same.filter(|(_, other, params)| (other, params) == (name, count));
                group.extend(same.map(|(symbol, ..)| *symbol));
                for supertype in &ty.supertypes {
                    if !seen.contains(supertype) {
                        seen.push(*supertype);
                    }
                }
            }
            groups.push(group);
        }
        loop {
            let before = family.len();
            for group in &groups {
                if !group.is_disjoint(&family) {
                    family.extend(group);
                }
            }
            if family.len() == before {
                return family;
            }
        }
    }

    fn types(&self) -> Vec<Members<'_>> {
        let own = self.file.declarations.iter().map(|decl| (None, decl));
        let std = rob_std::files().iter().enumerate();
        let std = std.flat_map(|(index, file)| {
            let decls = file.file.declarations.iter();
            decls.map(move |decl| (Some(index), decl))
        });
        let mut types = Vec::new();
        for (std_file, decl) in own.chain(std) {
            let symbol = |name: &Name| Symbol {
                std_file,
                span: name.span,
            };
            let (name, supertypes): (_, Vec<&Type>) = match &decl.kind {
                DeclKind::Class(item) => (&item.name, item.supertypes.iter().collect()),
                DeclKind::Interface(item) => (&item.name, item.supertypes.iter().collect()),
                DeclKind::Enum(item) => (&item.name, item.supertypes.iter().collect()),
                _ => continue,
            };
            let supertypes = supertypes.into_iter().filter_map(|ty| {
                let TypeKind::Named { path, .. } = &ty.kind else {
                    return None;
                };
                let name = path.last()?;
                match std_file {
                    Some(_) => rob_resolve::std_type(&name.text).and_then(self::symbol),
                    None => self.uses.get(&name.span).copied(),
                }
            });
            let member = |name, count| (symbol(name), &name.text[..], count);
            let own = members(decl).iter().filter_map(|decl| match &decl.kind {
                DeclKind::Function(item) => Some(member(&item.name, item.params.len())),
                DeclKind::Field(item) => Some(member(&item.name, 0)),
                _ => None,
            });
            let params = match &decl.kind {
                DeclKind::Class(item) => item.constructor.as_deref(),
                _ => None,
            };
            let params = params.unwrap_or_default().iter();
            let own = own.chain(params.map(|param| member(&param.name, 0)));
            types.push(Members {
                symbol: symbol(name),
                supertypes: supertypes.collect(),
                members: own.collect(),
            });
        }
        types
    }

    // Renaming

    /// Whether the name at `span` can change, without knowing the new one.
    pub fn can_rename(&self, span: Span, symbol: Symbol) -> Result<BTreeSet<Symbol>, String> {
        let name = self.text(symbol);
        if self.has_syntax_errors {
            return Err("correct the syntax errors first".to_owned());
        }
        let mut symbols = self.family(symbol);
        if symbols.iter().any(|symbol| symbol.std_file.is_some()) {
            return Err(format!("'{name}' comes from the standard library"));
        }
        let mut packages = symbols.iter();
        if let Some(package) = packages.find_map(|s| self.sources.dependency(s.span.start)) {
            return Err(format!("'{name}' comes from the dependency '{package}'"));
        }
        if self.sources.text[span.start..span.end] != *name {
            return Err(format!("an import gives this name to '{name}'"));
        }
        // An import brings all the overloads.
        let mut functions = self.functions.iter();
        if let Some((package, _)) = functions.find(|(_, name)| name.span == symbol.span) {
            if name == "main" && package.is_empty() {
                return Err("a program starts with 'main'".to_owned());
            }
            let same = self.functions.iter();
            let same = same.filter(|(other, own)| other == package && own.text == name);
            symbols.extend(same.map(|(_, name)| Symbol {
                std_file: None,
                span: name.span,
            }));
        }
        Ok(symbols)
    }

    /// The changes that give another name. `read` makes the same program from the new texts: if
    /// a name would refer to something else there, this is refused.
    pub fn rename(
        &self,
        span: Span,
        symbol: Symbol,
        new: &str,
        read: impl Fn(BTreeMap<PathBuf, String>) -> Result<Sources, String>,
    ) -> Result<Vec<Edit>, String> {
        let symbols = self.can_rename(span, symbol)?;
        if !is_name(new) {
            return Err(format!("'{new}' is not a valid name"));
        }
        let old = self.text(symbol);
        let mut places = self.places(&symbols);
        // The others have the name that an import gives.
        places.retain(|span| self.sources.text[span.start..span.end] == *old);
        let edits: Vec<Edit> = places
            .iter()
            .map(|span| Edit::replace(*span, new))
            .collect();
        let changed = self.sources.edited(&edits.iter().collect::<Vec<_>>());
        let after = Self::new(read(changed.into_iter().collect())?);
        if after.errors.len() > self.errors.len() {
            let mut errors = after.errors.iter();
            let is_new = |error: &&Diagnostic| {
                let mut known = self.errors.iter();
                !known.any(|known| known.message == error.message)
            };
            let error = errors.find(is_new).unwrap_or(&after.errors[0]);
            return Err(format!("'{new}' cannot be used: {}", error.message));
        }
        let moved = |at: usize| {
            let before = places.iter().take_while(|place| place.end <= at).count();
            at + before * new.len() - before * old.len()
        };
        let moved = |span: Span| match places.contains(&span) {
            true => Span::new(moved(span.start), moved(span.start) + new.len()),
            false => Span::new(moved(span.start), moved(span.end)),
        };
        let uses = self.uses.iter().map(|(span, symbol)| {
            let symbol = match symbol.std_file {
                None => Symbol {
                    std_file: None,
                    span: moved(symbol.span),
                },
                Some(_) => *symbol,
            };
            (moved(*span), symbol)
        });
        if !uses.eq(after.uses.iter().map(|(span, symbol)| (*span, *symbol))) {
            return Err(format!("'{new}' already means something else here"));
        }
        Ok(edits)
    }
}

/// The name of a symbol. `source` is the text of the program.
fn text(source: &str, symbol: Symbol) -> &str {
    let source = match symbol.std_file {
        Some(file) => rob_std::files()[file].source,
        None => source,
    };
    &source[symbol.span.start..symbol.span.end]
}

pub fn symbol(target: Target) -> Option<Symbol> {
    let (std_file, span) = match target {
        Target::Std { file, span } => (Some(file), span),
        _ => (None, target.declaration()?),
    };
    Some(Symbol { std_file, span })
}

pub fn members(decl: &Decl) -> &[Decl] {
    match &decl.kind {
        DeclKind::Class(item) => &item.members,
        DeclKind::Interface(item) => &item.members,
        DeclKind::Enum(item) => &item.members,
        _ => &[],
    }
}

/// How the declaration of the name at `name` is written, and its comments. It can be `decl`, or
/// inside.
fn show(source: &str, decl: &Decl, name: Span) -> Option<(String, String)> {
    let own = |found: &Name| found.span == name;
    let short = |found: &Name, ty: &Type| {
        // In the wrong order, as in `int size`, the type comes first.
        let start = found.span.start.min(ty.span.start);
        let text = &source[start..found.span.end.max(ty.span.end)];
        own(found).then(|| (text.to_owned(), String::new()))
    };
    let param = |param: &TypeParam| {
        let end = param.bounds.last().map_or(name.end, |ty| ty.span.end);
        own(&param.name).then(|| (source[name.start..end].to_owned(), String::new()))
    };
    let whole = || {
        let start = decl.span.start;
        let line = source[..start].rfind('\n').map_or(0, |end| end + 1);
        // To keep the margin of the first line, which the others have too.
        let start = match source[line..start].trim().is_empty() {
            true => line,
            false => start,
        };
        let comments = source[comment(source, line)..line].lines();
        let comments = comments.map(|line| line.trim().trim_start_matches('/').trim());
        let comments: Vec<&str> = comments.collect();
        let end = head(source, decl);
        (without_margin(&source[start..end]), comments.join("\n"))
    };
    match &decl.kind {
        DeclKind::Class(item) => {
            if own(&item.name) {
                return Some(whole());
            }
            let mut fields = item.constructor.iter().flatten();
            let field = fields.find_map(|param| short(&param.name, &param.ty));
            if let Some(found) = field.or_else(|| item.type_params.iter().find_map(param)) {
                return Some(found);
            }
        }
        DeclKind::Interface(item) => {
            if own(&item.name) {
                return Some(whole());
            }
            if let Some(found) = item.type_params.iter().find_map(param) {
                return Some(found);
            }
        }
        DeclKind::Enum(item) => {
            if own(&item.name) {
                return Some(whole());
            }
            if let Some(found) = item.type_params.iter().find_map(param) {
                return Some(found);
            }
            for variant in &item.variants {
                if own(&variant.name) {
                    let fields = variant.fields.iter();
                    let fields = fields
                        .map(|(name, ty)| &source[name.span.start.min(ty.span.start)..ty.span.end]);
                    let fields: Vec<&str> = fields.collect();
                    let text = match &fields[..] {
                        [] => variant.name.text.clone(),
                        fields => format!("{}({})", variant.name.text, fields.join(", ")),
                    };
                    return Some((text, String::new()));
                }
                let mut fields = variant.fields.iter();
                if let Some(found) = fields.find_map(|(name, ty)| short(name, ty)) {
                    return Some(found);
                }
            }
        }
        DeclKind::Function(item) => {
            if own(&item.name) {
                return Some(whole());
            }
            let mut params = item.params.iter();
            return params
                .find_map(|param| short(&param.name, &param.ty))
                .or_else(|| item.type_params.iter().find_map(param));
        }
        DeclKind::Field(item) => return own(&item.name).then(whole),
        DeclKind::Alias(item) => {
            return match own(&item.name) {
                true => Some(whole()),
                false => item.type_params.iter().find_map(param),
            }
        }
        DeclKind::Constructor(item) => {
            let mut params = item.params.iter();
            return params.find_map(|param| short(&param.name, &param.ty));
        }
    }
    members(decl)
        .iter()
        .find_map(|member| show(source, member, name))
}

/// Where a declaration ends, without what is between its braces.
fn head(source: &str, decl: &Decl) -> usize {
    let start = decl.span.start;
    let mut end = decl.span.end;
    match &decl.kind {
        // A long value says nothing about how to use it.
        DeclKind::Field(field) if source[field.name.span.start..end].contains('\n') => {
            end = field.ty.span.end;
        }
        DeclKind::Function(function) => {
            end = function.body.as_ref().map_or(end, |body| body.span.start);
        }
        DeclKind::Class(_) | DeclKind::Interface(_) | DeclKind::Enum(_) => {
            // The brace is before the first thing inside. A default value can have some too.
            let first = match &decl.kind {
                DeclKind::Enum(item) => item.variants.first().map(|variant| variant.name.span),
                _ => members(decl).first().map(|member| member.span),
            };
            end = first.map_or(end, |first| first.start);
            let mut depth = 0;
            for token in tokenize(&source[start..end]).tokens {
                match token.token {
                    Token::LParen => depth += 1,
                    Token::RParen => depth -= 1,
                    Token::LBrace if depth == 0 => {
                        end = start + token.span.start;
                        break;
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let text = source[start..end].trim_end().trim_end_matches(';');
    start + text.len()
}

#[cfg(test)]
mod tests {
    use std::{fs, thread};

    use super::*;
    use crate::project::Project;
    use crate::sources::read_saved;

    /// Gives another name to the declarations that are used, one at a time. Returns how many
    /// could change. It takes one of `parts` groups, that threads share.
    fn rename_all(
        program: &(dyn Fn(BTreeMap<PathBuf, String>) -> Sources + Sync),
        (part, parts): (usize, usize),
    ) -> usize {
        let index = Index::new(program(BTreeMap::new()));
        assert!(index.errors.is_empty(), "{:?}", index.errors);
        let uses = index.uses.iter().map(|(span, symbol)| (*symbol, *span));
        let symbols: BTreeMap<Symbol, Span> = uses.collect();
        let mut count = 0;
        for (symbol, span) in symbols.into_iter().skip(part).step_by(parts) {
            let name = index.text(symbol);
            assert!(index.describe(symbol).is_some(), "{name}");
            if symbol.std_file.is_some() {
                continue;
            }
            let is_type = name.starts_with(char::is_uppercase);
            let new = if is_type { "Zz9" } else { "zz9" };
            match index.rename(span, symbol, new, |texts| Ok(program(texts))) {
                Ok(_) => count += 1,
                Err(error) => {
                    assert!(
                        error.contains("' comes from the "),
                        "{}: {name}: {error}",
                        index.sources.name
                    );
                }
            }
        }
        count
    }

    fn read(path: &Path, texts: &BTreeMap<PathBuf, String>) -> std::io::Result<String> {
        match texts.get(path) {
            Some(text) => Ok(text.clone()),
            None => read_saved(path),
        }
    }

    #[test]
    fn a_parameter_in_the_wrong_order() {
        let text = "fun twice(int size): Int { return 2; }\n";
        let path = Path::new("a.rob");
        let index = Index::new(Sources::file(path, &|_| Ok(text.to_owned())).unwrap());
        let (_, symbol) = index.at(path, text.find("size").unwrap()).unwrap();
        assert_eq!(index.describe(symbol).unwrap().0, "int size");
    }

    #[test]
    fn every_name_of_the_examples_can_change() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let paths = fs::read_dir(folder).unwrap();
        let paths = paths.map(|entry| entry.unwrap().path());
        let paths = paths.filter(|path| path.extension().is_some_and(|name| name == "rob"));
        let threads = paths.map(|path| {
            thread::spawn(move || {
                rename_all(
                    &|texts| Sources::file(&path, &|path| read(path, &texts)).unwrap(),
                    (0, 1),
                )
            })
        });
        let threads: Vec<_> = threads.collect();
        let counts = threads.into_iter().map(|thread| thread.join().unwrap());
        let count: usize = counts.sum();
        assert!(count > 300, "{count}");
    }

    #[test]
    fn every_name_of_a_project_can_change() {
        let main =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dogfood/src/main.rob");
        let project = Project::of(&main).unwrap().unwrap();
        let program = |texts: BTreeMap<PathBuf, String>| {
            Sources::project(&project, &|path| read(path, &texts)).unwrap()
        };
        let program = &program;
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let count: usize = thread::scope(|scope| {
            let threads = (0..threads).map(|part| {
                // A whole program is slow to read again: one name out of four is enough here.
                scope.spawn(move || rename_all(program, (part * 4, threads * 4)))
            });
            let threads: Vec<_> = threads.collect();
            let counts = threads.into_iter().map(|thread| thread.join().unwrap());
            counts.sum()
        });
        assert!(count > 50, "{count}");
    }
}
