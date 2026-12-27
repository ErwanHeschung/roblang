# Dependencies

A project can use the code of another one, from a `git` address or from a folder of the same computer.

```sh
rob add https://github.com/ada/json   # its last version
rob update                            # newer versions of all of them, or 'rob update json'
rob remove json
```

## Using a project

`rob add` writes in `rob.toml`, which can also be changed by hand:

```toml
name = "tasks"
version = "0.1.0"

[dependencies]
json = { git = "https://github.com/ada/json", version = "1.2.0" }
tools = { path = "../tools" }     # from the folder of this rob.toml
```

Its names are then imported as those of any package, and they start with its name:

```rob
import json.Json;
import json.*;
```

With a `path`, `rob` always reads the current files of the folder: nothing is copied, and there is
nothing to run after a change.

With a `git`, the next command that needs the code downloads it, with the `git` of the computer. A
private project works if `git clone` does. The address starts with `https://` or `ssh://`, or is
written as `git@github.com:ada/json`.

## Versions

A version is a `git` tag with three numbers: `v1.2.0`. To publish one, `git tag v1.2.0` and
`git push --tags` are enough: there is no other site.

`version = "1.2.0"` accepts this version and the newer ones that do not break the code: up to `2.0.0`
excluded, or for `0.3.1`, up to `0.4.0` excluded. A program has a single version of each dependency:
the highest of those that are asked for. If `json` 1.2.0 and 1.4.0 are needed, both use 1.4.0. If they
are too different, such as 1.2.0 and 2.0.0, `rob` names who needs them and stops.

So a new version changes nothing until `rob update`. It never goes to one that can break the code: it
says that it exists.

`rob` writes the commit of each version in `rob.lock`, next to `rob.toml`. Keep both in `git`: everybody
then has the same code, even if someone moves a tag.

The code is in `~/.cache/rob/packages`, once for all the projects. When it is there and `rob.lock` is
right, `rob` needs no network. This folder can be deleted.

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
- A project that comes from `git` cannot need a `path`, which only exists on the computer of its author.
- Nothing of a dependency runs when it is downloaded. `rob add` says if it calls C code, which Rob
  cannot check.
- The C libraries of `[native]` are added to those of the program.
- `rob test`, `rob fmt`, `rob check --fix` and an editor that renames never change or run the code of
  a dependency. Do this from its own folder.

[`examples/dogfood`](../examples/dogfood) uses [`examples/json`](../examples/json).
