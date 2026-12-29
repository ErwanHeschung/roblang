//! Turns the MIR of a program into an executable: LLVM writes the machine code, and the C compiler
//! of the system links it.

mod boxes;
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
mod native;
mod objects;
mod parallel;
mod parts;
mod plain;
mod server;
mod split;
mod system;
mod text;
mod thread;
mod unicode;
mod value;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::error::Error as StdError;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::thread::{available_parallelism, scope};

use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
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

pub use cache::root as cache_folder;
use cache::Kept;
use debug::{Debug, Source};
use function::done;
use layout::{Names, Unit};
use objects::Action;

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
///
/// `libraries` are those of C that its `native` functions need, such as `sqlite3`.
pub fn build(
    program: &Program,
    mode: Mode,
    tests: Option<&[&str]>,
    libraries: &[String],
    executable: &Path,
) -> Result<(), Error> {
    if tests.is_none() {
        check_main(program)?;
    }
    let names = Names::new(program);
    let build = |can_reuse| {
        let code = match mode {
            Mode::Debug { files, source } => {
                let source = Source::new(files, source);
                let kept = Kept::new(files.name(0), tests.is_some(), can_reuse);
                parts(program, &names, &source, tests, &kept)?
            }
            Mode::Release => whole(program, &names, tests)?,
        };
        let has = |name: &str| code.used.contains(name);
        let more = unicode::FUNCTIONS.iter().any(|name| has(name));
        let more = more.then(unicode::source);
        let mut parts = Vec::new();
        if names.has_threads {
            parts.push(link::Part::Threads);
        }
        if has("rob_http_get") {
            parts.push(link::Part::Http);
        }
        if names.has_server {
            parts.push(link::Part::Server);
        }
        let of_requests = ["parts", "param", "header"];
        let mut of_requests = of_requests.iter();
        if of_requests.any(|name| has(&format!("rob_request_{name}"))) {
            parts.push(link::Part::Request);
        }
        let objects = &code.objects;
        link::link(
            objects,
            more.as_deref(),
            &parts,
            libraries,
            executable,
            matches!(mode, Mode::Debug { .. }),
            can_reuse,
        )
    };
    match build(true) {
        // Something else could have damaged what was kept.
        Err(Error::Failed(_)) => build(false),
        result => result,
    }
}

/// The LLVM code of a program before LLVM improves it, in one part. The tests of the compiler written
/// in Rob read it. The program can have no `main`.
pub fn code(program: &Program, mode: Mode) -> Result<String, Error> {
    let names = Names::new(program);
    let context = Context::create();
    let (source, is_release) = match mode {
        Mode::Debug { files, source } => (Some(Source::new(files, source)), false),
        Mode::Release => (None, true),
    };
    let machine = machine(is_release)?;
    let mut unit = unit(&context, &names, source.as_ref(), &machine);
    unit.is_part = false;
    let mut problems = check_types(&unit, program);
    if problems.is_empty() {
        problems = write(&unit, &program.functions.iter().collect::<Vec<_>>());
    }
    if problems.is_empty() {
        problems = unit.fill_tables();
    }
    if !problems.is_empty() {
        return Err(Error::Unsupported(problems));
    }
    if check_main(program).is_ok() {
        start(&unit, program, None, &used(&unit.module));
    }
    verify(&unit)?;
    Ok(unit.module.print_to_string().to_string())
}

/// The same code for this computer, as LLVM writes it. Fails if LLVM refuses it.
pub fn read_code(code: &str) -> Result<String, Error> {
    let context = Context::create();
    let data = machine(false)?.get_target_data().get_data_layout();
    let layout = data.as_str().to_string_lossy();
    let code = format!("target datalayout = \"{layout}\"\n{code}");
    let code = MemoryBuffer::create_from_memory_range_copy(code.as_bytes(), "rob");
    let module = context.create_module_from_ir(code).map_err(failed)?;
    module.verify().map_err(failed)?;
    Ok(module.print_to_string().to_string())
}

/// The machine code of a program.
struct Code {
    objects: Vec<Vec<u8>>,
    /// The functions of the runtime that it calls.
    used: HashSet<String>,
}

/// The names that a module does not contain.
fn used(module: &Module) -> HashSet<String> {
    let functions = module.get_functions();
    let functions = functions.filter(|function| function.count_basic_blocks() == 0);
    let names = functions.map(|function| function.get_name().to_string_lossy().into_owned());
    names.collect()
}

/// A single module: LLVM makes a faster program if it sees all of it.
fn whole(program: &Program, names: &Names, tests: Option<&[&str]>) -> Result<Code, Error> {
    let context = Context::create();
    let machine = machine(true)?;
    let unit = unit(&context, names, None, &machine);
    let mut problems = check_types(&unit, program);
    if problems.is_empty() {
        // In the order of the program.
        for function in &program.functions {
            unit.function(&function.name);
        }
        problems = write(&unit, &program.functions.iter().collect::<Vec<_>>());
    }
    if problems.is_empty() {
        problems = unit.fill_tables();
    }
    if !problems.is_empty() {
        return Err(Error::Unsupported(problems));
    }
    let used_before = used(&unit.module);
    start(&unit, program, tests, &used_before);
    verify(&unit)?;
    let options = PassBuilderOptions::create();
    // The second time, more numbers are known, such as the sizes of the lists that `List.of`
    // makes: more loops can be written without their tests.
    unit.module
        .run_passes("default<O3>,default<O3>", &machine, options)
        .map_err(failed)?;
    let object = object(&unit.module, &machine)?;
    Ok(Code {
        objects: vec![object],
        used: used(&unit.module),
    })
}

/// What a part of the program needs from the others.
#[derive(Default)]
struct Needs {
    actions: Vec<(Action, Ty)>,
    used: HashSet<String>,
    /// What cannot be compiled, with the name of the function.
    problems: Vec<(String, String)>,
}

/// Several modules, each one in its thread. The last one has what depends on all the others.
fn parts(
    program: &Program,
    names: &Names,
    source: &Source,
    tests: Option<&[&str]>,
    kept: &Kept,
) -> Result<Code, Error> {
    // LLVM is prepared once, before the threads.
    let machine = machine(false)?;
    let parts = split::split(program, source.files);
    let next = AtomicUsize::new(0);
    let objects = Mutex::new(Vec::new());
    let (send, receive) = mpsc::channel();
    let work = |send: Sender<Needs>| -> Result<(), Error> {
        let machine = self::machine(false)?;
        while let Some(part) = parts.get(next.fetch_add(1, Ordering::Relaxed)) {
            let context = Context::create();
            let unit = unit(&context, names, Some(source), &machine);
            let problems = write(&unit, part);
            unit.write_tests();
            let is_right = problems.is_empty();
            let needs = Needs {
                actions: unit.used_actions.borrow().clone(),
                used: used(&unit.module),
                problems,
            };
            // Nobody waits for it after an error.
            let _ = send.send(needs);
            if is_right {
                verify(&unit)?;
                let object = kept.object(&unit.module, || object(&unit.module, &machine))?;
                objects.lock().map_err(failed)?.push(object);
            }
        }
        Ok(())
    };
    let count = available_parallelism().map_or(1, usize::from);
    let used = scope(|scope| {
        let threads = (0..count.min(parts.len())).map(|_| {
            let (work, send) = (&work, send.clone());
            scope.spawn(move || work(send))
        });
        let threads: Vec<_> = threads.collect();
        drop(send);
        let context = Context::create();
        let unit = unit(&context, names, Some(source), &machine);
        let problems = check_types(&unit, program);
        if !problems.is_empty() {
            return Err(Error::Unsupported(problems));
        }
        let mut all = Needs::default();
        for needs in receive {
            all.used.extend(needs.used);
            all.problems.extend(needs.problems);
            all.actions.extend(needs.actions);
        }
        if !all.problems.is_empty() {
            let order = program.functions.iter().map(|function| &function.name);
            let order: HashMap<_, _> = order.zip(0..).collect();
            all.problems.sort_by_key(|(name, _)| order[name]);
            return Err(Error::Unsupported(all.problems));
        }
        unit.used_actions.replace(all.actions);
        let problems = unit.fill_tables();
        if !problems.is_empty() {
            return Err(Error::Unsupported(problems));
        }
        start(&unit, program, tests, &all.used);
        verify(&unit)?;
        let object = kept.object(&unit.module, || object(&unit.module, &machine))?;
        objects.lock().map_err(failed)?.push(object);
        for thread in threads {
            thread
                .join()
                .map_err(|_| failed("bug of the compiler: a thread stopped"))??;
        }
        all.used.extend(self::used(&unit.module));
        Ok(all.used)
    })?;
    kept.clean();
    let objects = objects.into_inner().map_err(failed)?;
    Ok(Code { objects, used })
}

fn object(module: &Module, machine: &TargetMachine) -> Result<Vec<u8>, Error> {
    let object = machine.write_to_memory_buffer(module, FileType::Object);
    Ok(object.map_err(failed)?.as_slice().to_vec())
}

/// For the computer that runs the compiler.
fn machine(is_release: bool) -> Result<TargetMachine, Error> {
    Target::initialize_native(&InitializationConfig::default()).map_err(failed)?;
    // Otherwise, it would be the system where LLVM was compiled, not the one that runs it.
    let processor = std::env::consts::ARCH;
    let triple = match std::env::consts::OS {
        "linux" => TargetTriple::create(&format!("{processor}-unknown-linux-gnu")),
        // For the linker of MinGW, even if `rob` itself comes from the one of Microsoft.
        "windows" => TargetTriple::create(&format!("{processor}-w64-windows-gnu")),
        _ => TargetMachine::get_default_triple(),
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

/// An empty module. With a source, it is for a debugger, and it is a part of the program.
fn unit<'c, 'p>(
    context: &'c Context,
    names: &'p Names<'p>,
    source: Option<&Source>,
    machine: &TargetMachine,
) -> Unit<'c, 'p> {
    let module = context.create_module("rob");
    let data = machine.get_target_data();
    module.set_triple(&machine.get_triple());
    module.set_data_layout(&data.get_data_layout());
    Unit {
        context,
        data,
        debug: source.map(|source| Debug::new(&module, source)),
        module,
        is_release: source.is_none(),
        is_part: source.is_some(),
        names,
        globals: RefCell::default(),
        functions: RefCell::default(),
        helpers: RefCell::default(),
        handles: RefCell::default(),
        used_actions: RefCell::default(),
        tests: RefCell::default(),
    }
}

/// Adds the constants, and gives what cannot be compiled among them and the types.
fn check_types(unit: &Unit, program: &Program) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    for info in program.types.iter().filter(|info| info.varies) {
        if info.kind != TypeKind::Interface {
            let what = unit.object_layout(info).err().into_iter();
            problems.extend(what.map(|what| (info.ty.to_string(), what)));
        }
    }
    if !problems.is_empty() {
        return problems;
    }
    for global in &program.globals {
        match unit.global(&global.name) {
            Ok((place, ty)) => {
                let layout = unit.layout(&ty).expect("it was just used");
                place.set_initializer(&layout.const_zero());
            }
            Err(what) => problems.push((global.name.clone(), what)),
        }
    }
    problems
}

/// Writes the code of these functions, and gives what cannot be compiled in each one.
fn write<'p>(unit: &'p Unit<'_, 'p>, functions: &[&'p Function]) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    for function in functions {
        let missing = function::translate(unit, function).err();
        let missing = missing.into_iter().flatten();
        let name = &function.name;
        problems.extend(missing.map(|what| (name.clone(), what)));
    }
    problems
}

/// The last step before the machine code.
fn verify(unit: &Unit) -> Result<(), Error> {
    if let Some(debug) = &unit.debug {
        debug.finish();
    }
    unit.module.verify().map_err(|error| {
        let error = error.to_string();
        failed(format!(
            "bug of the compiler: LLVM refuses its code: {error}"
        ))
    })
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
fn start(unit: &Unit, program: &Program, tests: Option<&[&str]>, used: &HashSet<String>) {
    let int = unit.context.i32_type();
    let pointer = unit.context.ptr_type(inkwell::AddressSpace::default());
    let main = int.fn_type(&[int.into(), pointer.into()], false);
    let main = unit
        .module
        .add_function("main", main, Some(Linkage::External));
    let builder = unit.context.create_builder();
    builder.position_at_end(unit.context.append_basic_block(main, "start"));
    let call = |name: &str| {
        let (function, _) = unit.function(name).expect("it was compiled");
        let call = done(builder.build_call(function, &[], ""));
        call.try_as_basic_value().basic()
    };
    // A test has another argument, which is not for the program.
    if tests.is_none() && used.contains("rob_arguments") {
        let ty = unit.context.void_type();
        let ty = ty.fn_type(&[int.into(), pointer.into()], false);
        let keep = unit.module.add_function("rob_keep_arguments", ty, None);
        let args: Vec<_> = main.get_param_iter().map(Into::into).collect();
        done(builder.build_call(keep, &args, ""));
    }
    for global in &program.globals {
        let value = call(&format!("value of {}", global.name));
        let (place, _) = unit.global(&global.name).expect("it was compiled");
        done(builder.build_store(
            place.as_pointer_value(),
            value.expect("every function gives a value"),
        ));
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
            let (function, _) = unit.function(name).expect("it was compiled");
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
