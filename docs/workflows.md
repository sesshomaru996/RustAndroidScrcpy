# RustAndroidScrcpy — chạy, ghi và phát lại workflow

Truyền JSON bên dưới cho tool `run` trên thiết bị đã chọn. Mỗi bước là đối số của một tool, thêm trường `tool`. Nếu đã biết quy trình, dùng một lần `run` thay vì gọi AI lại sau mỗi thao tác.

## Chạy thử và lưu

Ví dụ minh họa cho ứng dụng thử nghiệm; thay package và ID bằng thông tin từ máy thật. Ưu tiên resource ID hơn tọa độ hoặc chữ hiển thị khi chạy lại trên máy khác.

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

- Bỏ `save` để chỉ chạy. Có `save` thì lưu **trước khi chạy**, kể cả khi một bước sau đó thất bại. Không ghi đè tên có sẵn. Tên dài 1–64 ký tự ASCII: chữ, số, `-` và `_`.
- Danh sách: `{"list":true}`. Chạy lại: `{"name":"connect-smoke","vars":{"SERVER":"192.168.1.101:8080"}}`. Chỉ các bước được lưu, không lưu `vars`, `evidence` hoặc bộ lọc log ở cấp ngoài. Các thiết bị cùng tài khoản Windows dùng chung thư mục `%LOCALAPPDATA%\RustAndroidScrcpy\automation\workflows`.
- Biến thay thế toàn bộ một giá trị trực tiếp trong bước (chuỗi, số hoặc boolean), không ghép vào giữa chuỗi. Thiếu biến thì dừng trước thao tác đầu tiên. Không lưu văn bản điền trực tiếp. Với mật khẩu, dùng `"secret":"TEST_PASSWORD"` thay cho `"text"` ở bước `fill`, đặt biến môi trường `RAS_SECRET_TEST_PASSWORD` cho tiến trình chạy tool. Đừng đưa mật khẩu vào `vars`, selector hoặc nội dung assertion.
- Cho phép 1–128 bước: `app`, `action`, `wait`, `snapshot`, `screenshot`, `logs`, `debug`, `performance`, `assert_no_crash`. Không lồng `run`. Không tự thử lại thao tác. Assertion `assert_no_crash` kiểm tra bản ghi crash/ANR quan sát được từ đầu lần chạy đến bước đó; không đạt nếu cửa sổ log bị cắt. Đây không phải bảo đảm ứng dụng hoàn toàn không có lỗi.

## Đọc kết quả

Kiểm tra `ok`, `passed`, `total`, `ms`. Dừng tại lỗi đầu tiên, trả `failedStep` (đếm từ 1) và `error`. Bước đã chạy không được hoàn tác. Trường `report` trỏ tới báo cáo JSON trên máy, chỉ ghi loại tool, thời gian, kết quả, bộ đếm và đường dẫn bằng chứng, không chép toàn bộ tham số hay lỗi. Nếu không ghi được, xem `reportError`; không chạy lại thao tác chỉ để lấy báo cáo.

Muốn AI nhận trạng thái cuối, đặt `snapshot`, `screenshot`, `logs`, `debug` hoặc `performance` ở bước cuối; dữ liệu bước này nằm trong `output`. Không trả toàn bộ kết quả từng bước về AI.

`evidence:true` yêu cầu ảnh và log mức lỗi từ đầu lần chạy khi thất bại; đặt `package` cấp ngoài để lọc log này. Không bật mặc định vì ảnh có thể chứa dữ liệu riêng tư. Các bước `screenshot`, `logs` hoặc `debug` được yêu cầu trực tiếp vẫn có thể tạo tệp dù không bật bằng chứng tự động.

## Ghi thao tác qua tool

1. Gọi `run` với `{"record":"start"}`.
2. Gọi riêng lẻ các tool `action`, `wait`, `app` (launch/stop). Chỉ ghi thao tác thành công; không ghi thao tác trong một `run` khác hoặc thao tác tay trong cửa sổ Mirror.
3. Gọi `run` với `{"record":"stop","name":"demo"}`. Mỗi bước điền chữ thông thường được thay bằng biến `INPUT_n`, trong đó `n` là số thứ tự bước; xem `variables` trả về. Với `secret`, chỉ ghi tên tham chiếu. Nếu tên đã tồn tại, chọn tên mới; `{"record":"cancel"}` hủy bản ghi dở.
4. Gọi `{"name":"demo","vars":{"INPUT_2":"sample"}}` nếu bước 2 từng điền chữ. Kiểm tra lại selector và tọa độ trước khi phát trên máy khác. Tệp ghi dở thuộc thiết bị, nên dừng hoặc hủy ghi trước khi chuyển quyền điều khiển.
