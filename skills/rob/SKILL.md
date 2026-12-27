---
name: rob
description: Write, review and fix Rob (.rob) code. Use for any task that touches Rob source.
---

# Writing Rob

Rob reads like Java or Kotlin, compiles to native code and has no garbage collector.
The compiler makes real programs.

Check every file you write, then run it:

```sh
rob new hello                 # makes a project in the folder `hello`
rob check path/to/file.rob
rob check --fix path/to/file.rob   # applies the fixes that need no review, then shows what remains
rob test path/to/file.rob     # runs each `test "name" { assert(...); }` of the file (an error, as in `try f()`, makes it fail)
rob run path/to/file.rob
rob fmt path/to/file.rob      # writes the file again in the style of the language
rob explain E0312             # the rule behind an error code, with two examples
```

From the `roblang` repository, `rob` is `cargo run -q -p rob_cli --`. In a folder with a `rob.toml`
(`name = "hello"`), these commands need no file: they read all of `src`, and the program starts in
`src/main.rob`.

The package of a file is its folder: `src/app/user.rob` starts with `package app;`, and a file
directly in `src` has no package. The files of a package see each other. From another package, write
`import app.User;`, `import app.*;` or `import app.User as Customer;`. The standard library needs no
import. A `private` declaration is only for its file.

`check` exits with 0 if it finds no errors, 1 if there are some, and 2 if the command itself
failed.
With `--json` before the path, each error is one line of JSON. A fix marked `safe` can be
applied as is. `docs/diagnostics.md` describes the format and the error codes.

## Do not write

| Habit | Rob |
|---|---|
| `var x = 1`, `val x = 1` | `x: Int = 1;` or `mut x: Int = 1;` |
| `String name` | `name: String` |
| `&x`, `&mut x`, `'a` | `f(x)`, `f(mut x)`; lifetimes do not exist |
| `void f()`, `fn f() -> Int` | `fun f(): Unit`, `fun f(): Int` |
| `extends`, `implements` | `class Dog : Animal, Runner` |
| `a ? b : c` | `if (a) { b } else { c }` |
| `i++`, `for (;;)` | `i += 1`, `for (i: Int in 0..n)` |
| `a[i]`, `a[i] = b`, `a[i] += 1` | `a.get(i)`, `a.set(i, b)`, `a.getMut(i) += 1` |
| `do { ... } while (a);` | `while (true) { ... if (!a) { break; } }` |
| `a & (b == c)`, `(a & b) == c` | `a & b == c` means `(a & b) == c`; no `&` or `\|` on `Bool` |
| `new User("Ada")` | `User("Ada")` |
| `Result<T, E>`, `f()?` | `throws E`, `try f()` |
| `null`, `x != null` | `None`, `x != None` |
| `x -> x + 1` | `(x: Int) -> x + 1` |

Semicolons are mandatory. Every binding has a written type. Only the last expression of a
block has no semicolon, when it is the value of the block: `if (a) { 1 } else { 2 }`.

One arm can have several patterns, without names: `1 | 2 -> ...`. A `match` must cover every case; arms with a condition do not count. `x: Int;` must receive a
value on every path before it is read.

Functions can be overloaded if their parameter types differ. A local can hide one of an outer
block, but not of the same block. Outside its enum, a variant is written `Shape.Circle`,
also in patterns. Only `Some` and `None` stand alone.

## Ownership

```rob
fun size(items: List<Int>): Int { return items.size(); }          // reads
fun fill(mut cache: Map<Int, Long>): Unit { cache.put(1, 1); }    // modifies
fun send(move buffer: Buffer): Unit { }                           // takes ownership
```

```rob
size(items);
fill(mut cache);      // 'cache' must be declared 'mut'
send(move buffer);    // 'buffer' cannot be used afterwards
```

- Temporaries need no `move`: `send(Buffer.ofSize(16))`.
- Constructors take ownership: `Person(move name, 36)`.
- `b: Buffer = a;` moves `a`, unless its type is `Copy`. A `shared` handle is copied.
- Only an owner can give a value away. From a parameter, a field, a loop element or `get`, use
  `.clone()`. A `mut fun` can take a field if it puts another value in it.
- Lambda parameters, loop elements and pattern bindings borrow.
- To change the elements of a collection: `for (mut x: T in mut xs) { ... }`.
- To consume a collection: `for (move x: T in move xs) { ... }`.
- An escaping lambda that captures non-`Copy` values is written `move () -> ...`.
- Methods that change `this` are `mut fun`. The receiver must be `mut` and takes no marker.
- One call cannot change a value and read it: write `log.add(log.last().clone())`.

```rob
public class Counter() {
    private mut count: Int = 0;
    public mut fun increment(): Unit { count += 1; }
    public fun value(): Int { return count; }
}
```

## Generics

```rob
public fun largest<T: Comparable>(a: T, b: T): T { return if (a > b) { a } else { b }; }

best: Int = largest(1, 2);           // no '<Int>': it is found from the arguments and 'best'
names: List<String> = List.empty();  // never 'List.empty<String>()'
```

- `T` only has the members of its bounds, and `toString()`. Add what the body needs:
  `T: Comparable + Clonable`.
- `T: Numeric` allows `+ - * / %`; `T: Comparable` allows `<`.

## Inheritance

```rob
public class Dog(name: String) : Animal(name.clone()), Comparable {
    public override fun speak(): String { return "woof"; }        // 'open fun' in Animal
    public fun compareTo(other: Dog): Int { return name.compareTo(other.name); }
}
```

- A base class must be `open` or `abstract`, and cannot have a base class itself. Prefer
  interfaces.
- `class Dog(name: String, age: Int) : Animal(move name)`: `name` goes to the base class, and is not
  a field of `Dog`.
- Redefining a method of the base class needs `open` there and `override` here.
- A field implements a method without parameters: `class ParseError(message: String) : Error;`.
- The compiler writes `clone`, `equals`, `hash` and `toString`. Every field must then implement
  the same interface.

## Views

`T` is owned and `view T` is borrowed. Name the source when several parameters are borrowed:

```rob
fun find(users: Map<String, User>, key: String): view(users) User? {
    return users.get(key);
}
```

If the result can come from several, name them all: `view(a, b) String`. A method lends a part of
`this` if it names nothing: write `view(this, other) T` to lend an argument too.

`get` lends an element to read it, `getMut` (a `mut view T`) to change it in place:
`accounts.getMut(0).deposit(10);`. A `Cell` has `getMut` too, for one statement only. The code that it
runs cannot use a cell of the same type.

Views cannot be stored in fields or collections. Return an owned value, store an index, or
use `shared`.

## Collections

`List`, `Map`, `Set` and `Queue` (adds and removes at both ends).

`Array<Int, 8>` has a fixed size, which is a part of its type. Java's `int[]` is a `List<Int>`, or an
`Array` if its size is known when you write the code:

```rob
fun total<N: Size>(values: Array<Int, N>): Int { return values.sum(); }    // any size

fun start(): Array<Array<Int, 9>, 9> {
    mut board: Array<Array<Int, 9>, 9> = Array.filled(Array.filled(0));
    board.getMut(2).set(4, 7);
    return board;
}
```

```rob
groups.getOrPut(name.clone(), () -> List.empty()).add(1);    // Java: computeIfAbsent
for (entry: (String, List<Int>) in groups) { println(entry.0); }    // reads a map in place
for (key: String in groups.keys()) { groups.getMut(key)?.add(1); }
event: Event? = queue.removeFirst();
```

To make a class work in a `for`, write `each`. `yield` gives one element, `yield each` all those of
another collection. The call only goes in a `for`, never in a variable:

```rob
class Team(names: List<String>) : Iterable<String> {
    public fun each(): yields view String { yield each names; }     // Java: iterator()
}

fun evens(limit: Int): yields Int {
    for (i: Int in 0..limit) { if (i % 2 == 0) { yield i; } }
}
```

`Map.put` and `Map.remove` give the old value, as a `T?`.

## Sharing

- `shared T` is a reference-counted heap value, read-only through its handles.
- Use `Cell<T>` for a field that must change through a `shared` value.
- `spawn(move () -> work(copy))` runs code in a new thread, and `join()` waits for its result. What
  several threads change goes in a `Mutex<T>`, or in an `Atomic<T>` for a number: a `Cell` is refused.
  `names.getMut().add(x)` locks for one statement, and a statement can have one lock. Copy each
  `shared` handle in a variable for the lambda. `queue.getMutWhen((q: Queue<Int>) -> !q.isEmpty())`
  waits for a change.
- An `async fun` is called with `await f()`, or `try await f()` if it throws, only from an `async fun`,
  a `test` or the lambda of `spawn`. `async fun main` is allowed. To run several at the same time:
  `task: Task<Int, MyError> = spawn(() -> f());`, without `try` nor `await` in the lambda, then
  `try await task`. `Task<Int>` is for work that throws nothing. `try await Http.get(url)` reads a web
  page, and throws an `HttpError`.
- `System.arguments()` is the list of the arguments, without the name of the program, and
  `System.env("PORT")` a variable of the environment: a `String?`. `main` has no parameters.
  `rob run a.rob -- x y` gives two arguments.
- `try HttpServer.listen(8080, (request: HttpRequest) -> answer(mut app, request))` is a web server. It
  never ends, and throws an `HttpError` if it cannot use the port. It answers one request at a time, so
  `answer` can change `app` without a `Mutex`. Use `request.method`, `path`, `body`, `parts()`,
  `param("q")` and `header("Accept")`, and give `HttpResponse(200, text, "application/json")`. After a
  panic, the client receives 500 and the server goes on. A test calls `answer` with
  `HttpRequest("GET", "/tasks")`, and compares the result with `==`: both are data classes. The
  request ends after the answer: `request.clone()` keeps one.
- Use `weak T` for back-references. Cycles of `shared` values leak. `weak(object)` makes one, and
  `get()` reads it: a `shared T?`, which is `None` once the object is destroyed.
- Do not add `shared` or `.clone()` only to silence an error. First check whether the
  parameter should borrow or take ownership.

## Absence and errors

- `T?` means the value may be absent. Use `match`, `?.` or `?:`. Avoid `!!`.
- A function type can throw: `(String) -> Response throws ApiError`. The lambda then uses `try` as a
  function does. The lambdas of `map`, `filter` and the like cannot throw: use a `for` loop.
- "Not found" returns `T?`. "Could not do it" throws.

```rob
public fun parse(text: String): Int throws ParseError {
    if (!text.isNumeric()) { throw ParseError("not a number: ${text}"); }
    return text.toInt();
}

public fun main(): Unit {
    try {
        n: Int = try parse("42");     // every call that can throw is marked 'try'
        println("${n}");
    } catch (e: ParseError) {
        println(e.message());
    }
}
```

## Types

- There is no implicit numeric conversion: `n.toLong()`.
- Sum types are `enum`s and are read with `match`.
- `type Handler<S> = (mut S, Int) -> String;` gives a short name to a long type. It is only for types:
  write `List.empty()`, not `Users.empty()`.
- `data class Point(x: Int, y: Int) : Copy;` is duplicated instead of moved. Every field
  must be `Copy`.

## Where to look

- Complete programs: `examples/`
- Exact syntax: `docs/grammar.md`
- Ownership rules: `docs/adr/0002-parameter-modes-and-views.md`
- Standard library: `std/`. It only has signatures, for a small set of types. Do not invent
  other methods, and say so when you need one.
