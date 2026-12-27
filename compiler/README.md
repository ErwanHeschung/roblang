# The compiler in Rob

The compiler of Rob is written in Rust, in [`crates/`](../crates). This project writes it again in Rob,
part by part, to find what the language lacks.

| Part | In Rust | In Rob |
|---|---|---|
| Lexer: from the text to the tokens | `crates/rob_lexer` | `src/lexer` |
| Parser: from the tokens to the tree | `crates/rob_parser` | `src/parser`, and `src/ast` for the tree |
| Names: from each name to its declaration | `crates/rob_resolve` | `src/resolve` |
| Types: what each declaration and each value is | `crates/rob_types` | `src/types`, only a part |

They also give their errors, with the help and the fixes that `rob check --fix` applies. What an error
contains is in `src/diagnostic` (`crates/rob_diagnostics` in Rust), and the text of the files of a program
is in `src/source` (`crates/rob_span`).

The names do not have everything yet: the packages of other projects, the completion of an editor, and the
replacement of each `type A = ...;` by its type in the tree are only in Rust.

The types are read for all the declarations. Inside the functions, the variables, the operators, the
conditions and the loops are checked. The code that contains something else, such as a lambda or `match`, is
skipped: see `src/types/ready.rob`.

`crates/rob_cli/tests/compiler.rs` gives the same files to both, right and wrong ones, and compares all
their results. `rob` still uses the version in Rust.

```sh
cd compiler
rob test
rob run -- tokens src/main.rob    # writes the tokens of a file
rob run -- tree src/main.rob      # writes its tree
rob run -- names ../std/*.rob -- src/lexer/*.rob src/source/*.rob    # what each name refers to
rob run -- types ../std/*.rob -- src/lexer/*.rob src/source/*.rob    # the type of each value
```
