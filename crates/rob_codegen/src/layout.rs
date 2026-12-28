//! How each type is in memory.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::targets::TargetData;
use inkwell::types::{BasicType, BasicTypeEnum, StructType};
use inkwell::values::{FunctionValue, GlobalValue};
use inkwell::{AddressSpace, GlobalVisibility};
use rob_mir::{Function, Object, Program, Type, TypeInfo, TypeKind, Virtual};
use rob_resolve::Target;
use rob_types::{Prim, Ty};

use crate::boxes::{boxes, Boxes};
use crate::debug::Debug;
use crate::function::declare;
use crate::lambda;
use crate::objects::{places, Action};
use crate::server::has_server;
use crate::thread::{atomic, has_threads, mutex, task, task_error};

const INLINE_BYTES: u64 = 256;

/// What every part of the program can use.
pub(crate) struct Names<'p> {
    /// The classes and enums of the program.
    pub(crate) types: HashMap<&'p Ty, &'p TypeInfo>,
    /// The fields that have their own memory.
    boxes: Boxes<'p>,
    pub(crate) globals: HashMap<&'p str, Type>,
    pub(crate) functions: HashMap<&'p str, &'p Function>,
    /// The methods that depend on the object, and their places in the tables.
    pub(crate) virtuals: HashMap<&'p str, &'p Virtual>,
    pub(crate) places: HashMap<&'p str, usize>,
    /// The types whose objects are used without knowing it.
    pub(crate) objects: HashMap<&'p Ty, &'p Object>,
    /// What each lambda keeps from the function around.
    pub(crate) lambdas: HashMap<&'p str, Vec<Type>>,
    /// Whether the program starts a thread.
    pub(crate) has_threads: bool,
    /// Whether the program is a server.
    pub(crate) has_server: bool,
}

impl<'p> Names<'p> {
    pub(crate) fn new(program: &'p Program) -> Self {
        let globals = program.globals.iter();
        let globals = globals.map(|global| (&global.name[..], Type::Value(global.ty.clone())));
        let types = program.types.iter().map(|info| (&info.ty, info)).collect();
        Self {
            boxes: boxes(program, &types),
            types,
            globals: globals.collect(),
            functions: program.functions.iter().map(|f| (&f.name[..], f)).collect(),
            virtuals: program.virtuals.iter().map(|m| (&m.name[..], m)).collect(),
            places: places(program),
            objects: program.objects.iter().map(|o| (&o.ty, o)).collect(),
            lambdas: lambda::kept(program),
            has_threads: has_threads(program),
            has_server: has_server(program),
        }
    }
}

/// The program that is being translated, or a part of it.
pub(crate) struct Unit<'c, 'p> {
    pub(crate) context: &'c Context,
    pub(crate) module: Module<'c>,
    pub(crate) data: TargetData,
    pub(crate) is_release: bool,
    pub(crate) debug: Option<Debug<'c>>,
    pub(crate) names: &'p Names<'p>,
    /// Whether other modules contain the rest of the program.
    pub(crate) is_part: bool,
    pub(crate) globals: RefCell<HashMap<&'p str, GlobalValue<'c>>>,
    /// `None` for one that cannot be compiled.
    pub(crate) functions: RefCell<HashMap<&'p str, Option<FunctionValue<'c>>>>,
    /// The functions that work on each field of a type, such as its `clone`.
    pub(crate) helpers: RefCell<HashMap<String, FunctionValue<'c>>>,
    /// The types of handles whose object can be compiled.
    pub(crate) handles: RefCell<HashSet<String>>,
    /// What the program does with these objects, and what it knows about them.
    pub(crate) used_actions: RefCell<Vec<(Action, Ty)>>,
    /// The functions for `is`.
    pub(crate) tests: RefCell<BTreeMap<String, (Ty, FunctionValue<'c>)>>,
}

impl<'c, 'p> Unit<'c, 'p> {
    /// How the functions, the constants and the tables of the program are known. If the program is
    /// in several modules, each one finds those of the others.
    pub(crate) fn share(&self, value: GlobalValue<'c>) {
        if self.is_part {
            value.set_linkage(Linkage::External);
            value.set_visibility(GlobalVisibility::Hidden);
        } else {
            value.set_linkage(Linkage::Internal);
        }
    }

    /// A function of the program. If it cannot be compiled, what it misses is reported with its
    /// own code.
    pub(crate) fn function(&self, name: &str) -> Option<(FunctionValue<'c>, &'p Function)> {
        let (name, code) = self.names.functions.get_key_value(name)?;
        let known = self.functions.borrow().get(name).copied();
        let function = known.unwrap_or_else(|| {
            let function = declare(self, code).ok();
            self.functions.borrow_mut().insert(name, function);
            function
        });
        Some((function?, code))
    }

    /// A constant of the program, and its type.
    pub(crate) fn global(&self, name: &str) -> Result<(GlobalValue<'c>, Type), String> {
        let found = self.names.globals.get_key_value(name);
        let (name, ty) = found.ok_or("this constant")?;
        if let Some(place) = self.globals.borrow().get(name) {
            return Ok((*place, ty.clone()));
        }
        // A function of C can have the same name.
        let is_taken = self.module.get_function(name).is_some();
        let own = if is_taken {
            format!("{name}#")
        } else {
            name.to_string()
        };
        let place = self.module.add_global(self.layout(ty)?, None, &own);
        self.share(place);
        self.globals.borrow_mut().insert(name, place);
        Ok((place, ty.clone()))
    }

    /// The class or the enum of a value.
    pub(crate) fn info(&self, ty: &Type) -> Option<&'p TypeInfo> {
        match ty {
            Type::Value(ty) => self.names.types.get(ty).copied(),
            _ => None,
        }
    }

    /// A type in memory, or the name of the one that cannot be compiled yet.
    pub(crate) fn layout(&self, ty: &Type) -> Result<BasicTypeEnum<'c>, String> {
        let context = self.context;
        let ty = match ty {
            Type::Ref { mutable, ty } if self.varies(ty) => {
                return Ok(self.object_type(*mutable).into());
            }
            Type::Ref { ty, .. } => {
                // Nothing can be done yet with what it leads to.
                self.layout(&Type::Value(ty.clone()))?;
                return Ok(context.ptr_type(AddressSpace::default()).into());
            }
            Type::Iterator { from, .. } if is_range(from) => return Ok(range(context).into()),
            Type::Iterator { from, is_owner, .. } => {
                // The collection, then the next position. A loop that only reads an array has its
                // address: the elements are not anywhere else.
                let from = Type::Value(from.clone());
                let whole = self.layout(&from)?;
                let whole = match self.inline(&from) {
                    Some(_) if !is_owner => context.ptr_type(AddressSpace::default()).into(),
                    _ => whole,
                };
                let parts = [whole, context.i64_type().into()];
                return Ok(context.struct_type(&parts, false).into());
            }
            // The call waits in registers.
            Type::Generator(_) => return Ok(context.bool_type().into()),
            // The address of the mutex.
            Type::Lock(content) => {
                self.layout(&Type::Value(content.clone()))?;
                return Ok(context.ptr_type(AddressSpace::default()).into());
            }
            // The code, then the memory of the function around the loop.
            Type::Body(item) => {
                self.layout(item)?;
                let pointer = context.ptr_type(AddressSpace::default()).into();
                return Ok(context.struct_type(&[pointer, pointer], false).into());
            }
            ty => ty,
        };
        if let Some(inner) = content(ty) {
            let inner = self.layout(&inner)?;
            if is_address(ty) && inner.is_pointer_type() {
                return Ok(inner);
            }
            let fields = [context.bool_type().into(), inner];
            return Ok(context.struct_type(&fields, false).into());
        }
        if let Some(content) = cell(ty).or(atomic(ty)) {
            return self.layout(&content);
        }
        if let Some(content) = mutex(ty) {
            let int = context.i32_type().into();
            let parts = [self.layout(&content)?, int, int];
            return Ok(context.struct_type(&parts, false).into());
        }
        if let (Some(result), Type::Value(whole)) = (task(ty), ty) {
            // The result can contain the same type.
            if self.handles.borrow_mut().insert(whole.to_string()) {
                if let Err(what) = self.result(&result, task_error(ty).as_ref()) {
                    self.handles.borrow_mut().remove(&whole.to_string());
                    return Err(what);
                }
            }
            return Ok(context.ptr_type(AddressSpace::default()).into());
        }
        if let Some((element, size)) = self.inline(ty) {
            return Ok(self.layout(&element)?.array_type(size).into());
        }
        if let (Some(element), Type::Value(whole)) = (element(ty), ty) {
            // The element can contain the same type.
            if self.handles.borrow_mut().insert(whole.to_string()) {
                if let Err(what) = self.layout(&element) {
                    self.handles.borrow_mut().remove(&whole.to_string());
                    return Err(what);
                }
            }
            return Ok(text(context).into());
        }
        if let (Some(object), Type::Value(whole)) = (behind(ty), ty) {
            // The object can contain the same type.
            if self.handles.borrow_mut().insert(whole.to_string()) {
                if let Err(what) = self.layout(&object) {
                    self.handles.borrow_mut().remove(&whole.to_string());
                    return Err(what);
                }
            }
            return Ok(match &object {
                Type::Value(ty) if self.varies(ty) => self.object_type(false).into(),
                _ => context.ptr_type(AddressSpace::default()).into(),
            });
        }
        if let Type::Value(Ty::Function {
            params,
            result,
            throws,
            ..
        }) = ty
        {
            // One of these types can contain a function of the same type.
            let name = ty.to_string();
            if self.handles.borrow_mut().insert(name.clone()) {
                for part in params.iter().chain([&**result, &**throws]) {
                    if let Err(what) = self.layout(&Type::Value(part.clone())) {
                        self.handles.borrow_mut().remove(&name);
                        return Err(what);
                    }
                }
            }
            return Ok(context.ptr_type(AddressSpace::default()).into());
        }
        if let Some(items) = items(ty) {
            return Ok(self.fields(&items)?.into());
        }
        if let Some(info) = self.info(ty) {
            return match info.varies {
                true => Ok(self.object_type(false).into()),
                false => self.object_layout(info),
            };
        }
        Ok(match ty {
            Type::Value(Ty::Prim(prim)) => match prim {
                Prim::Byte => context.i8_type().into(),
                Prim::Short => context.i16_type().into(),
                Prim::Int | Prim::Char => context.i32_type().into(),
                Prim::Long => context.i64_type().into(),
                Prim::Float => context.f32_type().into(),
                Prim::Double => context.f64_type().into(),
                Prim::Bool => context.bool_type().into(),
                Prim::String => text(context).into(),
                // They contain nothing.
                Prim::Unit | Prim::Nothing => context.struct_type(&[], false).into(),
            },
            Type::Value(ty) if is_range(ty) => range(context).into(),
            ty if is_file(ty) || is_pointer(ty) => context.ptr_type(AddressSpace::default()).into(),
            Type::Value(ty) => return Err(format!("the type '{ty}'")),
            ty => return Err(format!("the type '{ty}'")),
        })
    }

    /// The element and the size of an array whose elements are where its variable is. A larger one
    /// is a list with the right size: LLVM handles each element of a value alone, which takes too
    /// long if there are many, and the stack is small.
    pub(crate) fn inline(&self, ty: &Type) -> Option<(Type, u32)> {
        let (element, size) = array(ty)?;
        let element_size = self.data.get_abi_size(&self.layout(&element).ok()?);
        (element_size * u64::from(size) <= INLINE_BYTES).then_some((element, size))
    }

    /// What an object contains, if this type is its class.
    pub(crate) fn object_layout(&self, info: &TypeInfo) -> Result<BasicTypeEnum<'c>, String> {
        match &info.kind {
            TypeKind::Class(fields) => {
                let parts = fields.iter().enumerate();
                let parts = parts.map(|(index, (_, ty))| self.part_layout(info, 0, index, ty));
                let parts = parts.collect::<Result<Vec<_>, _>>()?;
                Ok(self.context.struct_type(&parts, false).into())
            }
            TypeKind::Enum(variants) => self.whole_enum(info, variants),
            TypeKind::Interface => Err(format!("the type '{}'", info.ty)),
        }
    }

    fn fields(&self, types: &[Type]) -> Result<StructType<'c>, String> {
        let all = types.iter().map(|ty| self.layout(ty));
        let all = all.collect::<Result<Vec<_>, _>>()?;
        Ok(self.context.struct_type(&all, false))
    }

    /// The types of the parts of an object, and whether each one has its own memory.
    pub(crate) fn parts<'a>(&self, info: &'a TypeInfo) -> Vec<(&'a Ty, bool)> {
        let one = |variant, index, ty| (ty, self.is_boxed(info, variant, index));
        match &info.kind {
            TypeKind::Class(fields) => {
                let fields = fields.iter().enumerate();
                fields.map(|(index, (_, ty))| one(0, index, ty)).collect()
            }
            TypeKind::Enum(variants) => {
                let variants = variants.iter().enumerate();
                let parts = variants.flat_map(|(number, (_, types))| {
                    let types = types.iter().enumerate();
                    types.map(move |(index, ty)| one(number, index, ty))
                });
                parts.collect()
            }
            TypeKind::Interface => Vec::new(),
        }
    }

    /// Whether a part of an object has its own memory: see `boxes.rs`. `variant` is 0 for a class.
    pub(crate) fn is_boxed(&self, info: &TypeInfo, variant: usize, index: usize) -> bool {
        self.names.boxes.contains(&(&info.ty, variant, index))
    }

    fn part_layout(
        &self,
        info: &TypeInfo,
        variant: usize,
        index: usize,
        ty: &Ty,
    ) -> Result<BasicTypeEnum<'c>, String> {
        let ty = Type::Value(ty.clone());
        if !self.is_boxed(info, variant, index) {
            return self.layout(&ty);
        }
        // It contains the same type.
        let name = format!("{ty}#box");
        if self.handles.borrow_mut().insert(name.clone()) {
            if let Err(what) = self.layout(&ty) {
                self.handles.borrow_mut().remove(&name);
                return Err(what);
            }
        }
        Ok(self.context.ptr_type(AddressSpace::default()).into())
    }

    /// One variant of an enum: its number, then its values.
    pub(crate) fn variant(
        &self,
        info: &TypeInfo,
        number: usize,
        types: &[Ty],
    ) -> Result<StructType<'c>, String> {
        let mut parts = vec![self.context.i32_type().into()];
        for (index, ty) in types.iter().enumerate() {
            parts.push(self.part_layout(info, number, index, ty)?);
        }
        Ok(self.context.struct_type(&parts, false))
    }

    /// The memory that any variant can use. All of them start with their number.
    fn whole_enum(
        &self,
        info: &TypeInfo,
        variants: &[(String, Vec<Ty>)],
    ) -> Result<BasicTypeEnum<'c>, String> {
        let int = self.context.i32_type();
        let mut size = self.data.get_abi_size(&int);
        let mut align = self.data.get_abi_alignment(&int);
        for (number, (_, types)) in variants.iter().enumerate() {
            let variant = self.variant(info, number, types)?;
            size = size.max(self.data.get_abi_size(&variant));
            align = align.max(self.data.get_abi_alignment(&variant));
        }
        let bits = align * 8;
        let part = self
            .context
            .custom_width_int_type(bits.try_into().map_err(|_| "a type")?);
        let part = part.map_err(str::to_owned)?;
        let count = size.div_ceil(u64::from(align));
        let count = u32::try_from(count).map_err(|_| "a type that is too large")?;
        Ok(part.array_type(count).into())
    }

    /// What a function gives: its result, and whether it failed with which error.
    pub(crate) fn result(
        &self,
        result: &Type,
        error: Option<&Ty>,
    ) -> Result<BasicTypeEnum<'c>, String> {
        let layout = self.layout(result)?;
        let Some(error) = error else {
            return Ok(layout);
        };
        let failed = self.context.bool_type().into();
        let fields = [failed, layout, self.layout(&Type::Value(error.clone()))?];
        Ok(self.context.struct_type(&fields, false).into())
    }
}

/// A `String` or a collection: see `runtime.c`.
pub(crate) fn text(context: &Context) -> StructType<'_> {
    let long = context.i64_type().into();
    let data = context.ptr_type(AddressSpace::default()).into();
    context.struct_type(&[data, long, long], false)
}

/// The first number, and the one after the last. A loop moves the first one.
fn range(context: &Context) -> StructType<'_> {
    let int = context.i32_type().into();
    context.struct_type(&[int, int], false)
}

pub(crate) fn is_range(ty: &Ty) -> bool {
    matches!(ty, Ty::Named { name, decl: Target::Std { .. }, .. } if name == "Range")
}

/// What an optional type contains.
pub(crate) fn content(ty: &Type) -> Option<Type> {
    match ty {
        Type::Option(inner) => Some((**inner).clone()),
        Type::Value(Ty::Option(inner)) => Some(Type::Value((**inner).clone())),
        _ => None,
    }
}

/// Whether an optional value contains something that has an address, which is never zero. If its
/// layout is only this address, zero is `None`.
pub(crate) fn is_address(option: &Type) -> bool {
    let is_handle = |ty: &Ty| matches!(ty, Ty::Shared(_) | Ty::Weak(_) | Ty::Function { .. });
    content(option).is_some_and(|inner| match &inner {
        Type::Ref { .. } => true,
        Type::Value(ty) => {
            is_handle(ty) || is_file(&inner) || is_pointer(&inner) || task(&inner).is_some()
        }
        _ => false,
    })
}

/// The object behind a `shared` or `weak` handle.
pub(crate) fn behind(ty: &Type) -> Option<Type> {
    match ty {
        Type::Value(Ty::Shared(inner) | Ty::Weak(inner)) => Some(Type::Value((**inner).clone())),
        _ => None,
    }
}

/// What an array contains, and its size.
pub(crate) fn array(ty: &Type) -> Option<(Type, u32)> {
    let Type::Value(Ty::Named { args, .. }) = ty else {
        return None;
    };
    match (collection(ty), &args[..]) {
        (Some(Collection::Array), [element, Ty::Size(size)]) => {
            let size = u32::try_from(*size).expect("the size was checked");
            Some((Type::Value(element.clone()), size))
        }
        _ => None,
    }
}

/// The types that keep their elements side by side.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Collection {
    List,
    Queue,
    Set,
    Map,
    Array,
}

pub(crate) fn collection(ty: &Type) -> Option<Collection> {
    let Type::Value(Ty::Named {
        name,
        decl: Target::Std { .. },
        ..
    }) = ty
    else {
        return None;
    };
    match name.as_str() {
        "List" => Some(Collection::List),
        "Queue" => Some(Collection::Queue),
        "Set" => Some(Collection::Set),
        "Map" => Some(Collection::Map),
        "Array" => Some(Collection::Array),
        _ => None,
    }
}

/// What a collection contains: keys with their values for a `Map`.
pub(crate) fn element(ty: &Type) -> Option<Type> {
    let kind = collection(ty)?;
    let Type::Value(Ty::Named { args, .. }) = ty else {
        return None;
    };
    match kind {
        Collection::Map => Some(Type::Value(Ty::Tuple(args.clone()))),
        _ => args.first().cloned().map(Type::Value),
    }
}

/// What a `Cell` contains.
pub(crate) fn cell(ty: &Type) -> Option<Type> {
    match ty {
        Type::Value(Ty::Named {
            name,
            decl: Target::Std { .. },
            args,
        }) if name == "Cell" => args.first().cloned().map(Type::Value),
        _ => None,
    }
}

/// A `File` is the address of what `runtime.c` knows about it.
pub(crate) fn is_file(ty: &Type) -> bool {
    matches!(ty, Type::Value(Ty::Named { name, decl: Target::Std { .. }, .. }) if name == "File")
}

/// An address that C gave.
pub(crate) fn is_pointer(ty: &Type) -> bool {
    matches!(ty, Type::Value(ty) if ty.is_std(&["Pointer"]))
}

/// The parts of a tuple.
pub(crate) fn items(ty: &Type) -> Option<Vec<Type>> {
    match ty {
        Type::Tuple(items) => Some(items.clone()),
        Type::Value(Ty::Tuple(items)) => Some(items.iter().cloned().map(Type::Value).collect()),
        _ => None,
    }
}
