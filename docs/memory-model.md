# Rob Memory Model

> **Status:** living document. This file specifies how Rob manages memory: ownership,
> value vs `shared`, move semantics, mutation and aliasing, inferred lifetimes, and the
> "no hidden allocation" guarantee.
>
> **Issue:** [#3 Specify the memory model](https://github.com/ErwanHeschung/roblang/issues/3)
> **Companion docs:** syntax in [`grammar.md`](grammar.md), typing in
> [`type-system.md`](type-system.md). This file owns the *runtime meaning* of ownership;
> the type checker enforces the rules stated here.
>
> **Scope:** value types by default, `shared` heap types, move semantics, inferred
> lifetimes, no hidden allocation.

---

## 0. Design principles

1. **Values live inline by default.** A value is stored on the stack or embedded in its
   container. The heap is entered only on explicit request (`shared`) or through a
   collection type, for a value whose class is not known, or for a field that contains
   the type of its own object (§ 5). Any other number or object is never boxed.
2. **Single ownership by default.** Every value has exactly one owner at a time. When the
   owner goes out of scope, the value is destroyed (deterministic, no GC).
3. **Sharing is explicit.** Multiple owners require the `shared` qualifier, which is
   reference counted. The cost (a refcount, a heap allocation) is visible in the type.
4. **Intent is written, lifetimes are inferred.** Signatures and calls say whether a value is
   read, modified (`mut`) or consumed (`move`), as decided in
   [ADR 0002](adr/0002-parameter-modes-and-views.md). The programmer never writes a lifetime;
   the compiler performs the exclusivity and region analysis.
5. **Safety is static.** No use-after-free and no data race can occur in safe code; both are
   compile errors. This is a consequence of principles 2 through 4.

---

## 1. Value types by default

A `class`, `data class`, `enum`, or primitive is a **value type**. Its storage is inline:

```rob
data class Point(x: Int, y: Int) : Copy;

p: Point = Point(1, 2);      // 16 bytes on the stack, no allocation
line: Segment = Segment(Point(0, 0), Point(1, 1));  // points embedded in Segment
```

Value types have **no identity**: two equal values are indistinguishable (§ 7 of
`type-system.md`). They are never absent (only `T?` can be, which is `Option<T>`). Nothing about a
value type touches the heap.

`shared` (§ 3) is the only built-in way to put a user value on the heap; collections
(`List`, `Map`) allocate internally but that allocation is a documented property of the
collection type, not a hidden effect of ordinary code.

---

## 2. Ownership: move and copy

### 2.1 Move is the default

Binding, assigning, or returning a value **transfers ownership**. Passing an argument does
not: a parameter borrows unless it is declared `move` (§ 2.4). For a non-`Copy` value this is a **move**: the source name becomes invalid, and using it
afterward is a compile error.

```rob
a: Buffer = Buffer.ofSize(1024);
b: Buffer = a;          // MOVE: ownership transferred to b
use(a);                 // ERROR: 'a' was moved to 'b'

use(b);                 // BORROW: 'b' is still valid
send(move b);           // MOVE: 'send' declares a 'move' parameter
use(b);                 // ERROR: 'b' was moved into 'send'
```

A move is a shallow, O(1) transfer (it copies the value's bits and invalidates the source);
it never deep-copies owned heap data and never allocates. This is what makes ownership
transfer free.

### 2.2 `Copy` for trivial values (explicit opt-in)

A type may declare conformance to the built-in **`Copy`** interface. A `Copy` value is
**duplicated** instead of moved: the source stays valid.

```rob
data class Point(x: Int, y: Int) : Copy;
```

```rob
p: Point = Point(1, 2);
q: Point = p;           // COPY: both p and q are valid
use(p);                 // OK
```

Rules for `Copy`:

- All primitives (`Byte`, `Short`, `Int`, `Long`, `Float`, `Double`, `Bool`, `Char`) are
  `Copy` intrinsically.
- A user type may declare `: Copy` **only if every field is `Copy`**; otherwise it is a
  compile error. This keeps `Copy` meaning "trivially, cheaply duplicable with no owned
  resource".
- `Copy` is **explicit** on purpose (it is a visible part of a type's contract, and it
  changes the semantics of every assignment of that type). Adding a non-`Copy` field to a
  `Copy` type is a clear error at the declaration, never a silent switch to move.
- `Copy` implies a bitwise duplicate. It cannot be combined with a custom destructor
  (§ 6), because a type that needs cleanup is not trivially duplicable.

### 2.3 Explicit deep copy: `clone`

For a non-`Copy` type that you genuinely want to duplicate (including its owned heap data),
conform to **`Clonable`** and call `.clone()`. This is always explicit, so the cost of a
deep copy is always visible at the call site.

```rob
a: Buffer = Buffer.ofSize(1024);
b: Buffer = a.clone();  // explicit deep copy (allocates); 'a' still valid
```

| Kind | Assignment does | Source after | Cost |
|------|-----------------|--------------|------|
| non-`Copy` value | move | invalid | O(1), no alloc |
| `Copy` value | duplicate | valid | O(size), no alloc |
| `.clone()` | deep copy | valid | may allocate |
| `shared` value (§ 3) | share (refcount + 1) | valid | atomic-or-not increment |

### 2.4 Parameters and receivers

| Declaration | Callee may | Call site | Caller afterwards |
|---|---|---|---|
| `x: T` | read | `f(x)` | keeps the value |
| `mut x: T` | read and modify | `f(mut x)` | keeps the modified value |
| `move x: T` | take ownership | `f(move x)` | can no longer use it |

Methods follow the same rule for `this`, with `fun`, `mut fun` and `move fun`. Constructor
parameters always take ownership. Lambda parameters, loop elements and pattern bindings
borrow by default. The full rules are in
[ADR 0002](adr/0002-parameter-modes-and-views.md).

### 2.5 What the compiler checks

`rob check` follows the values on every path of a function, through branches, loops and errors.

- **Copied, not moved:** a `Copy` value, a `shared` or `weak` handle, and a tuple or a `T?` that
  only contains these.
- **A moved value cannot be used** (E0401), even if it was moved on one path only. A `mut` variable
  can receive a new value, and be used again.
- **Parts:** a field or an element of a tuple can be moved alone. The others stay usable, but not
  the whole value.
- **Only the owner can give a value away** (E0402). A parameter without `move`, a field in a `fun`,
  a loop element, a view and the object behind a `shared` handle belong to someone else. So does
  what a lambda takes from outside, because it can run several times.
- **A `mut` parameter, or a field in a `mut fun`, can be taken** if it receives another value before
  the function ends (E0404). This includes a `return`, or an error that leaves the function:

  ```rob
  class Log {
      mut lines: List<String> = List.empty();

      mut fun flush(): List<String> {
          old: List<String> = lines;
          lines = List.empty();
          return old;
      }
  }
  ```

- **A constructor owns its parameters.** `this.age = age;` gives one to a field, and
  `super(move name);` gives one to the base class. To keep the value in both, clone it:
  `super(name.clone());`.
- **A lambda that is kept must be `move`** (E0405), if it uses a value that is not copied. It is kept
  when it is returned, stored, or given to a `move` parameter.

These correct programs are refused:

- a taken field that only a `finally` replaces;
- a taken field, when an error is thrown and caught in the same function, if this function also has
  a `throws`.

A view, or a lambda, cannot be used after its source is moved (§ 4.3).

---

## 3. `shared`: heap, reference-counted ownership

Single ownership cannot express graphs, back-references, or "many readers keep this alive".
For those, `shared T` provides **shared ownership**: the value lives on the heap and is
reference counted.

```rob
node: shared Node = shared Node(value = 1);   // heap-allocated, refcount = 1
alias: shared Node = node;                     // SHARE: refcount = 2, both valid
```

- Assigning a `shared` value does **not** move it; it produces another owner and increments
  the refcount. The value is destroyed when the last owner is dropped (refcount reaches 0).
- `shared` puts the value on the heap, and it is spelled in the type, satisfying "no hidden
  allocation" (§ 5).
- `a.clone()` copies the object, and gives a `T`. `b = a` copies the handle. In generic code, the
  `clone` of a `T` that is a `shared` type copies the handle.
- A `shared T` replaces a type parameter `T: Interface` only if the interface has no `mut fun` and no
  `move fun`, because the object can neither change nor be given away (E0320).
- The end of a long chain of objects, such as a linked list, does not need one call inside another
  for each of them. The order in which they are destroyed is not specified.

### 3.1 Inferred atomicity

The refcount is **non-atomic** (fast) when the value cannot leave its originating thread, and
**atomic** (thread-safe) when it can (§ 8). The choice is made by the compiler and is
invisible in the source: there is no `Rc` vs `Arc` distinction to write.

The rule is simple, and conservative. The refcount is atomic if the program uses `spawn` or `parallel for` somewhere,
and if the type of the value can go to a thread: it contains no `Cell` outside a `Mutex`, no lambda
and no `Task`. A program without `spawn` has no atomic refcount, and its locks cost nothing.

### 3.2 Mutating shared state

A `shared` value may have several live owners, so unrestricted mutation through one owner
would break exclusivity (§ 4) or race across threads. Therefore a `shared` value is
**read-only through its shared handles** by default. To mutate shared state, wrap the
interior in a standard-library cell whose cost matches the sharing:

- single-thread shared: a `Cell`, checked at compile time (§ 4),
- cross-thread shared: a `Mutex`, or an `Atomic` for a number, a `Bool` or a `Char` (§ 8).

The cell type is chosen by the programmer and is visible in the field type, so the
synchronization cost is never hidden.

### 3.3 Cycles

Reference counting does not collect cycles. A cycle of `shared` values leaks. The standard
library provides a **`weak`** handle (a non-owning reference that does not keep the value
alive) to break cycles; back-references in graph structures should use it. The linter warns
on `shared` structures that can form cycles without a `weak` edge.

`weak(object)` makes a handle from a `shared` one, and `get()` reads it. It gives a `shared T?`:
one more owner of the object, or `None` once the object is destroyed.

```rob
up: weak Tree = weak(root);
println(up.get()?.name ?: "destroyed");     // the object stays until the end of the statement

parent: shared Tree? = up.get();            // it stays as long as 'parent'
```

- An object is destroyed when its last `shared` owner leaves. From then on `get()` gives `None`.
- There is no other way to reach the object: `up.name` is an error, whose fix adds `get()?.`.
- `weak T` is copied like `shared T`, and `weak Dog` is accepted where `weak Animal` is expected.
- Its text is only its type, such as `weak Tree`: a parent and its children would never end.

---

## 4. Mutation and aliasing

### 4.1 Immutable by default, `mut` to opt in

Bindings and fields are **immutable by default**. Reassignment and in-place mutation require
`mut` (this settles the open `mut` question in `grammar.md`):

```rob
mut total: Int = 0;
total += 1;             // OK

name: String = "Ada";
name = "Bob";           // ERROR: 'name' is not 'mut'
```

On a binding or field, `mut` expresses *intent to change it*. On a parameter or argument, it
grants exclusive access for the duration of the call (§ 2.4).

### 4.2 Exclusivity

The compiler enforces one invariant:

> At any point in the program, a value is reached either through **exactly one mutating
> access**, or through **any number of read-only accesses**, never both at once.

This is the guarantee Rust encodes with `&mut` (unique) versus `&` (shared). In Rob,
signatures give the kind of access (§ 2.4), and the compiler infers how long it lasts.

```rob
mut list: List<Int> = List.empty();
list.add(1);            // unique mutable access to 'list' here: OK

first: Int = list.get(0);   // read-only access
list.add(2);                // OK: 'first' is an Int (Copy), not a live view into 'list'
```

When a piece of code would require simultaneous mutable and readable access to the same
value (aliased mutation), the compiler rejects it and points at the conflict, suggesting
either a restructure or `shared` + a cell (§ 3.2). The programmer never sees a lifetime;
they see a plain-language conflict.

### 4.3 What the compiler checks

**Who can change a value** (E0312). Everything on the way to the value must allow it: `user.names`
can change if `user` is `mut` and the field `names` too.

| Can change | Can only be read |
|---|---|
| a `mut` variable, field or parameter | the same without `mut`, and a `move` parameter |
| the object of a `mut fun` or a `move fun` | the object of a `fun` |
| an element in `for (mut x: T in xs)` | an element in `for (x: T in xs)`, a name in a pattern |
| a `mut view`, as the one of `getMut` | a `view`, and a `shared` object |

In a constructor, a field without `mut` receives its value once, and a field with `mut` can change
after it. A function that returns a `mut view` must be allowed
to change the value itself.

**The marker** (E0406). `f(mut x)` is written if `f` changes its parameter, and only then. A new value
needs none: `f(List.empty())`. A loop is not a call: its only marker is the one of its variable, as in
`for (mut x: T in xs)`.

**One change, or many reads, in a call** (E0407). A call uses its object and its arguments at the
same time, with what they borrow: a view borrows its source, and a lambda what it takes from outside.
A tuple and an operator such as `==` follow the same rule. In a text such as `"${a} ${b}"`, each part
gives its text before the next one runs, so a later part can change an earlier one.

```rob
log.write(log.last());            // ERROR: 'last' lends a part of the log that 'write' changes
log.write(log.last().clone());    // OK
log.add(log.size());              // OK: an Int is copied
pair(mut user.name, mut user.mail);    // OK: two different fields
```

The object and the named arguments are only lent when all the arguments are ready, so
`log.add(count(mut log))` is correct. A view exists as soon as it is computed.

**One change, or many reads, over time** (E0408). A view in a variable uses its source until the last
time it can be read, on each path of the code. A loop uses what it reads until its last turn. A
variable that contains a lambda uses what the lambda takes from outside.

```rob
first: view String = words.get(0);
println(first);
words.add("end");       // OK: 'first' is not used after

for (word: String in words) {
    words.add(word.clone());    // ERROR: the loop still reads 'words'
}
```

The arguments are ready before a call changes anything, so `words.add(first.clone())` is correct.

A function that yields uses its arguments until the last turn, so the body of the loop cannot change
them. The elements that it lends follow the same rule as those of a list.

**The end of the source** (E0409). A view cannot be used after the block where its value is declared,
and a function cannot return a view of something that it owns. A new value that is lent without a name
lasts until the end of the block.

**The source of a returned view** (E0410). A call only looks at the signature, so the signature must
say everything that the result can come from:

| Signature | The result comes from |
|---|---|
| `fun get(index: Int): view T` in a class | `this` |
| `fun first(items: List<T>, from: Int): view T` | `items`, the only parameter that can lend something |
| `fun longest(a: String, b: String): view(a, b) String` | `a` or `b` |
| `fun getOr(key: K, other: V): view(this, other) V` in a class | `this` or `other` |

A `move` parameter ends with the function, and a `Copy` one is copied: neither needs a name. The body
is refused if it can return anything else. An implementation cannot lend more than its interface says.

**Stored views** (E0411). `view` is only written for a variable or for a result. A parameter is
already borrowed.

**Static fields** (E0326). Any function can change a `static mut` field, even during a call that reads
it. Its type must be `Copy`, such as `Int`. A list goes in a `Cell`: `static names: Cell<List<String>>`.

**The content of a `Cell`** (E0412, E0413). Several objects can use the same cell, so two more rules
protect the content that `getMut` lends:

- It is only lent for one statement. A `for` loop and a `match` are one statement, with their body.
- During this time, no code that runs can use a cell of the same type. The compiler follows the calls,
  every implementation of an interface, the lambdas written there and the `clone` or `equals` that an
  operator or the standard library calls. A lambda that comes from elsewhere is refused.

```rob
accounts.getMut().put(nextId(), move account);    // OK: 'nextId' runs before the content is lent
for (mut a: Account in accounts.getMut()) {
    reset();                                      // ERROR if 'reset' uses a 'Cell<List<Account>>'
}
```

The code must be evaluated in this order: in `cell.getMut().f(args)`, the arguments first; in
`target = value`, the value first. The object of `f().total += value` is found once, after the value.

The compiler compares types, not objects, so it refuses some correct programs, such as a change of two
cells of the same type in one call. `Cell.get` obeys the same rule when it runs a `clone` written in
the program. Threads cannot share a cell (§ 8).

---

## 5. No hidden allocation

Every heap allocation in a Rob program is visible in the source:

- `shared T` — allocates a reference-counted box (spelled in the type).
- collection types (`List`, `Map`, `String`, ...) — allocate internally; this is part of
  the type's documented contract, not an effect of ordinary syntax.
- an `Array<T, N>` allocates nothing up to 256 bytes: its elements are in its variable or its field.
  A larger one has its own memory, like a list that cannot grow.
- a value whose type is an interface or an `open` class (`s: Shape = Circle(1.0)`): its size is not
  known, so the object is allocated and the value contains its address. A parameter `s: Shape` that
  only reads or changes a `Circle` allocates nothing.
- a field that contains the type of its own object, as in `data class Node(value: Int, next: Node?)` or
  `enum Expr { Number(value: Int), Not(of: Expr) }`: the size of the object would have no end, so the
  field contains the address of its value. `None` allocates nothing. The compiler does it for the
  fields that are optional and the values of variants; those of a chain of types that always contain
  each other are refused (E0327).
- an explicit `unsafe`/FFI boundary.

Ordinary value code (locals, fields, calls, returns, moves, `Copy`) allocates **nothing**.
A **strict lint mode** flags every allocation site (including collection growth) for code
that must be allocation-free, so a hot path can be audited to zero heap traffic.

There is no autoboxing, no implicit `String` concatenation buffer beyond what the operation
documents, and no hidden closure allocation for a lambda that does not escape: written in a call that
borrows it, or kept in a variable that never gives it away. A lambda that goes elsewhere has one
allocation, or none if it uses nothing from outside.

---

## 6. Destruction (deterministic, RAII)

A value is destroyed **when its owner goes out of scope**, deterministically, in reverse
order of declaration within a scope. There is no finalizer thread and no GC pause.

- Destroying a value destroys the values it owns (its fields), recursively.
- A `shared` value is destroyed when its last owner is dropped.
- A class can run code at its end, to release something else than memory: see `Droppable` below.
- Moving a value transfers the destruction obligation to the new owner; a moved-from name is
  never destroyed. If only some paths move it, a hidden flag tells whether it is still there.
- If one field was moved, the others are still destroyed.
- The parameters that a function owns end after its variables, the last one first.
- `return`, `break`, `continue` and an error destroy what they leave, from the inside to the
  outside. A `finally` block runs after the end of the values of its `try`, and before the end of
  those around. The returned value is computed first.
- An assignment computes the new value, destroys the old one, then stores the new one.
- A loop that moves its elements destroys those that it did not reach.
- A value without a name ends with its statement. If a view reads it, it lasts until the end of the
  block. The names of a `match` own their part of a new value, or of a variable given with
  `match (move x)`. The parts without a name end with the `match`.

`rob_ownership` finds these places once a file has no error, and gives them to
[the next stage](mir.md).

**`Droppable`.** A class that implements this interface writes what happens at the end of its objects:

```rob
class Lock : Droppable {
    path: String;

    Lock(path: String) {
        this.path = path;
    }

    override mut fun drop(): Unit { println("unlock ${path}"); }
}

fun main(): Unit {
    lock: Lock = Lock("data");
    println("work");
}   // unlock data
```

- The compiler calls `drop` wherever it destroys the object, before the fields. A program cannot call
  it, so it runs once.
- `drop` cannot throw. A panic ends the program without the `drop` of what still
  exists; so does the end of the program for a constant or a static field.
- Nobody can take a field out of the object, with `move`, a pattern or a `move fun`: `drop` needs all
  of them. A `mut fun` still can, if it puts another value there.
- The class cannot be `Copy`, and the compiler does not write its `clone`: the two objects would
  release the same thing.
- An object has one `drop`: that of a base class cannot be `open`, and a subclass cannot be
  `Droppable` if its base class is not. A field with its own `drop` does the same. An `enum` cannot
  be `Droppable`, but its values can.
- What `drop` uses counts where an object can be destroyed: a `Cell` that it changes cannot be lent
  there (§ 3.2), and a thread cannot destroy an object whose `drop` uses what belongs to another one.

```rob
fun writeReport(path: String): Unit throws IoError {
    mut file: File = try File.create(path);     // acquires the handle
    try file.writeLine("done");
    // 'file' goes out of scope here -> handle closed automatically
}
```

---

## 7. Inferred lifetimes

Rob performs the region/lifetime analysis that guarantees no reference outlives the value it
points into. **This analysis is entirely internal.** There is no lifetime syntax in the
language: no named lifetimes, no `'a`, nothing generated for the user to accept.

- A return type `T` is owned. A borrowed result is written `view T`, for example
  `fun first(items: List<T>): view T`, and the compiler proves it does not dangle.
- When several parameters could be the source, the signature names it: `view(items) T`.
- Views cannot be stored in fields or collections in v1, so regions are inferred inside one
  function body at a time.

### 7.1 When inference cannot prove safety

If the compiler cannot prove a value lives long enough, it does **not** ask the programmer
to write a lifetime. It says what is wrong, and offers changes that solve it:

```
error[E0402]: 'name' cannot be given away: it belongs to the object
  fix: return 'view String'
  fix: give a copy: 'name.clone()'
```

- **Another signature:** `move`, `mut`, `mut fun`, `view T`, or one more source for a view.
- **A copy:** `.clone()`, if the type is `Clonable`.
- **`shared`:** the value stays alive for all its users, which are then counted.

Only a missing or useless marker, such as `move` in a call, is fixed without a review.

This keeps the promise absolute: **a Rob programmer never reads or writes a lifetime.** The
escape hatch is always `shared` or a clearer ownership shape, never annotation.

> This inference is the project's headline technical risk. If real programs push too much
> code into the `shared` fallback, the model degrades toward reference counting everywhere.
> Measuring the inference success rate on real programs is a gating concern tracked outside
> this document.

---

## 8. Concurrency and data-race freedom

Data-race freedom falls out of ownership, at compile time:

- **Moving into a task** transfers ownership: a value sent to another thread is no longer
  accessible on the sender, so two threads never hold a mutating path to the same value.
- **Sharing across threads** requires a `shared` value. Its refcount is atomic (§ 3.1), and mutation
  still goes through a `Mutex` or an `Atomic` (§ 3.2).
- A value that is safe to send to another thread is **inferred** (`Sendable`); sending another one is
  a compile error (E0414), not a runtime hazard.

**What can go to a thread.** Nothing is declared, except the bound of a type parameter:
`<T: Sendable>`. A program cannot write `class A : Sendable`.

| Value | Given to a thread | Behind a `shared` handle |
|---|---|---|
| numbers, `String`, and the lists and objects made of them | yes | yes |
| `Atomic<T>` | yes | yes |
| `Mutex<T>` | if `T` can be given | if `T` can be given |
| `Cell<T>` | if `T` can be given | no |
| a lambda, a `Task` | no | no |
| an interface, an open class | if every class that it can be allows it | the same |

The lambda of `spawn` is written in the call, and the compiler also checks the `static` fields and the
constants that its code uses, even through other functions.

**Locks.** `Mutex.getMut` locks, and lends the content for one statement, like `Cell.getMut` (E0412).
The lock ends with the statement. The one of the condition of an `if` or of a `while` ends before the
body.

```rob
fun f(names: Mutex<List<String>>): Unit {
    names.getMut().add("a");                                    // locked, then free
    if (names.getMut().isEmpty()) { names.getMut().clear(); }   // free in the body
    for (name: String in names.getMut()) { println(name); }     // locked during the whole loop
}
```

- While a thread has a lock, it cannot take another one, whatever its type, call `spawn` or `join`,
  use `await` on a task, or destroy a task, whose end waits for its thread (E0413). So two threads
  never wait for the lock of each other, and a thread never waits for itself.
- `getMutWhen(ready)` waits until `ready` is true for the content. `ready` is tested each time another
  thread ends a statement that could change the content: there is no signal to send, so none
  can be forgotten. `waitFor(millis, ready)` stops waiting after some time.
- `Atomic` is for a single number. Each operation is seen by all the threads in the same order.

**`async` and `await`.** A function that can wait for a long time says `async`, and the code that calls
it writes `await`. So the reader sees where a function waits.

- `await f()` runs `f` and waits for its result. It starts no thread.
- `spawn(() -> f())` runs `f` in a new thread, and `await task` waits for it. The code before this
  `await` runs at the same time.
- `await` is allowed in an `async` function, in a `test` and in the lambda of a `spawn` (E0335). A
  function that is not `async` can call `spawn`, then `join`, which waits as `await` does.
- For now, each task has its own thread, even when it only waits: thousands of tasks work, not
  a million. Programs will not have to change if tasks share threads later.
- For now, an `async` function cannot return a view, nor yield.

**Parallel loops.** `parallel` before a `for` shares its turns between the cores of the computer. The
code after the loop starts once they are all done.

```rob
fun multiply(a: List<List<Double>>, b: List<List<Double>>, n: Int): List<List<Double>> {
    mut c: List<List<Double>> = List.filled(n, List.filled(n, 0.0));
    parallel for (i: Int in 0..n) {
        row: mut view List<Double> = c.getMut(i);   // the row of this turn, and of no other
        for (k: Int in 0..n) {
            for (j: Int in 0..n) { row.getMut(j) += a.get(i).get(k) * b.get(k).get(j); }
        }
    }
    return c;
}
```

- It reads a range, a `List` or an `Array` (E0338). With `mut`, each turn changes its own element:
  `parallel for (mut price: Double in prices) { price *= 1.2; }`.
- A turn reads what is around it if threads can share it, as behind a `shared` handle in the table above
  (E0414). It changes what it declares, an `Atomic`, a `Mutex`, and, in a list, only the element that
  has the number of the turn: `c.set(i, ...)` or `c.getMut(i)` (E0415).
- So a turn that needs the result of the one before is an error, and that loop is a normal `for`.
- The result does not depend on the number of cores, except for what goes through an `Atomic` or a
  `Mutex`, and for the order of what the turns print. If turns throw, the loop throws the error of the
  first one, as a normal loop does. Turns that come after it can have run.
- The compiler never makes a loop parallel by itself. Starting one costs a few microseconds, so it is of
  no use for a loop that is shorter than that.
- A parallel loop inside another one is a normal loop: the cores already work.
- A turn must not wait for what a later turn does, with `getMutWhen`: on one core, they run in order.

**A web server.** `HttpServer.listen` calls its lambda for one request at a time, in the thread that
called it. So the lambda follows the usual rules: it can change a variable from outside, without a
`Mutex`.

- After a panic, the client receives 500 and the server goes on. What the request had changed stays
  changed, and its memory is not freed.
- The program still stops, with the code 101, if the request had taken a value out of a place that stays
  after it and could have left it empty, if it had locked a `Mutex`, or if the panic is in another
  thread or in a `parallel for`. The client of that request receives 500 in the first two cases.

**Errors of a task.** The type of the task says which error its `await` can throw: `Task<Int, FetchError>`.
`Task<Int>` throws nothing. The lambda is then only a call, without `try`: the error goes in the task, and
appears at its `await`. If nobody waits for the task, its error is lost.

```rob
class FetchError : Error { override fun message(): String { return "failed"; } }
async fun size(name: String): Int throws FetchError {
    if (name.isEmpty()) { throw FetchError(); }
    return name.length();
}
async fun both(): Int throws FetchError {
    task: Task<Int, FetchError> = spawn(() -> size("first"));   // at the same time as the next line
    second: Int = try await size("second");
    return second + (try await task);
}
```

What the compiler does not see:

- `getMutWhen` waits without end if no thread makes its condition true. A program without `spawn`
  stops with a panic instead.
- The end of a `Task` waits for its thread. A function that destroys one, called while a lock is
  held, waits with the lock.

```rob
async fun parallelSum(move chunks: List<Buffer>): Long {
    // each chunk is MOVED into its task; no chunk is aliased across threads
    mut tasks: List<Task<Long>> = List.empty();
    for (move chunk: Buffer in chunks) {
        tasks.add(spawn(move () -> sumOf(chunk)));
    }
    mut total: Long = 0;
    for (move task: Task<Long> in tasks) { total += await task; }
    return total;
}
```

---

## 9. Worked examples

### 9.1 Move, Copy, clone side by side

```rob
data class Id(value: Long) : Copy;         // trivially copyable
data class Doc(id: Id, body: String);      // owns a String -> not Copy

fun demo(): Unit {
    a: Id = Id(1);
    b: Id = a;            // COPY: a still valid
    print(a.value);       // OK

    d1: Doc = Doc(Id(2), "hello");
    d2: Doc = d1;         // MOVE: d1 invalid
    // print(d1.body);    // ERROR: d1 was moved
    d3: Doc = d2.clone(); // explicit deep copy; d2 still valid
}
```

### 9.2 Shared graph with a weak back-edge

```rob
class Tree {
    mut children: List<shared Tree> = List.empty();
    parent: Cell<weak Tree?> = Cell(None);                    // non-owning back-reference, breaks the cycle

    mut fun addChild(child: shared Tree): Unit {
        children.add(child);
    }

    // 0 for the root.
    fun depth(): Int {
        up: shared Tree? = parent.get()?.get();
        return if (up == None) { 0 } else { up.depth() + 1 };
    }
}
```

### 9.3 Ownership error and its fix

```rob
// Does NOT compile: the return type is owned, but 'u.name' is borrowed from 'users'.
fun firstNameBroken(users: List<User>): String {
    u: view User = users.get(0);
    return u.name;
}

// Fix 1: return a view. The caller must keep 'users' alive and unmodified while using it.
fun firstName(users: List<User>): view String {
    u: view User = users.get(0);
    return u.name;
}

// Fix 2: return an owned copy.
fun firstNameOwned(users: List<User>): String {
    u: view User = users.get(0);
    return u.name.clone();
}
```

---

## 10. Open questions

- **MM-Open-1, Inference reach.** Region inference is the headline risk. The elision
  heuristics must be prototyped on real programs; the target is a high share of code needing
  no `shared` fallback. Below target, the fallback becomes "reference counting everywhere".
- **MM-Open-2, Shared mutation cells.** Settled: `Cell`, `Mutex` and `Atomic` (§ 3.2, § 4, § 8).
- **MM-Open-3, `weak` semantics.** Settled: `get()` gives a `shared T?` (§ 3.3).
- **MM-Open-4, Sendable inference.** Settled: inferred, without any declaration (§ 8).
- **MM-Open-5, `Copy` size limit.** Whether the linter warns when a large struct is declared
  `Copy` (silent expensive copies), and if so at what size threshold.
- **MM-Open-6, Self-referential values.** Whether any safe construct allows a value to hold a
  reference into itself, or whether these always require `shared`.

---

*Last updated: see git history. Any change to the memory model semantics **must** update
this file.*
