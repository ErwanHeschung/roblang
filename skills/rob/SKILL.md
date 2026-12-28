---
name: rob
description: Write, review and fix Rob (.rob) code. Use for any task that touches Rob source.
---

# Writing Rob

Rob reads like Java or Kotlin, compiles to native code and has no garbage collector. You have seen
little Rob code: do not guess, ask the tools.

```sh
rob new hello          # makes a project. In its folder, the commands below need no file
rob check a.rob        # finds the errors. --fix writes the missing mut and move, --json is for tools
rob test a.rob         # runs each `test "name" { ... }`
rob run a.rob -- x y   # makes the program and runs it, with two arguments
rob fmt a.rob          # writes the file again in the style of the language
rob doc List.get       # what the standard library has: a type, a method or a function
rob explain E0312      # the rule behind an error code, with two examples
```

Write a file, then repeat `rob check` until it is right: an error says what to write. `check` exits with
0 without errors, 1 with some, and 2 if the command failed. From the `roblang`
repository, `rob` is `cargo run -q -p rob_cli --`.

## Do not write

| Habit | Rob |
|---|---|
| `var x = 1`, `val x = 1` | `mut x: Int = 1;`, `x: Int = 1;` |
| `String name`, `x -> x + 1` | `name: String`, `(x: Int) -> x + 1` |
| `&x`, `&mut x`, `'a` | `f(x)`, `f(mut x)`; lifetimes do not exist |
| `void f()`, `fn f() -> Int` | `fun f(): Unit`, `fun f(): Int` |
| `extends`, `implements`, `new User()` | `class Dog : Animal, Runner`, `User()` |
| `a ? b : c` | `if (a) { b } else { c }` |
| `i++`, `for (;;)`, `do { } while (a)` | `i += 1`, `for (i: Int in 0..n)`, `while (true) { ... break; }` |
| `a[i]`, `a[i] = b`, `a[i] += 1` | `a.get(i)`, `a.set(i, b)`, `a.getMut(i) += 1` |
| `null`, `x!!` | `None`, then `match`, `?.` or `?:` (`x ?: panic("why")`) |
| `Result<T, E>`, `f()?` | `throws E`, `try f()` |
| `(Int) x`, `x as Int` | `x.toInt()`: no number changes its type alone |
| `List.empty<Int>()` | `xs: List<Int> = List.empty();` |

Every variable has a written type, in loops and lambdas too. Every statement ends with `;`, except the
last expression of an `if` or `match` block, which is its value. A number is an `Int` only where one is expected:
`List.of(1, 2)` alone is a `List<Long>`. `&` and `|` are for numbers only.

## Ownership

A value has one owner. A class can contain itself: `next: Node?`. A parameter reads (`x: T`), modifies (`mut x: T`) or takes (`move x: T`), and the
call says it too.

```rob
class Counter(name: String) {
    private mut count: Int = 0;

    mut fun add(n: Int): Unit { count += n; } // changes `this`
    fun value(): Int { return count; }
}

fun total(items: List<Int>): Int { return items.sum(); }
fun fill(mut items: List<Int>): Unit { items.add(3); }
fun close(move counter: Counter): Int { return counter.value(); }

test "ownership" {
    mut items: List<Int> = List.of(1, 2);
    fill(mut items); // `items` must be `mut`
    for (mut item: Int in mut items) { item *= 2; } // changes the elements

    mut counter: Counter = Counter("a"); // a class that is made here needs no `move`
    counter.add(total(items)); // nothing before `counter`
    assert(close(move counter) == 12); // `counter` is gone
}
```

- `b: T = a;` moves `a`, unless its type is `Copy`: numbers, `Bool`, `Char`, `data class P(x: Int) : Copy;`.
- Only an owner gives a value away. From a parameter, a field, a loop or `get`, write `.clone()`.
  A `mut fun` can take a field if it puts another value in it.
- `for (move x: T in move xs)` empties a collection. A lambda that is kept, and uses variables from
  outside, is written `move () -> ...`.
- One call cannot change a value and read it: put what it reads in a variable first.
- `class Conn(id: Int) : Droppable { override mut fun drop(): Unit { ... } }` runs `drop` by itself when
  the object is destroyed. Never call it.
- `private native fun getenv(name: String): String?;` calls C. Only numbers, `Bool`, `String`, `Pointer`
  and lambdas that C runs at once. What C gives is `String?` or `Pointer?`. C writes where there is `mut`.
  `rob bind sqlite3.h sqlite3_open` writes it. `rob.toml` needs `[native]` and `libraries = ["sqlite3"]`.
- Do not add `.clone()` or `shared` only to silence an error: first ask who should own the value.

## Types

```rob
interface Shape {
    fun area(): Double; // with a body: the default
}

// The parameters are fields, public unless `private`.
class Square(side: Double) : Shape {
    override fun area(): Double { return side * side; }
}

open class Animal(name: String) { // `open` to have subclasses, one level only
    open fun speak(): String { return "..."; }
}

class Dog(name: String) : Animal(move name) {
    override fun speak(): String { return "woof"; }
}

enum Event { Click(x: Int, y: Int), Key(code: Int), Quit }

fun describe(event: Event): String {
    return match (event) { // all cases; `move x` takes parts
        Event.Click(x, _) if x < 0 -> "outside",
        Event.Click(x, y) -> "${x},${y}",
        Event.Key(13 | 32) -> "action",
        Event.Key(_) | Event.Quit -> "other"
    };
}

fun largest<T: Comparable + Clonable>(a: T, b: T): T {
    return if (a > b) { a.clone() } else { b.clone() };
}

test "types" {
    shapes: List<Shape> = List.of(Square(2));
    assert(shapes.get(0).area() == 4);
    assert(Dog("Rex").speak() == "woof" && Dog("Rex").name == "Rex");
    assert(describe(Event.Click(1, 2)) == "1,2" && describe(Event.Key(32)) == "action");
    assert(largest("a", "b") == "b");
}
```

- The compiler writes `clone`, `==`, `hash` and `toString` if every field has them.
- `type Handler<S> = (mut S, Int) -> String;` names a long type. Functions can be overloaded.

## Absence and errors

"Not found" is a `T?`. "Could not do it" throws an error that the type of the function names.

```rob
class ParseError(message: String) : Error;

fun parse(text: String): Int throws ParseError {
    return text.toIntOrNone() ?: throw ParseError("not a number: ${text}");
}

fun sum(texts: List<String>): Int throws ParseError {
    mut sum: Int = 0;
    for (text: String in texts) { sum += try parse(text); } // `try` at each call that can throw
    return sum;
}

test "errors" {
    assert((try sum(List.of("1", "2"))) == 3); // an error makes the test fail
    try {
        try parse("x");
        assert(false);
    } catch (e: ParseError) {
        assert(e.message() == "not a number: x");
    }
    names: List<String> = "a,b".split(",");
    first: String? = if (names.isEmpty()) { None } else { names.get(0).clone() };
    size: Int = first?.length() ?: 0;
    if (first != None) { assert(first == "a" && size == 1); }
}
```

The lambdas of `map`, `filter` and the like cannot throw: use a `for`. `main` cannot throw either.

## Collections and views

`view T` is a part of something else, that you only read: a function can return it, but no field and no
collection can keep it. Return a copy or an index instead, or use `shared`.

```rob
fun longest(names: List<String>, other: Int): view(names) String { // says where it comes from
    mut best: Int = 0;
    for (i: Int in 0..names.size()) {
        if (names.get(i).length() > names.get(best).length()) { best = i; }
    }
    return names.get(best);
}

// `each` makes `for` work.
class Team(names: List<String>) : Iterable<String> {
    override fun each(): yields view String { yield each names; }
}

test "collections" {
    names: List<String> = List.of("Ada", "Linus");
    assert(longest(names, 0) == "Linus");
    mut sizes: Map<Int, List<String>> = Map.empty();
    for (name: String in Team(move names)) {
        sizes.getOrPut(name.length(), () -> List.empty()).add(name.clone());
    }
    for (entry: (Int, List<String>) in sizes) { assert(entry.0 == entry.1.get(0).length()); }
    large: List<Int> = sizes.keys().filter((n: Int) -> n > 3).map((n: Int) -> n * 10);
    assert(large == List.of(50) && sizes.get(9) == None);
    mut board: Array<Array<Int, 3>, 3> = Array.filled(Array.filled(0)); // a size that never changes
    board.getMut(1).set(2, 7);
}
```

## Sharing, threads and servers

```rob
class Node(name: String) {
    parent: Cell<weak Node?> = Cell(None); // `weak` for what goes back up: no leak
}

async fun double(n: Int): Int { return n * 2; }

fun answer(mut visits: Map<String, Int>, request: HttpRequest): HttpResponse {
    visits.getOrPut(request.path.clone(), () -> 0) += 1;
    return HttpResponse(200, request.param("q") ?: "nothing", "application/json");
}

fun serve(): Unit { // from `main`. One request at a time, so no lock
    mut visits: Map<String, Int> = Map.empty();
    port: Int = System.env("PORT")?.toIntOrNone() ?: 8080;
    try {
        try HttpServer.listen(port, (request: HttpRequest) -> answer(mut visits, request));
    } catch (e: HttpError) {
        Log.error(e.message()); // `LOG_LEVEL=debug` shows all
    }
}

test "sharing" {
    root: shared Node = shared Node("root"); // counted, read-only
    child: shared Node = shared Node("child");
    child.parent.set(weak(root)); // a `Cell` changes through `shared`
    assert(child.parent.get()?.get()?.name == "root");

    names: shared Mutex<List<Int>> = shared Mutex(List.empty()); // between threads, not a `Cell`
    copy: shared Mutex<List<Int>> = names;
    task: Task<Unit, Nothing> = spawn(move () -> copy.getMut().add(1)); // locks for one statement
    task.join();
    assert(names.get().size() == 1 && await double(2) == 4);
    mut out: List<Int> = List.filled(9, 0);
    parallel for (i: Int in 0..9) { out.set(i, i); } // on all the cores: changes only the place `i`
}
```

## Files

`src/app/user.rob` starts with `package app;`, and a file directly in `src` has no package. Files of a
package see each other. Elsewhere: `import app.User;`, `import app.*;` or
`import app.User as Customer;`. The standard library needs no import, and `rob add <git address>` adds
a package. The program starts in `src/main.rob`, with `fun main(): Unit`, or `Int` for an exit
code. `System.arguments()` has its arguments.

Rob's repository has `docs/` and `examples/`. If `rob doc` does not show a method, it does not exist: say so.
