//! Hằng số dùng chung và tọa độ UI chuẩn 1280×720 cho Rise of Kingdoms (tiếng Việt).

use std::path::PathBuf;

use crate::core::types::{Point, Region, ResourceType};

pub const ROK_PACKAGE: &str = "com.lilithgame.roc.gp";
pub const ROK_PACKAGE_VN: &str = "com.rok.gp.vn";
pub const ROK_PACKAGES: [&str; 2] = [ROK_PACKAGE, ROK_PACKAGE_VN];

pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 720;
pub const DEFAULT_SETTINGS_PATH: &str = "config/settings.json";
pub const DEFAULT_INSTANCES_PATH: &str = "config/instances.json";
pub const TEMPLATES_DIR: &str = "assets/templates";
pub const STATE_DIR: &str = "state";

/// Thư mục gốc runtime: cạnh file `.exe` khi chạy bản đóng gói, hoặc CWD khi chạy qua `cargo`.
pub fn app_base_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let in_cargo_target = dir.ancestors().take(3).any(|p| {
            p.file_name().is_some_and(|n| n == "debug" || n == "release")
                && p.parent()
                    .and_then(|pp| pp.file_name())
                    .is_some_and(|n| n == "target")
        });
        if !in_cargo_target {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Phân giải đường dẫn tương đối (`config/...`, `state`, ...) theo thư mục gốc ứng dụng.
pub fn resolve_app_path(rel: &str) -> PathBuf {
    app_base_dir().join(rel)
}

// Thời gian chờ mặc định (giây)
pub const DEFAULT_GAME_LOAD_WAIT_SECS: u64 = 60;
pub const DEFAULT_EMULATOR_BOOT_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_EMULATOR_AD_CLEANUP_WAIT_SECS: u64 = 10;

/// Ngưỡng RSS tối thiểu mỗi chuyến (mặc định 1.000.000).
pub const DEFAULT_MIN_TRANSFER_BATCH: u64 = 1_000_000;

// --- Tọa độ Chuyển Tài Nguyên (Transfer RSS - 1280×720) ---
pub const COORD_BAR_TAP: Point = Point { x: 365, y: 22 };
pub const COORD_BAR_BOX: (i32, i32) = (150, 20);
pub const COORD_INPUT_X: Point = Point { x: 638, y: 143 };
pub const COORD_INPUT_Y: Point = Point { x: 790, y: 143 };
pub const COORD_INPUT_BOX: (i32, i32) = (90, 32);
pub const COORD_INPUT_OK: Point = Point { x: 1195, y: 670 };
pub const COORD_INPUT_OK_BOX: (i32, i32) = (80, 36);
pub const COORD_SEARCH_GO: Point = Point { x: 884, y: 142 };
pub const WORLD_MAP_CENTER: Point = Point { x: 640, y: 360 };
pub const WORLD_MAP_TOP_COORD_ROI: Region = Region { x: 245, y: 5, width: 185, height: 34 };

/// Vùng tọa độ "X:... Y:..." trên popup thành phố, tính tương đối từ tâm nút "HỖ TRỢ".
pub const TRANSFER_POPUP_COORD_REL: (i32, i32, i32, i32) = (40, -284, 195, -248);

// Hộp thoại "HỖ TRỢ TÀI NGUYÊN"
pub const TRANSFER_SLIDER_START_X: i32 = 594;
pub const TRANSFER_SLIDER_END_X: i32 = 1000;

pub const fn transfer_slider_y(resource: ResourceType) -> i32 {
    match resource {
        ResourceType::Food => 224,
        ResourceType::Wood => 312,
        ResourceType::Stone => 402,
        ResourceType::Gold => 490,
    }
}

pub const TRANSFER_CAPACITY_ROI: Region = Region { x: 235, y: 555, width: 245, height: 37 };
pub const TRANSFER_TRANSPORT_BTN: Point = Point { x: 784, y: 590 };
pub const TRANSFER_TRANSPORT_BTN_BOX: (i32, i32) = (160, 48);
pub const TRANSFER_TRANSPORT_BTN_ROI: Region = Region { x: 688, y: 557, width: 192, height: 66 };
pub const TRANSFER_TRAVEL_TIME_ROI: Region = Region { x: 765, y: 593, width: 82, height: 25 };
pub const TRANSFER_DIALOG_CLOSE: Point = Point { x: 1092, y: 82 };
pub const TRANSFER_BTN_CYAN_RATIO_MIN: f32 = 0.35;

pub const ASSIST_TITLE_ROI: Region = Region { x: 430, y: 45, width: 420, height: 80 };
pub const ASSIST_BTN_ROI: Region = Region { x: 80, y: 310, width: 1120, height: 290 };

// Modal "Đội Quân" (thu hồi quân đang đi farm)
pub const ARMIES_EXPAND_ROI: Region = Region { x: 1145, y: 115, width: 70, height: 70 };
pub const ARMIES_SCROLL_FROM: Point = Point { x: 640, y: 560 };
pub const ARMIES_SCROLL_TO: Point = Point { x: 640, y: 260 };
pub const ARMIES_DIALOG_CLOSE: Point = Point { x: 1092, y: 82 };

// Vùng an toàn đóng popup
pub const SAFE_DISMISS_POPUP_REGION: Region = Region { x: 70, y: 240, width: 80, height: 140 };
pub const SAFE_DISMISS_RIGHT_REGION: Region = Region { x: 1120, y: 260, width: 80, height: 120 };

// Quảng cáo MuMu overlay
pub const MUMU_AD_CLOSE_TEMPLATE: &str = "buttons/mumu_ad_close.png";
pub const MUMU_AD_CLOSE_OFFSET_X: i32 = 70;
pub const MUMU_AD_CLOSE_OFFSET_Y: i32 = 0;
pub const MUMU_AD_CLOSE_FALLBACK: Point = Point { x: 1104, y: 110 };

// Chuyển nhân vật (grid 2 cột trên 1280×720)
pub const CHAR_GRID_LEFT_X: i32 = 310;
pub const CHAR_GRID_RIGHT_X: i32 = 830;
pub const CHAR_GRID_START_Y: i32 = 250;
pub const CHAR_GRID_ROW_HEIGHT: i32 = 140;
pub const CHAR_CARD_BOX: (i32, i32) = (240, 80);
pub const EXIT_CANCEL_FALLBACK: Point = Point { x: 770, y: 475 };
