//! Turns the MIR of a program into an executable: LLVM writes the machine code, and the C compiler
//! of the system links it.

mod built;
mod function;
mod layout;
mod link;
mod value;

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::path::Path;

use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use inkwell::values::{BasicValueEnum, FunctionValue};
use inkwell::OptimizationLevel;
use rob_mir::{Function, Program, Type};
use rob_types::{Prim, Ty};

use function::done;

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

/// Writes the executable of a program.
pub fn build(program: &Program, executable: &Path) -> Result<(), Error> {
    let context = Context::create();
    let machine = machine()?;
    let module = module(&context, program)?;
    module.set_triple(&machine.get_triple());
    module.set_data_layout(&machine.get_target_data().get_data_layout());
    let object = machine
        .write_to_memory_buffer(&module, FileType::Object)
        .map_err(failed)?;
    link::link(object.as_slice(), executable)
}

/// For the computer that runs the compiler.
fn machine() -> Result<TargetMachine, Error> {
    Target::initialize_native(&InitializationConfig::default()).map_err(failed)?;
    let triple = TargetMachine::get_default_triple();
    let target = Target::from_triple(&triple).map_err(failed)?;
    let level = OptimizationLevel::None;
    // `PIC`, because the systems load executables at an address that changes.
    let machine =
        target.create_target_machine(&triple, "", "", level, RelocMode::PIC, CodeModel::Default);
    machine.ok_or_else(|| failed("LLVM does not know this computer"))
}

fn module<'c>(context: &'c Context, program: &Program) -> Result<Module<'c>, Error> {
    check_main(program)?;
    let module = context.create_module("rob");
    let mut unsupported = Vec::new();
    for global in &program.globals {
        unsupported.push((
            global.name.clone(),
            "a constant or a static field".to_owned(),
        ));
    }
    let mut functions = HashMap::new();
    let mut add = |function: &Function, missing: Vec<String>| {
        unsupported.extend(
            missing
                .into_iter()
                .map(|what| (function.name.clone(), what)),
        );
    };
    for function in &program.functions {
        match function::declare(context, &module, function) {
            Ok(value) => {
                functions.insert(&function.name[..], (value, function));
            }
            Err(missing) => add(function, missing),
        }
    }
    let known = program.functions.iter();
    for function in known.filter(|function| functions.contains_key(&function.name[..])) {
        if let Err(missing) = function::translate(context, &module, &functions, function) {
            add(function, missing);
        }
    }
    if !unsupported.is_empty() {
        return Err(Error::Unsupported(unsupported));
    }
    start(context, &module, functions["main"].0);
    module.verify().map_err(|error| {
        let error = error.to_string();
        failed(format!(
            "bug of the compiler: LLVM refuses its code: {error}"
        ))
    })?;
    Ok(module)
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

/// Writes the `main` function that the system calls. It returns the exit code.
fn start<'c>(context: &'c Context, module: &Module<'c>, main: FunctionValue<'c>) {
    let int = context.i32_type();
    let function = module.add_function("main", int.fn_type(&[], false), Some(Linkage::External));
    let builder = context.create_builder();
    builder.position_at_end(context.append_basic_block(function, "start"));
    let code = done(builder.build_call(main, &[], "code"));
    let code = match code.try_as_basic_value().basic() {
        Some(BasicValueEnum::IntValue(code)) => code,
        _ => int.const_zero(),
    };
    done(builder.build_return(Some(&code)));
}
