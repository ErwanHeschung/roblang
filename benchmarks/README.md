# Benchmarks

Six programs, written the same way in Rob, Rust and Java. They must print the same result.

| Program | What it measures |
|---|---|
| `nbody` | arithmetic on the fields of objects |
| `trees` | many small objects, created then destroyed |
| `matrix` | lists of lists of numbers |
| `sieve` | a large list, read and written everywhere |
| `words` | texts, and a map whose keys are texts |
| `sort` | comparisons and swaps |

**Goal:** at most 1.3 times the duration of Rust, for 4 programs of 6.

```sh
cargo build --release
python3 benchmarks/run.py               # all of them, 5 times each
python3 benchmarks/run.py --runs 3 sort # only this one
```

It needs `rustc`, and Java 21 or later. The duration is the median of the runs. It contains the start
of the program, which is longer for Java. Rust uses `opt-level=3`, and Rob uses `--release`.

The CI publishes the table in the summary of the job `benchmarks`. Its computers are shared, so look
at the ratios and not at the seconds.

The programs are written in the simplest way, not in the fastest one. In `matrix`, the indices stop
Rust from calculating two numbers at once, and Rob finds how to do it. With
`row.iter_mut().zip(other)`, Rust does it too, and takes as long as Rob.

In `trees`, Rust asks the system for the memory of each object, and Rob keeps the memory of the objects
that ended for the next ones. It never gives it back to the system before the end of the program. A
Rust program can choose to do the same, with a crate.

In `trees`, Rust uses `Box`, which has one owner. Rob only has `shared` for this, and it counts the
owners.
