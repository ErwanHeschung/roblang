<div align="center">

<img src="docs/assets/logo.svg" alt="Rob logo" width="150" height="150" />

# Rob

**The readability of Java with the performance profile of Rust.**

[![License: MIT or Apache 2.0](https://img.shields.io/badge/license-MIT%20or%20Apache%202.0-blue.svg)](#license)

</div>

Rob (Rust + Object) is a statically typed, compiled programming language. It keeps the
familiar shape of Java, classes, interfaces, and clear type declarations, while
compiling to native code with no garbage collector and static memory safety. This
repository holds the language specification and the compiler, which is written in Rust.

> **Status: early design and bootstrap.** The specification is taking shape under
> `docs/`, the first reference programs live under `examples/`, and the compiler covers
> a small bootstrap subset of the grammar end to end. The language is not yet ready for
> general use.

## A taste of Rob

```rob
package examples;

fun main(): Unit {
    name: String = "world";
    println("hello, ${name}!");
}
```

Immutable by default, with opt-in mutation, ranges, and built-in null safety through
`T?`:

```rob
fun fibIter(n: Int): Long {
    mut a: Long = 0;
    mut b: Long = 1;
    for (i: Int in 0..n) {
        next: Long = a + b;
        a = b;
        b = next;
    }
    return a;
}
```

More programs, from `quicksort` to a small ray tracer, live under [`examples/`](examples). The largest one,
[`examples/dogfood`](examples/dogfood), is a server that keeps tasks. It uses
[`examples/json`](examples/json), a project that only shares its code.
[`examples/sqlite`](examples/sqlite) uses a library made in C.

## Why Rob

- **Familiar surface.** Classes, interfaces, enums, and data classes, with `fun`
  methods and `name: Type` declarations. A Java developer should read Rob and feel at
  home.
- **No garbage collector.** Value types live inline by default, heap sharing is
  explicit and reference counted, and lifetimes are inferred rather than annotated.
- **Visible intent.** Calls show what happens to a value: `f(x)` reads, `f(mut x)` modifies,
  `f(move x)` takes ownership.
- **Made for people and AI agents.** Self-contained signatures, one obvious way to write
  things, and a compact [agent guide](skills/rob/SKILL.md).
- **Safety without ceremony.** Null safety is built in through `T?`, exclusivity is
  checked, and errors are typed and checked at the call site.

## Documentation

The language design lives in [`docs/`](docs):

- [`docs/grammar.md`](docs/grammar.md) defines the full MVP syntax in EBNF.
- [`docs/type-system.md`](docs/type-system.md) specifies primitives, generics, and null safety.
- [`docs/memory-model.md`](docs/memory-model.md) covers value types, sharing, moves, and lifetimes.
- [`docs/mir.md`](docs/mir.md) describes the simple steps that a program becomes before LLVM.
- [`docs/adr/`](docs/adr) records the significant design decisions.

## Repository layout

```
docs/        language specification: grammar, type system, memory model, and ADRs
examples/    reference programs written in Rob (.rob)
benchmarks/  the speed of Rob next to Rust and Java
std/         signatures of the standard library, in Rob
skills/      guide for AI agents writing Rob
compiler/    the same compiler, being written again in Rob
crates/      the compiler, as a Cargo workspace
  rob_cli          the `rob` command
  rob_span         source positions, shared by every stage
  rob_diagnostics  errors, as text and as JSON
  rob_ast          abstract syntax tree
  rob_lexer        tokenizer (logos)
  rob_parser       recursive-descent / Pratt parser
  rob_std          the files of `std`, built into the compiler
  rob_resolve      links each name to its declaration
  rob_types        type checker
  rob_ownership    checks who owns and changes each value
  rob_mir          turns a correct program into simple steps, close to the machine
  rob_codegen      turns these steps into an executable, with LLVM
  rob_bind         writes the functions of a C header in Rob
  rob_fmt          writes the code again in the style of the language
```

`rob_lexer` covers every token of the language and is tested on all the reference
programs. `rob_parser` reads whole files and `rob_resolve` checks their names. `rob_types`
checks operators, calls, members and generics, and lists the versions of the generic code.
`rob_ownership` refuses the use of a value that was moved, a change that is not allowed, a call that
changes and reads the same value, a view that is used after its value changed or ended, and a
signature that does not say what a view comes from. It also finds where each value is destroyed, and
in which order. `rob_mir` writes these steps as a graph of blocks, which `rob mir file.rob` prints,
and checks that each value is destroyed exactly once.
Snapshot tests pin the output of each stage, and `crates/rob_cli/tests/rejected/` has programs that
must be refused, for each error code.
The memory errors have more programs in `crates/rob_cli/tests/memory/`, by kind, next to correct
programs that are close to them.

## Installing

There is no published version yet. From the first one, this installs `rob` on any Linux, for x86-64
and ARM processors, and on macOS 15 or later, for the Macs with an Apple processor:

```sh
curl -fsSL https://raw.githubusercontent.com/ErwanHeschung/roblang/main/install.sh | sh
```

On Windows 10 or later, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/ErwanHeschung/roblang/main/install.ps1 | iex
```

On Linux and macOS, it puts one file in `~/.local/bin`, and does not need `sudo`. LLVM is inside it. To
make programs, Rob also needs a C compiler such as `gcc` or `clang`: the script says how to install it if
there is none. To remove Rob, delete `~/.local/bin/rob`.

On Windows, it goes in `%LOCALAPPDATA%\Programs\rob`, which it adds to your `PATH`. The C compiler is the
`gcc` of MinGW: `winget install BrechtSanders.WinLibs.POSIX.UCRT` installs it. The programs that Rob
makes do not need it to run.

To publish a version, set its number in `Cargo.toml`, then push the tag, such as `v0.1.0`. GitHub
builds it, installs it on new systems, and publishes it if all is well.

## Building

The compiler builds with a stable Rust toolchain (see `rust-toolchain.toml`, which
`rustup` reads automatically), LLVM 18 and a C compiler, which links the programs. On Ubuntu 24.04:

```sh
sudo apt install llvm-18-dev gcc gdb libsqlite3-dev   # the last two are only for the tests
```

On macOS, use `brew install llvm@18`. If LLVM 18 is somewhere else, give its folder in `LLVM_SYS_181_PREFIX`.
On Windows, `scripts/llvm-windows.sh` shows what the tests use.

```sh
git clone https://github.com/ErwanHeschung/roblang.git
cd roblang
cargo build --all                                          # build every crate
cargo test --all                                           # run all tests
cargo fmt --all -- --check                                 # check formatting
cargo clippy --all-targets --all-features -- -D warnings   # lints, warnings denied
```

Put the `rob` command in your `PATH`:

```sh
export PATH="$PWD/target/debug:$PATH"
```

| Command | What it does |
|---|---|
| `rob new hello` | makes a project that can already run, in the folder `hello` |
| `rob run examples/03_fizzbuzz.rob` | makes the program and runs it. What follows `--` is for the program: `rob run a.rob -- 8080` |
| `rob build examples/03_fizzbuzz.rob` | makes the program `03_fizzbuzz` |
| `rob check examples/03_fizzbuzz.rob` | only looks for errors. `--fix` applies the simple corrections, such as a missing `mut`, `--json` is for tools |
| `rob test <file>` | runs the tests of the file |
| `rob fmt <file>` | writes the code again in [the style of the language](docs/format.md) |
| `rob add <address>` | adds a [dependency](docs/packages.md), from `git` or from a folder |
| `rob explain E0312` | explains an error code, with two examples |
| `rob doc List` | shows what the standard library has: `rob doc List.get`, or `rob doc` for all the names |
| `rob bind sqlite3.h` | writes the functions of a C library in Rob: `rob bind sqlite3.h sqlite3_open` for one |
| `rob guide` | prints a short guide to the language, also made for AI agents |

[`docs/diagnostics.md`](docs/diagnostics.md) lists the error codes and describes the JSON format.

In a terminal, `rob new` alone asks for the name, `rob test` has symbols, and the errors have colors.
Another program or a file always receives simple text, and `NO_COLOR=1` removes the colors.

A project is a folder with a `rob.toml`, and its code in `src`. It starts in `src/main.rob`, and
`rob new hello && cd hello && rob run` makes and runs one. This is its `rob.toml`:

```toml
name = "hello"
version = "0.1.0"
```

If it calls a C library ([how](docs/type-system.md#55-functions-of-c)), its name goes there too:

```toml
[native]
libraries = ["sqlite3"]
```

Inside it, `rob run`, `rob build`, `rob test`, `rob check` and `rob fmt` need no file. The program
goes in `target/debug/`, or in `target/release/` with `--release`. The file `src/app/user.rob` starts
with `package app;`, and the other packages use it with `import app.User;`: see
[`docs/names.md`](docs/names.md#files-and-packages).

A project can use the code of another one. `rob add https://github.com/ada/json` takes its last version,
and `rob add ../json` a folder. Then `import json.Json;` works. `rob update` looks for newer versions, and
`rob remove json` removes it: see [`docs/packages.md`](docs/packages.md).

`rob` keeps what it compiled in `~/.cache/rob`, so the next build is faster. This folder can be deleted.

VS Code shows the colors and the errors, completes and formats the code, and finds or renames what a name
refers to, with the extension in [`editors/vscode`](editors/vscode). Another editor can start `rob lsp`, a language server.

A test is next to the code that it covers. Each one runs alone, so one that stops does not stop the
others:

```rob
fun double(x: Int): Int { return x * 2; }

test "double" {
    assert(double(2) == 4);
}
```

For now, `build` covers numbers, texts, optional values, tuples, classes, interfaces, enums,
errors, generic code, `shared` objects, lambdas, collections, loops, files, threads, parallel loops, `async`
and a small web server. It names what it cannot compile yet. The result of `main`, if it is an `Int`,
is the exit code of the program. A panic gives 101, and so do calls that are too deep.
`printError("...")` writes on the error output.

`System.arguments()` gives the words after the name of the program, and `System.env("PORT")` a
variable of the environment, or `None`.

Messages with their date and level go to the error output:

```rob
AUDIT: LogLevel = LogLevel("AUDIT", 35); // between `warn`, which is 30, and `error`, which is 40

fun main(): Unit {
    Log.debug("not written, unless LOG_LEVEL is debug");
    Log.info("listening on ${8080}"); // 2026-12-27T15:04:07Z INFO  listening on 8080
    Log.at(AUDIT, "user 42 deleted an invoice");
}
```

`LOG_LEVEL` is `debug`, `info`, `warn`, `error` or the lowest rank to write. Without it, `info`. The
code inside a message that is not written does not run.

A web server is one call:

```rob
fun main(): Unit {
    mut visits: Int = 0;
    try {
        try HttpServer.listen(8080, (request: HttpRequest) -> {
            visits += 1;
            name: String = request.param("name") ?: "you";
            HttpResponse(200, "Hello ${name}, visit ${visits}")
        });
    } catch (e: HttpError) {
        println(e.message());
    }
}
```

It answers one request at a time, so it needs no lock, and a request that takes a long time makes the
others wait. After a panic, the client receives 500 and the server goes on.

Follow a program line by line, and see its variables:

```sh
gdb ./03_fizzbuzz
(gdb) break 03_fizzbuzz.rob:5
(gdb) run
```

`break main` also stops once before the program, in the function that starts it: `continue` goes on.

Add `--release` for a program that runs faster. A calculation whose result does not fit wraps instead
of stopping the program, and a debugger cannot follow the source.

Continuous integration runs formatting, clippy with warnings denied, and the test
suite on every push to `main` and every pull request.

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) for the
workflow, branch and commit conventions, and the checks your change is expected to
pass.

## License

Rob is dual licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution you submit for
inclusion in this project shall be dual licensed as above, without any additional terms
or conditions.
