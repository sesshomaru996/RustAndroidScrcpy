# RustAndroidScrcpy — Running, recording, and replaying workflows

Pass the JSON below to the `run` tool for the selected device. Each step contains the arguments for one tool plus a `tool` field. If you already know the sequence, make one `run` call instead of asking the AI for each next action.

## Run and save a workflow

This example uses a test app. Replace the package and IDs with values from the actual device. For reliable playback across devices, prefer resource IDs over coordinates or visible text.

```json
{
  "save": "connect-smoke",
  "vars": {"SERVER": "192.168.1.100:8080"},
  "package": "com.example.remote",
  "evidence": true,
  "steps": [
    {"tool": "app", "action": "launch", "package": "com.example.remote"},
    {"tool": "wait", "target": "com.example.remote:id/address", "timeout_ms": 10000},
    {"tool": "action", "type": "fill", "target": "com.example.remote:id/address", "text": "${SERVER}"},
    {"tool": "action", "type": "click", "target": "com.example.remote:id/connect"},
    {"tool": "wait", "target": "com.example.remote:id/dashboard"},
    {"tool": "action", "type": "assert_text", "text": "Connected"},
    {"tool": "assert_no_crash", "package": "com.example.remote"}
  ]
}
```

- Omit `save` to run without saving. With `save`, the workflow is saved **before execution**, even if a later step fails. Existing names cannot be overwritten. Use 1–64 ASCII letters, digits, hyphens (`-`), or underscores (`_`).
- List workflows with `{"list":true}`. Replay with `{"name":"connect-smoke","vars":{"SERVER":"192.168.1.101:8080"}}`. Only steps are saved, not top-level `vars`, `evidence`, or log filters. All devices under the same Windows account share `%LOCALAPPDATA%\RustAndroidScrcpy\automation\workflows`.
- A variable replaces an entire direct field value in a step (a string, number, or boolean), not part of a string. Missing variables stop execution before the first action. Do not save literal text for `fill`. For passwords, use `"secret":"TEST_PASSWORD"` instead of `"text"` in the `fill` step and set the `RAS_SECRET_TEST_PASSWORD` environment variable for the tool process. Keep passwords out of `vars`, selectors, and assertions.
- A workflow accepts 1–128 steps: `app`, `action`, `wait`, `snapshot`, `screenshot`, `logs`, `debug`, `performance`, or `assert_no_crash`. Nested `run` calls are not allowed. Actions are not retried automatically. The `assert_no_crash` assertion checks for observed crash or ANR records from the start of the run through that step. It fails if the log window was truncated. Passing does not guarantee a bug-free app.

## Read the results

Check `ok`, `passed`, `total`, and `ms`. Execution stops at the first error and returns `failedStep` (one-based) and `error`. Completed steps are not rolled back. The `report` field points to a local JSON report containing only tool types, timing, outcomes, counts, and evidence paths, not full arguments or error details. If the report could not be written, check `reportError`. Do not repeat actions just to generate a report.

To return the final state to the AI, end with `snapshot`, `screenshot`, `logs`, `debug`, or `performance`. The final step’s data appears in `output`. The AI does not receive the full results of every step.

Set `evidence:true` to request a screenshot and error-level logs since the start of the run on failure. Set the top-level `package` to filter those logs. Automatic evidence collection is off by default because screenshots may contain private data. Explicit `screenshot`, `logs`, or `debug` steps can still create files when automatic evidence collection is off.

## Record tool calls

1. Call `run` with `{"record":"start"}`.
2. Call `action`, `wait`, or `app` (`launch` or `stop`) individually. Only successful calls are recorded. Steps inside another `run` and manual interactions in the Mirror window are excluded.
3. Call `run` with `{"record":"stop","name":"demo"}`. Each ordinary text input becomes an `INPUT_n` variable, where `n` is the step number. See the returned `variables` list. For `secret`, only the reference name is recorded. If the name already exists, choose another. Use `{"record":"cancel"}` to discard an unfinished recording.
4. If step 2 of the recording filled a text field, replay with `{"name":"demo","vars":{"INPUT_2":"sample"}}`. Check selectors and coordinates before replaying on a different device. Unfinished recordings are device-specific, so stop or cancel recording before handing over control.
