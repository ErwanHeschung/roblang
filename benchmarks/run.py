#!/usr/bin/env python3
"""Compares the speed of Rob with Rust, Go and Java. See README.md."""

import argparse
import hashlib
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROGRAMS = ["nbody", "trees", "matrix", "sieve", "words", "sort"]
LANGUAGES = ["rust", "rob", "java"]
# The programs of others, with their argument and whether they only have one core: some of their
# versions use all those that exist.
OFFICIAL = {
    "binarytrees": (["18"], False),
    "merkletrees": (["18"], False),
    "nbody": (["30000000"], False),
    "nsieve": (["13"], False),
    "fannkuch-redux": (["11"], True),
    "fasta": (["25000000"], True),
    "spectral-norm": (["5500"], True),
    "matmul": ([], False),
    "nqueen": ([], False),
    "sudoku": ([], False),
    "bedcov": ([], False),
}
OFFICIAL_LANGUAGES = ["rust", "rob", "go", "java"]
GOAL = 1.3  # times the duration of Rust
NEEDED = 4  # programs that must reach the goal


def build(name, rob, out, folder=HERE):
    """Compiles a program in each language, and gives the commands that run it."""
    source = folder / name / name
    rob_program, rust_program, classes = out / f"{name}-rob", out / f"{name}-rust", out / name
    go_program = out / f"{name}-go"
    has_go = Path(f"{source}.go").exists()
    # Without `javac` in the PATH, the compiler can still be inside `java`.
    javac = ["javac"] if shutil.which("javac") else ["java", "-m", "jdk.compiler/com.sun.tools.javac.Main"]
    for command in [
        [rob, "build", "--release", "-o", rob_program, f"{source}.rob"],
        ["rustc", "--edition", "2021", "-C", "opt-level=3", "-o", rust_program, f"{source}.rs"],
        [*javac, "-d", classes, f"{source}.java"],
        *([["go", "build", "-o", go_program, f"{source}.go"]] if has_go else []),
    ]:
        subprocess.run(command, check=True)
    main_class = name if (classes / f"{name}.class").exists() else "app"
    return {
        "rob": [rob_program],
        "rust": [rust_program],
        "go": [go_program],
        "java": ["java", "-cp", classes, main_class],
    }


def run(command):
    """Gives a digest of the output, the duration and the work of the processor in seconds, and the
    memory in megabytes."""
    # In memory, so that the speed of the disk does not count.
    with tempfile.TemporaryFile(dir="/dev/shm" if os.path.isdir("/dev/shm") else None) as output:
        start = time.perf_counter()
        process = subprocess.Popen(command, stdout=output)
        _, status, usage = os.wait4(process.pid, 0)
        duration = time.perf_counter() - start
        process.returncode = os.waitstatus_to_exitcode(status)
        if process.returncode != 0:
            sys.exit(f"{command} stopped with the code {process.returncode}")
        output.seek(0)
        work = usage.ru_utime + usage.ru_stime
        return hashlib.file_digest(output, "sha256").hexdigest(), duration, work, usage.ru_maxrss / 1024


def measure(name, commands, runs, languages=LANGUAGES):
    durations = {language: [] for language in languages}
    works = {language: [] for language in languages}
    memory = dict.fromkeys(languages, 0)
    outputs = {}
    # The languages take turns, so a slow moment of the computer is shared.
    for _ in range(runs):
        for language in languages:
            outputs[language], duration, work, size = run(commands[language])
            durations[language].append(duration)
            works[language].append(work)
            memory[language] = max(memory[language], size)
    if len(set(outputs.values())) != 1:
        sys.exit(f"{name}: the programs do not give the same result: {outputs}")
    times = {language: statistics.median(durations[language]) for language in languages}
    return times, {language: statistics.median(works[language]) for language in languages}, memory


def official(options):
    """The programs of others. Only the versions in Rob are ours."""
    names = options.programs or list(OFFICIAL)
    cores = options.cores or sorted(os.sched_getaffinity(0))
    rows, ratios = [], {language: [] for language in OFFICIAL_LANGUAGES}
    print("| Program | Rust | Rob | Go | Java | Rob / Rust | Rob / Go | Rob / Java |")
    print("|---|---|---|---|---|---|---|---|")
    with tempfile.TemporaryDirectory() as folder:
        for name in names:
            arguments, one_core = OFFICIAL[name]
            commands = build(name, options.rob.resolve(), Path(folder), HERE / "official")
            commands = {language: [*command, *arguments] for language, command in commands.items()}
            everything = os.sched_getaffinity(0)
            os.sched_setaffinity(0, cores[:1] if one_core else cores)
            times, works, memory = measure(name, commands, options.runs, OFFICIAL_LANGUAGES)
            os.sched_setaffinity(0, everything)
            cells = [f"{times[language]:.2f} s" for language in OFFICIAL_LANGUAGES]
            for language in ["rust", "go", "java"]:
                ratios[language].append(times["rob"] / times[language])
                cells.append(f"{ratios[language][-1]:.2f}")
            print(f"| `{name}` | {' | '.join(cells)} |", flush=True)
            cells = [f"{works[language]:.2f} s" for language in OFFICIAL_LANGUAGES]
            cells += [f"{memory[language]:.0f} MB" for language in OFFICIAL_LANGUAGES]
            rows.append(f"| `{name}` | {' | '.join(cells)} |")
    means = [f"**{statistics.geometric_mean(ratios[language]):.2f}**" for language in ["rust", "go", "java"]]
    print(f"| Geometric mean | | | | | {' | '.join(means)} |")
    print("\nWork of the processor, on all the cores, and memory:\n")
    print("| Program | Rust | Rob | Go | Java | Rust | Rob | Go | Java |")
    print("|---|---|---|---|---|---|---|---|---|")
    print("\n".join(rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("programs", nargs="*", help="all by default")
    parser.add_argument("--official", action="store_true", help="the programs of others, with Go")
    parser.add_argument(
        "--cores",
        type=lambda text: [int(core) for core in text.split(",")],
        help="the cores that --official uses, such as 0,2,4,6",
    )
    parser.add_argument("--rob", default=HERE.parent / "target/release/rob", type=Path)
    parser.add_argument("--runs", default=5, type=int)
    options = parser.parse_args()
    if options.official:
        return official(options)
    options.programs = options.programs or PROGRAMS

    print("| Program | Rust | Rob | Java | Rob / Rust | Rob / Java | Memory: Rust, Rob, Java |")
    print("|---|---|---|---|---|---|---|")
    reached = 0
    with tempfile.TemporaryDirectory() as folder:
        for name in options.programs:
            commands = build(name, options.rob.resolve(), Path(folder))
            times, _, memory = measure(name, commands, options.runs)
            ratio = times["rob"] / times["rust"]
            reached += ratio <= GOAL
            print(
                f"| {name} | {times['rust']:.2f} s | {times['rob']:.2f} s | {times['java']:.2f} s "
                f"| {ratio:.2f} {'✅' if ratio <= GOAL else '❌'} | {times['rob'] / times['java']:.2f} "
                f"| {', '.join(f'{memory[language]:.0f} MB' for language in LANGUAGES)} |",
                flush=True,
            )
    print(f"\n{reached} of {len(options.programs)} programs take at most {GOAL} times the duration of Rust "
          f"(goal: {NEEDED} of {len(PROGRAMS)}).")


if __name__ == "__main__":
    main()
