# Rob Names and Scopes

> **Issue:** [#13 Name resolution](https://github.com/ErwanHeschung/roblang/issues/13)
> **Companion:** [`grammar.md`](grammar.md), [`type-system.md`](type-system.md)

This document says which declaration a name refers to.

## Where a name is looked up

A name is searched in this order, and the first match wins:

1. The locals: variables, parameters and pattern bindings.
2. The members of the enclosing type, including inherited ones. `this.` is optional.
3. The declarations and the imports of the file. Their order does not matter.
4. The standard names that need no import, such as `println` or `List`.

Type parameters come before the types of the file. In a field initializer or an `init`
block, the parameters of the primary constructor come before the fields.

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

**A local cannot hide another local**, even in a nested block or a lambda. The meaning of a
name does not change inside a function.

A local can hide a member or a top-level name. `this.name` still refers to the member.

## Duplicates

- Two declarations of a file cannot have the same name, and an import counts as one. **There
  is no overloading**: use another name or a default value.
- A field and a method can have the same name, as in Java: `size` is the field and `size()`
  is the method. Two fields or two methods cannot.
- A type parameter of a method cannot have the name of one of its class.
- A file can declare a type with the name of a standard one, which is then hidden.

## Variants

Inside its enum, a variant is written alone: `Circle(r)`. Elsewhere, it needs the name of the
enum: `Shape.Circle(r)`. `Some` and `None` never need one.

In a pattern, a name that starts with an uppercase letter is always a variant. Without this
rule, `Circle -> ...` outside `Shape` would declare a variable that matches everything.

## Not checked yet

- Names after a dot, except the variants of an enum: they need the type of the object.
- Names that come from other files. An import is trusted. After `import a.b.*`, or in a type
  that inherits from an imported one, unknown names are not reported.
