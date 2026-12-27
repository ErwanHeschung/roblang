//! What a debugger such as `gdb` needs: the line of each instruction, and the variables.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::env;
use std::sync::Arc;

use inkwell::basic_block::BasicBlock;
use inkwell::context::Context;
use inkwell::debug_info::{
    AsDIScope, DICompileUnit, DIFile, DIFlags, DIFlagsConstants, DILocation, DIScope, DIType,
    DWARFEmissionKind, DWARFSourceLanguage, DebugInfoBuilder,
};
use inkwell::module::{FlagBehavior, Module};
use inkwell::types::{BasicType, BasicTypeEnum, StructType};
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;
use rob_mir::{Function, Type, TypeInfo, TypeKind};
use rob_span::{Files, Span};
use rob_types::{Prim, Ty};

use crate::layout::{behind, cell, content, element, items, Unit};

/// Kinds of basic types, in the DWARF standard.
const BOOLEAN: u32 = 0x02;
const FLOAT: u32 = 0x04;
const SIGNED: u32 = 0x05;
const LETTER: u32 = 0x06;
const UNICODE: u32 = 0x10;
/// A type that is the address of a value, but that people read as the value.
const REFERENCE: u32 = 0x10;

const NO_FLAGS: DIFlags = DIFlags::ZERO;

pub(crate) struct Source<'a> {
    pub(crate) files: &'a Files,
    /// Where each line starts.
    lines: Arc<[usize]>,
    /// For each file, the number of its first line in `lines`.
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    pub(crate) fn new(files: &'a Files, text: &str) -> Self {
        let breaks = text.match_indices('\n').map(|(index, _)| index + 1);
        let lines: Arc<[usize]> = std::iter::once(0).chain(breaks).collect();
        let starts = (0..files.len()).map(|index| {
            let start = files.span(text, index).start;
            lines.partition_point(|line| *line < start)
        });
        Self {
            files,
            starts: starts.collect(),
            lines,
        }
    }
}

pub(crate) struct Debug<'c> {
    builder: DebugInfoBuilder<'c>,
    /// The first file of the program, for the types.
    file: DIFile<'c>,
    /// Each file, and the number of its first line in `lines`.
    files: Vec<(DIFile<'c>, usize)>,
    unit: DICompileUnit<'c>,
    /// Where each line starts.
    lines: Arc<[usize]>,
    types: RefCell<HashMap<String, DIType<'c>>>,
    /// The types whose parts are being described.
    open: RefCell<HashSet<String>>,
}

/// A part of the source where some variables have a meaning.
pub(crate) struct Scope<'c> {
    span: Span,
    scope: DIScope<'c>,
}

/// The smallest part that contains this place. The first one is the whole function.
fn around<'s, 'c>(scopes: &'s [Scope<'c>], at: usize) -> Option<&'s Scope<'c>> {
    let inside = scopes.iter().skip(1);
    let inside = inside.filter(|scope| scope.span.start <= at && at < scope.span.end);
    let smallest = inside.min_by_key(|scope| scope.span.end - scope.span.start);
    smallest.or(scopes.first())
}

impl<'c> Debug<'c> {
    pub(crate) fn new(module: &Module<'c>, source: &Source) -> Self {
        let Source { files, starts, .. } = source;
        let int = module.get_context().i32_type();
        let version = inkwell::debug_info::debug_metadata_version();
        let version = int.const_int(u64::from(version), false);
        module.add_basic_value_flag("Debug Info Version", FlagBehavior::Warning, version);
        let folder = env::current_dir().unwrap_or_default();
        let folder = folder.to_string_lossy();
        let (builder, unit) = module.create_debug_info_builder(
            true,
            // The debuggers know it best.
            DWARFSourceLanguage::C11,
            files.name(0),
            &folder,
            "rob",
            false,
            "",
            0,
            "",
            DWARFEmissionKind::Full,
            0,
            false,
            false,
            "",
            "",
        );
        let all = (0..files.len()).map(|index| {
            let file = match index {
                0 => unit.get_file(),
                _ => builder.create_file(files.name(index), &folder),
            };
            (file, starts[index])
        });
        Self {
            file: unit.get_file(),
            files: all.collect(),
            builder,
            unit,
            lines: source.lines.clone(),
            types: RefCell::new(HashMap::new()),
            open: RefCell::new(HashSet::new()),
        }
    }

    pub(crate) fn finish(&self) {
        self.builder.finalize();
    }

    /// The file that contains this place, with the number of its first line in `lines`.
    fn file_of(&self, at: usize) -> (DIFile<'c>, usize) {
        let line = self.lines.partition_point(|start| *start <= at);
        let after = self.files.partition_point(|(_, first)| *first < line);
        self.files[after - 1]
    }

    /// The line and the column in its file, which start at 1.
    fn line(&self, at: usize) -> (u32, u32) {
        let line = self.lines.partition_point(|start| *start <= at);
        let column = at - self.lines[line - 1] + 1;
        let (_, first) = self.file_of(at);
        let number = |value: usize| u32::try_from(value).unwrap_or(0);
        (number(line - first), number(column))
    }

    /// The place of an instruction. `None` for a function that is not in the source.
    pub(crate) fn place(
        &self,
        context: &'c Context,
        scopes: &[Scope<'c>],
        at: usize,
    ) -> Option<DILocation<'c>> {
        let scope = around(scopes, at)?.scope;
        let (line, column) = self.line(at);
        let builder = &self.builder;
        Some(builder.create_debug_location(context, line, column, scope, None))
    }

    /// Describes a function and its variables. Gives the parts of its code, or nothing if it is not
    /// in the source. `turn` is where a loop starts, if the function only runs its turns.
    pub(crate) fn describe(
        &self,
        unit: &Unit<'c, '_>,
        function: FunctionValue<'c>,
        code: &Function,
        places: &[PointerValue<'c>],
        start: BasicBlock<'c>,
        turn: Option<usize>,
    ) -> Vec<Scope<'c>> {
        let Some(at) = code.at else {
            return Vec::new();
        };
        let at = turn.unwrap_or(at);
        let (line, _) = self.line(at);
        let (file, _) = self.file_of(at);
        let mut types = code.locals.iter().map(|local| self.ty(unit, &local.ty));
        let result = types.next();
        let params: Vec<DIType> = types.by_ref().take(code.params).collect();
        let signature = self
            .builder
            .create_subroutine_type(file, result, &params, NO_FLAGS);
        let whole = self.builder.create_function(
            self.unit.as_debug_info_scope(),
            &code.name,
            // `gdb` would only know this second name.
            None,
            file,
            line,
            signature,
            true,
            true,
            line,
            NO_FLAGS,
            false,
        );
        function.set_subprogram(whole);
        let mut scopes = vec![Scope {
            span: Span::new(0, usize::MAX),
            scope: whole.as_debug_info_scope(),
        }];
        // The largest first: each one is inside another.
        let mut spans = code.scopes.clone();
        spans.sort_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
        spans.dedup();
        for span in spans {
            let (line, column) = self.line(span.start);
            let parent = around(&scopes, span.start).map_or(scopes[0].scope, |scope| scope.scope);
            let block = self
                .builder
                .create_lexical_block(parent, file, line, column);
            let scope = block.as_debug_info_scope();
            scopes.push(Scope { span, scope });
        }
        for (index, local) in code.locals.iter().enumerate() {
            let Some(at) = local.at.filter(|_| !places[index].is_null()) else {
                continue;
            };
            let ty = self.ty(unit, &local.ty);
            let is_param = turn.is_none() && (1..=code.params).contains(&index);
            let (line, _) = self.line(at);
            let name = &local.name;
            let (variable, scope) = if is_param {
                let number = u32::try_from(index).expect("a function has few parameters");
                let scope = scopes[0].scope;
                let builder = &self.builder;
                let variable = builder
                    .create_parameter_variable(scope, name, number, file, line, ty, true, NO_FLAGS);
                (variable, scope)
            } else {
                let scope = around(&scopes, at).map_or(scopes[0].scope, |scope| scope.scope);
                let builder = &self.builder;
                let variable =
                    builder.create_auto_variable(scope, name, file, line, ty, true, NO_FLAGS, 0);
                (variable, scope)
            };
            let context = unit.context;
            let place = self
                .builder
                .create_debug_location(context, line, 0, scope, None);
            self.builder
                .insert_declare_at_end(places[index], Some(variable), None, place, start);
        }
        scopes
    }

    // Types

    fn basic(&self, name: &str, bits: u64, kind: u32) -> DIType<'c> {
        let ty = self
            .builder
            .create_basic_type(name, bits, kind, NO_FLAGS)
            .expect("it has a name");
        ty.as_type()
    }

    /// An address.
    fn pointer(&self, to: DIType<'c>) -> DIType<'c> {
        let space = AddressSpace::default();
        let pointer = self.builder.create_pointer_type("", to, 64, 64, space);
        pointer.as_type()
    }

    /// A type whose parts are not known here.
    fn hidden(&self, name: &str) -> DIType<'c> {
        self.structure(name, 0, 0, DIFlags::FWD_DECL, &[])
    }

    fn structure(
        &self,
        name: &str,
        size: u64,
        align: u32,
        flags: DIFlags,
        parts: &[DIType<'c>],
    ) -> DIType<'c> {
        let scope = self.file.as_debug_info_scope();
        let ty = self.builder.create_struct_type(
            scope, name, self.file, 0, size, align, flags, None, parts, 0, None, "",
        );
        ty.as_type()
    }

    fn part(&self, name: &str, ty: DIType<'c>, size: u64, offset: u64) -> DIType<'c> {
        let scope = self.file.as_debug_info_scope();
        let builder = &self.builder;
        let part =
            builder.create_member_type(scope, name, self.file, 0, size, 8, offset, NO_FLAGS, ty);
        part.as_type()
    }

    /// A type whose parts are the first ones of `layout`. The ones without a name are not shown.
    fn parts(
        &self,
        unit: &Unit<'c, '_>,
        name: &str,
        layout: BasicTypeEnum<'c>,
        fields: StructType<'c>,
        parts: &[(String, DIType<'c>)],
    ) -> DIType<'c> {
        let mut all = Vec::new();
        for (index, (part, ty)) in (0..).zip(parts) {
            let field = fields.get_field_type_at_index(index);
            let size = field.map_or(0, |field| unit.data.get_bit_size(&field));
            let offset = unit.data.offset_of_element(&fields, index).unwrap_or(0) * 8;
            if !part.is_empty() {
                all.push(self.part(part, *ty, size, offset));
            }
        }
        let size = unit.data.get_abi_size(&layout) * 8;
        let align = unit.data.get_abi_alignment(&layout) * 8;
        self.structure(name, size, align, NO_FLAGS, &all)
    }

    /// Describes a type.
    fn ty(&self, unit: &Unit<'c, '_>, ty: &Type) -> DIType<'c> {
        let name = ty.to_string();
        if let Some(known) = self.types.borrow().get(&name) {
            return *known;
        }
        // An object can contain a handle for an object of the same type.
        if !self.open.borrow_mut().insert(name.clone()) {
            return self.hidden(&name);
        }
        let found = self.new_type(unit, &name, ty);
        self.open.borrow_mut().remove(&name);
        self.types.borrow_mut().insert(name, found);
        found
    }

    fn new_type(&self, unit: &Unit<'c, '_>, name: &str, ty: &Type) -> DIType<'c> {
        let Ok(layout) = unit.layout(ty) else {
            return self.hidden(name);
        };
        let value = |ty: &Ty| self.ty(unit, &Type::Value(ty.clone()));
        let varies = match ty {
            Type::Value(Ty::Shared(ty) | Ty::Weak(ty)) => unit.varies(ty),
            Type::Value(ty) | Type::Ref { ty, .. } => unit.varies(ty),
            _ => false,
        };
        if let (true, BasicTypeEnum::StructType(fields)) = (varies, layout) {
            let table = self.pointer(self.hidden("table"));
            let object = self.pointer(self.hidden("object"));
            let parts = [("table".to_owned(), table), ("object".to_owned(), object)];
            return self.parts(unit, name, layout, fields, &parts);
        }
        if let Type::Ref { ty, .. } = ty {
            let reference = self.builder.create_reference_type(value(ty), REFERENCE);
            return reference.as_type();
        }
        if let Some(object) = behind(ty) {
            return self.pointer(self.ty(unit, &object));
        }
        if let Some(content) = cell(ty) {
            return self.ty(unit, &content);
        }
        if let Some((element, size)) = unit.inline(ty) {
            let element_type = self.ty(unit, &element);
            let bits = unit.data.get_abi_size(&layout) * 8;
            let align = unit.data.get_abi_alignment(&layout) * 8;
            let range = 0..i64::from(size);
            let array = self
                .builder
                .create_array_type(element_type, bits, align, &[range]);
            return array.as_type();
        }
        let mut parts: Vec<(String, DIType)> = Vec::new();
        if let (Some(element), BasicTypeEnum::StructType(fields)) = (element(ty), layout) {
            parts.push(("data".to_owned(), self.pointer(self.ty(unit, &element))));
            parts.push(("size".to_owned(), self.basic("Long", 64, SIGNED)));
            return self.parts(unit, name, layout, fields, &parts);
        }
        if let (Some(inner), true) = (content(ty), layout.is_pointer_type()) {
            return self.ty(unit, &inner); // `None` is the address 0
        }
        if let Some(inner) = content(ty) {
            parts.push(("exists".to_owned(), self.basic("Bool", 8, BOOLEAN)));
            parts.push(("value".to_owned(), self.ty(unit, &inner)));
        } else if let Some(items) = items(ty) {
            let items = items.iter().enumerate();
            parts.extend(items.map(|(index, item)| (format!("_{index}"), self.ty(unit, item))));
        } else if let Some(info) = unit.info(ty) {
            match &info.kind {
                TypeKind::Class(fields) => {
                    parts.extend(fields.iter().enumerate().map(|(index, (name, ty))| {
                        (name.clone(), self.value(unit, info, (0, index), ty))
                    }));
                }
                TypeKind::Enum(variants) => {
                    return self.variants(unit, name, layout, info, variants);
                }
                TypeKind::Interface => return self.hidden(name),
            }
        } else if let Type::Value(Ty::Prim(prim)) = ty {
            match prim {
                Prim::Byte => return self.basic("Byte", 8, SIGNED),
                Prim::Short => return self.basic("Short", 16, SIGNED),
                Prim::Int => return self.basic("Int", 32, SIGNED),
                Prim::Long => return self.basic("Long", 64, SIGNED),
                Prim::Float => return self.basic("Float", 32, FLOAT),
                Prim::Double => return self.basic("Double", 64, FLOAT),
                Prim::Bool => return self.basic("Bool", 8, BOOLEAN),
                Prim::Char => return self.basic("Char", 32, UNICODE),
                Prim::Unit | Prim::Nothing => {}
                Prim::String => {
                    let long = self.basic("Long", 64, SIGNED);
                    let data = self.pointer(self.basic("char", 8, LETTER));
                    parts.push(("data".to_owned(), data));
                    parts.push(("size".to_owned(), long));
                }
            }
        } else {
            return self.pointer(self.hidden(name));
        }
        match layout {
            BasicTypeEnum::StructType(fields) => self.parts(unit, name, layout, fields, &parts),
            _ => self.hidden(name),
        }
    }

    /// A part of an object, or its address if it has its own memory.
    fn value(
        &self,
        unit: &Unit<'c, '_>,
        info: &TypeInfo,
        (variant, index): (usize, usize),
        ty: &Ty,
    ) -> DIType<'c> {
        let value = self.ty(unit, &Type::Value(ty.clone()));
        match unit.is_boxed(info, variant, index) {
            true => self.pointer(value),
            false => value,
        }
    }

    /// An enum: the name of its variant, then the values of each one, in the same memory.
    fn variants(
        &self,
        unit: &Unit<'c, '_>,
        name: &str,
        layout: BasicTypeEnum<'c>,
        info: &TypeInfo,
        variants: &[(String, Vec<Ty>)],
    ) -> DIType<'c> {
        let scope = self.file.as_debug_info_scope();
        let numbers = (0..).zip(variants);
        let numbers = numbers.map(|(number, (variant, _))| {
            let builder = &self.builder;
            builder.create_enumerator(variant, number, true)
        });
        let numbers: Vec<_> = numbers.collect();
        let int = self.basic("Int", 32, SIGNED);
        let kind = self
            .builder
            .create_enumeration_type(scope, "", self.file, 0, 32, 32, &numbers, int);
        let mut all = vec![self.part("variant", kind.as_type(), 32, 0)];
        for (number, (variant, types)) in variants.iter().enumerate() {
            if types.is_empty() {
                continue;
            }
            let Ok(fields) = unit.variant(info, number, types) else {
                continue;
            };
            let mut parts = vec![(String::new(), int)];
            for (index, ty) in types.iter().enumerate() {
                let ty = self.value(unit, info, (number, index), ty);
                parts.push((format!("_{index}"), ty));
            }
            let whole = fields.as_basic_type_enum();
            let content = self.parts(unit, &format!("{name}.{variant}"), whole, fields, &parts);
            let size = unit.data.get_abi_size(&fields) * 8;
            all.push(self.part(variant, content, size, 0));
        }
        let size = unit.data.get_abi_size(&layout) * 8;
        let align = unit.data.get_abi_alignment(&layout) * 8;
        self.structure(name, size, align, NO_FLAGS, &all)
    }
}
