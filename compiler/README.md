# The compiler in Rob

The compiler of Rob is written in Rust, in [`crates/`](../crates). This project writes it again in Rob,
part by part, to find what the language lacks.

| Part | In Rust | In Rob |
|---|---|---|
| Lexer: from the text to the tokens | `crates/rob_lexer` | `src/lexer` |
| Parser: from the tokens to the tree | `crates/rob_parser` | `src/parser`, and `src/ast` for the tree |
| Names: from each name to its declaration | `crates/rob_resolve` | `src/resolve` |
| Types: what each declaration and each value is | `crates/rob_types` | `src/types` |
| Ownership: who can give or change each value, and where each value is destroyed | `crates/rob_ownership` | `src/ownership` |
| Simple code (MIR): each function as short steps, with its calls and the ends of its values | `crates/rob_mir` | `src/mir` |
| Machine code: each function in the language of LLVM, which makes the program | `crates/rob_codegen` | `src/llvm` |
| Program: LLVM makes the machine code, and the C compiler of the system links it | `crates/rob_codegen` | `src/build`, in part |

They also give their errors, with the help and the fixes that `rob check --fix` applies. What an error
contains is in `src/diagnostic` (`crates/rob_diagnostics` in Rust), and the text of the files of a program
is in `src/source` (`crates/rob_span`).

The names and the types do not have everything yet: the packages of other projects, the completion of an editor, and the
replacement of each `type A = ...;` by its type in the tree are only in Rust.

The ownership part has all its rules (`E0312`, `E0401` to `E0415`), and finds where each value is destroyed.

The simple code is complete: the functions with all they contain, the methods that each object runs when its class
is only known at run time, what each type contains, and the order in which the constants get their value.
`compiler mir` writes it, and says which functions it cannot translate because the program has errors.

The machine code is complete: the numbers, the texts, the tuples and the
optional values, the classes, the enums, the errors, the collections and the lambdas, the `shared` objects,
the open classes and the interfaces, the functions that yield, the threads, the locks and the parallel loops,
the functions of C, the files and the server, with their operators and their methods, the loops, the calls,
the constants, and the end of each value. `compiler llvm` writes it as LLVM reads it, to find errors and then
to run fast. In Rust, the code goes to LLVM without this text. The test gives the text to LLVM, and compares
what LLVM understands from both.

`compiler build` makes a program of it, to find errors or to run fast. It does not keep what it compiled for the
next time, and does not make the program of the tests: only Rust does. `crates/rob_cli/tests/made.rs` makes the
programs of the other tests with it, and compares what they write.

It calls the functions that LLVM has for C, so building this project needs the library `LLVM-18`. If the
linker does not find it, `LIBRARY_PATH` says where it is:
`LIBRARY_PATH=/usr/lib/llvm-18/lib rob build`.

`crates/rob_cli/tests/compiler.rs` gives the same files to both, right and wrong ones, and compares all
their results. `rob` still uses the version in Rust.

```sh
cd compiler
rob test
rob run -- tokens src/main.rob    # writes the tokens of a file
rob run -- tree src/main.rob      # writes its tree
rob run -- names ../std/*.rob -- src/lexer/*.rob src/source/*.rob    # what each name refers to
rob run -- types ../std/*.rob -- src/lexer/*.rob src/source/*.rob    # the type of each value, and the errors
rob run -- mir ../std/*.rob -- src/lexer/*.rob src/source/*.rob      # the functions as simple code
rob run -- llvm ../std/*.rob -- src/source/*.rob    # the code for LLVM
rob run -- build release hello ../crates/rob_codegen/runtime ../std/*.rob -- ../examples/01_hello_world.rob    # the program
```
