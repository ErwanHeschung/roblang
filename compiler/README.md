# The compiler in Rob

The compiler of Rob is written in Rust, in [`crates/`](../crates). This project writes it again in Rob,
part by part, to find what the language lacks.

| Part | In Rust | In Rob |
|---|---|---|
| Lexer: from the text to the tokens | `crates/rob_lexer` | `src/lexer` |
| Parser: from the tokens to the tree | `crates/rob_parser` | `src/parser`, and `src/ast` for the tree |

Both also give their errors, with the help and the fixes that `rob check --fix` applies. What an error
contains is in `src/diagnostic` (`crates/rob_diagnostics` in Rust).

`crates/rob_cli/tests/compiler.rs` gives the same files to both, right and wrong ones, and compares all
their results. `rob` still uses the version in Rust.

```sh
cd compiler
rob test
rob run -- tokens src/main.rob    # writes the tokens of a file
rob run -- tree src/main.rob      # writes its tree
```
