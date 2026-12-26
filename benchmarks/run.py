#!/usr/bin/env python3
"""Compares the speed of Rob with Rust and Java. See README.md."""

import argparse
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
GOAL = 1.3  # times the duration of Rust
NEEDED = 4  # programs that must reach the goal


def build(name, rob, out):
    """Compiles a program in the three languages, and gives the commands that run it."""
    source = HERE / name / name
    rob_program, rust_program, classes = out / f"{name}-rob", out / f"{name}-rust", out / name
    # Without `javac` in the PATH, the compiler can still be inside `java`.
    javac = ["javac"] if shutil.which("javac") else ["java", "-m", "jdk.compiler/com.sun.tools.javac.Main"]
    for command in [
        [rob, "build", "--release", "-o", rob_program, f"{source}.rob"],
        ["rustc", "--edition", "2021", "-C", "opt-level=3", "-o", rust_program, f"{source}.rs"],
        [*javac, "-d", classes, f"{source}.java"],
    ]:
        subprocess.run(command, check=True)
    return {"rob": [rob_program], "rust": [rust_program], "java": ["java", "-cp", classes, name]}


def run(command):
    """Gives the output, the duration in seconds and the memory in megabytes."""
    with tempfile.TemporaryFile() as output:
        start = time.perf_counter()
        process = subprocess.Popen(command, stdout=output)
        _, status, usage = os.wait4(process.pid, 0)
        duration = time.perf_counter() - start
        process.returncode = os.waitstatus_to_exitcode(status)
        if process.returncode != 0:
            sys.exit(f"{command} stopped with the code {process.returncode}")
        output.seek(0)
        return output.read(), duration, usage.ru_maxrss / 1024


def measure(name, commands, runs):
    durations = {language: [] for language in LANGUAGES}
    memory = dict.fromkeys(LANGUAGES, 0)
    outputs = {}
    # The languages take turns, so a slow moment of the computer is shared.
    for _ in range(runs):
        for language in LANGUAGES:
            outputs[language], duration, size = run(commands[language])
            durations[language].append(duration)
            memory[language] = max(memory[language], size)
    if len(set(outputs.values())) != 1:
        sys.exit(f"{name}: the programs do not give the same result: {outputs}")
    return {language: statistics.median(durations[language]) for language in LANGUAGES}, memory


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("programs", nargs="*", default=PROGRAMS, help="all by default")
    parser.add_argument("--rob", default=HERE.parent / "target/release/rob", type=Path)
    parser.add_argument("--runs", default=5, type=int)
    options = parser.parse_args()

    print("| Program | Rust | Rob | Java | Rob / Rust | Rob / Java | Memory: Rust, Rob, Java |")
    print("|---|---|---|---|---|---|---|")
    reached = 0
    with tempfile.TemporaryDirectory() as folder:
        for name in options.programs:
            commands = build(name, options.rob.resolve(), Path(folder))
            times, memory = measure(name, commands, options.runs)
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
