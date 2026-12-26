# ADR 0002: Visible parameter modes and views

- **Status:** Accepted
- **Date:** 2026-12-25
- **Amends:** [`memory-model.md`](../memory-model.md) § 0 (principle 4), § 2.1, § 4, § 7;
  [`lifetime-inference-prototype.md`](../lifetime-inference-prototype.md) rules E6 and E7
- **Companion:** [ADR 0003](0003-ai-friendly-language.md)

---

## Context

The specification gave two incompatible answers to "what happens to an argument?":

- `memory-model.md` § 2.1 said passing a non-`Copy` value **moves** it.
- The lifetime-inference prototype counted the same parameters as **borrows**, and the
  reference programs relied on that (`02_fibonacci` passes `cache` twice,
  `18_option_demo` passes `directory` inside a loop).

Inferring the answer from the callee's body would remove the contradiction, but a reader
could not tell from a call whether a value survives it, and editing a body could break
callers without any signature change. Rule E7, which inferred the source of a returned
borrow from the body, had that same defect.

## Decision

**A signature states what a function does with each value, and a call repeats it when the
effect matters to the caller.** Lifetimes remain unwritten.

### 1. Parameters

| Declaration | Meaning | Call site |
|---|---|---|
| `x: T` | read-only borrow, caller keeps the value | `f(x)` |
| `mut x: T` | exclusive borrow, callee may modify it | `f(mut x)` |
| `move x: T` | callee takes ownership | `f(move x)` |

- `f(mut x)` requires `x` to be a `mut` binding or field.
- `move` is required when the argument is a named non-`Copy` value. Temporaries, such as
  literals and constructor calls, need no marker.
- In generic code, `T` is treated as non-`Copy`.
- Constructor parameters are stored, so they always take ownership:
  `Person(move name, 36)`.
- Passing a `shared` value borrows the handle. Storing the handle adds an owner.

### 2. Receivers

- `fun` reads `this`; `mut fun` may modify it; `move fun` consumes it.
- The receiver has no call-site marker. A `mut fun` requires a `mut` receiver, so
  `account.deposit(100)` requires `mut account`.

### 3. Other bindings

- Lambda parameters, loop elements and pattern bindings borrow by default, like
  parameters. `for (mut x: T in mut xs)` changes the elements in place, and
  `for (move x: T in move xs)` consumes the collection.
- If `match` reads a new value, such as the result of a call, nobody else owns it. The pattern
  bindings then own its parts.
- A declaration with `=` owns its value, so `b: Buffer = a;` still moves `a`.
- A lambda that does not escape borrows its captures. One that escapes and captures
  non-`Copy` values must be written `move (...) -> ...`.

### 4. Views

- A return type `T` is owned. A borrowed result is written `view T`.
- A view borrows from `this` in a method, or from the only borrowed parameter in a free
  function. In any other case the signature names the source:
  `fun find(users: Map<String, User>, key: String): view(users) User?`.
- If the result can come from several parameters, all of them are named: `view(a, b) String`.
  `this` can be one of them: `view(this, other) T`.
- `mut view T` can change the value. Nothing else can use its source while it exists. In the
  standard library, `getMut` gives one where `get` gives a `view T`.
- `view T?` is an optional view, as `shared T?` is an optional shared handle.
- A view of a `Copy` value converts to the value by copying it.
- In v1 a view cannot be stored in a field or a collection. Use an index, an owned value or
  `shared`.

## Consequences

**Positive**

- A call can be understood, and checked, using only the callee's signature. This also
  makes incremental checking (#56) simpler.
- Exclusivity and region analysis become local to one function body.
- The model stays free of lifetime syntax: `view(users)` names a parameter, not a region.

**Costs**

- Principle 4, "aliasing is inferred, never annotated", no longer holds in full. Intent is
  written; regions are still inferred.
- More keywords for a Java developer: `move` and `view`.
- The ban on stored views excludes some zero-copy designs, such as a parser struct holding
  a slice of its source.

## Alternatives considered

- **Move by default** (the former § 2.1): repeated reads would need `clone` or `shared`.
- **Infer modes from the body:** shorter, but contracts become invisible and fragile.
- **Mark declarations only:** simpler calls, but mutation is hidden where it happens.

## Follow-ups

- **PM-1:** Done in [`lifetime-inference-prototype.md`](../lifetime-inference-prototype.md) § 8
  and § 9. The model is kept, with three additions: `for (mut x: T in mut xs)`, `mut view T` with
  the `getMut` methods, and views with several sources, `view(a, b) T`.
- **PM-2:** Align the scope of #22 and #24, and drop the generated annotation from #25.
- **PM-3:** Specify the `Cell` API used by `11_binary_tree` (MM-Open-2).
