# SQLite

A program that uses a C library, without another tool. `src/sqlite/database.rob` has the functions
of SQLite, which `rob bind` wrote from its header, and puts them behind the class `Database`. The rest of the program never sees
C: an error is a `SqlError`, and the database closes by itself.

It needs the library and its files for developers, such as `apt install libsqlite3-dev`. Then:

```sh
rob run
rob test
```
