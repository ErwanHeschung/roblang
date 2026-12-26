# GATE: lifetime-inference prototype on the reference programs

> **Status:** gate analysis, paper prototype.
> **Issue:** [#6 GATE: prototype lifetime inference on the 20 reference programs](https://github.com/ErwanHeschung/roblang/issues/6)
> **Corpus:** [`../examples/`](../examples) (the 20 programs from issue #5).
> **Companion:** [`memory-model.md`](memory-model.md) (§ 4 exclusivity, § 7 inferred lifetimes).
>
> **Acceptance:** ≥ 90% of borrows inferred without annotations. If below, pivot to a hybrid
> ownership + transparent ARC model before writing the compiler.

> **Partly superseded (2026-12-25):** [ADR 0002](adr/0002-parameter-modes-and-views.md)
> introduces explicit parameter modes and views. Rule E7 is replaced by `view(source)`, E6 by
> `move` lambdas, and several examples have changed. The figures below describe the earlier
> design. § 8 measures the new one.

---

## 0. Verdict (read this first)

**PASS on the metric, with a qualified reading.**

- **34 / 35 borrow relationships (97%) are inferred with no annotation** by the elision
  rules below; the remaining one is inferred by the constraint-based region pass (still no
  annotation). By the letter of the acceptance criterion, the gate passes and no pivot is
  forced.
- **But the pass is soft.** The corpus contains **zero borrows stored in a data structure**,
  which is the category that actually forces lifetime annotations in Rust. Every long-lived
  reference in the corpus was expressed with `shared` (refcounting) instead. So the programs
  do not stress the hard case; they route around it by design.
- **The honest conclusion is that this validates the hybrid model, not pure inference.** The
  current design already *is* ownership + explicit ARC (`shared`). Inference handles the easy
  ~97%; `shared` handles the graphs and back-references. That split is exactly the safety net
  the pivot describes, except the ARC is **explicit** (`shared` in the type) rather than
  **transparent**.
- **Recommendation:** accept the gate, keep the **explicit-`shared`** hybrid, and do **not**
  adopt transparent ARC (it would violate the no-hidden-allocation guarantee of
  `memory-model.md` § 5). Before trusting this result enough to build the real checker, run
  the **adversarial corpus** in § 6, which deliberately targets the struct-stored-borrow case
  the current programs avoid.

The rest of this document is the model and the per-program evidence behind that verdict.

---

## 1. What counts as a "borrow"

A **borrow** is a reference into a value the current code does not own, whose validity the
compiler must prove. Three things are **not** borrows and need no lifetime reasoning:

- a **`Copy`** value (it is duplicated, § `type-system.md`),
- a **moved** value (ownership transfers; the source is gone),
- a **`shared`** value (reference counted; it lives as long as any owner, § 3 rules).

So a borrow is a read-only or mutable *view* into caller-owned, non-`Copy`, non-`shared`
data: a method receiver (`this`), a by-reference parameter, a reference returned from a
function, a field projection, or a loop over a collection.

We count borrows at **signature boundaries** (where an annotation would otherwise live).
Local, in-a-single-body borrows are always solved by the intra-procedural pass and are not
the annotation burden; as in Rust, annotations only ever appear on signatures.

---

## 2. The region-inference model (pseudo-code)

Region inference is constraint-based (Polonius-style), computed over the control-flow graph.

```
// A region is a set of program points where a reference must stay valid.
// Every owned value V has an origin region = the scope that created it.
// Every borrow B introduces a region variable r(B).

for each borrow B:
    // (C1) a borrow cannot outlive the value it points into
    r(B)  ⊆  region(owner(B))
    // (C2) a borrow must be live at every point where it is used
    for each use u of B:  point(u) ∈ r(B)

for each returned borrow R that flows from borrows {B1..Bk}:
    // (C3) the result's region is bounded by the inputs it derives from
    r(R)  ⊆  intersection(region(B1) .. region(Bk))

solve:
    least-fixpoint over the CFG for every r(B)   // liveness propagation
check:
    no owner is dropped at a point still inside its borrow's region  // == no dangling
    no two live borrows of the same value conflict (one mutable xor many shared)  // == § 4
```

If the check fails, inference reports an ownership error and offers `shared` or a
restructure (`memory-model.md` § 7.1). There is no annotation to emit.

---

## 3. Extended elision rules

Elision is the set of shortcuts that discharge the common borrow shapes **before** the full
constraint solve, so that ordinary signatures need no annotation. Rules, in priority order:

- **E1 (receiver).** A method's `this` borrow takes the receiver's region. A returned borrow
  with no other source borrows from `this`.
- **E2 (single input).** If a function has exactly one borrowed input, any returned borrow
  takes that input's region.
- **E3 (owned output).** If the return is an owned value (freshly constructed, moved out, or
  `Copy`), it carries no region and inference trivially succeeds.
- **E4 (field projection).** Borrowing a field yields a borrow with the container's region.
- **E5 (shared).** A `shared` value has an unbounded (refcounted) region; it imposes no
  constraint. `weak` handles are checked when `get()` reads them, not here.
- **E6 (escaping closure).** A closure that outlives the current scope captures its free
  non-`Copy` variables **by move**, not by borrow. (This is what lets returned/spawned
  closures type-check without lifetimes.)
- **E7 (provenance, the "extended" rule).** If a returned borrow provably derives, by
  intra-procedural dataflow, from a single input among several, it takes that input's region.
  This is the one rule beyond classic Rust elision; it covers the multi-input case that
  Rust would reject and require an annotation for.

E1 through E6 are local pattern matches. E7 needs the dataflow of § 2 but still emits no
annotation.

---

## 4. Per-program analysis

Columns: **B** = borrow relationships at signatures; then how each is discharged. `Copy` /
`move` / `shared` mean "not a borrow". **Elide** = discharged by E1 to E6. **Region** =
needed E7 / the constraint solve. **Annot** = inference failed (would need annotation or a
`shared` fallback).

| # | Program | B | Elide | Region | Annot | Notes |
|---|---------|---|-------|--------|-------|-------|
| 1 | hello_world | 0 | 0 | 0 | 0 | no borrows |
| 2 | fibonacci | 1 | 1 | 0 | 0 | `cache` mut ref, output `Long` owned (E3) |
| 3 | fizzbuzz | 0 | 0 | 0 | 0 | all `Int` (Copy) |
| 4 | temperature | 0 | 0 | 0 | 0 | `Celsius`/`Fahrenheit` are `Copy` |
| 5 | bank_account | 4 | 4 | 0 | 0 | 4 `this` borrows, owned returns (E1, E3) |
| 6 | shapes | 2 | 2 | 0 | 0 | `area`/`describe` on `this` (E1) |
| 7 | quicksort | 2 | 2 | 0 | 0 | `items` single input, owned list out (E2, E3); `compareTo` E1 |
| 8 | binary_search | 1 | 1 | 0 | 0 | `sorted` in, `Int?` out (E3) |
| 9 | generic_stack | 4 | 4 | 0 | 0 | `pop`/`peek`/`size`/`message` on `this`; `peek` return via E1 |
| 10 | linked_list | 2 | 2 | 0 | 0 | nodes are `shared` (E5); `size`/`sumWith` on `this` |
| 11 | binary_tree | 2 | 2 | 0 | 0 | `shared` edges + `weak` parent (E5); `attach*` on `this` |
| 12 | json | 1 | 1 | 0 | 0 | `render` on `this`, owned `String` out (E1, E3) |
| 13 | csv_parser | 2 | 2 | 0 | 0 | `line` in, owned `Person` out; `message` on `this` |
| 14 | word_count | 1 | 1 | 0 | 0 | `text` in, owned `Map` out (E2, E3) |
| 15 | higher_order | 1 | 1 | 0 | 0 | `compose` returns a closure capturing by move (E6) |
| 16 | calculator | 2 | 2 | 0 | 0 | `Expr` children are `shared` (E5); `eval`/`message` on `this` |
| 17 | file_io | 2 | 2 | 0 | 0 | `File` iterator borrows the file, local region (E1) |
| 18 | option_demo | 1 | 0 | 1 | 0 | `lookupNickname(directory, key)`: two ref inputs, result flows only from `directory` (E7) |
| 19 | vectors_raytrace | 4 | 4 | 0 | 0 | `Vec3` args are `Copy`; only `this` borrows remain (E1) |
| 20 | async_fetch | 3 | 3 | 0 | 0 | `spawn` closures capture `u` by move (E6); owned outputs |
| | **Total** | **35** | **34** | **1** | **0** | |

### The one interesting case (program 18)

```rob
fun lookupNickname(directory: Map<String, User>, key: String): String?? { ... }
```

Two borrowed inputs (`directory`, `key`), and a returned borrow. **Classic Rust elision
rejects this** ("two inputs, no `self`, cannot pick a lifetime") and demands an annotation.
Rob's **E7** inspects the body, sees the result flows only from `directory` (via
`directory.get(key)` then a field of the found `User`), never from `key`, and assigns the
result `directory`'s region. No annotation. This is the single case in the corpus that
exercises anything beyond textbook elision, and it is exactly the kind the "extended elision
rules" in the issue are meant to capture.

---

## 5. Result and interpretation

- Borrows total: **35**. Inferred without annotation: **35** (34 by elision, 1 by E7 /
  region). Annotation required: **0**. Inference rate **100%**, or **97%** if E7 is scored as
  "beyond elision" and counted conservatively. Either way **≥ 90%**: the gate passes.

But two facts qualify the number, and a GATE must state them:

1. **The corpus avoids the hard category.** Not one program stores a borrow inside a struct
   or returns a struct that holds a borrow. Every persistent link (linked list, tree,
   expression AST) uses `shared`. In real Rust, struct-held references are the dominant
   source of explicit lifetimes. Their absence here is why the rate is so high.
2. **Author bias.** The same author wrote the programs, the elision rules, and this analysis.
   Programs written to a mental model of the rules will fit the rules. The 100% is therefore
   an upper bound, not an unbiased estimate.

So the honest reading is not "pure inference solves 100% of real code". It is: **the design
already routes the hard cases to explicit `shared` (ARC), and inference cleanly covers what
remains.** That is a hybrid ownership + ARC model. The gate's pivot clause is effectively
already satisfied by the language's own design, with one improvement over the pivot's
wording: the ARC is **explicit** (`shared` appears in the type), which keeps the
no-hidden-allocation guarantee (`memory-model.md` § 5). **Transparent ARC would break that
guarantee and should not be adopted.**

---

## 6. Adversarial corpus (required before trusting this gate)

To make the gate meaningful rather than self-fulfilling, these programs must be written
**independently** and re-run through the model. They target the categories the current
corpus avoids:

1. **Struct holding a borrow.** A `Parser` that holds a reference into the source `String`
   it scans (the canonical lifetime-parameter case). Does inference need a struct-level
   region, and can it be elided?
2. **Return a borrow chosen from two inputs by a runtime condition.** `pick(a, b, cond)`
   returning a reference to `a` or `b`. E7's provenance is ambiguous here; expected to
   require `shared` or a restructure. This is the honest failure case.
3. **Iterator that outlives one mutation.** Build an iterator over a collection, then attempt
   to mutate the collection while it is live. Must be rejected by § 2's conflict check.
4. **Cache returning interior references.** A memo table returning references to stored
   values, then a later insertion. Tests borrow-vs-mutation across calls.
5. **Self-referential value.** A value that wants to point into itself. Expected: only
   expressible via `shared`; confirms the fallback boundary.

**Gate decision rule for the adversarial run:** if, on that corpus, the share of borrows that
need `shared` (rather than being inferred) is small and each `shared` is defensible, keep the
explicit-`shared` hybrid. If `shared` has to be sprinkled everywhere to make ordinary code
compile, that is the real trigger to revisit the model (and only then consider making the ARC
more automatic, weighed against § 5).

---

## 7. Follow-ups

- **LI-1:** Written and measured in § 8. The owner accepted the results, but nobody
  else has written programs for it yet.
- **LI-2:** Specify E7's provenance dataflow precisely (what "provably derives from a single
  input" means, and its limits).
- **LI-3:** Define the conflict check of § 2 against `memory-model.md` § 4 (exclusivity), with
  the iterator-invalidation case as the worked example.
- **LI-4:** Decide the diagnostic wording when inference falls back to `shared`, so the
  "no lifetime annotation, ever" promise is kept in the error text.

---

## 8. Second run: the difficult programs

> **Issue:** [#68](https://github.com/ErwanHeschung/roblang/issues/68)
> **Status:** decision accepted by the project owner on 2026-12-25 (§ 8.2).

[`../examples/memory/`](../examples/memory) has the five programs of § 6, and a sixth one on
objects that change inside a list. Each function is one case, with a comment that says what the
ownership checker must do. The cases were classified by hand from the rules of
[ADR 0002](adr/0002-parameter-modes-and-views.md), since the checker does not exist yet.

- **OK:** accepted.
- **BUG:** refused, and the program is really wrong.
- **LIMIT:** refused, but the program is valid. It must be written in another way.

| Program | OK | BUG | LIMIT |
|---|---|---|---|
| 1. Parser that reads a text | 4 | 1 | 2 |
| 2. Result from one of two parameters | 3 | 1 | 1 |
| 3. List that changes while it is read | 4 | 3 | 0 |
| 4. Cache that lends its values | 5 | 1 | 0 |
| 5. Values that point to each other | 2 | 0 | 1 |
| 6. Objects that change inside a list | 3 | 1 | 2 |
| **Total** | **21** | **7** | **6** |

Of the 27 valid cases, 21 (78%) are accepted. The programs were chosen to be difficult, so this is
not the rate of ordinary code. The reasons for the 6 limits matter more than the number.

### 8.1 The limits

| Limit | Cases | Other way to write it |
|---|---|---|
| An object cannot be changed inside a list | 2 | take the list apart and build it again |
| A view cannot be stored in a field | 2 | own the value, or keep an index |
| A result cannot come from two parameters | 1 | `clone` |
| A view from a `mut fun` prevents the next call | 1 | `clone`, or separate the data from the position |

- **The first one is a real problem.** It is ordinary code in Java, and the other way is heavy.
  The reference programs never do it, so the first run could not see it.
- `shared` is needed once, for two objects that know each other. This is its purpose.
- No `clone` is needed only because of the ban on stored views.

### 8.2 Decision

Keep the model, and the ban on stored views for v0.1, with two additions before #21:

1. **Change an element in place.** `for (mut account: Account in mut accounts)` for a loop, and a
   result `mut view T` for a single element. The list cannot be used while such a view is.
2. **Several sources.** `view(a, b) String` borrows from both parameters.

With them, 24 of the 27 valid cases are accepted. The programs now use them, so their comments no
longer match the table above.

### 8.3 What the checker must do

- **Follow each path** (#23). `Cache.load` returns a view on one path and inserts on the other.
  Without this, a very common function is refused.
- **A `view` from a `mut fun` only reads** (#24). The object can be read while the view is used, but
  not modified. For this to be safe, a view of the content of a `Cell` must not
  outlive the statement (§ 9.3).
- **Refuse a `view` in a field or a collection** (#24). `rob check` accepts it for now.

### 8.4 Limits of this run

The rules, the programs and the classification have the same author, as in § 5. A reviewer should
look for a common kind of program that is missing here, as the sixth one was. § 9 does it with
Java code that nobody wrote for Rob.

---

## 9. Third run: existing Java code

> **Status:** measured on 2026-12-25. Decision accepted by the project owner on the same day.

Six projects, main sources only, about 1 million lines: commons-lang (`9f8fbc0`), Gson (`e44a74a`),
Guava (`8828ed0`), jsoup (`d90d575`), Kafka (`0046887`) and Spring PetClinic (`3be767b`).

### 9.1 How often each form appears

| Form | Found | In Rob |
|---|---|---|
| An object from a collection is changed (`map.get(k).add(x)`) | 434 | needs `mut view T` |
| The element of a loop is changed | 141 of 3902 loops | needs `for (mut ...)` |
| A class keeps an object from its constructor, and changes it | 448 of 3886 classes | see § 9.3 |
| A method returns one of several parameters | 25 of 62666 methods | needs `view(a, b)` |
| A collection changes during its own loop | 1 | refused |

These counts come from the form of the code, without its types. A method counts as a change if its
name starts with `add`, `set`, `put`, `remove`, and so on. In a random sample of 18 matches of the first
two rows, 15 were right. One cause of the wrong ones, methods named `apply`, was then removed. Kafka
gives most of the matches.

### 9.2 Twelve classes rewritten

Two classes of 40 to 130 lines were drawn at random in each project. Their parts that concern
memory were rewritten in Rob, and `rob check` accepts their types. The ownership was checked by hand.

| Result | Classes |
|---|---|
| Same design | `MutableTriple`, `MutableBoolean`, `EvictingQueue`, `ParseSettings`, `MaterializedStoreFactory`, `NumberTypeAdapter` |
| Same design, with copies of texts that Java shares | `NamespaceBindings` |
| Needs `mut view T` | `Owner` |
| Changes an object that others keep | `VisitController`, `ForwardingDisabledProcessorContext` |
| Not rewritten: based on reflection | `RuntimeTypeAdapterFactory`, `ImmutableTypeToInstanceMap` |

`std` also lacks a queue, and patterns lack alternatives (`A | B ->`).

### 9.3 The new problem: shared objects that change

An application often has a service, such as a repository, that several objects keep and change. In
Rob it must be `shared`, and so read-only. `Cell` is the way to change its content, but
`Cell.get` copies the value, and a `Map` cannot be copied. **A shared repository that keeps a `Map`
cannot be written today.** The 448 classes above are the upper limit for this case: when nobody else
keeps the object, the class can simply own it.

**Decision:** `getMut` lends the content for a change, as it does for the element of a `List` or of
a `Map`.

```rob
owners.getMut().put(id, move owner);
```

Rust (`RefCell`) and Swift (classes) check at run time that nobody else uses the content, and stop
the program otherwise. Rob tries to refuse these programs at compile time, with three rules:

1. The view that `Cell.getMut` gives lasts for one statement. It cannot be kept in a variable or
   returned.
2. During this time, no code that runs can use a cell of the same type. The compiler follows the
   calls. For an interface, it follows every class that implements it. A lambda that it cannot
   follow is refused. `Cell.get` obeys the same rule when it runs a `clone` written by the
   programmer.
3. The arguments are computed before the content is lent. In
   `accounts.getMut().put(nextId(), account)`, `nextId` can use the cell.

[`7_shared_objects.rob`](../examples/memory/7_shared_objects.rob) tries to break them. By hand, they
refuse its six traps. An earlier version of rule 2 looked at the links between the types, instead of
the calls. It missed one trap, and it refused correct code found in § 10.

These rules refuse some correct programs. **They are not proven to be enough.** The checker applies
them since #97. It refuses the six traps, and 28 others in `crates/rob_ownership/tests/cells`. If a
program breaks them one day, the other choice is a check at run time. A [similar proposal for Rust](https://internals.rust-lang.org/t/zero-cost-interior-mutability-proposal/21814)
was criticized for its analysis of the whole program, which is difficult with interfaces and
libraries.

### 9.4 Conclusion

The two additions of § 8.2 are confirmed. `mut view T` matters most, and `view(a, b)` is rare. With
them and `Cell.getMut`, the 10 rewritten classes can be written. This is a small sample, and it
says nothing about code that uses reflection.

---

## 10. Fourth run: Java classes with the additions

> **Status:** measured on 2026-12-25.

The three additions of § 8.2 and § 9.3 now exist in the parser and the type checker, so Java classes
were rewritten with them. This time, only classes that contain a difficult form of § 9.1 were drawn.
10 come from the projects of § 9, and 12 from six new ones, about 2.3 million lines: Netty
(`0556707`), Tomcat (`86519e4`), Jenkins (`b0b2c4f`), MyBatis (`b5f9844`), Keycloak (`ce60841c`) and
Closure Compiler (`0c5173d`). In the new projects, 272 of 7145 loops change their element, a rate
close to the first one (3.8% and 3.6%).

`rob check` accepts the types of the 22 rewrites. The ownership was checked by hand, by the author of
the rules. Only the parts that concern memory were kept.

| Result | Classes |
|---|---|
| Same design | 12 |
| Another design | 6 |
| Needs a lock between threads, which `std` did not have (added in #92) | 4 |

No class was blocked by an element that cannot change in place.

### 10.1 The classes that need another design

| Class | Why | In Rob |
|---|---|---|
| `LogSegments` | returns a list of elements that it owns | receives a lambda, or keeps `shared` elements |
| `ComparableUtils` | a short-lived object keeps a parameter | a function with three parameters |
| `AbstractJWTClientValidator` | keeps a context that belongs to the caller | each method receives the context |
| `Linter` | two objects keep each other | one owns the other |
| `FlightRecorderInputStream` | a thread can still read a stream that was given up | consumes the stream |
| `ConsistentHash` | gives `this` to a service that keeps it | a `static` function receives the `shared` object |

The first three come from the ban on stored views. The decision stays for v0.1, but this is the first
rule to look at again.

### 10.2 What is missing

For the ownership checker (#21 to #24):

- Two fields of `this` can be lent at the same time (`BatchExecutor`).
- Done in #21: a value can be moved out of a `mut` field, if the field receives another value before
  anything can read it (`BatchExecutor.flush`).
- Done in #21: a value can be moved out of a tuple, one element at a time.

The checker of #21 found three mistakes in the moves of these rewrites, which the check by hand had
missed: two missing `move`, and a lambda that gave away a value from outside.

For `std` and the type checker:

- Done in #92: a lock for threads. `ShareGroupMetrics`, `EventAccumulator`, `RequestGroupInfo` and
  `ThreadSafeDelegatingErrorManager` are in `crates/rob_cli/tests/run/threads_java.rob`. The last one
  does not implement the interface that it protects: its methods are not `mut`, because every thread
  has it behind a `shared` handle. A lock around any `ErrorManager` that is one itself could contain
  itself, and is refused.
- An ordered map.
- The same method is often written twice, once with `view` and once with `mut view`
  (`Owner.getPet`).

Added since: collections are `Clonable` when their elements are, `Map` can be read in place, `Set`
and `Queue` exist, and `List` and `Map` have the methods that the rewrites needed.
