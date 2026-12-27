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

## The programs of others

`official` has eleven programs of two known collections. We only wrote the versions in Rob.

- [Programming Language Benchmarks](https://github.com/hanabi1224/Programming-Language-Benchmarks), at `1181b3b`
  (MIT), which has the problems of the Benchmarks Game: `binarytrees`, `merkletrees`, `nbody`, `nsieve`,
  `fannkuch-redux`, `fasta` and `spectral-norm`.
- [plb2](https://github.com/attractivechaos/plb2), at `ad18b20` (CC0): `matmul`, `nqueen`, `sudoku` and
  `bedcov`.

```sh
python3 benchmarks/run.py --official                  # needs Go too
python3 benchmarks/run.py --official --cores 1,3,6,8  # on these cores, for steadier results
```

| Program | Rust | Rob | Go | Java | Rob / Rust | Rob / Go | Rob / Java |
|---|---|---|---|---|---|---|---|
| `binarytrees` | 0.99 s | 0.57 s | 0.95 s | 0.54 s | 0.57 | 0.60 | 1.05 |
| `merkletrees` | 1.22 s | 0.81 s | 1.47 s | 0.76 s | 0.66 | 0.55 | 1.07 |
| `nbody` | 0.95 s | 1.01 s | 1.17 s | 1.30 s | 1.07 | 0.86 | 0.78 |
| `nsieve` | 1.33 s | 1.31 s | 1.32 s | 1.38 s | 0.98 | 0.99 | 0.95 |
| `fannkuch-redux` | 1.59 s | 1.78 s | 1.42 s | 1.72 s | 1.12 | 1.25 | 1.04 |
| `fasta` | 0.89 s | 1.06 s | 2.37 s | 2.29 s | 1.19 | 0.45 | 0.46 |
| `spectral-norm` | 1.09 s | 1.07 s | 1.09 s | 4.03 s | 0.98 | 0.99 | 0.27 |
| `matmul` | 1.04 s | 2.13 s | 1.32 s | 2.24 s | 2.04 | 1.61 | 0.95 |
| `nqueen` | 2.51 s | 2.58 s | 2.98 s | 2.92 s | 1.03 | 0.87 | 0.88 |
| `sudoku` | 2.36 s | 1.80 s | 2.08 s | 2.30 s | 0.76 | 0.87 | 0.78 |
| `bedcov` | 0.86 s | 0.96 s | 0.96 s | 2.26 s | 1.12 | 1.01 | 0.43 |
| Geometric mean | | | | | **0.99** | **0.86** | **0.73** |

Below 1, Rob is faster. This is the median of 5 runs, on an Intel Core Ultra 7 155H with Linux, Rust 1.100.1,
Go 1.27.5 and Java 21.0.13. A second series gave the same ratios, within 4 %.

The work of the processor counts all the cores, so it has the garbage collectors of Go and Java, which run at
the same time as the program. For the memory, 19 MB is the least that this measure can see.

| Program | Rust | Rob | Go | Java | Rust | Rob | Go | Java |
|---|---|---|---|---|---|---|---|---|
| `binarytrees` | 0.99 s | 0.56 s | 2.02 s | 0.61 s | 34 MB | 65 MB | 39 MB | 911 MB |
| `merkletrees` | 1.22 s | 0.81 s | 2.94 s | 0.86 s | 66 MB | 130 MB | 78 MB | 1042 MB |
| `nbody` | 0.94 s | 1.01 s | 1.18 s | 1.30 s | 19 MB | 19 MB | 19 MB | 45 MB |
| `nsieve` | 1.33 s | 1.31 s | 1.33 s | 1.39 s | 80 MB | 79 MB | 139 MB | 182 MB |
| `fannkuch-redux` | 1.59 s | 1.78 s | 1.42 s | 1.71 s | 19 MB | 19 MB | 19 MB | 45 MB |
| `fasta` | 0.89 s | 1.05 s | 2.37 s | 2.28 s | 19 MB | 19 MB | 19 MB | 45 MB |
| `spectral-norm` | 1.09 s | 1.07 s | 1.09 s | 4.02 s | 19 MB | 19 MB | 19 MB | 43 MB |
| `matmul` | 1.04 s | 2.13 s | 1.33 s | 2.27 s | 54 MB | 53 MB | 54 MB | 110 MB |
| `nqueen` | 2.51 s | 2.58 s | 2.99 s | 2.92 s | 19 MB | 19 MB | 19 MB | 43 MB |
| `sudoku` | 2.36 s | 1.80 s | 2.08 s | 2.45 s | 19 MB | 19 MB | 19 MB | 72 MB |
| `bedcov` | 0.86 s | 0.96 s | 0.96 s | 2.75 s | 78 MB | 104 MB | 64 MB | 1132 MB |

**The rules.** For each language, it is the fastest version of the collection that needs no package, no
instructions for one processor, and no more than one thread. Some programs only have versions with several
threads in Go or Java: `fannkuch-redux`, `fasta` and `spectral-norm` run on a single core, in every language.
The versions in Rob follow the algorithm of Rust, and the four programs must print the same result.

**What to know**
- `binarytrees` and `merkletrees`: Rob keeps the memory of the objects that ended for the next ones, and uses
  twice as much of it. Rust asks the system each time. With a crate for this, it would be faster.
- `matmul`: Rob does not calculate two numbers at once when it writes through a `mut view`
  ([#199](https://github.com/ErwanHeschung/roblang/issues/199)).
- `sudoku`: Rust uses small numbers of 8 and 16 bits, and Rob uses `Int`, as Java does.
- `bedcov`: we corrected one character of the version in Rust, which forgot an interval (`1..n` is now
  `0..n`). It did not give the result of the others.
- `fasta`: we removed an invisible mark at the start of the version in Java, which `javac` refuses.

**Left out**
- `mandelbrot` and `knucleotide`: no version in Rust without a package.
- `regex-redux`, `pidigits` and `edigits`: Rob has no regular expressions and no large numbers.
- `coro-prime-sieve`: Rob has no channels.
- `http-server`, `json-serde`, `lru` and `secp256k1`: no version in Java.
