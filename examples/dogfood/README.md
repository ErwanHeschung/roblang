# tasks

A server that keeps tasks, written to try Rob on a real program (#47): JSON, routes, users, a file,
filters, undo, reports and tests. The standard library has no HTTP server yet, so the program reads
one request on each line.

```sh
rob run < requests.txt     # the answers, and the tasks in tasks.jsonl
rob test
```

| Folder | |
|---|---|
| `src/json` | the values, the parser, and how to write them |
| `src/http` | requests, routes, and the errors that have an answer |
| `src/tasks` | the tasks, their file, the filters, the reports and the history |
| `src/app` | what each route does |

All the errors arrive in `Router.answer`, which is the only place that turns one into a response.
