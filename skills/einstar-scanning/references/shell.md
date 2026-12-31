# From a shell, without MCP

The same commands, with the same checks, in the program `einstar-probe`. Answers are JSON; the exit code of
`--call` is 0 when it went well.

```sh
einstar-probe --commands                                       # all commands with parameters
einstar-probe --call state.read
einstar-probe --call scan.detail --with mm=0.5
einstar-probe --call scan.open --with "name=2026-12-31 19-10-05"
einstar-probe --call state.wait --with for=ready
einstar-probe --call model.picture --with from=top --with show=seen --out top.png
einstar-probe --call model.export --with format=stl
```

`--with` takes `name=value`, a whole JSON object, or `-` to read JSON from standard input. `--confirm` is
what `confirm: true` is elsewhere. `--out` never replaces a file.

Many commands in one go, one JSON request per line in and one answer per line out:

```sh
einstar-probe --headless --shell --scans scans < steps.jsonl
```

```json
{"id": "scan.open", "params": {"name": "chair refined"}}
{"id": "state.wait", "params": {"for": "ready"}}
{"steps": [{"id": "model.table", "params": {"hide": true}}, {"id": "model.holes", "params": {"fill": "small"}}]}
{"id": "model.picture", "params": {"from": "corner"}, "out": "chair.png"}
{"id": "model.export", "params": {"format": "stl"}}
```

Each answer is `{"ok": true, "result": ...}` or `{"ok": false, "error": ..., "kind": ...}`. The lines after
a refusal still run, so check the answers.

- Without `--headless` they go to the live view that is running (`--port`, 8317 unless given).
- `--headless` runs one of its own: for saved scans, or with `--replay` and `--calibration` for a
  recording. The scanner itself needs the live view. It does not disturb a live view that is running, but the same scan
  cannot be open in both.
- Lights stay on only while someone watches. A single `--call` does not watch, so switching lights on that
  way works only while the page is open. `--shell` watches from the moment it switched them on until
  the scanner is stopped, it ends, or 5 minutes after its last line began.
