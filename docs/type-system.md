# Rob Type System

> **Status:** living document. This file specifies the semantics of Rob's type system.
> The **syntax** it refers to is defined in [`grammar.md`](grammar.md); this file defines
> what the well-formed programs *mean* to the type checker.
>
> **Issue:** [#2 Specify the type system](https://github.com/ErwanHeschung/roblang/issues/2)
> **Scope:** primitives, classes, interfaces, monomorphized generics, explicit types
> everywhere (no inference).
>
> The **memory model** (value vs `shared`, move semantics, lifetimes) is specified
> separately in `memory-model.md`; this file only touches memory semantics where they
> affect typing (identity, equality).

---

## 0. Design principles

1. **Static.** Every expression has a type known at compile time. No runtime type
   information is required for dispatch in the default (non-virtual) case.
2. **Nominal.** Types are equal by name, not by shape. Two classes with identical fields
   are distinct types. Interface conformance is declared, never structural.
3. **Explicit.** Every declaration (local, field, parameter, return, loop element) carries
   a written type. There is no `var` and no declaration-site type inference (see § 6).
4. **Monomorphized.** Generics are compiled by specialization, not erasure (see § 5). A
   type parameter behaves, after compilation, exactly like the concrete type it was
   instantiated with.
5. **Null-safe by construction.** A type `T` never contains the absence of a value; absence
   is a separate type `T?`, which is sugar for the ordinary enum `Option<T>` (see § 4).

---

## 1. Primitive types

Primitives are value types with a fixed size and no identity. They are always copied,
never aliased, and never absent (only `T?` can be absent).

### 1.1 Integers

Signed, two's complement, fixed width. No unsigned types in v1.

| Type | Width | Range |
|------|-------|-------|
| `Byte` | 8-bit | -128 .. 127 |
| `Short` | 16-bit | -32 768 .. 32 767 |
| `Int` | 32-bit | -2 147 483 648 .. 2 147 483 647 |
| `Long` | 64-bit | -2^63 .. 2^63 - 1 |

Overflow of a signed integer operation is a **checked error in debug builds** (panic) and
**wraps two's-complement in release builds**, mirroring the safety/performance split of a
systems language. Explicit wrapping/saturating/checked operations are provided as methods
in the standard library (`addWrapping`, `addChecked`, ...), not as operators.

A division by zero is a panic in every build. The result of `/` goes towards zero, and that of `%`
has the sign of the left side: `-7 / 2` is `-3` and `-7 % 2` is `-1`.

**Bits.** `&`, `|`, `^`, `~`, `<<`, `>>` and `>>>` work on two integers of the same type, as in
Java, except that:

- `a & b == c` means `(a & b) == c`. In Java it means `a & (b == c)`, which is a common trap.
- They do not accept a `Bool`: write `&&`, `||` and `!=`.
- `Byte` and `Short` stay what they are. Java makes an `Int` first, so `b >>> 1` differs there when
  `b` is negative.

The right side of a shift is an `Int`, and the result has the type of the left side. `>>` keeps the
sign, and `>>>` puts zeros on the left. The bits that go out are lost, without a panic. Only the last
5 bits of the number of steps count for an `Int`, and 6 for a `Long`: `x << 33` would be `x << 1`. If
that number is written in the code, it is an error; a calculated one, such as `x >>> -n`, is
accepted.

`0xFFFFFFFF` can be an `Int`: it writes its 32 bits, so it is `-1`. The same goes for the 64 bits of a
`Long`, but not for a `Byte`, where `b & 0xFF` would only be `b`.

### 1.2 Floating point

IEEE 754 binary floating point.

| Type | Width | Standard |
|------|-------|----------|
| `Float` | 32-bit | IEEE 754 binary32 |
| `Double` | 64-bit | IEEE 754 binary64 |

`Float`/`Double` follow IEEE semantics for `NaN`, infinities, and signed zero. Equality on
floats is IEEE equality (`NaN != NaN`); this is the one primitive whose `==` is not
reflexive, and the linter warns on direct float equality.

### 1.3 Boolean, character, unit

| Type | Meaning |
|------|---------|
| `Bool` | `true` or `false`. Not convertible to/from integers. |
| `Char` | A **Unicode scalar value** (`U+0000 .. U+10FFFF`, excluding surrogates), 32-bit. A single `Char` can hold any code point, including emoji. |
| `Unit` | The type with exactly one value, written `()`. The result type of a function that returns nothing meaningful (the equivalent of `void`). A function with no declared return type returns `Unit`. |

`String` is **not** a primitive: it is a standard-library value type holding UTF-8 bytes.
Because `Char` is a Unicode scalar and `String` is UTF-8, indexing a `String` by `Char` is
not O(1) and is therefore not provided by `[]`; iteration yields `Char` values decoded from
the UTF-8 sequence.

### 1.4 `Nothing` (bottom type)

`Nothing` is the type with **no values**. It is the result type of expressions that never
produce a value: `return`, `break`, `continue`, an infinite loop, or a call that always
diverges. `Nothing` is a subtype of every type (§ 4.3), which is what makes

```rob
name: String = maybe() ?: return "";
```

type-check: the right operand of `?:` has type `Nothing`, assignable to `String`.

---

## 2. Literal typing

Literals are the one place where a value's type is not written explicitly, so their typing
rules must be pinned down precisely. **This is not declaration-site inference** (§ 6): the
declaration's type is still mandatory. It only decides which primitive type a bare literal
denotes.

### 2.1 Default types

An unsuffixed literal used with **no expected type** takes its default:

| Literal | Default type |
|---------|--------------|
| `42`, `0xFF`, `0b1010` | `Long` (64-bit) |
| `3.14`, `6.022e23` | `Double` (64-bit) |
| `'a'`, `'\u{1F600}'` | `Char` |
| `"text"` | `String` |
| `true`, `false` | `Bool` |
| `None` | `Nothing?`, assignable to any `T?` (§ 4) |

### 2.2 Context coercion

When a **numeric literal** appears where a specific primitive numeric type is expected (a
declaration with a written type, an argument to a typed parameter, an assignment target),
the literal takes that expected type **if the value is representable in it**; otherwise it
is a compile error.

```rob
count: Int = 0;         // literal 0 typed as Int, not Long
ratio: Float = 1.5;     // literal 1.5 typed as Float
tiny: Byte = 200;       // ERROR: 200 not representable in Byte (-128..127)
big: Byte = 100;        // OK
```

The type written in a `for` is expected too, and so is the type of the left side of a calculation, in
each branch of its right side:

```rob
for (size: Int in List.of(1, 4)) { }      // a List<Int>
total += if (isLast) { 1 } else { 2 };    // the type of `total`
```

The object of a method takes the expected type too, if this type has the method. Otherwise it is an
`Int`, or a `Long` if it does not fit or if only `Long` has the method:

```rob
code: Char = 65.toChar();        // Int
most: Long = 8.max(size);        // Long, because the result is a Long
big: String = 3000000000.toString();   // Long
```

This keeps every declaration explicitly typed while avoiding a spurious "Long is not Int"
error on `Int count = 0`. Coercion applies **only to literals**, never to typed values
(§ 3). A `Long` *variable* is never silently usable where an `Int` is expected.

---

## 3. Conversions between primitives

There are **no implicit conversions between distinct primitive types**, not even widening.
This is a deliberate safety choice (it removes a large class of silent bugs and matches the
zero-surprise goal). Conversions are explicit methods:

```rob
n: Int = 300;
w: Long = n.toLong();       // explicit widening
b: Byte = n.toByte();       // explicit narrowing (may truncate; documented)
f: Double = n.toDouble();
c: Char = 65.toChar();      // Int -> Char (checked: must be a valid scalar)
```

To a smaller integer, the last bits are kept: `300.toByte()` is `44`. From a real number, the
decimals are removed, a value that does not fit becomes the closest integer, and `NaN` becomes 0.

`Bool` has no numeric conversion. The only exception to "no implicit conversion" is literal
context coercion (§ 2.2), which is a property of *literals*, not of values.

---

## 4. Optionality and the type lattice

### 4.1 `T?` is `Option<T>`

Absence is not a null sentinel baked into every type; it is an ordinary value of a standard
generic enum:

```rob
enum Option<T> { Some(value: T), None }
```

`T?` is **syntactic sugar for `Option<T>`**, and the only way to write it: `Option<Int>`, `Option.Some(1)`
and `Option.None` are refused in a program (E0118). There is no `null`: absence is written `None`.
`T` and `T?` are distinct types: a bare value `v: T` is usable where `T?` is expected
because it widens to `Some(v)` (§ 4.3), but not the reverse.

```rob
name:  String  = "Ada";    // a String
found: String? = "Ada";    // Some("Ada")
maybe: String? = None;
name = maybe;              // ERROR: String? (an Option) is not a String
maybe = name;             // OK: "Ada" widens to Some("Ada")
```

Because `T?` is a genuine `Option<T>`, it **nests**, and the two kinds of absence stay
distinct (a nullable-only model such as Kotlin's or Swift's collapses both into one `null`
and cannot tell them apart):

```rob
b1: String?? = Some(None);  // the outer value EXISTS; its inner is absent
b2: String?? = None;        // the outer value does NOT exist
b1 == b2;                    // false
```

This is exactly the "check if it **exists**" versus "check if it **is empty**" distinction:
`b1` exists (it is `Some(...)`) even though what it holds is empty. `T??` is
`Option<Option<T>>`, so `T?` never collapses.

`Option<T>` is a value type. For a `shared`/reference payload the compiler uses the
null-pointer niche (a `None` is a null pointer), so `T?` over a reference costs nothing
beyond `T`; for a value payload it is a tag plus the value. Optionality is therefore
zero-overhead in the common reference case and never introduces a hidden allocation.

### 4.2 Checking existence and unwrapping

You test **existence** (is it `Some`?), never a null sentinel. All of the following are
supported:

| Form | Result | Meaning |
|------|--------|---------|
| `match (x) { Some(v) -> ..., None -> ... }` | per arm | destructure on existence; binds `v : T` in the `Some` arm |
| `if (v: T = x) { ... }` | binds `v : T` | **optional binding**: the branch runs only if `x` exists (proposed grammar sugar, see note) |
| `x?.m()` | `R?` | call `m` only if `x` exists, else `None`. If `m` already returns `R?`, the result is `R?`, not `R??` |
| `x ?: y` | common type of `T` and typeof `y` | the value if it exists, else `y` |
| `x ?: panic("why")` | `T` | the value; stops the program with this message if `None` |
| `if (x != None) { ... }` | `x : T` in branch | sugar for "is `Some`"; flow-narrows to `T` |

Three methods read the value with a lambda. They give `None` if there is none:

| Form | Result | Meaning |
|------|--------|---------|
| `x.map((v: T) -> ...)` | `R?` | what the lambda gives |
| `x.flatMap((v: T) -> ...)` | `R?` | the same, for a lambda that gives an `R?` itself |
| `x.filter((v: T) -> ...)` | `T?` | a copy of the value, if the lambda gives `true` |

Everything else on `T?` goes through the forms of the first table: `x.map(...)` is a method of the
option, and `x?.map(...)` one of its value.

Flow narrowing (inside a `Some` arm, an optional binding, or an `if (x != None)` guard,
`x`/`v` has the unwrapped type `T`) refines *usage*, not the *declaration*, so it respects
the explicit-types rule (§ 6).

**Where a value is known to exist.** Besides the body of `if (x != None)`, this is the case:

- after a test that leaves: `if (x == None) { return; }`, `x ?: return` or `x ?: panic("why")`;
- after `while (x == None) { ... }` without `break`;
- after an assignment of a value that exists: `x = 3;`;
- on the right of `&&` and `||`: `x != None && x > 3`.

`if (shape is Circle)` works the same way: `shape` is a `Circle` in the branch.

This applies to variables, parameters and fields (`user.age`), but not to a `static mut`
field, which any function can change. The compiler forgets it as soon as the value can
change:

- it is assigned, or passed with `mut`;
- a `mut fun` is called on the object that contains it;
- a loop changes it further down, because its body runs again;
- a lambda reads it, if it is `mut`, because the lambda can run later.

> **Grammar note.** `match`, `?.`, `?:`, and `!= None` already exist in
> [`grammar.md`](grammar.md). The optional-binding form `if (v: T = expr)` is a **proposed
> addition** to the grammar's `ifStmt`/`ifExpr`, tracked as a grammar follow-up; it is not
> yet part of the formal grammar. Existence checking is fully expressible today with
> `match`.

### 4.3 Subtyping

Rob's subtyping relation `<:` is:

1. `T <: T` (reflexive).
2. `Nothing <: T` for every `T` (bottom).
3. `T <: T?` for every `T` (a bare `v : T` widens to `Some(v) : T?`). Note `T?` does not
   collapse: `T?` and `T??` are distinct types (§ 4.1).
4. If `C` declares `: I` (implements interface `I`) then `C <: I`.
5. If `C` declares `: B` (extends class `B`, at most one level, § 5.6) then `C <: B`.
6. Subtyping is **not** propagated through generics: `List<Cat>` is **not** a subtype of
   `List<Animal>` (generics are invariant in v1, § 5.3).

There is no universal top type in v1 other than as a generic bound (`Any` is a standard
interface, not a magic supertype). Primitive types participate in subtyping only via rules
1 through 3.

---

## 5. Classes, interfaces, generics

### 5.1 Classes as nominal types

A `class C` introduces a type named `C`. Its type identity is its name plus its type
arguments (for a generic class). Fields and methods are accessed nominally. A class is a
**value type** by default (stack/inline); this affects identity and equality (§ 7) but not
the typing rules here.

**Members.** `object.name` is a field, and `object.name()` calls a method. `this.` is optional
inside the type.

- The names between the parentheses of a `data class` are fields.
- A `static` member belongs to the type: `File.open(path)`. It cannot be used on an object,
  and a static function has no `this`.
- The constants and the `static` fields get their value before `main` starts, each one after those
  that its value needs.
- A `private` member can only be used inside the type that declares it, on any object of
  that type. A class that extends it can declare a member with the same name.
- A field without `mut` can only be set by its declaration or by a constructor.
- A value of type `T?` has no members. `x?.name` reads one if `x` exists, and has an optional
  type.

**Constructors.** `C(args)` creates an object. An interface or an enum has no constructor. A `data
class` has one, with its fields between the parentheses. Another class writes its own, with the name
of the class:

```rob
class User : Person {
    age: Int;

    User(name: String, age: Int) {
        super(move name);
        this.age = age;
    }

    User(name: String) {
        this(move name, 18);
    }
}
```

- A class can have several constructors, if their parameters have different types. Without any, it is
  created by `C()`.
- `super(...)` calls a constructor of the base class, and `this(...)` another one of the same class.
  They can only come first, and their arguments cannot use the object. Without them, the base class is
  made without arguments.
- The base class comes first, then the values written with the fields, then the constructor. After
  `this(...)`, every field has its value, so only those with `mut` can change.
- Until every field has a value, only those that have one can be read: `this` and the methods cannot be
  used. The constructor of an `open` or `abstract` class can never use them, because the fields of a
  derived class have no value yet.
- A `private` constructor can only be called inside the class.
- A constructor cannot throw or wait yet. A `static` function can, then call the constructor.

### 5.2 Interfaces (traits)

An `interface I` introduces a type. A class conforms to `I` only by **declaring** `: I` and
providing an implementation for every abstract member; conformance is never inferred from
shape. Interfaces are the primary polymorphism mechanism. An interface may provide default
method bodies; a conforming class may override them.

A variable of interface type (`shape: Drawable`) is a form of polymorphism that requires
**dynamic dispatch**; the compiler represents it as a fat pointer (data + method table).
Calls through a concrete class type are statically dispatched. (How this interacts with
value layout is a memory-model concern.)

A class must write every method that its interfaces declare without a body, unless it is
`abstract`. Three things save work:

- A field implements a method without parameters that has its name and type. So
  `data class ParseError(message: String) : Error;` is complete. If the method does not return a `view`,
  its result is a copy, so the type of the field must be `Clonable`. An interface declares no field:
  this method says the same thing.
- The compiler writes `clone`, `equals`, `hash` and `toString` from the fields, if the class
  does not. For this, every field must implement the interface too: a `Clonable` class cannot
  have a field that is not `Clonable`, unless it writes `clone`. The same goes for the fields of
  an enum. A `Droppable` class always writes its own `clone` ([memory-model.md](memory-model.md) § 6).
- A method inherited from the base class implements the one of an interface.

**Data classes.** A `data class` that is not `open` implements `Clonable`, `Equatable` and
`Hashable` without saying it, each one if all its fields do. So it can be the key of a `Map`, and
`data class Box<T>(value: T)` is `Clonable` when `T` is. It can still write its own methods. It is
`Copy` only if it says so. To use it where the type is an interface, such as `x: Clonable`, it must
declare it too.

A `match` can open a data class, with one pattern for each parameter of its constructor:

```rob
match (point) {
    Point(0, y) -> "on the y axis at ${y}",
    Point(x, _) -> "x is ${x}"
}
```

Outside the class, `_` is the only pattern for a `private` parameter.

**Taking the parts.** `match (x)` only reads `x`. `match (move x)` gives it away, so the names own
their parts and nothing is copied. A caught error can be thrown again this way:

```rob
match (move error) {
    Stop.Return(value) -> { return value; },
    other -> { throw other; }
}
```

**Several patterns.** An arm can have several patterns, and one of them is enough. Each one
declares the same names (E0208), with the same types: the first one that matches gives their values.
They can also be inside another pattern:

```rob
match (key) {
    'q' | 'Q' -> stop(),
    '+' | '-' if isEditing -> change(key),
    '0'..='9' | 'a'..='f' -> add(key),
    _ -> {}
}
match (shape) { Shape.Circle(size) | Shape.Square(_, size) -> size, Shape.Dot -> 0 }
match (size) { Some(1 | 2) -> "small", Some(_) -> "large", None -> "unknown" }
```

`'0'..='9'` is a range of numbers or characters, such as `-10..=10`. It includes its end, unlike the `0..9` of a loop.

**`equals` and `hash`.** Two equal objects must have the same hash, or a `Set` does not find them.
A `Hashable` type that writes `equals` must then write `hash` too (E0333).

The `toString` of the compiler gives `Point(1, 2)` for an object, `Circle(2.0)` or `Empty` for a
variant, `Some(1)` or `None`, and `(1, a)` for a tuple. Its `hash` can change from one version of the
compiler to the next, so do not store it.

A class or an `enum` can contain itself, if one of its objects can be without another one (E0327):

```rob
data class Node(value: Int, next: Node?);
enum Expr { Number(value: Int), Sum(left: Expr, right: Expr) }
```

Such a field has its own memory (`memory-model.md` § 5), and nothing changes in the program: the
object still owns what it contains. It cannot be `Copy`.

If two interfaces give a body to the same method, the class must write its own.

#### The `This` self-type

Inside an interface (or `open` class), `This` denotes "the concrete type that conforms".
When a class `C` implements the interface, every `This` in the inherited signatures is
bound to `C`. In a class that is not `open`, `This` is the class itself.

```rob
interface Comparable {
    override fun compareTo(other: This): Int;      // 'This' = the implementing type
}

data class Version(major: Int, minor: Int) : Comparable {
    override fun compareTo(other: Version): Int {   // 'This' resolved to Version
        return if (major != other.major) { major - other.major }
               else { minor - other.minor };
    }
}
```

`This` is **invariant in parameter position** (you can only `compareTo` your own type) and
**covariant in return position** (a builder can return `This` and callers see the concrete
type). It is resolved during monomorphization, so it carries no runtime cost.

### 5.3 Generics and monomorphization

A generic declaration is a template over type parameters:

```rob
class Box<T> { value: T; Box(value: T) { this.value = value; } fun get(): T { return value; } }
```

- **Monomorphization:** for each distinct set of type arguments actually used, the compiler
  emits a specialized copy (`Box<Int>`, `Box<String>` are separate compiled types). There
  is **no type erasure**: `T` is a real, fully-known type in the generated code, so type
  arguments are available, fields of type `T` are laid out inline, and there is no boxing.
- **Bounds:** a type parameter may require interface conformance: `<T: Comparable>`, or
  several: `<T: Comparable + Hashable>`. Inside the body, `T` may use exactly the members
  guaranteed by its bounds (and the members of `Any`). An unbounded `T` supports only what
  every type supports.
- **`where`:** a method can require more from a type parameter of its class:
  `fun sum(): T where T: Numeric;` in `List<T>`. It can be called on a `List<Int>`, not on a
  `List<String>`.
- **Variance:** generic types are **invariant** in v1 (§ 4.3 rule 6). `Box<Cat>` is neither
  a subtype nor a supertype of `Box<Animal>`. Declaration-site or use-site variance is a
  post-v1 consideration (see Open questions).
- **Instantiation legality:** `Box<T>` may be instantiated with any `T` satisfying its
  bounds; violating a bound is a compile error reported at the use site.

**Type arguments of a call.** The compiler finds them from the arguments, and from the type
that the code around expects:

- `a: List<Int> = List.empty();` uses the declared type. A literal number adapts too:
  `a: Box<Int> = Box(1);`.
- If nothing gives them, they must be written: `make<Int>()`. For a static function, such as
  `List.empty()`, put the result in a variable with its type.
- With overloads, an exact type wins over a type parameter: `f(x: Int)` over `f<T>(x: T)`.

**Bounds of built-in types.** A tuple or a `T?` is `Copy`, `Clonable`, `Equatable` or `Hashable`
if everything in it is. A `List`, `Map`, `Set` or `Queue` is `Clonable` or `Equatable` in the same way,
and a `List` can be `Hashable`. An `Array` is like a `List` here. A `shared` or `weak` handle is `Clonable`.

**Sizes.** The size of an `Array<T, N>` is a part of its type: `Array<Int, 3>` and `Array<Int, 4>`
are two types. `Array.of(1, 2, 3)` has the size 3, and `Array.filled(0)` takes the size of the type
that is expected. A type parameter for a size has the bound `Size`, and it is only an argument of
another type: `fun total<N: Size>(a: Array<Int, N>): Int`. `a.get(8)` is an error if `a` has 8
elements.

**Operators.** `T: Numeric` allows arithmetic, and `T: Comparable` allows `<`. A literal number
takes the type `T`.

**Generic methods of an interface.** In `v.visit(1)`, if `visit<T>` is generic and `v` is an
interface, the class of `v` is only known when running, so the version to generate is not
known: this is an error. The same goes for a generic method that is `open`. Use the class, or
a type parameter: `fun f<V: Visitor>(v: V)`.

**Versions.** The compiler starts from the code without type parameters and lists the versions
that it uses. Generic code that nothing uses has none. Code that needs an infinite number,
such as an `f<T>` that calls `f<List<T>>`, is an error.

**Function types.** The modes are part of the type: `(move Text) -> Unit` and `(Text) -> Unit` are
different. A lambda whose result is a `view` needs a type that says so, `(User) -> view Text`. The
parameters and the result must be the same types: `() -> Dog` is not a `() -> Animal`. The name of a
function is not a value: write a lambda that calls it (E0301). Two variables that contain a lambda are
only equal if it is the same one.

A lambda can throw if its type says so, with the same rules as a function (§ 8):

```rob
class NotFound : Error { name: String; NotFound(name: String) { this.name = name; } override fun message(): String { return "no ${name}"; } }
fun find(name: String): Int throws NotFound { throw NotFound(name.clone()); }
fun run(route: (String) -> Int throws NotFound): Int {
    try { return try route("a"); } catch (e: NotFound) { return 404; }
}
fun main(): Unit {
    println("${run((name: String) -> try find(name))}");
    println("${run((name: String) -> 200)}");            // it does not have to throw
}
```

- `throws` belongs to the closest `->`. For a function that throws and returns a lambda, write
  `fun f(): (() -> Int) throws Bad`.
- The errors must be the same types too: a variable of type `() -> Int` is not a
  `() -> Int throws Bad`. Write a lambda that calls it.
- `fun retry<T, E: Error>(work: () -> T throws E): T throws E` throws what its lambda throws. If the
  lambda throws nothing, the call needs no `try`.
- The lambdas given to the standard library, such as in `map`, cannot throw. Use a `for` loop.

Monomorphization is purely a compilation strategy; at the type-checking level a generic is
checked once against its bounds, then each instantiation is checked for bound satisfaction.

### 5.4 Functions that yield

A function whose result starts with `yields` gives several values, one by one, to the loop that calls
it. `yield` gives one value, then the function goes on after the turn of the loop:

```rob
fun evens(limit: Int): yields Int {
    for (i: Int in 0..limit) {
        if (i % 2 == 0) { yield i; }
    }
}

fun main(): Unit {
    for (n: Int in evens(10)) { println("${n}"); }
}
```

- `yields T` gives values, that the loop owns. `yields view T` lends them, and `yields mut view T` lets
  the loop change them (`for (mut x: T in ...)`).
- `yield each items;` yields all the elements of a collection, or of another call. It is how a tree
  calls itself.
- `return;` ends the values. `break`, `return` or an error in the loop end the function too: its
  `finally` blocks run and its variables are destroyed.
- Such a call only goes in a `for` or after `yield each` (E0334). `yield` is refused in a lambda and in
  a `finally` (E0116). For now, the function can be neither `async` nor `throws`, but the body of the
  loop can throw.

A class is `Iterable<T>` when it has the method `each`, which lends its elements. It can also give new
values (`yields T`) if `T` is a plain type such as `Int`:

```rob
class Node : Iterable<Int> {
    value: Int;
    left: Node?;
    right: Node?;

    Node(value: Int, left: Node?, right: Node?) {
        this.value = value;
        this.left = left;
        this.right = right;
    }

    override fun each(): yields Int {
        if (left != None) { yield each left; }
        yield value;
        if (right != None) { yield each right; }
    }
}

fun total(tree: Node): Int {
    mut sum: Int = 0;
    for (value: Int in tree) { sum += value; }
    return sum;
}
```

Nothing is allocated: the body of the loop becomes a function that `yield` calls.

### 5.5 Functions of C

`native` declares a function whose code is in C, with its name in C:

```rob
private native fun sqlite3_open(path: String, mut db: Pointer?): Int;
private native fun sqlite3_errmsg(db: Pointer): String?;
```

| Rob | C |
|---|---|
| `Byte`, `Short`, `Int`, `Long` | `int8_t`, `int16_t`, `int32_t`, `int64_t` |
| `Float`, `Double`, `Bool` | `float`, `double`, `bool` |
| `String`, `String?` | `const char *`: a copy, which ends with a zero |
| `Pointer`, `Pointer?` | any address, such as `sqlite3 *` |
| `mut x: T` | `T *`, where C writes. Not for a `String` |
| `(Int) -> Int`, `((Int) -> Int)?` | `int32_t (*)(int32_t)`: C calls the lambda |

- It is always `private`, and outside of a type (E0337). The compiler cannot see what C does: the class
  or the function that calls it is what makes it safe. A `Droppable` class closes what C opened
  ([memory-model.md](memory-model.md) § 6).
- C can give `NULL`, so an address or a text that comes from C is always a `Pointer?` or a `String?`.
- The declaration must be the same as in C: nothing checks it. The type `long` of C is a `Long` on
  Linux and macOS, and an `Int` on Windows.
- A `String` only exists for C during the call, and C stops at the first zero in it. A `String?` that
  comes back is a copy, where what is not UTF-8 becomes U+FFFD. If C asks to free it, use a `Pointer?`.
- A `Pointer` can be copied and compared, nothing else. It stays in its thread.
- C can call a lambda only during the call that receives it, and in the same thread. The compiler cannot
  see it, so a lambda that C calls later stops the program, like a panic. The same is true if C calls it
  again while it runs. The lambda uses the types of the table. It cannot throw, and it cannot give a
  `String`: C would not know when the text ends.
- A panic in a lambda that C calls ends the program, even in an `HttpServer`: C could not finish its work.
- A function with `...`, such as `printf`, and a `struct` are not possible yet.

```rob
private native fun ftw(folder: String, each: (String?, Pointer?, Int) -> Int, folders: Int): Int;

fun count(folder: String): Int {
    mut files: Int = 0;
    ftw(folder, (path: String?, info: Pointer?, kind: Int) -> {
        files += 1;
        return 0; // go on
    }, 10);
    return files;
}
```

`rob bind` writes these declarations from the header of the library. Give it the names that you need, or
none to have them all, and put the result in the file that uses them:

```sh
rob bind sqlite3.h sqlite3_open sqlite3_errmsg SQLITE_OK >> src/database.rob
```

A header does not say everything. An address that is given to C is always optional there, and one where C
can write is a `mut` parameter, so read the documentation of the library: if C wants several numbers at
this address, or an address that C keeps, write `Pointer?` instead. `Pointer.at(-1)` makes the few
addresses that are only a number. A function that C receives is a lambda, except one that has a single
`void *` and gives nothing: C keeps those to free something later, so they are a `Pointer?`. For any other
function that C keeps, also write `Pointer?`. A folder that the C compiler does not know goes in the variable `CPATH`.

The functions of the C library are always there. The others need their library in `rob.toml`:

```toml
[native]
libraries = ["sqlite3"]
```

[`examples/sqlite`](../examples/sqlite) is a complete program.

### 5.6 Inheritance

Implementation inheritance is limited to **one level** and is discouraged (the linter warns;
prefer interfaces). A class may extend at most one base class, which must be `open`, and may
additionally implement any number of interfaces. Overriding a base method requires the base
method to be `open` and the override to be marked `override` (static dispatch by default,
virtual is opt-in). The type rules for overrides:

- `override` is mandatory to redefine any inherited method: one of the base class, one of an
  interface, or `toString`, which every type has. It is an error if there is nothing to redefine.
- The `mut` and `move` markers, of the parameters and of the method, are the same.
- Both results are owned, or both are a `view`. The override cannot lend more than the original
  says, and a `mut view` stays a `mut view`.
- The override can throw less than the original, but not more.
- The override's parameter types are **identical** to the base (no parameter variance).
- The override's return type may be a **subtype** of the base return type (covariant
  return, including `This`).
- The override may not widen nullability (cannot return `T?` where the base returns `T`).

An `abstract` class can be a base class, but has no objects. Only its `abstract` methods have no
body.

**Dispatch.** A call is virtual only if the object can redefine the method: the static type
is an interface, or an open class whose method is `open`, `abstract` or comes from an
interface. Every other call is static, including `super.f()`.

**Objects of an unknown class.** A value of type `Shape` can be a `Circle` or a `Square`, so:

- A method whose parameters are written with `This`, such as `compareTo`, cannot be called on it
  (E0329): the other object could be of another class. `==` is accepted, and is false between two
  classes. A type parameter `T: Comparable` cannot be `Comparable` itself, for the same reason.
- It is never `Copy`, and an `open` class cannot be `Copy`.
- `fun f(mut s: Shape)` can change the object, but not replace it with another one (E0328): the
  caller can have a `Circle` there.

Any other `mut` argument has exactly the type of the parameter: a function with a `mut x: Int?` can
put `None` in it, so it does not accept an `Int`. It is the same for the elements of a `mut` loop,
and for the arguments of a lambda.

---

## 6. Explicit typing rule (no inference)

The checker requires a written type in every **binding position**:

| Position | Type required? |
|----------|:--------------:|
| Local declaration (`x: Int = ...`) | yes |
| Local declaration without initializer (`x: Int;`) | yes |
| Field | yes |
| Function/method parameter | yes |
| Function/method return | yes (absence means `Unit`) |
| Lambda parameter | yes |
| Loop element (`for (i: Int in ...)`) | yes |
| Type parameter bound | optional (unbounded allowed) |

What the checker still computes on its own (this is **not** declaration inference):

- the type of every **expression** (needed to check assignability),
- **literal** types via § 2,
- **flow narrowing** of nullability and type tests within a scope (§ 4.2),
- **generic argument** types when they are unambiguous from the value arguments of a call
  (e.g. `Box(42)` infers `Box<Long>`); an explicit `Box<Int>(42)` is always allowed and is
  required when the arguments do not determine the type parameters.

The guiding line: **a reader never has to run type inference in their head to know the type
of a named thing.** Every `name` has its type spelled next to it; only anonymous
intermediate expressions are typed by the compiler.

A long type can have a short name: `type Handler<S> = (mut S, Request) -> Response;`. It is the same
type, not a new one: a `Handler<App>` can be used where the whole type is written, and errors show
the whole type. The short name can only be used as a type: to create a value or to extend a class,
write the name of the class.

---

### 6.1 Operators

- `+ - * / %` need two numbers of the same type. `+` also joins two `String`s.
- `< > <= >=` compare two numbers, `Char`s or `String`s, or two values of a `Comparable` type.
- `&& || !` need `Bool`s, and `..` needs `Int`s.
- A literal number takes the type of the other operand: in `n * 2`, `2` has the type of `n`.

### 6.2 The value of a block

The block of an `if` or a `match` has the value of its last expression, if it has no semicolon.
The body of a function or a lambda gives its value with `return` (E0118). If the result is not `Unit`, every
path must return a value, throw, or never end.

### 6.3 Every case of a `match`

A `match` covers every value of its subject, even when its result is not used. The error gives
the missing cases. An arm with a condition (`x if (x > 0)`) covers nothing, because the
condition can be false. Numbers and texts cannot all be listed, so they need a `_` arm.

### 6.4 `is` for a question

`event is Event.Key(_)` says whether a value is this variant. `|` gives several choices:
`event is Event.Key(_) | Event.Quit`. What is in the variant can be any pattern of `match`, but without
a name: `is` answers, and `match` reads. So a `match` that only gives `true` for some variants and
`false` for all the others is an error, with a fix. `None` has its own test: `x == None`.

`shape is Circle`, with the name of a class, asks for the class of the object (§ 4.2).

### 6.5 Values before use

A variable can be declared without a value: `x: Int;`. This also applies to a `T?`, which is
not `None` by default.

- It must receive a value on every path before it is read. A lambda counts as a read where it is
  created.
- Without `mut`, it receives one value. So a loop that can start again cannot set a variable
  declared outside.
- A field without a value must receive one on every path of each constructor.

---

### 6.6 Names for the parts of a tuple

A variable or a loop can name the parts of a tuple. The types stay written, and `_` ignores a part:

```rob
(name: String, mut age: Int) = readUser();
for ((name: String, _) in users) { println(name); }
```

It means the same as a variable for the tuple, and one variable per part (`name: String = t.0;`).
In a loop, a part is a view of the element, as the element itself would be:
`for (mut (_, age: Int) in users) { age += 1; }` changes the list, and
`for (move (name: String, _) in users)` takes the elements.

`indexed()` gives each element of a `List` or an `Array` after its index:

```rob
for ((i: Int, name: String) in names.indexed()) { println("${i}: ${name}"); }
```

It copies nothing: the element is still read in its place. It is a function that yields, so it only goes
in a loop (E0334), and its elements cannot change: use `0..names.size()` and `getMut(i)` for that.

## 7. Equality and identity

- **Value types** (primitives, plain classes, data classes) have **no identity**; two
  values are interchangeable when equal. `==` on a plain class is **memberwise structural
  equality**; on a `data class` it is generated and guaranteed structural.
- **`shared` values** additionally have reference identity; `==` remains structural, a
  separate reference-identity check is available via the standard library.
- `==` requires both operands to have a common type; comparing unrelated types is a compile
  error rather than always-false.
- Overriding equality is done by conforming to the standard `Equatable` interface; the
  operator `==` dispatches to it.

---

## 8. Errors

[ADR 0001](adr/0001-error-handling.md) explains the model. The compiler checks these rules:

- A call that can throw needs `try`, and `try` is only for such a call (E0330). `try a().b()` is for
  `b`. If `a` can throw too, write `try (try a()).b()`.
- An error must be caught, or declared with `throws` (E0331). `throws Problem` also covers the
  subclasses of `Problem`. A constructor and the value of a field cannot throw, so they catch their own
  errors. A lambda can throw if its type says so: `() -> Int throws Problem` (§ 5.3).
- Something in the `try` block must be able to throw what a `catch` receives (E0332). The first
  `catch` that accepts the error receives it, so the most precise one comes first.
- Only a type that implements `Error` can be thrown, declared or caught (E0320).

---

## 9. Worked examples

### 9.1 Primitives, literals, coercion, explicit conversion

```rob
fun sizes(): Unit {
    b: Byte   = 127;            // literal coerced to Byte
    s: Short  = 1000;
    i: Int    = 42;            // coerced to Int, not the Long default
    l: Long   = 42;            // Long
    f: Float  = 1.5;
    d: Double = 3.14;          // Double default
    wide: Long = i.toLong();   // explicit widening; 'i' alone is not a Long
}
```

### 9.2 Generic container with a bound and `This`

```rob
interface Hashable { fun hash(): Long; }

class Set<T: Hashable> {
    private mut items: List<T> = List.empty();

    mut fun add(move item: T): Bool {
        for (existing: T in items) {
            if (existing.hash() == item.hash()) { return false; }
        }
        items.add(move item);
        return true;
    }
}
```
`Set<T>` is monomorphized per element type; `T.hash()` is legal because the bound
`T: Hashable` guarantees it.

### 9.3 Optionality, existence, narrowing, `Nothing`

```rob
fun lengthOr(text: String?, fallback: Int): Int {
    match (text) {
        Some(s) -> return s.length(),   // exists: 's' bound as String
        None    -> return fallback      // does not exist
    };
}

fun require(value: String?): String {
    return value ?: panic("missing");   // panic(): Nothing, so result is String
}

// Existence vs emptiness: a cache lookup can distinguish
// "no entry" from "entry present but holds nothing".
fun report(lookup: String??): String {
    return match (lookup) {
        None       -> "no entry",       // the key is absent
        Some(None) -> "entry is empty", // the key exists, value absent
        Some(Some(v)) -> "value ${v}"
    };
}
```

---

## 10. Open questions

- **TS-Open-1, Overflow policy.** Debug-panic / release-wrap is implemented (§ 1.1): `rob build`
  and `rob build --release`. Confirm against the perf targets, and decide whether a global
  `overflow = checked|wrapping` build flag exists.
- **TS-Open-2, Variance.** Generics are invariant in v1. Decide whether declaration-site
  variance (`out`/`in`) is a v1.x or v2 feature.
- **TS-Open-3, `Any` and top type.** Is there a universal `Any` interface all types conform
  to, and does it include primitives? Needed to define unbounded generic capabilities
  precisely.
- **TS-Open-4, Numeric literal default.** Integer literals default to `Long` (§ 2.1). This
  differs from Java/Kotlin (`Int`/32-bit). Confirm; a 32-bit default is the main alternative.
- **TS-Open-5, `This` in non-final classes.** Semantics of `This` under one-level
  inheritance (§ 5.6) versus interfaces need a couple of edge cases nailed down (e.g. a base
  method returning `This` called on a subclass value).
- **TS-Open-6, Operator overloading.** `==` dispatches to `Equatable`; decide whether other
  operators (`+`, `<`) are overloadable via interfaces (`Addable`, `Comparable`) or reserved
  to built-ins.
- **TS-Open-7, Optional-binding syntax.** `T?` is `Option<T>` (§ 4.1), so existence checks
  work today via `match`. The ergonomic `if (v: T = expr)` binding (§ 4.2) still needs to be
  ratified and added to `grammar.md`; confirm the exact form (also `while (v: T = expr)`?).

---

*Last updated: see git history. Any change to the type system semantics **must** update
this file.*
