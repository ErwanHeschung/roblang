# The style of the code

`rob fmt` writes the code again in the only style of the language. It has no settings.

```sh
rob fmt                 # all the files of the project
rob fmt src/main.rob    # one file
rob fmt --check         # changes nothing, and ends with the code 1 if a file is not in the style
```

It writes the name of each file that changes, and nothing if all of them are already in the style.
If a file cannot be read, the command shows the errors and no file changes. The names and the types
can be wrong.

Only the spaces, the new lines and what [means the same](#one-spelling) can change. After each file, the command
reads the new text again: if it is not the same program with the same comments, the file stays as it
was.

## Lines

- 4 spaces for each level, and lines of 100 characters at most. A text or a comment is never cut, so
  it can make a line longer.
- One statement, one member and one declaration on each line.
- At most one empty line in a row, and none after a `{` or before a `}`. There is always one after
  the package, after the imports, and between the variants of an enum and its members.

## Braces

What is between braces stays on one line if you wrote it on one line, it fits, and there is only one
statement:

```rob
fun name(): String { return "Ada"; }
if (total > 1) { return "big"; } else { return "small"; }
```

A new line after the `{` keeps it on several lines. In an `if` with its `else`, or a `try` with its
`catch`, all the braces are on one line or none.

It is the same for a `match`, and for an `enum` without members: all the items are on one line, or
each one has its own. A class or an interface with members always has several lines.

## Lists

Parameters, arguments and tuples are on one line if they fit. Otherwise each item has its line:

```rob
fun register(
    name: String,
    address: String,
    numbers: List<Int>,
    done: (Int) -> Bool
): Bool throws RegisterError {
```

Three cases are more compact:

- numbers and other constants fill each line;
- a call that is the only argument of another one starts on the same line: `print(List.of(`;
- a lambda with braces does not cut the list around it:

```rob
people.each((mut person: Person) -> {
    person.age += 1;
});
```

## Long expressions

Operators and calls start the new line:

```rob
isReady: Bool = first.length() + second.length() > third.size() && second.startsWith("a")
    || third.isEmpty();
names: List<String> = people
    .filter((person: Person) -> person.age > 18)
    .map((person: Person) -> person.name)
    .sorted();
```

The first call stays with a type, `this`, or a name of 3 letters at most: `List.of(1)`, `xs.map(f)`.

## One spelling

Some words can be written in several ways that mean the same. The command keeps one:

- a `,` after the last item and a `;` alone are left out;
- the modifiers are in the order `private static override open native`, with `abstract` in the place
  of `open`;
- the letters of a number are small, except for the digits of a hexadecimal one: `1e3`, `0xFF`;
- there are no parentheses around a whole value or a name: `if (a == 1)`, not `if ((a == 1))`. Those
  inside an operation stay, because they can make it clearer: `a + (b * c)`.

## Comments

A comment stays on its line, or at the end of the line. There is one space before it, so the comments
of several lines are not aligned.
