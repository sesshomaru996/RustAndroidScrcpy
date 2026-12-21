# RustAndroidScrcpy — Windows x64 (0.1)

Quản lý, điều khiển và kiểm thử thiết bị Android trên Windows. Bản đóng gói có giao diện Rust/egui (`RustAndroidScrcpy.exe`), CLI và MCP cho AI (`ras.exe`). Giữ thư mục `tools` cạnh hai tệp thực thi. Thiết bị phải cấp quyền USB debugging hoặc đã ghép đôi Wireless debugging. Với Wi-Fi, dùng cổng kết nối hiện trên điện thoại, không phải cổng ghép đôi. Thiết bị đã kết nối ADB tự xuất hiện.

## Kết nối và điều khiển

Trên Android 11 trở lên, kết nối cùng mạng Wi-Fi với máy tính, mở **Developer options → Wireless debugging** và bật tính năng này. Trong **Devices → Pair device**, chọn một trong hai cách:

- **Pairing code**: trên điện thoại chọn **Pair device with pairing code**, nhập IP:port trong hộp thoại và mã 6 chữ số rồi bấm **Pair and connect**.
- **QR code**: chọn **Pair device with QR code** trên điện thoại để quét mã trên máy tính. Mã chờ tối đa 2 phút. Không chia sẻ mã. Nếu mạng chặn mDNS, dùng cách nhập mã.

Sau khi ghép đôi, ứng dụng tìm cổng kết nối qua mDNS. Nếu máy chưa xuất hiện, dùng **Connect** với IP:port ở màn hình Wireless debugging chính, khác với cổng ghép đôi.

Trong **Devices**, bật **Screen off while mirroring** trước khi mở Mirror hoặc Record MP4 để tắt màn hình vật lý nhưng vẫn truyền hình và điều khiển. Trong cửa sổ Mirror dùng **Alt trái + O** để tắt, **Alt trái + Shift + O** để bật lại, **Alt trái + R** để xoay. **Show physical touches** hiển thị điểm chạm trên điện thoại. **Tools → Controls** có thêm nút bật/tắt tiếng, mở thông báo và cài đặt.

Khi bấm **X**, mặc định ứng dụng hỏi thu xuống khay hệ thống, thoát hoặc hủy. Để lưu lựa chọn, vào **Preferences → When closing the manager → Save preferences**. Nhấp trái biểu tượng khay để mở lại hoặc nhấp phải để mở/thoát. Các cửa sổ Mirror và ghi hình độc lập vẫn chạy; đóng từng cửa sổ để hoàn tất MP4.

## AI Automation

UI Inspector mặc định giữ kết nối ADB với một helper tạm trên Android, không cài APK. Mỗi lần đọc vẫn truy vấn cây hiện tại. Sau 60 giây không đọc, helper tự thoát. Nếu không tương thích, ứng dụng dùng lại `uiautomator dump`. [Chọn backend và đo tốc độ](docs/inspector.md#backend).

Mở tab **AI Automation** → **Copy Codex TOML** hoặc **Copy MCP JSON** để lấy cấu hình đúng đường dẫn bản đang chạy. [Skill cho AI](skills/rust-android-scrcpy/SKILL.md) · [Đọc và thao tác màn hình](docs/inspector.md). Thử nhanh trong thư mục giải nén: `.\ras.exe device`, sau đó `.\ras.exe snapshot --device 192.168.1.130` (thay IP bằng máy của bạn).

- [Kết nối CLI/MCP, thiết lập quyền và sử dụng công cụ](docs/automation.md) · [Workflow, ghi và phát lại](docs/workflows.md) · [Logcat và chẩn đoán](docs/diagnostics.md).
- Trong **AI Automation**, chọn đúng serial để xem phiên giữ quyền điều khiển, lịch sử công cụ và báo cáo workflow. **Errors only** lọc lỗi trong tối đa 100 sự kiện gần nhất (64 KiB cuối của nhật ký). Mức giảm dung lượng chỉ tính theo byte ở các lượt có số liệu đầu vào và đầu ra, không phải số token hay chi phí thực tế của model.
- **Pause / Resume** và **Stop / Enable** đặt hoặc gỡ chặn lệnh của `ras` trên thiết bị đó. Không ngắt ngang lệnh ADB đang chạy, không chặn Mirror hay ADB ngoài ứng dụng. Nếu vừa Pause vừa Stop, cần Enable rồi Resume. **Release lease** thu hồi quyền giữ thiết bị khi không có lệnh đang thực thi. Để thao tác thủ công không bị AI giành lại quyền, giữ Stop trong lúc điều khiển.
- **Open artifacts** mở thư mục lưu dữ liệu cục bộ dưới `%LOCALAPPDATA%\RustAndroidScrcpy\automation`. Ảnh màn hình, nội dung giao diện, log và báo cáo có thể chứa dữ liệu riêng tư. Kiểm tra trước khi chia sẻ.

## Giao diện quản lý thiết bị

- Devices: lọc theo model, IP, serial, biệt danh hoặc nhóm. Select visible thay lựa chọn bằng tất cả kết quả online. Lọc không tự bỏ chọn các máy khác. Mirror selected mở cửa sổ riêng cho từng máy được chọn.
- Live grid: xem trước các máy đã chọn và đang hiện trên màn hình. Mỗi ô dùng một scrcpy-server 5.1, H.264 tối đa 384 px, 10 fps, 350 kbps, không audio. Chỉ giữ khung mới nhất. Mirror tạm dừng ô tương ứng và mở scrcpy có điều khiển. Đóng cửa sổ đó để trở lại lưới. Đóng trình quản lý không ép dừng cửa sổ scrcpy độc lập; đóng từng cửa sổ để hoàn tất MP4.
- Preferences: Focus 1920/60/8 Mbps, Balanced 1280/30/4 Mbps, Economy 640/15/1 Mbps (giới hạn cạnh dài/fps/bitrate). Codec, audio, luôn trên cùng áp dụng cho phiên mới. D3D11VA chỉ dành cho preview, có thử lại bằng CPU. Save preferences lưu vào `%LOCALAPPDATA%\RustAndroidScrcpy\settings.json` cùng thư mục log Mirror. Khi chưa có tệp mới, ứng dụng đọc lại `%LOCALAPPDATA%\EscrcpyNative\settings.json` của bản cũ, không sửa tệp này.
- Tools: chọn thiết bị trước. Files > Go để liệt kê, tải lên/xuống. Upload có thể ghi đè tệp trùng tên. Apps > Refresh apps để xem ứng dụng bên thứ ba. Install APK dùng adb install -r. Các nút nhóm ghi rõ số máy, tối đa 3 tác vụ cùng lúc. Shell chạy trực tiếp trên máy đang chọn, chỉ chạy lệnh tin cậy.
- Không có zero-copy: FFmpeg riêng mỗi ô, chuyển RGB về RAM rồi đưa lên texture. Khi mở Mirror, scrcpy dùng decoder riêng. Không tự đổi bitrate trong phiên. Pin cập nhật khi kết nối và sau khoảng 120 giây không có sự kiện ADB nếu không thu nhỏ.

## Build và kiểm tra

PowerShell 7, Rust stable MSVC x64, Visual Studio C++ Build Tools, FFmpeg standalone trong PATH. Đóng gói helper cần JDK 17+ (JAVA_HOME), Android SDK platform 34+ và build-tools (ANDROID_SDK_ROOT, ANDROID_HOME hoặc %LOCALAPPDATA%\Android\Sdk). Bản portable không cần JDK/SDK. Từ thư mục mã nguồn:

    ./scripts/package.ps1
    cargo test --release --locked
    $env:ANDROID_SERIAL = '<serial từ adb devices>'
    python scripts/test-mcp.py $env:ANDROID_SERIAL --benchmark
    cargo test --release --locked live_preview -- --ignored --nocapture
    ./scripts/measure.ps1 -ProcessName RustAndroidScrcpy -Seconds 15
    ./scripts/measure.ps1 -ProcessName RustAndroidScrcpy,scrcpy -Seconds 15

Gói cài đặt di động: `dist/RustAndroidScrcpy-win64.zip`. Test `live_preview` chạy trên điện thoại được chỉ định, không lưu ảnh. Script đo cộng tất cả process trùng tên, không gồm ADB server; đóng các phiên không liên quan trước khi đo. Working set có thể đếm trùng trang chia sẻ. Private bytes là bộ nhớ riêng đã commit, không phải RAM cư trú.

## Thành phần bên ngoài

- https://github.com/Genymobile/scrcpy/releases/tag/v5.1 — bộ công cụ Windows chính thức gồm adb, SDL và các thư viện FFmpeg; xem tools/LICENSE.txt.
- FFmpeg CLI cho grid: bản cục bộ Gyan Essentials, https://www.gyan.dev/ffmpeg/builds/ và https://ffmpeg.org/ ; xem tools/FFmpeg-LICENSE.txt. Gói để chạy cục bộ, chưa chuẩn bị bộ mã nguồn và thông báo giấy phép cho phát hành lại.
- Tham khảo chức năng: https://github.com/viarotel-org/escrcpy . Đây không phải bản phát hành chính thức của dự án đó.
