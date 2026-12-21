# RustAndroidScrcpy — AI automation

Open PowerShell in the release folder alongside **ras.exe** and **tools**. Core features require an authorized ADB device but not the GUI, Node, Python, or an Android helper. The CLI and MCP share a Rust engine. The GUI and other processes share state through a local directory and file locks, not a Windows service.

## Getting started

```powershell
.\ras.exe device
.\ras.exe app --device 192.168.1.130 --action current
.\ras.exe snapshot --device 192.168.1.130 --limit 15
.\ras.exe snapshot --device 192.168.1.130 --mode delta
.\ras.exe --help
```

Replace the example IP with the device's Wi-Fi IP or serial. An IP selects only an **already online** device by its `wlan0` address. To connect first, run `.\ras.exe device --action connect --endpoint 192.168.1.130:PORT`, replacing `PORT` with the connection port shown after pairing. With multiple devices, specify the exact serial. Each CLI invocation starts a new process. You can pass JSON instead of flags or send UTF-8 JSON on stdin:

```powershell
@'
{"device":"192.168.1.130","steps":[{"tool":"app","action":"current"},{"tool":"snapshot","mode":"compact","limit":10}]}
'@ | .\ras.exe run -
```

The CLI prints JSON and exits with a nonzero status on errors, including workflows that return `ok:false`. MCP uses the same tool names and arguments. Results appear in `content` as text and, when requested, images.

## MCP

Choose **one** registration method. Adjust the executable path to match the extracted release folder. For Codex, use TOML:

```toml
[mcp_servers.rust_android_scrcpy]
command = 'D:\WorkingSpace\escrcpy\dist\RustAndroidScrcpy\ras.exe'
args = ["mcp", "--stdio"]
tool_timeout_sec = 180
```

For Claude Code or Gemini CLI, merge this into the existing JSON configuration:

```json
{"mcpServers":{"rust_android_scrcpy":{"command":"D:/WorkingSpace/escrcpy/dist/RustAndroidScrcpy/ras.exe","args":["mcp","--stdio"]}}}
```

The [rust-android-scrcpy skill](../skills/rust-android-scrcpy/SKILL.md) works independently of MCP. Copy the entire skill folder into the client's skills directory, for example `$HOME\.agents\skills\rust-android-scrcpy` for Codex. There is no need to load all the documentation at the start of a session.

STDIO is the default. Use one process per client.

Optional **Streamable HTTP** listens only on loopback. Set `RAS_HTTP_TOKEN` to a random secret of at least 32 non-whitespace ASCII characters, then run `.\ras.exe mcp --http 8765`. POST JSON to `http://127.0.0.1:8765/mcp` with an `Authorization: Bearer <token>` header. The server rejects browser `Origin` headers, limits requests to 1 MiB, and does not support SSE or OAuth. Each endpoint acts as **one controller** with a shared device selection and lease. Give each agent a separate port and token. Never expose the port publicly or grant untrusted clients the developer profile.

## 12 tools

| Tool | Behavior |
|---|---|
| device | `list`, `select` by `device`, or `connect` by `endpoint`. MCP retains the selection for the session. |
| app | `current`; `list` by `query` and `offset` (50 packages per page); `info`, `launch`, or `stop` by `package`; `install` from a local APK `path` using `adb install -r`. The `stop` action force-stops the app. |
| snapshot / action / wait / screenshot | See [UI Inspector](inspector.md). In MCP, set `inline:true` to include the image. The default is a file path, except for visual snapshots. |
| run | See [Workflows](workflows.md). Pass `devices` as an array of 1–16 distinct **serials** to run `steps` or a saved workflow by `name` on up to three devices at a time. Results are grouped by serial. Do not combine `devices` with `device`, `save`, `list`, or `record`. |
| logs / debug / performance | See [Diagnostics](diagnostics.md). The `since` argument accepts seconds, epoch milliseconds, `last_action`, or an `A…` ID from a write command. It sets a start time, not an end time. |
| files | Developer only: `list`, `push`, or `pull` with a `remote` path under `/sdcard/`. For `push`, also supply the PC file's `path`; this may overwrite an existing file. A `pull` saves the file in the device's local directory. |
| session | `status` and `resume` return `last`, state, lease, and directory. Use `history` to read recent log entries, `read` with a text filename in `name` (not a path) and a byte `offset`, or `release` to give up the lease. |

To build, install, and test an Android project with a Gradle wrapper, first obtain permission to install the APK. Run this example from the Android project folder, substituting the actual paths, package, and selector:

```powershell
$ras = 'D:\WorkingSpace\escrcpy\dist\RustAndroidScrcpy\ras.exe'
.\gradlew.bat assembleDebug
if ($LASTEXITCODE) { throw 'Build failed' }
$env:RAS_PROFILE = 'developer'
@'
{"device":"192.168.1.130","steps":[
 {"tool":"app","action":"install","path":"app/build/outputs/apk/debug/app-debug.apk"},
 {"tool":"app","action":"launch","package":"com.example.app"},
 {"tool":"wait","target":"com.example.app:id/home"},
 {"tool":"assert_no_crash","package":"com.example.app"}
]}
'@ | & $ras run -
```

## Sessions, permissions, and data

- `RAS_PROFILE`: **automation** (default) allows reads, input, app launch and stop, and workflows. **observe** is read-only and disallows batch operations except listing. **developer** also allows APK installation, file operations, and WebView access. There is no arbitrary shell tool. These restrictions apply to ras only; they do not isolate the Windows account or block other ADB clients.
- `RAS_PACKAGES`: a comma-separated allowlist. The tool checks the foreground app before UI commands and requires an allowed package for diagnostics and `launch`, `stop`, and `info`. Enabling the list disables the app actions `list`, `current`, and `install`. This is not a sandbox: screens can change, and overlays, keyboards, history, workflows, and files can expose data from other apps.
- `RAS_SESSION`: a name of up to 64 ASCII letters, digits, underscores, or hyphens. Set a unique name per client to retain a lease across CLI invocations. By default, the CLI locks for one command. MCP automatically holds the write lease for 120 seconds from the start of each write command. Even if the lease expires, a running command keeps its lock until it finishes. Other agents can read between commands. After a disconnect, wait for expiry or choose **Release lease** in the GUI. Use one ADB transport per device to avoid two independent serials. To hand off control, call `release`, have the next agent select the same device, then use `session` with `resume` or `history`. This does not restore app state.
- For a `fill` action, set `secret` to `KEY` to read `RAS_SECRET_KEY` from the environment instead of passing the password through chat. Use test accounts only. Values may appear on screen, in logs, or in Android processes.
- `max_bytes` (minimum 512) caps the JSON response per device. It does not count tokens or include inline images. If a result exceeds the limit, call `session read` with the artifact name and use the returned `next` value as the next `offset`. Pages contain up to 8192 bytes. Avoid reusing a limit too small for the read response. Byte comparisons on the dashboard are not billable token counts.
- Data defaults to `%LOCALAPPDATA%\RustAndroidScrcpy\automation`. Automatic cleanup is off by default. Set `RAS_RETENTION_DAYS` to a positive number of days to remove old shot, baseline, result, report, and `L*.json` files. Cleanup runs on device calls at most once per hour and may delete templates still in use. It leaves workflows, recordings, history, and downloaded files intact. Enable it only if this policy is acceptable. Use **Open artifacts** to review and remove private data.

## Integration test

After packaging, run `python scripts/test-mcp.py 192.168.1.130` from the repository with the device unlocked and a standard Android UI visible. The test checks the current app, snapshots, lease behavior across two clients, images, logs, reports, and pagination. It does not tap the screen or install apps, but saves evidence locally. Python is only needed for this test.
