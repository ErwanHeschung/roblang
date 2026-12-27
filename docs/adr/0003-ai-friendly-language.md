# ADR 0003: Rob as a language AI agents can use well

- **Status:** Accepted
- **Date:** 2026-12-25
- **Issue:** [#66 AI-friendly Rob](https://github.com/ErwanHeschung/roblang/issues/66)
- **Companion:** [ADR 0002](0002-parameter-modes-and-views.md),
  [`skills/rob/SKILL.md`](../../skills/rob/SKILL.md)

---

## Context

Models have seen little or no Rob code. They will fall back on Java, Kotlin or Rust habits,
so a new language starts with a handicap. An agent can compensate if the rules fit in its
context, signatures tell the whole story, and the compiler answers quickly and precisely.
Most of this also helps people.

## Decision

Ease of use by agents is a design goal, with these requirements.

### 1. Language: local reasoning

- Signatures state types, errors (`throws`), and ownership (`mut`, `move`, `view`).
- Prefer one way to express something. A new feature that duplicates an existing one needs
  a justification in its ADR.
- Reuse Java or Kotlin syntax only when the meaning is close. A familiar form with a
  different meaning is a trap for models and people alike.

### 2. Compiler: errors that can be acted on

- Every diagnostic has a stable code, a precise span and a plain-language cause.
- `rob check --json` emits one JSON object per diagnostic, with a versioned schema.
- A fix is marked `safe` only if it preserves the program's intent. `rob fix` applies safe
  fixes only. Adding `clone` or `shared` is a suggestion, never a safe fix.
- `rob explain <code>` prints the rule with a failing and a corrected example.
- The parser recognizes common foreign syntax (`var x = 1`, `String name`, `&x`) and shows
  the Rob equivalent.

```json
{"schema":1,"code":"E0401","severity":"error","message":"'cache' is modified by 'fill' but passed without 'mut'","file":"src/main.rob","span":{"start":412,"end":417},"fixes":[{"title":"pass as 'mut cache'","applicability":"safe","edits":[{"start":412,"end":412,"text":"mut "}]}]}
```

### 3. Tools: a short, predictable loop

- `rob check`, `rob test`, `rob fmt` and `rob fix` never prompt, have documented exit codes
  and produce deterministic output.
- `test "name" { ... }` blocks live next to the code they cover.
- `rob doc <symbol>` prints signatures and examples, including for dependencies, at the
  installed version. This avoids guessing APIs.

### 4. Documentation: a compact, tested skill

- `skills/rob/SKILL.md` teaches Rob to an agent and stays under 10 000 characters. `rob guide` prints it.
- Each Rob snippet in it is a program with a test, which CI runs.
- `rob new` adds an `AGENTS.md` that points to `rob guide`, for the installed version.

### 5. Measurement

Claims about AI usability must be measured. A small suite of tasks with hidden tests
records, for several models given only the skill and the CLI:

- success on the first attempt, and after at most five check/fix rounds,
- tokens used,
- the most frequent diagnostic codes, which show what to improve.

Model versions and prompts are recorded with the results.

## Consequences

- Diagnostics become a public interface: codes and the JSON schema need compatibility care.
- The skill must change in the same pull request as the syntax it describes.
- The evaluation costs money to run, so it runs on demand or before a release, not on every
  pull request.

## Not doing

- No AI-only syntax or separate dialect: people must review what agents write.
- No model inside the compiler: output stays deterministic and works offline.
- No MCP server at first. A good CLI with JSON output is enough to start.

## Follow-ups

- **AI-1:** Keep token spans in the lexer (#8).
- **AI-2:** Add the JSON output, fixes and `explain` to the diagnostics engine (#19).
- **AI-3:** Add `check`, `fix` and `doc` to the CLI (#42), and `AGENTS.md` to `rob new` (#44).
- **AI-4:** Specify `test` blocks and assertions.
- **AI-5:** Build the evaluation once programs can run (#35).
