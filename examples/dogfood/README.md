# tasks

A server that keeps tasks, written to try Rob on a real program (#47): JSON, routes, users, a file,
filters, undo, reports and tests. The standard library gives the web
server, and the program does the rest.

```sh
rob run              # http://localhost:8080, and the tasks in tasks.jsonl
sh requests.sh       # in another terminal: many requests, with curl
rob test
```

The header `X-User` says who asks: a real server would check it. For another port:
`PORT=9000 rob run`.

| Folder | |
|---|---|
| [`../json`](../json) | another project, which `rob.toml` names: the values, the parser, and how to write them |
| `src/http` | requests, routes, and the errors that have an answer |
| `src/tasks` | the tasks, their file, the filters, the reports and the history |
| `src/app` | what each route does |

All the errors arrive in `Router.answer`, which is the only place that turns one into a response.
