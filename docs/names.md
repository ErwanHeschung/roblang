# Rob Names and Scopes

> **Issue:** [#13 Name resolution](https://github.com/ErwanHeschung/roblang/issues/13)
> **Companion:** [`grammar.md`](grammar.md), [`type-system.md`](type-system.md)

This document says which declaration a name refers to.

## Where a name is looked up

A name is searched in this order, and the first match wins:

1. The locals: variables, parameters and pattern bindings.
2. The members of the enclosing type, including inherited ones. `this.` is optional.
3. The declarations and the imports of the file. Their order does not matter.
4. The declarations of the other files of the package.
5. The names of each `import app.*;`.
6. The standard names, such as `println` or `List`. They need no import.

Type parameters come before the types of the file. In a field initializer or an `init`
block, the parameters of the primary constructor come before the fields.

## Files and packages

A project has all its files in `src`, and the program starts with `main` in `src/main.rob`. The
package of a file is its folder: `src/app/shapes/circle.rob` starts with `package app.shapes;`.
The files directly in `src` have no package. The name of a file is free, and a file can have
several declarations.

The files of a package see each other. The other ones need an import:

```rob
import app.User;                // a type, a function with its overloads, or a constant
import app.shapes.*;            // everything in 'app.shapes', but not in 'app.shapes.flat'
import shop.User as Customer;   // two packages can have the same name
```

Without an import, a type can be written with its package: `shop.User`. Nothing can import a file
that has no package.

A declaration outside a type is visible everywhere, unless it is `private`: only its file can use
it then. A `private` overload does not exist for the other files.

If two `import app.*;` have the same name, using it is an error. An import of this name solves it.

The packages of a dependency start with its name, as in `import json.Json;`: see
[packages.md](packages.md).

A command with a file, such as `rob run tool.rob`, only reads this file. Its package can have any
name.

## Locals

A local exists from the end of its declaration to the end of its block. It cannot be used in
its own value.

```rob
fun example(x: Int): Int {
    if (x > 0) {
        y: Int = x + 1;
        return y;
    }
    return x;           // 'y' does not exist here
}
```

A local can hide a local of an outer scope: in a nested block, a loop, a lambda or a pattern.
The outer one is visible again after the block. The parameters are the outermost scope, so
the body of a function can hide them.

```rob
fun show(user: User?): Unit {
    match (user) {
        Some(user) -> println(user.name),   // the value inside the option
        None       -> println("nobody")
    };
}
```

The same scope cannot declare a name twice, because the second one is often a mistake.

A local can also hide a member or a top-level name. `this.name` still refers to the member.

## Overloading

Functions of a file, or methods of a type, can share a name if the types of their parameters
differ:

```rob
fun area(side: Double): Double { return side * side; }
fun area(width: Double, height: Double): Double { return width * height; }
```

The result type, the names of the parameters and their `mut` or `move` markers are not
enough to tell two overloads apart.

The type checker chooses the overload from the arguments. If several ones fit, the one whose
parameters have exactly the types of the arguments wins: `f(x: Int)` before `f(x: Int?)`.
Otherwise the call is an error, and never a silent choice. For example, `f(1)` is ambiguous
between `f(x: Int)` and `f(x: Long)`, because `1` can have both types.

## Duplicates

- Apart from overloads, two declarations of a package cannot have the same name, even if they are
  `private`. An import cannot have the name of a declaration of its file.
- A field and a method can have the same name, as in Java: `size` is the field and `size()`
  is the method. Two fields cannot.
- A type parameter of a method cannot have the name of one of its class.
- A file can declare a type with the name of a standard one, which is then hidden.

## Variants

Inside its enum, a variant is written alone: `Circle(r)`. Elsewhere, it needs the name of the
enum: `Shape.Circle(r)`. `Some` and `None` never need one.

In a pattern, a name that starts with an uppercase letter is always a variant. Without this
rule, `Circle -> ...` outside `Shape` would declare a variable that matches everything.
