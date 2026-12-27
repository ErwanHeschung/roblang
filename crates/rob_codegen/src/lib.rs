//! Turns the MIR of a program into an executable: LLVM writes the machine code, and the C compiler
//! of the system links it.

mod built;
mod cache;
mod debug;
mod file;
mod function;
mod generator;
mod lambda;
mod layout;
mod link;
mod list;
mod objects;
mod parts;
mod plain;
mod server;
mod system;
mod text;
mod thread;
mod unicode;
mod value;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error as StdError;
use std::fmt;
use std::path::Path;

use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::passes::PassBuilderOptions;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine, TargetTriple,
};
use inkwell::values::BasicValueEnum;
use inkwell::OptimizationLevel;
use rob_mir::{Function, Program, Type, TypeKind};
use rob_span::Files;
use rob_types::{Prim, Ty};

use debug::Debug;
use function::done;
use layout::Unit;

/// Why there is no executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The program has no `main` function that can start it.
    Main(String),
    /// What the compiler cannot translate yet, with the function that contains it.
    Unsupported(Vec<(String, String)>),
    /// LLVM, the linker or the disk refused something.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Main(message) | Error::Failed(message) => f.write_str(message),
            Error::Unsupported(items) => {
                let items = items
                    .iter()
                    .map(|(function, what)| format!("cannot compile {what} yet, in '{function}'"));
                f.write_str(&items.collect::<Vec<_>>().join("\n"))
            }
        }
    }
}

impl StdError for Error {}

fn failed(error: impl fmt::Display) -> Error {
    Error::Failed(error.to_string())
}

/// What the executable is for.
#[derive(Debug, Clone, Copy)]
pub enum Mode<'a> {
    /// To find errors: it stops at a calculation that does not fit, and a debugger can follow the
    /// source.
    Debug { files: &'a Files, source: &'a str },
    /// To run fast: a calculation that does not fit wraps.
    Release,
}

/// Writes the executable of a program.
///
/// Each of `tests` is the name of a function. With them, the program does not run `main`: it runs the
/// test whose position it receives.
pub fn build(
    program: &Program,
    mode: Mode,
    tests: Option<&[&str]>,
    executable: &Path,
) -> Result<(), Error> {
    let context = Context::create();
    let is_release = matches!(mode, Mode::Release);
    let machine = machine(is_release)?;
    let module = module(&context, program, mode, tests, &machine)?;
    if is_release {
        let options = PassBuilderOptions::create();
        // The second time, more numbers are known, such as the sizes of the lists that `List.of`
        // makes: more loops can be written without their tests.
        module
            .run_passes("default<O3>,default<O3>", &machine, options)
            .map_err(failed)?;
    }
    let object = machine
        .write_to_memory_buffer(&module, FileType::Object)
        .map_err(failed)?;
    let mut functions = unicode::FUNCTIONS.iter();
    let more = functions.any(|name| module.get_function(name).is_some());
    let more = more.then(unicode::source);
    let mut parts = Vec::new();
    if thread::has_threads(program) {
        parts.push(link::Part::Threads);
    }
    let has = |name: &str| module.get_function(name).is_some();
    if has("rob_http_get") {
        parts.push(link::Part::Http);
    }
    if server::has_server(program) {
        parts.push(link::Part::Server);
    }
    let of_requests = ["parts", "param", "header"];
    if of_requests
        .iter()
        .any(|name| has(&format!("rob_request_{name}")))
    {
        parts.push(link::Part::Request);
    }
    let object = object.as_slice();
    link::link(object, more.as_deref(), &parts, executable)
}

/// For the computer that runs the compiler.
fn machine(is_release: bool) -> Result<TargetMachine, Error> {
    Target::initialize_native(&InitializationConfig::default()).map_err(failed)?;
    // Otherwise, it would be the system where LLVM was compiled, not the one that runs it.
    let triple = match cfg!(target_os = "linux") {
        true => TargetTriple::create(&format!("{}-unknown-linux-gnu", std::env::consts::ARCH)),
        false => TargetMachine::get_default_triple(),
    };
    let target = Target::from_triple(&triple).map_err(failed)?;
    let level = match is_release {
        true => OptimizationLevel::Aggressive,
        false => OptimizationLevel::None,
    };
    // `PIC`, because the systems load executables at an address that changes.
    let machine =
        target.create_target_machine(&triple, "", "", level, RelocMode::PIC, CodeModel::Default);
    machine.ok_or_else(|| failed("LLVM does not know this computer"))
}

fn module<'c>(
    context: &'c Context,
    program: &Program,
    mode: Mode,
    tests: Option<&[&str]>,
    machine: &TargetMachine,
) -> Result<Module<'c>, Error> {
    if tests.is_none() {
        check_main(program)?;
    }
    let module = context.create_module("rob");
    let data = machine.get_target_data();
    module.set_triple(&machine.get_triple());
    module.set_data_layout(&data.get_data_layout());
    let debug = match mode {
        Mode::Debug { files, source } => Some(Debug::new(&module, files, source)),
        Mode::Release => None,
    };
    let mut unit = Unit {
        context,
        module,
        data,
        debug,
        is_release: matches!(mode, Mode::Release),
        types: program.types.iter().map(|info| (&info.ty, info)).collect(),
        globals: HashMap::new(),
        functions: HashMap::new(),
        helpers: RefCell::new(HashMap::new()),
        handles: RefCell::new(HashSet::new()),
        virtuals: program.virtuals.iter().map(|m| (&m.name[..], m)).collect(),
        places: objects::places(program),
        objects: program.objects.iter().map(|o| (&o.ty, o)).collect(),
        used_actions: RefCell::new(Vec::new()),
        tests: RefCell::new(BTreeMap::new()),
        lambdas: lambda::kept(program),
        has_threads: thread::has_threads(program),
        has_server: server::has_server(program),
    };
    let mut unsupported = Vec::new();
    for info in program.types.iter().filter(|info| info.varies) {
        if info.kind != TypeKind::Interface {
            let what = unit.object_layout(info).err().into_iter();
            unsupported.extend(what.map(|what| (info.ty.to_string(), what)));
        }
    }
    if !unsupported.is_empty() {
        return Err(Error::Unsupported(unsupported));
    }
    for global in &program.globals {
        let ty = Type::Value(global.ty.clone());
        match unit.layout(&ty) {
            Ok(layout) => {
                let place = unit.module.add_global(layout, None, &global.name);
                place.set_linkage(Linkage::Internal);
                place.set_initializer(&layout.const_zero());
                let place = place.as_pointer_value();
                unit.globals.insert(&global.name, (place, ty));
            }
            Err(what) => unsupported.push((global.name.clone(), what)),
        }
    }
    let mut add = |function: &Function, missing: Vec<String>| {
        let missing = missing.into_iter();
        unsupported.extend(missing.map(|what| (function.name.clone(), what)));
    };
    for function in &program.functions {
        match function::declare(&unit, function) {
            Ok(value) => {
                unit.functions.insert(&function.name, (value, function));
            }
            Err(missing) => add(function, missing),
        }
    }
    for function in &program.functions {
        if unit.functions.contains_key(&function.name[..]) {
            if let Err(missing) = function::translate(&unit, function) {
                add(function, missing);
            }
        }
    }
    if unsupported.is_empty() {
        unsupported = unit.fill_tables();
    }
    if !unsupported.is_empty() {
        return Err(Error::Unsupported(unsupported));
    }
    start(&unit, program, tests);
    if let Some(debug) = &unit.debug {
        debug.finish();
    }
    unit.module.verify().map_err(|error| {
        let error = error.to_string();
        failed(format!(
            "bug of the compiler: LLVM refuses its code: {error}"
        ))
    })?;
    Ok(unit.module)
}

/// Whether `main` can start the program.
fn check_main(program: &Program) -> Result<(), Error> {
    let refuse = |message: &str| Err(Error::Main(message.to_owned()));
    let Some(main) = program.functions.iter().find(|f| f.name == "main") else {
        return refuse("the program does not start: it has no 'main' function");
    };
    if main.params > 0 {
        return refuse("'main' cannot have parameters");
    }
    if main.throws.is_some() {
        return refuse("'main' cannot throw: nothing would catch the error");
    }
    match main.locals[0].ty {
        Type::Value(Ty::Prim(Prim::Unit | Prim::Int)) => Ok(()),
        _ => refuse("'main' must return 'Unit' or 'Int'"),
    }
}

/// Writes the `main` function that the system calls. It gives their value to the constants, then
/// returns the exit code.
fn start(unit: &Unit, program: &Program, tests: Option<&[&str]>) {
    let int = unit.context.i32_type();
    let pointer = unit.context.ptr_type(inkwell::AddressSpace::default());
    let main = int.fn_type(&[int.into(), pointer.into()], false);
    let main = unit
        .module
        .add_function("main", main, Some(Linkage::External));
    let builder = unit.context.create_builder();
    builder.position_at_end(unit.context.append_basic_block(main, "start"));
    let call = |name: &str| {
        let (function, _) = unit.functions[name];
        let call = done(builder.build_call(function, &[], ""));
        call.try_as_basic_value().basic()
    };
    // A test has another argument, which is not for the program.
    if tests.is_none() && unit.module.get_function("rob_arguments").is_some() {
        let ty = unit.context.void_type();
        let ty = ty.fn_type(&[int.into(), pointer.into()], false);
        let keep = unit.module.add_function("rob_keep_arguments", ty, None);
        let args: Vec<_> = main.get_param_iter().map(Into::into).collect();
        done(builder.build_call(keep, &args, ""));
    }
    for global in &program.globals {
        let value = call(&format!("value of {}", global.name));
        let (place, _) = unit.globals[&global.name[..]];
        done(builder.build_store(place, value.expect("every function gives a value")));
    }
    if let Some(tests) = tests {
        let number = int.fn_type(&[int.into(), pointer.into()], false);
        let number = unit.module.add_function("rob_test_number", number, None);
        let args: Vec<_> = main.get_param_iter().map(Into::into).collect();
        let number = done(builder.build_call(number, &args, ""));
        let number = number.try_as_basic_value().basic();
        let number = number.expect("it gives a number").into_int_value();
        let end = unit.context.append_basic_block(main, "end");
        let mut cases = Vec::new();
        for (index, _) in tests.iter().enumerate() {
            let block = unit.context.append_basic_block(main, "test");
            cases.push((int.const_int(index as u64, false), block));
        }
        done(builder.build_switch(number, end, &cases));
        for (name, (_, block)) in tests.iter().zip(&cases) {
            builder.position_at_end(*block);
            let (function, _) = unit.functions[name];
            done(builder.build_call(function, &[], ""));
            done(builder.build_unconditional_branch(end));
        }
        builder.position_at_end(end);
        done(builder.build_return(Some(&int.const_zero())));
        return;
    }
    let code = match call("main") {
        Some(BasicValueEnum::IntValue(code)) => code,
        _ => int.const_zero(),
    };
    done(builder.build_return(Some(&code)));
}
