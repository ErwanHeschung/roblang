# Rob standard library

The signatures of the types and functions that a program can use without an import. They
have no bodies: `rob_codegen` writes what each one does. `rob check` reads these files to know which
names exist.

They cover what the [reference programs](../examples) and the specification use, and will
grow with M5. Functions without a body are only allowed here, so `rob check` reports them as
errors if you give it one of these files.

| File | Content |
|---|---|
| `primitives.rob` | `Int`, `Long`, `Double`, `Bool`, `Char`, `Unit`, `Range`, ... |
| `interfaces.rob` | `Any`, `Copy`, `Clonable`, `Comparable`, `Hashable`, `Numeric`, `Sendable`, `Primitive`, `Error`, `Droppable`, `Size`, ... |
| `option.rob` | `Option`, behind `T?` |
| `string.rob` | `String` |
| `collections.rob` | `List`, `Map`, `Set`, `Queue` |
| `array.rob` | `Array`, whose size is a part of its type |
| `cell.rob` | `Cell` |
| `weak.rob` | `Weak`, behind `weak T` |
| `io.rob` | `println`, `readLine`, `File`, `IoError` |
| `log.rob` | `Log`, `LogLevel` |
| `panic.rob` | `panic`, `assert` |
| `thread.rob` | `spawn`, `Task`, `Mutex`, `Atomic` |
| `async.rob` | `Http`, `HttpError`. `Http` needs libcurl when the program runs |
| `system.rob` | `System`: the arguments of the program, and its environment |
| `server.rob` | `HttpServer`, `HttpRequest`, `HttpResponse` |

A method that only exists for some types says so after `where`:

```rob
public fun sum(): T where T: Numeric;       // List<Int>, but not List<String>
```
