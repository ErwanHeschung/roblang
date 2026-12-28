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
| Simple code (MIR): each function as short steps, with its calls and the ends of its values | `crates/rob_mir` | `src/mir`, in part |

They also give their errors, with the help and the fixes that `rob check --fix` applies. What an error
contains is in `src/diagnostic` (`crates/rob_diagnostics` in Rust), and the text of the files of a program
is in `src/source` (`crates/rob_span`).

The names and the types do not have everything yet: the packages of other projects, the completion of an editor, and the
replacement of each `type A = ...;` by its type in the tree are only in Rust.

The ownership part has all its rules (`E0312`, `E0401` to `E0415`), and finds where each value is destroyed.

The simple code has the functions with calculations, variables, conditions, loops, `match`, calls and errors
(`throw`, `try`), the constructors, the lambdas, the functions that yield, the variables that hold a `shared`
object, without the counts of owners that change nothing, the tasks (`spawn`, `await`), the locks, and the parallel
loops. It does not have yet: the messages of `Log`, and the tables of the methods that each object runs.
`compiler mir` says which functions it skips, and why. What comes next, from the simple code to the machine code,
is only in Rust.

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
```
