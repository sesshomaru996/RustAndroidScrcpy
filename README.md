# RustAndroidScrcpy — Windows x64 (0.1)

Manage, control, and test Android devices from Windows. The portable package includes a Rust/egui desktop app (`RustAndroidScrcpy.exe`) and a CLI and MCP server for AI automation (`ras.exe`). Keep the `tools` directory next to both executables. Authorize USB debugging or pair the device through Wireless debugging. Devices already connected to ADB appear automatically.

## Connect and control a device

On Android 11 or later, connect the phone and computer to the same Wi-Fi network. On the phone, open **Developer options → Wireless debugging** and turn it on. In **Devices → Pair device**, choose one of these methods:

- **Pairing code:** On the phone, select **Pair device with pairing code**. Enter the IP address and port from that dialog and the six-digit code, then click **Pair and connect**.
- **QR code:** On the phone, select **Pair device with QR code** and scan the code displayed on the computer. The QR code expires after two minutes. Do not share it. If the network blocks mDNS, use the pairing code instead.

After pairing, the app looks up the connection port via mDNS. If the device does not appear, use **Connect** with the IP address and port shown on the main Wireless debugging screen. This is not the port shown in the pairing dialog.

In **Devices**, enable **Screen off while mirroring** before opening **Mirror** or **Record MP4** to turn off the physical display while keeping video and controls active. In the mirror window, press **Left Alt + O** to turn the display off, **Left Alt + Shift + O** to turn it back on, or **Left Alt + R** to rotate. **Show physical touches** highlights touches made on the phone. **Tools → Controls** also provides buttons to toggle mute, open notifications, and open Settings.

Clicking **X** asks whether to minimize to the system tray, exit, or cancel by default. To save a preference, select an option in **Preferences → When closing the manager**, then click **Save preferences**. Left-click the tray icon to reopen the app, or right-click it for the open and exit commands. Mirror and recording windows remain open independently; close each recording window to finalize its MP4.

## AI Automation

By default, UI Inspector keeps an ADB connection to a temporary Android helper without installing an APK. Each read queries the current UI tree. The helper exits after 60 seconds of inactivity. If it is incompatible, the app falls back to `uiautomator dump`. See [backend selection and benchmarks](docs/inspector.md#backend).

Open the **AI Automation** tab and click **Copy Codex TOML** or **Copy MCP JSON** to get a configuration pointing to the build you are running. See the [AI skill](skills/rust-android-scrcpy/SKILL.md) and [UI Inspector guide](docs/inspector.md). To get started, run `.\ras.exe device` from the extracted folder, followed by `.\ras.exe snapshot --device 192.168.1.130` with your device's IP address.

- [CLI/MCP setup, permissions, and tools](docs/automation.md) · [Workflows, recording, and replay](docs/workflows.md) · [Logcat and diagnostics](docs/diagnostics.md)
- In **AI Automation**, select the device serial to view its control lease, tool history, and workflow reports. **Errors only** filters the latest 100 events at most, from the last 64 KiB of the log. The reported reduction is based on byte counts for calls with input and output measurements, not model tokens or actual cost.
- **Pause / Resume** and **Stop / Enable** block or unblock `ras` commands on that device. They do not interrupt running ADB commands or block Mirror or external ADB clients. If the device is both paused and stopped, click **Enable**, then **Resume**. **Release lease** revokes the control lease when no command is running. To keep AI from reacquiring control while operating the device manually, leave the device stopped.
- **Open artifacts** opens the local storage directory under `%LOCALAPPDATA%\RustAndroidScrcpy\automation`. Screenshots, UI content, logs, and reports may contain private data. Review them before sharing.

## Device manager

- **Devices:** Filter by model, IP address, serial, alias, or group. **Select visible** replaces the selection with all matching online devices. Filtering alone does not deselect other devices. **Mirror selected** opens a separate window for each selected device.
- **Live grid:** Preview selected devices whose tiles are visible. Each tile uses scrcpy-server 5.1 with H.264, a maximum size of 384 px, 10 fps, and 350 kbps, without audio. Only the latest frame is retained. **Mirror** pauses the corresponding preview and opens a controllable scrcpy window. Close that window to resume its preview.
- **Preferences:** Profiles set the maximum long-edge size, frame rate, and bitrate: Focus (1920 px / 60 fps / 8 Mbps), Balanced (1280 px / 30 fps / 4 Mbps), and Economy (640 px / 15 fps / 1 Mbps). Codec, audio, and always-on-top options apply to new sessions. D3D11VA is for previews only and falls back to CPU decoding if needed. **Save preferences** writes to `%LOCALAPPDATA%\RustAndroidScrcpy\settings.json`, alongside the mirror logs. If the new settings file does not exist, the app reads the legacy `%LOCALAPPDATA%\EscrcpyNative\settings.json` without modifying it.
- **Tools:** Select a device first. In **Files**, click **Go** to list files for upload or download. Uploading may overwrite a file with the same name. In **Apps**, click **Refresh apps** to list third-party apps. **Install APK** uses `adb install -r`. Group actions show the device count and run at most three tasks at a time. **Shell** runs commands directly on the selected device; only run commands you trust.
- Previews are not zero-copy: each tile has its own FFmpeg process, and RGB frames pass through system memory before being uploaded to a texture. Mirror uses its own scrcpy decoder. Bitrate does not adapt during a session. Battery status updates on connection and after about 120 seconds without ADB events if the window is not minimized.

## Build and test

Use PowerShell 7, stable Rust with the MSVC x64 toolchain, Visual Studio C++ Build Tools, and a standalone FFmpeg executable on PATH. Packaging the Android helper requires JDK 17+ (`JAVA_HOME`), Android SDK platform 34+, and Android SDK Build Tools (`ANDROID_SDK_ROOT`, `ANDROID_HOME`, or `%LOCALAPPDATA%\Android\Sdk`). The portable build does not require the JDK or SDK. From the repository root:

    ./scripts/package.ps1
    cargo test --release --locked
    $env:ANDROID_SERIAL = '<serial from adb devices>'
    python scripts/test-mcp.py $env:ANDROID_SERIAL --benchmark
    cargo test --release --locked live_preview -- --ignored --nocapture
    ./scripts/measure.ps1 -ProcessName RustAndroidScrcpy -Seconds 15
    ./scripts/measure.ps1 -ProcessName RustAndroidScrcpy,scrcpy -Seconds 15

The portable package is `dist/RustAndroidScrcpy-win64.zip`. The `live_preview` test runs on the specified device without saving screenshots. The measurement script totals all matching processes, excluding the ADB server. Close unrelated sessions before measuring. The working-set total can double-count shared pages. Private bytes measure committed private memory, not resident RAM.

## Third-party components

- [scrcpy 5.1](https://github.com/Genymobile/scrcpy/releases/tag/v5.1): The official Windows bundle provides ADB, SDL, and the FFmpeg libraries. See `tools/LICENSE.txt`.
- The live grid uses the [Gyan Essentials build](https://www.gyan.dev/ffmpeg/builds/) of the [FFmpeg](https://ffmpeg.org/) CLI. See `tools/FFmpeg-LICENSE.txt`. The package is for local use; the source bundle and license notices for redistribution have not been prepared.
- This project uses [Escrcpy](https://github.com/viarotel-org/escrcpy) as a feature reference and is not an official Escrcpy release.
