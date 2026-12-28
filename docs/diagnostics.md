# Rob Diagnostics

> **Issue:** [#19 Diagnostics engine](https://github.com/ErwanHeschung/roblang/issues/19)
> **Companion:** [ADR 0003](adr/0003-ai-friendly-language.md)

The compiler describes each problem with a stable code, a position, a message and, when
possible, some advice. The same data is written as text for people and as JSON for tools.

## Text

```
main.rob:3:5: error[E0115]: Rob has no 'var'
 3 |     var count: Int = 0;
   |     ^^^
   = fix: replace 'var' with 'mut'
```

`help` explains what to do. `fix` describes a change that a tool can apply, given in full in
the JSON output.

`rob check --fix` applies the fixes that are marked `safe`, writes the files, and shows the errors
that remain. An error with several safe fixes is left alone, because someone must choose.

It writes the missing `mut` and `move`. If a function changes its parameter, the parameter becomes
`mut`, then each call says `mut x`, then the variable of each caller becomes `mut`. A `mut` that would
change more than the code around it stays a suggestion: in the signature of a method that is `open`,
inherited or in an interface, on a `static` field, on a parameter that is a copied value such as an
`Int`, and in a loop on something else than a list.

## JSON

`rob check --json file.rob` writes one object per line on the standard output, and nothing if
there are no errors. The object below is shown on several lines for readability.

```json
{
  "schema": 1,
  "code": "E0115",
  "severity": "error",
  "message": "Rob has no 'var'",
  "file": "main.rob",
  "span": { "start": 24, "end": 27, "line": 3, "column": 5 },
  "help": null,
  "fixes": [
    {
      "title": "replace 'var' with 'mut'",
      "applicability": "safe",
      "edits": [{ "file": "main.rob", "start": 24, "end": 28, "text": "mut " }]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `schema` | Version of this format. It increases when a field changes or disappears, not when one is added. |
| `code` | Stable code, listed below. |
| `severity` | Always `error` for now. |
| `message` | What is wrong. The wording can change, so rely on `code`. |
| `file` | The file with the problem. |
| `span` | Where the problem is. `start` and `end` are byte offsets, and `end` is excluded. `line` and `column` start at 1, and columns count characters. |
| `help` | Advice in words, or `null`. |
| `fixes` | Possible changes, often empty. |
| `fixes[].applicability` | `safe` if the fix preserves the intent of the program, `suggestion` if it must be reviewed. |
| `fixes[].edits` | Text replacements, in source order. All of them must be applied together. Their `file` can be another one than the one of the error. |

An error can have several fixes. Each one is enough alone, and the best comes first. A fix that adds
a copy or a `shared` handle is always a `suggestion`, because it has a cost.

Edits use the offsets of the original file, and never overlap. To apply several, sort them by
`start` then `end`, and begin with the last one.

The command exits with 0 if there are no errors, 1 if there are some, and 2 if it could not
run. In that last case, the reason is on the standard error, as text.

## Codes

`rob explain E0312` writes the rule behind a code, with a program that is refused and one that is
accepted. [`errors.md`](errors.md) has all of them.

A code keeps its meaning once released, and is never reused. `crates/rob_cli/tests/rejected/` has
examples of programs for each one.

| Code | Problem |
|---|---|
| E0001 | Unexpected character |
| E0002 | Invalid number |
| E0003 | Number too large |
| E0004 | Invalid character literal |
| E0005 | Invalid escape sequence |
| E0006 | `$` without an interpolation |
| E0007 | String never closed |
| E0008 | Interpolation never closed |
| E0009 | Comment never closed |
| E0010 | Strings nested too deeply |
| E0101 | Something else was expected |
| E0102 | Invalid assignment target |
| E0103 | Operator that cannot be chained |
| E0104 | `if` used as a value without `else` |
| E0105 | `try` block without `catch` or `finally` |
| E0106 | `try` block used as a value |
| E0107 | Interpolation in a pattern |
| E0108 | Modifier written twice |
| E0109 | `mut fun` or `move fun` outside a type |
| E0110 | Constant without a value |
| E0111 | Nested type |
| E0112 | Import after a declaration |
| E0113 | Declaration inside a function |
| E0114 | Code nested too deeply |
| E0115 | Syntax from another language |
| E0116 | `yield` outside a function that yields |
| E0117 | Empty range in a pattern |
| E0118 | Written another way in Rob |
| E0201 | Unknown name |
| E0202 | Unknown type |
| E0203 | Unknown variant |
| E0204 | Name declared twice |
| E0205 | `this`, `super` or `This` outside a type |
| E0206 | `view` of something that is not a parameter |
| E0207 | Import or package that matches no file |
| E0208 | Name in one of several patterns |
| E0209 | `break` or `continue` outside a loop |
| E0301 | Wrong type |
| E0302 | Operator applied to the wrong types |
| E0303 | Number that does not fit in its type |
| E0304 | Function that can end without a value |
| E0305 | Missing or extra arguments |
| E0306 | No overload accepts the arguments |
| E0307 | Several overloads accept the arguments |
| E0308 | Call of something that is not a function |
| E0309 | `?:` on a value that always exists |
| E0310 | Unknown element of a tuple |
| E0311 | `as` between primitive types |
| E0312 | Change of a value that is not `mut` |
| E0313 | Unknown member |
| E0314 | Static member used on an object, or the opposite |
| E0315 | Private member used outside its type |
| E0316 | Type that cannot be inherited |
| E0317 | Inherited method that must be written |
| E0318 | Method that does not match the one it redefines |
| E0319 | Method without a body, or abstract method with one |
| E0320 | Type that does not implement the interface needed |
| E0321 | Type argument that must be written |
| E0322 | Generic code that needs an infinite number of versions |
| E0323 | Generic method called through an interface |
| E0324 | `match` that forgets a case |
| E0325 | Variable or field without a value |
| E0326 | `static mut` field whose type is not `Copy` |
| E0327 | Type that contains itself |
| E0328 | Object that could be replaced by one of another class |
| E0329 | Method that needs two objects of the same class |
| E0330 | Missing or useless `try` |
| E0331 | Error that nobody catches or declares |
| E0332 | `catch` that is never used |
| E0333 | `equals` written without `hash` |
| E0334 | Wrong use of a function that yields |
| E0335 | Missing or misplaced `await` |
| E0336 | Wrong use of `Droppable` |
| E0337 | Wrong `native` function |
| E0338 | Wrong use of a parallel loop |
| E0401 | Use of a value that was moved |
| E0402 | Value given away by someone who does not own it |
| E0403 | Missing or useless `move` |
| E0404 | Value taken from the caller and not replaced |
| E0405 | Lambda that is kept, and must be `move` |
| E0406 | Missing or useless `mut` |
| E0407 | Value changed and used at the same time |
| E0408 | Value changed while a view still reads it |
| E0409 | View that lasts longer than its value |
| E0410 | Missing or wrong source of a returned view |
| E0411 | View written where a value is stored |
| E0412 | Content of a `Cell` or a `Mutex` that is kept |
| E0413 | `Cell` or `Mutex` used while its content is lent |
| E0414 | Value that threads cannot share |
| E0415 | Value that several turns of a parallel loop use |
