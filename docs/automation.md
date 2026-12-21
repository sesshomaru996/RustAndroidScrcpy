# RustAndroidScrcpy — sử dụng với AI

Mở PowerShell trong thư mục phát hành, cạnh **ras.exe** và **tools**. Không cần mở GUI, cài Node, Python hay helper Android cho các chức năng chính. Thiết bị cần ADB đã được cấp quyền. Bản CLI và MCP dùng chung engine Rust; GUI và các tiến trình chia sẻ trạng thái qua thư mục cục bộ và khóa tệp, không phải một Windows Service.

## Bắt đầu

```powershell
.\ras.exe device
.\ras.exe app --device 192.168.1.130 --action current
.\ras.exe snapshot --device 192.168.1.130 --limit 15
.\ras.exe snapshot --device 192.168.1.130 --mode delta
.\ras.exe --help
```

Thay IP ví dụ bằng IP Wi-Fi hoặc serial thực tế. IP chỉ chọn thiết bị **đã online** qua địa chỉ wlan0. Khi chưa kết nối: `.\ras.exe device --action connect --endpoint 192.168.1.130:PORT` (thay PORT bằng cổng kết nối sau khi ghép đôi). Với nhiều thiết bị, luôn chọn đúng serial. Mỗi lần chạy CLI là tiến trình mới. Có thể truyền đối số dạng JSON thay cờ, hoặc dùng stdin UTF-8 như sau:

```powershell
@'
{"device":"192.168.1.130","steps":[{"tool":"app","action":"current"},{"tool":"snapshot","mode":"compact","limit":10}]}
'@ | .\ras.exe run -
```

CLI xuất JSON, mã thoát khác 0 khi lỗi kể cả workflow trả `ok:false`. MCP dùng cùng tên tool và đối số, trả kết quả trong content dạng text và ảnh khi yêu cầu.

## MCP

Chọn **một** cách đăng ký. Đổi đường dẫn cho đúng thư mục giải nén. Cấu hình Codex (TOML):

```toml
[mcp_servers.rust_android_scrcpy]
command = 'D:\WorkingSpace\escrcpy\dist\RustAndroidScrcpy\ras.exe'
args = ["mcp", "--stdio"]
tool_timeout_sec = 180
```

Claude Code hoặc Gemini CLI (ghép vào cấu hình JSON hiện có):

```json
{"mcpServers":{"rust_android_scrcpy":{"command":"D:/WorkingSpace/escrcpy/dist/RustAndroidScrcpy/ras.exe","args":["mcp","--stdio"]}}}
```

Skill [rust-android-scrcpy](../skills/rust-android-scrcpy/SKILL.md) độc lập với MCP. Có thể đặt cả thư mục skill vào thư mục skills của client. Ví dụ với Codex: `$HOME\.agents\skills\rust-android-scrcpy`. Không cần nạp toàn bộ tài liệu ở đầu phiên.

STDIO là mặc định, dùng mỗi client một process. Tùy chọn **Streamable HTTP** chỉ lắng nghe loopback: đặt biến môi trường RAS_HTTP_TOKEN chứa chuỗi ngẫu nhiên bí mật tối thiểu 32 ký tự ASCII không khoảng trắng rồi chạy `.\ras.exe mcp --http 8765`. Endpoint `http://127.0.0.1:8765/mcp`, POST JSON với Authorization: Bearer. Không chấp nhận Origin trình duyệt, giới hạn 1 MiB/request, không có SSE hoặc OAuth. Một endpoint là **một controller**, dùng chung thiết bị được chọn và lease; chạy cổng và token riêng cho từng agent. Không công khai cổng. Không cấp developer cho client không tin cậy.

## 12 tool

| Tool | Hành vi |
|---|---|
| device | list, select theo device, connect theo endpoint. select giữ lựa chọn trong phiên MCP. |
| app | current; list theo query và offset (50 gói/trang); info, launch, stop theo package; install theo path APK cục bộ bằng adb install -r. stop là force-stop. |
| snapshot / action / wait / screenshot | [UI Inspector](inspector.md). Với MCP dùng inline:true để nhận cả ảnh; mặc định nhận đường dẫn, trừ snapshot visual. |
| run | [Workflow](workflows.md). Gửi devices là mảng 1–16 **serial** khác nhau để chạy steps hoặc name, tối đa 3 máy đồng thời. Kết quả tách theo serial. Không kết hợp với device, save, list hoặc record. |
| logs / debug / performance | [Chẩn đoán](diagnostics.md). since nhận số giây, epoch ms, last_action hoặc ID A… từ lệnh ghi. Đây là mốc bắt đầu, không giới hạn cuối. |
| files | Developer: list, push hoặc pull với remote dưới /sdcard/. push thêm path file PC, có thể ghi đè. pull lưu trong thư mục thiết bị. |
| session | status/resume trả last, trạng thái, lease và thư mục; history đọc đoạn cuối nhật ký; read với name là tên tệp văn bản (không phải đường dẫn) và offset byte; release nhả quyền. |

Ví dụ build → cài → kiểm tra dự án Android có Gradle wrapper, sau khi đã được phép cài. Chạy từ thư mục dự án Android, thay đường dẫn, package và selector bằng giá trị thật:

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

## Phiên, quyền và dữ liệu

- RAS_PROFILE: **automation** mặc định (đọc, nhập liệu, khởi động, dừng app, workflow); **observe** chỉ đọc, không chạy batch ngoài list; **developer** cho phép thêm APK, files và WebView. Không có tool shell tùy ý. Đây là giới hạn của ras, không cô lập tài khoản Windows hay chặn ADB khác.
- RAS_PACKAGES: danh sách package cách nhau bằng dấu phẩy, kiểm tra app foreground trước lệnh UI và yêu cầu package được phép với chẩn đoán, launch/stop/info. Không dùng được app list/current/install khi bật. Không phải sandbox: màn hình có thể đổi, overlay, bàn phím, lịch sử, workflow và file có thể lộ dữ liệu ngoài app.
- RAS_SESSION: tên ASCII chữ/số/_/- tối đa 64 ký tự, đặt riêng cho từng client nếu muốn giữ lease giữa các lần chạy CLI. Mặc định CLI khóa trong một lệnh, MCP tự giữ quyền ghi 120 giây tính từ đầu mỗi lệnh ghi. Một lệnh chạy xong mới nhả khóa kể cả khi lease hết hạn. AI khác có thể đọc giữa hai lệnh. Nếu mất kết nối, chờ hết hạn hoặc Release lease trong GUI. Dùng một transport ADB cho mỗi máy để tránh hai serial độc lập. Bàn giao bằng release → agent mới chọn cùng thiết bị → session resume/history. Không tự khôi phục trạng thái app.
- Với action fill, đặt secret là tên KEY để đọc RAS_SECRET_KEY từ môi trường thay vì gửi mật khẩu vào hội thoại. Chỉ dùng tài khoản thử nghiệm; nội dung có thể hiện trên màn hình, log hoặc tiến trình Android.
- max_bytes ≥ 512 giới hạn JSON trả về của từng thiết bị, không phải tokenizer và không gồm ảnh inline. Khi vượt, dùng session read với tên artifact rồi offset=next để đọc tiếp. Trang tối đa 8192 byte. Không truyền lại giới hạn quá nhỏ khi đọc. So sánh byte trên dashboard không phải số token tính phí.
- Dữ liệu mặc định nằm trong %LOCALAPPDATA%\RustAndroidScrcpy\automation. Không tự xóa nếu chưa cấu hình. RAS_RETENTION_DAYS là số ngày dương để dọn shot, baseline, result, report và L*.json cũ, kiểm tra khi gọi thiết bị tối đa mỗi giờ; có thể làm mất template đang dùng. Không xóa workflow, recording, lịch sử, file tải về. Chỉ bật nếu chấp nhận chính sách này. Kiểm tra và dọn dữ liệu riêng tư qua Open artifacts.

## Kiểm tra tích hợp

Sau khi đóng gói, trong repo: `python scripts/test-mcp.py 192.168.1.130` trên màn hình đã mở khóa, có UI Android thông thường. Test đọc app hiện tại, snapshot, lease giữa hai client, ảnh, log, báo cáo và phân trang. Không bấm hoặc cài ứng dụng nhưng có lưu bằng chứng cục bộ. Python chỉ dùng cho test này.
