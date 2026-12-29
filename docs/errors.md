# Rob Errors

> **Companion:** [`diagnostics.md`](diagnostics.md)

The rule behind each error code. In each section, the compiler refuses the first program and accepts
the second one. `rob explain E0312` writes the section of a code in the terminal.

## E0001: Unexpected character

This character has no meaning in Rob. It can only be in a text or in a comment.

```rob
fun main(): Unit {
    x: Int = 7 # 2;
}
```

```rob
fun main(): Unit {
    x: Int = 7 % 2;
}
```

## E0002: Invalid number

A number has digits, which `_` can separate, and one `.` at most. Its letters are those of its base, such as `0x1F`, or of its type, such as `2.5f`.

```rob
fun main(): Unit {
    mask: Int = 0b12;
}
```

```rob
fun main(): Unit {
    mask: Int = 0b11;
}
```

## E0003: Number too large

No type can hold this number: it does not fit in 64 bits.

```rob
fun main(): Unit {
    atoms: Long = 99999999999999999999;
}
```

```rob
fun main(): Unit {
    atoms: Double = 99999999999999999999.0;
}
```

## E0004: Invalid character literal

A `Char` is exactly one character between `'`. A text is between `"`.

```rob
fun main(): Unit {
    letter: Char = 'ab';
}
```

```rob
fun main(): Unit {
    letter: Char = 'a';
    text: String = "ab";
}
```

## E0005: Invalid escape sequence

After `\`, only some characters have a meaning, such as `\n`, `\t`, `\\`, `\"` and `\$`. Write `\\` for the character `\` itself.

```rob
fun main(): Unit {
    path: String = "C:\data";
}
```

```rob
fun main(): Unit {
    path: String = "C:\\data";
}
```

## E0006: `$` without an interpolation

In a text, `$` starts a value: `${price}`. Write `\$` for the character itself.

```rob
fun main(): Unit {
    price: String = "$5";
}
```

```rob
fun main(): Unit {
    price: String = "\$5";
}
```

## E0007: String never closed

A text ends with `"`, on the line where it starts. Write `\n` for a new line.

```rob
fun main(): Unit {
    name: String = "Ada;
}
```

```rob
fun main(): Unit {
    name: String = "Ada";
}
```

## E0008: Interpolation never closed

In a text, `${` needs its `}`.

```rob
fun main(): Unit {
    n: Int = 3;
    println("n = ${n");
}
```

```rob
fun main(): Unit {
    n: Int = 3;
    println("n = ${n}");
}
```

## E0009: Comment never closed

A comment that starts with `/*` ends with `*/`.

```rob
/* The start of the program.
fun main(): Unit { }
```

```rob
/* The start of the program. */
fun main(): Unit { }
```

## E0010: Strings nested too deeply

A text can contain `${...}` with another text inside, but not with so many levels. Put the inner texts in variables.

```rob
fun main(): Unit {
    text: String = "${"${"${ ... }"}"}";
}
```

```rob
fun main(): Unit {
    inner: String = "a";
    text: String = "${inner}b";
}
```

## E0101: Something else was expected

The code does not follow the grammar at this place. The message says what could be there. A missing `;` or `}` just before is a common reason.

```rob
fun main(): Unit {
    x: Int = 1
    println("${x}");
}
```

```rob
fun main(): Unit {
    x: Int = 1;
    println("${x}");
}
```

## E0102: Invalid assignment target

Only a variable, a field or an element can receive a value. The result of a calculation cannot. A call can if it gives a `mut view`: `numbers.getMut(0) += 3;` or `counts.getOrPut(word, () -> 0) += 1;`. If this view can be absent, as in a `Map`, replace the value with `ages.put("a", 3)`, or name the view first: `mut age: mut view Int = ages.getMut("a") ?: return; age += 1;`.

In the same way, a `mut view` of an optional value or of a tuple cannot be given to a `mut` parameter of this type: the function could replace the whole value, and the view only gives access to the objects inside. Pass the variable or the field itself. For the elements of a list, use a loop: `for (mut x: B? in list) { change(mut x); }`.

```rob
fun main(): Unit {
    mut a: Int = 1;
    a + 1 = 2;
}
```

```rob
fun main(): Unit {
    mut a: Int = 1;
    a = 2;
}
```

## E0103: Operator that cannot be chained

Some operators, such as `..`, `==` and `is`, cannot follow each other. Write two operations.

```rob
fun main(): Unit {
    for (i: Int in 0..3..6) { }
}
```

```rob
fun main(): Unit {
    for (i: Int in 0..6) { }
}
```

## E0104: `if` used as a value without `else`

When `if` gives a value, it needs one for both cases.

```rob
fun main(): Unit {
    n: Int = 3;
    sign: Int = if (n > 0) { 1 };
}
```

```rob
fun main(): Unit {
    n: Int = 3;
    sign: Int = if (n > 0) { 1 } else { -1 };
}
```

## E0105: `try` block without `catch` or `finally`

A `try` block is there to deal with errors, or to run code at the end. It needs `catch` or `finally`.

```rob
fun main(): Unit {
    try {
        file: File = try File.open("a.txt");
    }
}
```

```rob
fun main(): Unit {
    try {
        file: File = try File.open("a.txt");
    } catch (e: IoError) {
        println(e.message());
    }
}
```

## E0106: `try` block used as a value

A `try` block does not give a value. Set a variable in each part.

```rob
fun main(): Unit {
    x: Int = try { 1 } catch (e: Error) { 2 };
}
```

```rob
fun size(path: String): Int {
    try {
        mut file: File = try File.open(path);
        return (try file.readAll()).length();
    } catch (e: IoError) {
        return 0;
    }
}
```

## E0107: Interpolation in a pattern

A pattern is a fixed value, so a text cannot contain `${...}` there. Use a condition.

```rob
fun f(name: String, other: String): Unit {
    match (name) {
        "${other}" -> println("same"),
        _ -> println("different")
    };
}
```

```rob
fun f(name: String, other: String): Unit {
    match (name) {
        text if text == other -> println("same"),
        _ -> println("different")
    };
}
```

## E0108: Modifier written twice

Once is enough.

```rob
class User {
    private private fun name(): String { return "Ada"; }
}
```

```rob
class User {
    fun name(): String { return "Ada"; }
}
```

## E0109: `mut fun` or `move fun` outside a type

`mut fun` says that a method changes its object, and `move fun` that it takes it. A function outside a type has no object: write `mut` or `move` before its parameters.

```rob
mut fun clear(names: List<String>): Unit { }
```

```rob
fun clear(mut names: List<String>): Unit { names.clear(); }
```

## E0110: Constant without a value

A constant needs its value where it is declared.

```rob
limit: Int;
```

```rob
limit: Int = 10;
```

## E0111: Nested type

A type cannot be declared inside another one. Put it next to it.

```rob
class Order {
    class Line;
}
```

```rob
class Line;
data class Order(line: Line);
```

## E0112: Import after a declaration

The imports come first, before all the declarations.

```rob
fun main(): Unit { }
import std.List;
```

```rob
import std.List;
fun main(): Unit { }
```

## E0113: Declaration inside a function

A function cannot contain a function or a type. Declare it outside, or use a lambda.

```rob
fun main(): Unit {
    fun double(x: Int): Int { return x * 2; }
}
```

```rob
fun main(): Unit {
    double: (Int) -> Int = (x: Int) -> x * 2;
    println("${double(2)}");
}
```

## E0114: Code nested too deeply

There are too many levels, such as parentheses or blocks inside each other. Put some parts in variables or in functions.

```rob
fun main(): Unit {
    x: Int = (((( ... 1 ... ))));
}
```

```rob
fun main(): Unit {
    part: Int = (1 + 2) * 3;
    x: Int = (part + 1) * 2;
}
```

## E0115: Syntax from another language

This is written as in another language. The fix shows how Rob says it.

```rob
fun main(): Unit {
    var count: Int = 0;
    count += 1;
}
```

```rob
fun main(): Unit {
    mut count: Int = 0;
    count += 1;
}
```

## E0116: `yield` outside a function that yields

`yield` gives a value to the loop that called the function. The result of this function must say
`yields`. It cannot be in a lambda or in a `finally`.

```rob
fun numbers(): Int {
    yield 1;
    return 2;
}
```

```rob
fun numbers(): yields Int {
    yield 1;
    yield 2;
}
```

## E0117: Empty range in a pattern

No value is in this range, because its end is before its start.

```rob
fun isDigit(c: Char): Bool {
    return match (c) { '9'..='0' -> true, _ -> false };
}
```

```rob
fun isDigit(c: Char): Bool {
    return match (c) { '0'..='9' -> true, _ -> false };
}
```

## E0118: Written another way in Rob

Rob has one way to write each thing, so that all programs look the same. The code is clear, but it is
written in another way. `rob check --fix` changes it.

| Instead of | Write |
|---|---|
| `fun f() {` | `fun f(): Unit {` |
| `fun f(): Int { 1 }` | `fun f(): Int { return 1; }` |
| `return ();` | `return;` |
| `"$name"` | `"${name}"` |
| `Option<Int>`, `Weak<Node>` | `Int?`, `weak Node` |
| `Option.Some(1)` | `Some(1)` |
| `for ((_: String, age: Int) in ages)` | `for ((_, age: Int) in ages)` |
| `for (mut n: Int in mut numbers)` | `for (mut n: Int in numbers)`. The same for `move` |
| `a.equals(b)` | `a == b` |
| `+1` | `1` |
| `class A() {}` | `class A;` |
| `class A(x: Int);` | `data class A(x: Int);`, or a field and a constructor in `class A { ... }` |
| `class B(x: Int) : A(x)` | a constructor that begins with `super(x);` |
| `init { ... }` | a constructor: `A(...) { ... }` |
| `A(move x: String)` for a constructor | `A(x: String)`: it always owns what it receives |
| `public fun f(): Int { ... }` | `fun f(): Int { ... }`: everything is public, unless it is `private` |
| `Circle(r)`, inside its enum `Shape` too | `Shape.Circle(r)` |
| `abstract fun` or `open fun` in an interface, `open fun` in a class that is not `open` | `fun` |
| `name: String;` in an interface | `fun name(): view String;`: a field `name` of a class implements it |
| `override`, `open` or `abstract` on a field | nothing: a field is never redefined |
| `abstract open class A` | `abstract class A` |
| `class A : Any`, `<T: Any>` | `class A`, `<T>` |
| `fun f(): Int throws Nothing` | `fun f(): Int` |
| `match (x) { Token.Int(_) -> true, _ -> false }` | `x is Token.Int(_)` |
| `x is Token.Int(n)` | `x is Token.Int(_)`, or `match` to read what it contains |
| `x is None`, `x is Some(_)` | `x == None`, `x != None` |
| `Task<Int, Nothing>` | `Task<Int>` |
| `items.getMut(0) = 3` | `items.set(0, 3)`; `getMut` is for `items.getMut(0) += 3` |
| `static K: Int = 3;` outside a type | `K: Int = 3;` |
| `fun f<T>(x: T): T where T: Copy` | `fun f<T: Copy>(x: T): T` |
| `where T: Copy, T: Comparable` | `where T: Copy + Comparable` |
| `class A : Copy, Clonable` | `class A : Copy` |
| `for (x: Int in xs.each())` | `for (x: Int in xs)` |

```rob
fun hello(name: String) {
    println("Hello $name");
}
```

```rob
fun hello(name: String): Unit {
    println("Hello ${name}");
}
```

## E0201: Unknown name

No variable, field, function or import has this name here. A name of another package needs an import. A variable only exists until the end of its block.

```rob
fun main(): Unit {
    if (true) { x: Int = 1; }
    println("${x}");
}
```

```rob
fun main(): Unit {
    x: Int = 1;
    if (true) { println("${x}"); }
}
```

## E0202: Unknown type

No type has this name in the file, in its package, in its imports or in the standard library.
A short name, as in `type Users = List<User>;`, can only be used as a type: write `List.empty()`, not
`Users.empty()`. It cannot stand for itself.

```rob
fun age(user: Usr): Int { return 3; }
```

```rob
class User;
fun age(user: User): Int { return 3; }
```

## E0203: Unknown variant

This enum has no variant with this name.

```rob
enum Color { Red, Green; }
fun f(): Color { return Color.Blue; }
```

```rob
enum Color { Red, Green, Blue; }
fun f(): Color { return Color.Blue; }
```

## E0204: Name declared twice

Two declarations of the same place cannot have the same name. Functions can, if the types of their parameters are different. A variable can hide one of an outer block.

```rob
fun main(): Unit {
    x: Int = 1;
    x: Int = 2;
}
```

```rob
fun main(): Unit {
    x: Int = 1;
    y: Int = 2;
}
```

## E0205: `this`, `super` or `This` outside a type

`this`, `super` and `This` are about the object of a method. They have no meaning outside a type.

```rob
fun show(): Unit { println("${this}"); }
```

```rob
class User {
    name: String;

    User(name: String) {
        this.name = name;
    }

    fun show(): Unit { println(this.name); }
}
```

## E0206: `view` of something that is not a parameter

`view(a) T` says that the result reads inside the parameter `a`. The name must be one of the parameters, or `this` in a method.

```rob
fun first(a: String): view(b) String { return a; }
```

```rob
fun first(a: String): view(a) String { return a; }
```

## E0207: Import or package that matches no file

An import gives the package of a name, then the name: `import app.User;`. The package is the folder of the file in `src`, and the file says it too: `src/app/user.rob` starts with `package app;`. The names of the standard library need no import. The code of another project needs its name in the `[dependencies]` of `rob.toml` first.

```rob
import std.collections.List;
fun main(): Unit { println("${List.of(1, 2)}"); }
```

```rob
fun main(): Unit { println("${List.of(1, 2)}"); }
```

## E0208: Name in one of several patterns

`A | B` accepts a value that matches one of the patterns. A name that is only inside `A` would have no value when `B` matches, so it is refused. Give the same names in each pattern, or write `_`.

```rob
enum Shape { Circle(size: Int), Square(size: Int), Dot }
fun size(s: Shape): Int {
    return match (s) { Shape.Circle(n) | Shape.Square(_) -> n, Shape.Dot -> 0 };
}
```

```rob
enum Shape { Circle(size: Int), Square(size: Int), Dot }
fun size(s: Shape): Int {
    return match (s) { Shape.Circle(n) | Shape.Square(n) -> n, Shape.Dot -> 0 };
}
```

## E0209: `break` or `continue` outside a loop

`break` ends the closest loop and `continue` starts its next turn, so they are written in its body. The body of a lambda is not in the loop around it: end the lambda with `return`. The condition of a `while` is not in its body either: write `while (true)`, with the `break` in the body.

```rob
fun main(): Unit {
    List.of(1, 2).map((n: Long) -> {
        if (n == 2) { break; }
        println("${n}");
    });
}
```

```rob
fun main(): Unit {
    for (n: Long in List.of(1, 2)) {
        if (n == 2) { break; }
        println("${n}");
    }
}
```

## E0301: Wrong type

The value does not have the type that is needed here. A number does not change its type by itself: use a function such as `toLong()`.

```rob
fun main(): Unit {
    age: Int = "3";
}
```

```rob
fun main(): Unit {
    age: Int = 3;
}
```

## E0302: Operator applied to the wrong types

This operator does not work with these types. Both sides have the same type most of the time.

```rob
fun main(): Unit {
    n: Int = 3;
    text: String = "n = " + n;
}
```

```rob
fun main(): Unit {
    n: Int = 3;
    text: String = "n = ${n}";
}
```

## E0303: Number that does not fit in its type

The number is too large or too small for its type. `Byte` goes from -128 to 127, and `Int` to about 2 billion.

```rob
fun main(): Unit {
    b: Byte = 200;
}
```

```rob
fun main(): Unit {
    b: Int = 200;
}
```

## E0304: Function that can end without a value

A function that gives a value must do it on every path.

```rob
fun sign(n: Int): Int {
    if (n > 0) { return 1; }
}
```

```rob
fun sign(n: Int): Int {
    if (n > 0) { return 1; }
    return -1;
}
```

## E0305: Missing or extra arguments

The call does not give the parameters of the function: some are missing, there are too many, or a name is wrong.

```rob
fun add(a: Int, b: Int): Int { return a + b; }
fun f(): Int { return add(1); }
```

```rob
fun add(a: Int, b: Int): Int { return a + b; }
fun f(): Int { return add(1, 2); }
```

## E0306: No overload accepts the arguments

Several functions have this name, but none accepts these arguments.

```rob
fun show(n: Int): Unit { }
fun show(text: String): Unit { }
fun f(): Unit { show(true); }
```

```rob
fun show(n: Int): Unit { }
fun show(text: String): Unit { }
fun f(): Unit { show("${true}"); }
```

## E0307: Several overloads accept the arguments

Several functions with this name accept these arguments, and none fits better. Give a value whose type is known.

```rob
fun f(x: Int): Unit { }
fun f(x: Long): Unit { }
fun g(): Unit { f(1); }
```

```rob
fun f(x: Int): Unit { }
fun f(x: Long): Unit { }
fun g(): Unit {
    x: Long = 1;
    f(x);
}
```

## E0308: Call of something that is not a function

Only a function, a class or a lambda can be called. `super(...)` and `this(...)` can only begin a constructor, and a constructor cannot call itself.

```rob
fun main(): Unit {
    x: Int = 1;
    x();
}
```

```rob
fun main(): Unit {
    x: () -> Int = () -> 1;
    x();
}
```

## E0309: `?:` on a value that always exists

`?:` is for a value that can be `None`. This one always exists.

```rob
fun f(name: String): String { return name ?: "nobody"; }
```

```rob
fun f(name: String?): String { return name?.clone() ?: "nobody"; }
```

## E0310: Unknown element of a tuple

A tuple of two values has the elements `.0` and `.1`. They can also have names:
`(name: String, age: Int) = user;`, or `for ((name: String, _) in users)`.

```rob
fun f(pair: (Int, Int)): Int { return pair.2; }
```

```rob
fun f(pair: (Int, Int)): Int { return pair.1; }
```

## E0311: `as` between primitive types

`as` is for the classes of an object. Use a function to change a number: its name says what can be lost.

```rob
fun f(n: Long): Int { return n as Int; }
```

```rob
fun f(n: Int): Long { return n.toLong(); }
```

## E0312: Change of a value that is not `mut`

A variable, a field or a parameter only changes if it is declared `mut`. A name in a pattern never does.

```rob
fun main(): Unit {
    count: Int = 0;
    count += 1;
}
```

```rob
fun main(): Unit {
    mut count: Int = 0;
    count += 1;
}
```

## E0313: Unknown member

The type of this value has no field or method with this name.

```rob
data class User(name: String);
fun f(user: User): Unit { println(user.nam); }
```

```rob
data class User(name: String);
fun f(user: User): Unit { println(user.name); }
```

## E0314: Static member used on an object, or the opposite

A `static` member belongs to the class: `User.create()`. The others belong to an object: `user.rename()`.

```rob
class User {
    static fun create(): User { return User(); }
}
fun f(user: User): Unit { user.create(); }
```

```rob
class User {
    static fun create(): User { return User(); }
}
fun f(): User { return User.create(); }
```

## E0315: Private member used outside its type

Only the code of the type can use a private member, so a class cannot use those of its base class. A member is public unless it is `private`.

```rob
data class Account(private total: Int);
fun f(account: Account): Int { return account.total; }
```

```rob
class Account {
    private total: Int;

    Account(total: Int) {
        this.total = total;
    }

    fun balance(): Int { return total; }
}
fun f(account: Account): Int { return account.balance(); }
```

## E0316: Type that cannot be inherited

A class can inherit from one class, which must be `open` or `abstract`, and from several interfaces. There is only one level of classes.

```rob
class Animal;
class Dog : Animal;
```

```rob
open class Animal;
class Dog : Animal;
```

## E0317: Inherited method that must be written

A class must write all the methods that its interfaces and its abstract class leave empty.

```rob
interface Shape { fun area(): Double; }
data class Square(side: Double) : Shape;
```

```rob
interface Shape { fun area(): Double; }
class Square : Shape {
    side: Double;

    Square(side: Double) {
        this.side = side;
    }

    override fun area(): Double { return side * side; }
}
```

## E0318: Method that does not match the one it redefines

A method that takes the place of another one needs the same signature. The new one says `override`, also when it is a method of an interface, or `toString`, which every type has. A method of a class can only be redefined if it is `open`.

```rob
open class Animal { open fun name(): String { return "animal"; } }
class Dog : Animal { fun name(): String { return "dog"; } }
```

```rob
open class Animal { open fun name(): String { return "animal"; } }
class Dog : Animal { override fun name(): String { return "dog"; } }
```

## E0319: Method without a body, or abstract method with one

A function needs a body. Only an `abstract` method and a method of an interface can have none.

```rob
class Shape { fun area(): Double; }
```

```rob
abstract class Shape { abstract fun area(): Double; }
```

## E0320: Type that does not implement the interface needed

This type does not have an interface that the code needs. For example, the key of a `Map` must be `Hashable`.

```rob
class Point { x: Int = 0; }
fun f(names: Map<Point, String>): Unit { }
```

```rob
data class Point(x: Int, y: Int);
fun f(names: Map<Point, String>): Unit { }
```

## E0321: Type argument that must be written

Nothing says which type to use here. Give a type to the variable, or write it in the call.

```rob
fun main(): Unit {
    List.empty();
}
```

```rob
fun main(): Unit {
    names: List<String> = List.empty();
}
```

## E0322: Generic code that needs an infinite number of versions

Each call of this function needs a version for a larger type, without end.

```rob
fun grow<T>(x: T): Unit { grow((x, x)); }
fun main(): Unit { grow(1); }
```

```rob
fun size<T>(x: List<T>): Int { return x.size(); }
fun main(): Unit { size(List.of(1, 2)); }
```

## E0323: Generic method called through an interface

The compiler makes one version of a generic method for each type. Through an interface, it does not know which class has the method. Use a generic function, which knows the class.

```rob
interface Visitor { fun visit<T>(x: T): Unit; }
fun f(v: Visitor): Unit { v.visit(1); }
```

```rob
interface Visitor { fun visit<T>(x: T): Unit; }
fun f<V: Visitor>(v: V): Unit { v.visit(1); }
```

## E0324: `match` that forgets a case

A `match` needs an answer for each possible value. An arm with a condition does not count. `_` accepts all the others.

```rob
enum Color { Red, Green; }
fun f(color: Color): Int {
    return match (color) { Color.Red -> 1 };
}
```

```rob
enum Color { Red, Green; }
fun f(color: Color): Int {
    return match (color) { Color.Red -> 1, Color.Green -> 2 };
}
```

## E0325: Variable or field without a value

A variable can receive its value later, but on every path before it is read. A field needs one at the end of each constructor. Before that, a constructor can only use the fields that have one, not the whole object. The constructor of an `open` or `abstract` class can never use the whole object, because the fields of a derived class have no value yet.

```rob
fun f(ok: Bool): Int {
    x: Int;
    if (ok) { x = 1; }
    return x;
}
```

```rob
fun f(ok: Bool): Int {
    x: Int;
    if (ok) { x = 1; } else { x = 2; }
    return x;
}
```

## E0326: `static mut` field whose type is not `Copy`

Any function can change a `static mut` field, at any time. So it can only have a simple value, such as a number, which is copied when it is read.

```rob
class Registry { static mut names: List<String> = List.empty(); }
```

```rob
class Registry { static mut count: Int = 0; }
```

## E0327: Type that contains itself

An object can contain another one of its own type, but not always: nobody could create the first one. An optional field, a `List` or another variant of the `enum` gives an end. The error is also for a `Copy` type that contains itself, because its copy would need memory, and for a type that needs a larger one, as in `data class A<T>(next: A<List<T>>?);`.

```rob
data class Node(value: Int, next: Node);
```

```rob
data class Node(value: Int, next: Node?);
```

## E0328: Object that could be replaced by one of another class

Behind an interface or an open class, the object can be of any class, which can have another size. So it can change, but not be replaced.

```rob
interface Shape { mut fun grow(): Unit; }
class Square : Shape {
    mut side: Int;

    Square(side: Int) {
        this.side = side;
    }

    override mut fun grow(): Unit { side += 1; }
}
fun change(mut shape: Shape): Unit { shape = Square(1); }
```

```rob
interface Shape { mut fun grow(): Unit; }
class Square : Shape {
    mut side: Int;

    Square(side: Int) {
        this.side = side;
    }

    override mut fun grow(): Unit { side += 1; }
}
fun change(mut shape: Shape): Unit { shape.grow(); }
```

## E0329: Method that needs two objects of the same class

This method compares or mixes two objects of the same class. Here, each one can be of a different class. A generic function says that they have the same one.

```rob
fun order(a: Comparable, b: Comparable): Int { return a.compareTo(b); }
```

```rob
fun order<T: Comparable>(a: T, b: T): Int { return a.compareTo(b); }
```

## E0330: Missing or useless `try`

`try` is written before each call that can throw, and only there. So the reader sees where the function can stop.

```rob
fun read(): File throws IoError { return File.open("a.txt"); }
```

```rob
fun read(): File throws IoError { return try File.open("a.txt"); }
```

## E0331: Error that nobody catches or declares

An error must be caught, or be in the `throws` of the function. A `test` needs neither: an error that arrives there makes it fail, with the message of the error.

```rob
fun read(): File { return try File.open("a.txt"); }
```

```rob
fun read(): File throws IoError { return try File.open("a.txt"); }
```

## E0332: `catch` that is never used

Nothing in the `try` block can throw this error, or a `catch` above has it already.

```rob
fun main(): Unit {
    try { println("a"); } catch (e: IoError) { }
}
```

```rob
fun main(): Unit {
    println("a");
}
```

## E0333: `equals` written without `hash`

Two equal objects need the same `hash`, or a `Map` could not find them. Write both, or none in a `data class`.

```rob
class Id : Hashable {
    n: Int;

    Id(n: Int) {
        this.n = n;
    }

    override fun equals(other: This): Bool { return n == other.n; }
}
```

```rob
class Id : Hashable {
    n: Int;

    Id(n: Int) {
        this.n = n;
    }

    override fun equals(other: This): Bool { return n == other.n; }
    override fun hash(): Long { return n.hash(); }
}
```

## E0334: Wrong use of a function that yields

A function that yields gives its values one by one, to a loop. It has no result to keep in a variable.

```rob
fun numbers(): yields Int { yield 1; yield 2; }
fun main(): Unit {
    all: Int = numbers();
}
```

```rob
fun numbers(): yields Int { yield 1; yield 2; }
fun main(): Unit {
    for (n: Int in numbers()) { println("${n}"); }
}
```

## E0335: Missing or misplaced `await`

The call of an `async` function can take a long time, so the code shows where it waits. Only another `async` function, a `test`, or the lambda given to `spawn` can wait.

```rob
async fun size(url: String): Int { return url.length(); }
fun show(): Unit { println("${size("a")}"); }
```

```rob
async fun size(url: String): Int { return url.length(); }
async fun show(): Unit { println("${await size("a")}"); }
```

## E0336: Wrong use of `Droppable`

The compiler calls `drop` when the object is destroyed, once. So a program never calls it, and nothing can copy the object without its own `clone`. To close something earlier, end the block of its variable, or give it to a function with `move`.

```rob
class Door : Droppable {
    name: String;

    Door(name: String) {
        this.name = name;
    }

    override mut fun drop(): Unit { println("close ${name}"); }
}
fun main(): Unit {
    mut door: Door = Door("front");
    door.drop();
    println("outside");
}
```

```rob
class Door : Droppable {
    name: String;

    Door(name: String) {
        this.name = name;
    }

    override mut fun drop(): Unit { println("close ${name}"); }
}
fun close(move door: Door): Unit { }
fun main(): Unit {
    door: Door = Door("front");
    close(move door);
    println("outside");
}
```

## E0401: Use of a value that was moved

`move` gives the value to someone else, so this variable is empty. Use the value before, or give a `clone()`.

```rob
fun send(move name: String): Unit { }
fun f(move name: String): Unit {
    send(move name);
    println(name);
}
```

```rob
fun send(move name: String): Unit { }
fun f(move name: String): Unit {
    println(name);
    send(move name);
}
```

## E0402: Value given away by someone who does not own it

Only the owner of a value can give it away. A parameter without `move` belongs to the caller, and a field to its object. Give a `clone()`, or lend the value with `view`. The names of a `match` only read a variable: `match (move x)` gives them its parts.

```rob
class User {
    name: String;

    User(name: String) {
        this.name = name;
    }

    fun give(): String { return name; }
}
```

```rob
class User {
    name: String;

    User(name: String) {
        this.name = name;
    }

    fun give(): view String { return name; }
}
```

## E0403: Missing or useless `move`

`move` is written where a value is given away, and only there. So the reader sees where a variable becomes empty. A new value, as in `send("Ada")`, and a value that is copied, as an `Int`, need no `move`.

```rob
fun send(move name: String): Unit { }
fun f(move name: String): Unit { send(name); }
```

```rob
fun send(move name: String): Unit { }
fun f(move name: String): Unit { send(move name); }
```

## E0404: Value taken from the caller and not replaced

A function can take the content of a `mut` parameter or field, but it must put another value there before its end.

```rob
class Log {
    mut lines: List<String> = List.empty();
    mut fun take(): List<String> { return lines; }
}
```

```rob
class Log {
    mut lines: List<String> = List.empty();
    mut fun take(): List<String> {
        old: List<String> = lines;
        lines = List.empty();
        return old;
    }
}
```

## E0405: Lambda that is kept, and must be `move`

This lambda lives longer than the function, so it cannot read its variables. With `move`, it takes them.

```rob
fun later(move name: String): () -> Unit {
    return () -> println(name);
}
```

```rob
fun later(move name: String): () -> Unit {
    return move () -> println(name);
}
```

## E0406: Missing or useless `mut`

`mut` is written where a call can change a value, and only there. So the reader sees what can change.

```rob
fun fill(mut names: List<String>): Unit { names.add("Ada"); }
fun f(mut names: List<String>): Unit { fill(names); }
```

```rob
fun fill(mut names: List<String>): Unit { names.add("Ada"); }
fun f(mut names: List<String>): Unit { fill(mut names); }
```

## E0407: Value changed and used at the same time

While a call changes a value, nothing else can use it.

```rob
fun addAll(mut target: List<Int>, source: List<Int>): Unit { }
fun f(mut numbers: List<Int>): Unit { addAll(mut numbers, numbers); }
```

```rob
fun addAll(mut target: List<Int>, source: List<Int>): Unit { }
fun f(mut numbers: List<Int>): Unit {
    copy: List<Int> = numbers.clone();
    addAll(mut numbers, copy);
}
```

## E0408: Value changed while a view still reads it

A view reads inside another value. This value cannot change as long as the view is used.

```rob
fun f(mut words: List<String>): Unit {
    first: view String = words.get(0);
    words.add("end");
    println(first);
}
```

```rob
fun f(mut words: List<String>): Unit {
    first: view String = words.get(0);
    println(first);
    words.add("end");
}
```

## E0409: View that lasts longer than its value

A view cannot last longer than the value that it reads. Return the value itself.

A `mut view` only looks at a value of someone else. `x += 1` changes this value, but `x = other` makes `x` look at another one. A new value, as in `x = 7`, would then belong to nobody: give it to the owner with `items.set(0, 7)`.

```rob
fun greet(name: String): view String { return "Hello ${name}"; }
```

```rob
fun greet(name: String): String { return "Hello ${name}"; }
```

## E0410: Missing or wrong source of a returned view

The caller must know what a returned view reads. With several parameters, name them: `view(a, b)`.

```rob
fun longest(a: String, b: String): view String {
    return if (a.length() >= b.length()) { a } else { b };
}
```

```rob
fun longest(a: String, b: String): view(a, b) String {
    return if (a.length() >= b.length()) { a } else { b };
}
```

## E0411: View written where a value is stored

A view is only for a variable or a result. A field, a parameter or a list keeps the value itself, or a `shared` handle. A parameter without `mut` or `move` already reads without a copy.

```rob
data class Parser(text: view String);
```

```rob
data class Parser(text: String);
```

## E0412: Content of a `Cell` or a `Mutex` that is kept

`getMut` lends the content of a `Cell` or of a `Mutex` for one action: a call, or a loop. A variable cannot keep it.

```rob
class Bank {
    names: Cell<List<String>> = Cell(List.empty());
    fun clear(): Unit {
        all: mut view List<String> = names.getMut();
        all.clear();
    }
}
```

```rob
class Bank {
    names: Cell<List<String>> = Cell(List.empty());
    fun clear(): Unit { names.getMut().clear(); }
}
```

## E0413: `Cell` or `Mutex` used while its content is lent

While `getMut` lends the content of a `Cell`, no code that runs can use this cell, even through another function. While a `Mutex` is locked, no code can lock another one, nor wait for a thread: two threads could wait for each other without end.

```rob
class Bank {
    names: Cell<List<String>> = Cell(List.empty());
    fun reset(): Unit { names.set(List.empty()); }
    fun f(): Unit {
        for (name: String in names.getMut()) { reset(); }
    }
}
```

```rob
class Bank {
    names: Cell<List<String>> = Cell(List.empty());
    fun reset(): Unit { names.set(List.empty()); }
    fun f(): Unit {
        for (name: String in names.getMut()) { println(name); }
        reset();
    }
}
```

## E0414: Value that threads cannot share

Two threads cannot use a `Cell`, a `static mut` field or a lambda at the same time. A `Mutex` lends its content to one thread at a time, and an `Atomic` is a number that several threads can change.

```rob
class Counter { total: Cell<Int> = Cell(0); }
fun f(counter: shared Counter): Unit {
    copy: shared Counter = counter;
    spawn(move () -> copy.total.set(1));
}
```

```rob
class Counter { total: Atomic<Int> = Atomic(0); }
fun f(counter: shared Counter): Unit {
    copy: shared Counter = counter;
    spawn(move () -> copy.total.set(1));
}
```

## E0338: Wrong use of a parallel loop

`parallel for` shares its turns between the cores of the computer, so it needs to know them all when it starts: it reads a range such as `0..n`, a `List` or an `Array`. The other turns go on at the same time, so a turn cannot stop the loop with `break` or `return`, nor wait with `await`. It can end early with `continue`, and it can throw an error.

```rob
fun f(values: List<Int>): Unit {
    parallel for (value: Int in values) {
        if (value < 0) { break; }
        println("${value}");
    }
}
```

```rob
fun f(values: List<Int>): Unit {
    parallel for (value: Int in values) {
        if (value < 0) { continue; }
        println("${value}");
    }
}
```

## E0415: Value that several turns of a parallel loop use

The turns of a `parallel for` run at the same time, so two of them cannot use a value that one of them changes. A turn can change what it declares, its own element with `mut`, or the element `i` of a list when the loop counts with `i`. For a sum, write each result in a list, and add them after the loop.

```rob
fun f(values: List<Int>): Int {
    mut total: Int = 0;
    parallel for (value: Int in values) { total += value * value; }
    return total;
}
```

```rob
fun f(values: List<Int>): Int {
    mut squares: List<Int> = List.filled(values.size(), 0);
    parallel for (i: Int in 0..values.size()) {
        squares.set(i, values.get(i) * values.get(i));
    }
    return squares.sum();
}
```

## E0337: Wrong `native` function

The code of a `native` function is in C, which can break what Rob guarantees. So it is always `private`, outside of a type, without a body: write a class or a function that calls it, for the rest of the program. Its types are numbers, `Bool`, `String` and `Pointer`, with lambdas that C calls before it ends. C can give `NULL`, so what comes from it is a `String?` or a `Pointer?`.

```rob
native fun getenv(name: String): String;
fun main(): Unit { println(getenv("HOME")); }
```

```rob
private native fun getenv(name: String): String?;
fun main(): Unit { println(getenv("HOME") ?: "no home"); }
```
