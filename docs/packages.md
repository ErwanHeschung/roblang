# Dependencies

A project can use the code of another one. For now, this is a folder of the same computer.

## Using a project

`rob.toml` gives its name and its folder, from the folder of this `rob.toml`:

```toml
name = "tasks"
version = "0.1.0"

[dependencies]
json = { path = "../json" }
```

Its names are then imported as those of any package, and they start with its name:

```rob
import json.Json;
import json.*;
```

`rob` always reads the current files of this folder: nothing is copied, and there is nothing to run
after a change.

## Sharing code

A project `json` shares what is in `src/json`, with the folders inside. These files start with
`package json;`, so an import is the same in the project and in those that use it. A `private`
declaration stays in its file, as always.

```
json/
  rob.toml          name = "json"
  src/
    json/           shared
      value.rob     package json;
    main.rob        optional, not shared
```

Without `src/main.rob`, `rob check`, `rob test` and `rob fmt` work, and there is no program to build.

The name must be one that Rob can read: `my_json` and not `my-json`.

## Rules

- A file only sees its own project and the dependencies that the `rob.toml` of this project names.
  If `json` uses `text`, a program that needs `text` too must name it.
- A name is only used once: two dependencies cannot have the same one, and neither can a dependency
  and a folder of `src`. This also counts the dependencies of the dependencies.
- Two projects cannot depend on each other.
- The C libraries of `[native]` are added to those of the program.
- `rob test`, `rob fmt`, `rob check --fix` and an editor that renames never change or run the code of
  a dependency. Do this from its own folder.

[`examples/dogfood`](../examples/dogfood) uses [`examples/json`](../examples/json).
