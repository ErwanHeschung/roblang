#!/bin/sh
# Try it: `rob run` in a terminal, then `sh requests.sh` in another one.
url=${1:-http://localhost:8080}

# ask USER METHOD PATH [BODY]. The user `-` is nobody.
ask() {
    echo "> $*"
    if [ "$1" = - ]; then user=; else user="X-User: $1"; fi
    # The `curl` of Windows loses some letters of its arguments, so it reads the body.
    printf '%s' "${4:-}" | curl -s --max-time 20 -w ' %{http_code}\n' -X "$2" -H "$user" \
        ${4:+-d @-} "$url$3"
}

ask - GET /
ask ada POST /tasks '{"title": "Write the parser", "priority": "high", "due": "2026-03-01"}'
ask ada POST /tasks '{"title": "Write the tests"}'
ask bob POST /tasks '{"title": "Buy \"good\" coffee ☕", "due": "2026-01-15"}'
ask bob POST /tasks '{"title": "Write the tests"}'
ask - POST /tasks '{"title": "Nobody"}'
ask bob POST /tasks '{"title": "Rest", "priority": "huge"}'
ask bob POST /tasks '{"title": 3}'
ask bob POST /tasks '{"title": '
ask ada PATCH /tasks/1 '{"status": "done"}'
ask ada PATCH /tasks/1 '{"status": "doing", "title": "Write the JSON parser"}'
ask bob PATCH /tasks/1 '{"title": "Mine now"}'
ask root PATCH /tasks/3 '{"due": null, "priority": "low"}'
ask ada POST /tasks/1/labels/code
ask ada POST /tasks/1/labels/code
ask ada DELETE /tasks/1/labels/home
ask bob POST /tasks/1/comments '{"text": "Do not forget the escapes"}'
ask - GET /tasks/1
ask - GET /tasks/42
ask - GET /tasks/abc
ask - GET '/tasks?sort=priority&limit=2'
ask - GET '/tasks?owner=ada&status=todo'
ask - GET '/tasks?search=write%20the&sort=title'
ask - GET '/tasks?sort=color'
ask - PATCH /tasks
ask - GET /nothing
ask - PUSH /
ask bob DELETE /tasks/1
ask bob DELETE /tasks/3
ask ada DELETE /tasks/2
ask bob POST /undo
ask ada POST /undo
ask - GET /history
ask - GET /reports/board
ask - GET /reports/csv
ask - GET /reports/pdf
ask - GET /stats
