# The middle representation (MIR)

Once a program has no error, `rob_mir` rewrites it as simple steps, close to what a machine does.
`rob_codegen` turns them into LLVM code (#29 to #34), without any rule of the language to know.

`rob mir file.rob` prints the MIR of a program. It is made for the people who work on the compiler.

## An example

```rob
fun show(move names: List<String>, isSorted: Bool): Unit throws Empty {
    if (isSorted) {
        println(try first(move names));
    }
}
```

```
fun show(names: List<String>, isSorted: Bool): Unit throws Empty
    gone: Bool
    _4: Empty
    _5: String
    _6: &String
    _7: Unit
  b0:
    gone = false
    if isSorted goto b1 else b4
  b1:
    gone = true
    _5 = first(move names) -> b2, error _4 -> b5
  b2:
    _6 = &_5
    _7 = std println(_6) -> b3
  b3:
    drop _5
    goto b4
  b4:
    drop names unless gone
    return
  b5:
    throw move _4
```

`try` became an error edge, from `b1` to `b5`. `names` is given away on one path only, so a flag
says whether `drop` still has something to destroy at the end. The result of `first` has no name in
the source, and is destroyed at the end of its statement.

## What a program contains

- **Types.** The classes and the enums of the values, with their fields. Those of the base class
  come first, so that an object can be used as one of its base class. `fun` names the methods that
  the program writes among `clone`, `equals`, `hash` and `toString`: the compiler writes the others.
- **Virtual methods and objects.** `virtual Shape.area` is a method that is called without knowing
  the class of the object. `object Circle` is a class used that way, with the function that it runs
  for each of these methods. If the class gives another type than the interface says, a function such
  as `Circle.copy as &Shape` calls the one of the class and changes its result.
- **Functions.** Each version of a generic function is a separate one, such as `Stack<Int>.push`. So
  are the constructors (`Stack<Int>.new`), the lambdas (`main.lambda1`) and the methods that an
  interface requires and that a field gives. Only the functions that can run from the declarations
  of the file are there.
- **Globals.** The constants and the `static` fields, each with a function that gives its value
  (`value of LIMIT`). They get it before `main` starts, each one after those that it needs.

## Functions

A function has numbered locals. The first one, `result`, receives the result. The parameters come
next, then what a lambda keeps from the function around, between `[` and `]`.

The type of a local says what it holds: a value (`User`), the address of a value that belongs to
someone else (`&User`, `&mut User`), the reader of a loop
(`each &User`), a call that yields (`each Int`) or the body of
the loop that receives its values (`body(Int)`). An optional value or a
tuple can hold addresses: `&User?` is an optional address, and `&(User?)` the address of an optional
value.

A **place** is a local or a global, and a path to one of its parts:

| Written | Meaning |
| --- | --- |
| `user.name` | a field |
| `pair.0` | a part of a tuple |
| `user!` | the content of an optional value that exists |
| `shape.Rect.0` | a value of a variant |
| `user^` | what an address, or a `shared` handle, leads to |

The code is a graph of **blocks**. The statements of a block run in order, then its last line says
where to go.

| Statement | Meaning |
| --- | --- |
| `a = b` | copies a plain value, or an address |
| `a = move b` | moves the value: `b` must not be used after |
| `a = &b`, `a = &mut b` | borrows |
| `a = share b` | copies `shared` and `weak` handles, and counts them |
| `a = convert b` | the same value with another type: optional, an interface, a base class |
| `a = cast b` | a more precise type, after a test |
| `a = b is Rect`, `a = b is Some` | tests |
| `a = empty object` | memory for an object, whose fields are given next |
| `a = each f(b)` | keeps a call of a function that yields, for the loop that follows |
| `a = each std parallel(b)` | the same for a `parallel for`: `b` is its range or its list |
| `leave a` | the loop ends before its function that yields: this one must stop |
| `drop a` | destroys the value |
| `drop m` of a type `lock(T)` | unlocks a `Mutex<T>`. `std Mutex<T>.lock` gives this value |
| `drop a unless gone` | the same, only if `gone` is false |
| `drop a except a.b` | destroys the other parts |
| `drop a except a.b if gone` | without `a.b` only if `gone` is true |

| End of a block | Meaning |
| --- | --- |
| `goto b1`, `if a goto b1 else b2` | |
| `a = f(b) -> b1, error e -> b2` | calls, then goes to `b1`, or to `b2` with the error in `e` |
| `a = next b -> b1, end b2` | the next element of a loop, or `b2` after the last one |
| `return`, `throw move e` | |
| `panic "..."` | stops the program |

A call names what it runs: a function of the program, `std` for one that the compiler or the
standard library gives, `native` if its code is in C, `virtual` if it depends on the object, or `call` for a lambda.

## What the translation decides

- A method is `virtual` only if the object can be of another class than the one that is known.
- A constructor contains the one of the base class, or the one that `this(...)` calls. With several,
  the name says the types: `User.new(String, Int)`.
- `finally` is copied at each exit of its `try`.
- A lambda borrows what it uses, and `move` gives it the values. A `Copy` value that nothing changes
  is copied.
- A function that yields receives the body of the loop as its last parameter, and calls it for each
  `yield`. The answer is `false` if the loop stops: the function then destroys what it owns and
  returns. `rob_codegen` turns the blocks of the loop into this function.
- The body of a `parallel for` is such a function too, that several threads call. Each thread has its
  own copy of the locals that the turns write and that the function around reads: only the compiler
  makes some, for an error.
- Default values are written at the call.
- A variable that only reads `shared` handles is not one more owner, in a function that destroys
  nothing and only calls functions like it: `a = convert b` replaces `a = share b`, and there is no
  `drop a`.
- The order of the `drop` comes from `rob_ownership`. See
  [the memory model](memory-model.md).

## The checks

`rob_mir::verify` reads the result again, without trusting the translation. It follows each local on
every path, and reports a problem if:

- a value is used before it exists, or after it was moved or destroyed;
- a value that the function owns is still there at the end;
- a value is destroyed twice, or replaced without being destroyed;
- a flag of a `drop` does not match what happened.

A problem is a bug of the compiler, not of the program. The tests of `rob_mir` run it on the
reference programs and on those of the memory model, then remove and double each `drop` to make sure
that it finds the mistake.

## What is not translated yet

`rob mir` names what is missing and stops with the code 2: a
default value that is not a constant, or that is for a `mut` parameter, and a `move` lambda that
takes a part of an optional value.
