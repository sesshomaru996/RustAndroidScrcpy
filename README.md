# Escrcpy Native — Windows x64 (0.1)

Ứng dụng Rust/egui độc lập. Không thay thế hoặc nhập cấu hình Escrcpy Electron. Chạy escrcpy-native.exe cùng thư mục tools. Thiết bị phải cấp quyền USB debugging hoặc đã ghép đôi Wireless debugging. Với Wi-Fi, dùng cổng kết nối hiện trên điện thoại, không phải cổng ghép đôi. Thiết bị đã kết nối ADB tự xuất hiện.

- Devices: lọc theo model, IP, serial, biệt danh hoặc nhóm. Select visible thay lựa chọn bằng tất cả kết quả online. Lọc không tự bỏ chọn các máy khác. Mirror selected mở cửa sổ riêng cho từng máy được chọn.
- Live grid: xem trước các máy đã chọn và đang hiện trên màn hình. Mỗi ô dùng một scrcpy-server 5.1, H.264 tối đa 384 px, 10 fps, 350 kbps, không audio. Chỉ giữ khung mới nhất. Mirror tạm dừng ô tương ứng và mở scrcpy có điều khiển. Đóng cửa sổ đó để trở lại lưới. Đóng trình quản lý không ép dừng cửa sổ scrcpy độc lập; đóng từng cửa sổ để hoàn tất MP4.
- Preferences: Focus 1920/60/8 Mbps, Balanced 1280/30/4 Mbps, Economy 640/15/1 Mbps (giới hạn cạnh dài/fps/bitrate). Codec, audio, luôn trên cùng áp dụng cho phiên mới. D3D11VA chỉ dành cho preview, có thử lại bằng CPU. Save preferences lưu vào %LOCALAPPDATA%/EscrcpyNative cùng thư mục log.
- Tools: chọn thiết bị trước. Files > Go để liệt kê, tải lên/xuống. Upload có thể ghi đè tệp trùng tên. Apps > Refresh apps để xem ứng dụng bên thứ ba. Install APK dùng adb install -r. Các nút nhóm ghi rõ số máy, tối đa 3 tác vụ cùng lúc. Shell chạy trực tiếp trên máy đang chọn, chỉ chạy lệnh tin cậy.
- Không có zero-copy: FFmpeg riêng mỗi ô, chuyển RGB về RAM rồi đưa lên texture. Khi mở Mirror, scrcpy dùng decoder riêng. Không tự đổi bitrate trong phiên. Pin cập nhật khi kết nối và sau khoảng 120 giây không có sự kiện ADB nếu không thu nhỏ.

## Build và kiểm tra

PowerShell 7, Rust stable MSVC x64, Visual Studio C++ Build Tools, FFmpeg standalone trong PATH. Từ thư mục mã nguồn:

    ./scripts/package.ps1
    cargo test --release --locked
    $env:ANDROID_SERIAL = '<serial từ adb devices>'
    cargo test --release --locked live_preview -- --ignored --nocapture
    ./scripts/measure.ps1 -ProcessName escrcpy-native -Seconds 15
    ./scripts/measure.ps1 -ProcessName escrcpy-native,scrcpy -Seconds 15

Test live chạy trên điện thoại được chỉ định, không lưu ảnh. Script đo cộng tất cả process trùng tên, không gồm ADB server; đóng các phiên không liên quan trước khi đo. Working set có thể đếm trùng trang chia sẻ. Private bytes là bộ nhớ riêng đã commit, không phải RAM cư trú.

## Thành phần bên ngoài

- https://github.com/Genymobile/scrcpy/releases/tag/v5.1 — bộ công cụ Windows chính thức gồm adb, SDL và các thư viện FFmpeg; xem tools/LICENSE.txt.
- FFmpeg CLI cho grid: bản cục bộ Gyan Essentials, https://www.gyan.dev/ffmpeg/builds/ và https://ffmpeg.org/ ; xem tools/FFmpeg-LICENSE.txt. Gói để chạy cục bộ, chưa chuẩn bị bộ mã nguồn và thông báo giấy phép cho phát hành lại.
- Tham khảo chức năng: https://github.com/viarotel-org/escrcpy . Đây không phải bản phát hành chính thức của dự án đó.
