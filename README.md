# transfer-rss

Ứng dụng desktop tự động chuyển tài nguyên (Transfer RSS) cho **Rise of Kingdoms** (giao diện tiếng Việt, độ phân giải `1280×720`) trên giả lập **MuMu Player**, viết bằng Rust (`eframe`/`egui`).

## Tính năng chính

- Tự động phát hiện và quản lý nhiều instance **MuMu Player** + kết nối `adb.exe`.
- Nhận diện giao diện game bằng template matching **ZNCC** thuần Rust (27 ảnh template được nhúng sẵn vào binary).
- Đọc tọa độ thành phố, sức chứa vận chuyển và thời gian hành quân bằng **Windows OCR API**.
- Tùy chọn thứ tự & giới hạn chuyển từng loại tài nguyên (Lương thực / Gỗ / Đá / Vàng), thu hồi quân đang farm, chuyển toàn bộ nhân vật, chế độ tăng tốc, và `Dry-run`.
- Phát hiện CAPTCHA và tự tạm dừng chờ người chơi xác minh thủ công.
- Hỗ trợ đóng gói thành **1 file `.exe` độc lập** (`windows_subsystem = "windows"`, kèm icon ứng dụng và tự lưu `config/`, `state/` cạnh file `.exe`).

## Cấu trúc thư mục

```text
assets/
  icon.ico          # Icon ứng dụng Windows (đa kích thước)
  icon.png          # Icon cửa sổ GUI (256×256)
  templates/        # 27 ảnh template RoK tiếng Việt (1280×720), nhúng vào binary khi build
config/             # settings.example.json, instances.example.json
state/              # Dữ liệu phiên chạy (gitignored)
src/
  main.rs           # Điểm khởi chạy GUI
  lib.rs
  config/           # Struct cấu hình & đọc/ghi JSON
  core/             # ADB, MuMuManager, input, state machine, vision/OCR, character switcher, engine
  tasks/            # Luồng Transfer RSS
  gui/              # Giao diện egui (control bar, instance list, transfer config, progress table, log)
  utils/            # Tọa độ 1280×720, phân giải đường dẫn runtime, logging
tests/              # Smoke test & fixture ảnh thật
build.rs            # Gắn icon.ico và metadata vào file .exe trên Windows
```

## Chạy và đóng gói

Yêu cầu: Windows 10/11 (64-bit), Rust toolchain, Windows SDK (khi build release trên Windows), và MuMu Player.

```powershell
# Chạy kiểm tra
cargo test --lib
cargo test --test config_smoke

# Chạy ở chế độ dev
cargo run

# Build 1 file .exe độc lập (tại target\release\transfer-rss.exe)
cargo build --release
```
