//! Tác vụ chuyển tài nguyên từ acc farm sang acc chính.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rand::Rng;

use crate::config::TargetCoords;
use crate::core::adb::AdbController;
use crate::core::error::{CoreError, Result};
use crate::core::input::InputSimulator;
use crate::core::state_machine::GameStateMachine;
use crate::core::types::{Region, ResourceType};
use crate::core::vision::{FrameBuffer, OcrEngine, VisionEngine, WinOcrEngine, compute_cyan_ratio};
use crate::utils::constants::{
    ARMIES_DIALOG_CLOSE, ARMIES_EXPAND_ROI, ARMIES_SCROLL_FROM, ARMIES_SCROLL_TO,
    ASSIST_BTN_ROI, ASSIST_TITLE_ROI, COORD_BAR_BOX, COORD_BAR_TAP, COORD_INPUT_BOX,
    COORD_INPUT_OK, COORD_INPUT_OK_BOX, COORD_INPUT_X, COORD_INPUT_Y, COORD_SEARCH_GO,
    DEFAULT_MIN_TRANSFER_BATCH, SAFE_DISMISS_POPUP_REGION, SAFE_DISMISS_RIGHT_REGION,
    TRANSFER_BTN_CYAN_RATIO_MIN, TRANSFER_CAPACITY_ROI, TRANSFER_DIALOG_CLOSE,
    TRANSFER_POPUP_COORD_REL, TRANSFER_SLIDER_END_X, TRANSFER_SLIDER_START_X,
    TRANSFER_TRANSPORT_BTN, TRANSFER_TRANSPORT_BTN_BOX, TRANSFER_TRANSPORT_BTN_ROI,
    TRANSFER_TRAVEL_TIME_ROI, WORLD_MAP_CENTER, WORLD_MAP_TOP_COORD_ROI, transfer_slider_y,
};

use super::{Task, TaskContext, TaskOutcome};

const TPL_COORD_SEARCH_BTN: &str = "transfer_rss/coord_search_btn.png";
const TPL_ASSIST_BTN: &str = "transfer_rss/assist_btn.png";
const TPL_ASSIST_TITLE: &str = "transfer_rss/assist_title.png";
const TPL_ARMY_EXPAND_BTN: &str = "transfer_rss/army_expand_btn.png";
const TPL_ARMIES_TITLE: &str = "transfer_rss/armies_title.png";
const TPL_RECALL_ARMY_BTN: &str = "transfer_rss/recall_army_btn.png";
const TRANSFER_FULL_RATIO: f64 = 0.99;

#[derive(Debug, Clone)]
pub struct TransferConfig {
    pub target: TargetCoords,
    pub resources: Vec<ResourceType>,
    pub resource_limits: HashMap<ResourceType, i32>,
    pub recall_armies: bool,
    pub fast_mode: bool,
    pub dry_run: bool,
    pub max_trips: u32,
    pub min_batch: u64,
    pub recall_wait_timeout_secs: u64,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self {
            target: TargetCoords::default(),
            resources: ResourceType::ALL.to_vec(),
            resource_limits: HashMap::new(),
            recall_armies: true,
            fast_mode: false,
            dry_run: false,
            max_trips: 0,
            min_batch: DEFAULT_MIN_TRANSFER_BATCH,
            recall_wait_timeout_secs: 180,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TransferResult {
    pub trips_sent: u32,
    pub total_transferred: u64,
    pub recalled_armies: u32,
    pub travel_time_sec: u32,
    pub stop_reason: String,
    pub resource_trips: HashMap<ResourceType, u32>,
    pub resource_transferred: HashMap<ResourceType, u64>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionTotals {
    pub trips: u32,
    pub transferred: u64,
    pub resource_trips: HashMap<ResourceType, u32>,
    pub resource_transferred: HashMap<ResourceType, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssistOpenStatus {
    Opened,
    MarchFull,
    NoAssistButton,
    CoordMismatch,
    Blocked,
}

// ============================================================================
// Pure OCR Parsers (được test kỹ)
// ============================================================================

/// Chuẩn hóa lỗi nhận diện chữ thành số thường gặp trong OCR.
fn normalize_ocr_digits(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            'O' | 'o' | 'D' | 'Q' => '0',
            'l' | 'I' | '|' => '1',
            'S' | 's' => '5',
            'B' => '8',
            _ => c,
        })
        .collect()
}

/// Parse tọa độ từ chuỗi OCR: `"X:696 Y:1021"`, `"#3060 X:696 Y:1021"`, `"696 1021"`.
pub fn parse_coords_text(text: &str) -> Option<(u32, u32)> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    let norm = normalize_ocr_digits(cleaned);
    let lower = norm.to_lowercase();

    if let (Some(xi), Some(yi)) = (lower.find('x'), lower.find('y'))
        && xi < yi
    {
        let x_digits: String = lower[xi + 1..yi]
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let y_digits: String = lower[yi + 1..]
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let (Ok(x), Ok(y)) = (x_digits.parse::<u32>(), y_digits.parse::<u32>())
            && x <= 2000
            && y <= 2000
        {
            return Some((x, y));
        }
    }

    let nums: Vec<u32> = lower
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u32>().ok())
        .collect();
    if nums.len() == 2 && nums[0] <= 2000 && nums[1] <= 2000 {
        return Some((nums[0], nums[1]));
    }
    None
}

/// Kiểm tra tọa độ OCR trên popup có khớp hoặc chỉ lệch tối đa 1 chữ số nhiễu OCR.
pub fn is_close_coord_ocr(read_xy: (u32, u32), target_xy: (u32, u32)) -> bool {
    if read_xy == target_xy {
        return true;
    }
    let rx = read_xy.0.to_string();
    let ry = read_xy.1.to_string();
    let tx = target_xy.0.to_string();
    let ty = target_xy.1.to_string();

    let close_part = |a: &str, b: &str| -> bool {
        (a.len() >= 2 && (a.contains(b) || b.contains(a)))
            || (a.len() == b.len() && a.chars().zip(b.chars()).filter(|(c1, c2)| c1 != c2).count() <= 1)
    };

    (rx == tx && close_part(&ry, &ty)) || (ry == ty && close_part(&rx, &tx))
}

/// Parse chuỗi sức chứa vận chuyển: `"0/10.000.000"`, `"10,000,000/10,000,000"` -> `(used, cap)`.
pub fn parse_capacity_text(text: &str) -> Option<(u64, u64)> {
    let norm = normalize_ocr_digits(text);
    let (left, right) = norm.split_once('/')?;
    let left_digits: String = left.chars().filter(|c| c.is_ascii_digit()).collect();
    let right_digits: String = right.chars().filter(|c| c.is_ascii_digit()).collect();
    if left_digits.is_empty() || right_digits.is_empty() {
        return None;
    }
    let used = left_digits.parse::<u64>().ok()?;
    let cap = right_digits.parse::<u64>().ok()?;
    if cap == 0 {
        return None;
    }
    Some((used, cap))
}

/// Parse chuỗi thời gian `"HH:MM:SS"` hoặc `"MM:SS"` nằm bất kỳ đâu trong chuỗi OCR thành tổng số giây.
pub fn parse_travel_time_text(text: &str) -> Option<u32> {
    let norm = normalize_ocr_digits(text);
    let bytes = norm.as_bytes();
    for i in 0..bytes.len() {
        if !bytes[i].is_ascii_digit() {
            continue;
        }
        // Thử khớp HH:MM:SS hoặc H:MM:SS hoặc MM:SS tại vị trí i
        let rest = &norm[i..];
        let token: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == ':')
            .collect();
        let parts: Vec<&str> = token.split(':').filter(|s| !s.is_empty()).collect();
        if parts.len() == 3
            && let (Ok(h), Ok(m), Ok(s)) = (
                parts[0].parse::<u32>(),
                parts[1].parse::<u32>(),
                parts[2].parse::<u32>(),
            )
            && m < 60
            && s < 60
        {
            return Some(h * 3600 + m * 60 + s);
        }
        if parts.len() == 2
            && let (Ok(m), Ok(s)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
            && m < 60
            && s < 60
        {
            return Some(m * 60 + s);
        }
    }
    None
}

/// Parse chuỗi số đạo quân `"3/5"` (hỗ trợ trường hợp OCR mất dấu `'/'`).
pub fn parse_march_counts_text(text: &str) -> Option<(u32, u32)> {
    let norm = normalize_ocr_digits(text);
    let trimmed = norm.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (left, right) = if let Some((l, r)) = trimmed.split_once('/') {
        (l.to_string(), r.to_string())
    } else {
        let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
        match digits.len() {
            2 => (digits[..1].to_string(), digits[1..2].to_string()),
            3 => (digits[..1].to_string(), digits[2..3].to_string()),
            n if n >= 4 => {
                let mid = n / 2;
                (digits[..mid].to_string(), digits[mid..].to_string())
            }
            _ => return None,
        }
    };
    let cur: u32 = left
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    let max: u32 = right
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    if max == 0 { None } else { Some((cur, max)) }
}

// ============================================================================
// TransferRssTask
// ============================================================================

pub type LogCallback = Arc<dyn Fn(&str) + Send + Sync>;
pub type ProgressCallback = Arc<dyn Fn(&TransferResult) + Send + Sync>;

pub struct TransferRssTask {
    pub config: TransferConfig,
    pub result: TransferResult,
    pub adb: Arc<dyn AdbController>,
    pub device: String,
    pub vision: Arc<dyn VisionEngine>,
    pub ocr: Arc<dyn OcrEngine>,
    pub input: InputSimulator,
    pub state_machine: Arc<GameStateMachine>,
    pub session_totals: Option<SessionTotals>,
    pub on_log: Option<LogCallback>,
    pub on_progress: Option<ProgressCallback>,
    verified_assist_pos: Option<(i32, i32)>,
    known_capacity: u64,
}

impl TransferRssTask {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: TransferConfig,
        adb: Arc<dyn AdbController>,
        device: impl Into<String>,
        vision: Arc<dyn VisionEngine>,
        ocr: Arc<dyn OcrEngine>,
        input: InputSimulator,
        state_machine: Arc<GameStateMachine>,
    ) -> Self {
        Self {
            config,
            result: TransferResult::default(),
            adb,
            device: device.into(),
            vision,
            ocr,
            input,
            state_machine,
            session_totals: None,
            on_log: None,
            on_progress: None,
            verified_assist_pos: None,
            known_capacity: 0,
        }
    }

    fn log(&self, msg: &str) {
        if let Some(cb) = &self.on_log {
            cb(msg);
        }
        tracing::info!("[{}] {}", self.device, msg);
    }

    fn emit_progress(&self) {
        if let Some(cb) = &self.on_progress {
            cb(&self.result);
        }
    }

    fn template_box(&self, template: &str) -> Option<(i32, i32)> {
        self.vision
            .template_size(template)
            .map(|(w, h)| (w as i32, h as i32))
    }

    fn tap_template(&self, x: i32, y: i32, template: &str, reaction: bool) -> Result<()> {
        if reaction {
            self.input.reaction_wait()?;
        }
        self.input
            .tap_box(x, y, self.template_box(template), true)
    }

    fn check_and_handle_captcha(&self, shot: Option<&FrameBuffer>) -> Result<()> {
        let owned;
        let frame = match shot {
            Some(f) => f,
            None => {
                owned = self.adb.screencap_frame(&self.device)?;
                &owned
            }
        };
        if self.state_machine.is_captcha_visible(frame) {
            let cb = |msg: &str| self.log(msg);
            self.state_machine.wait_until_captcha_cleared(&cb)?;
        }
        Ok(())
    }

    fn wait_for_template(
        &self,
        ctx: &TaskContext,
        template: &str,
        roi: Option<Region>,
        timeout_ms: u64,
        threshold: f32,
        poll_ms: u64,
    ) -> Result<(Option<(i32, i32, f32)>, Option<FrameBuffer>)> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut last_shot = None;
        loop {
            ctx.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device) {
                if let Some(m) = self.vision.find_template(&frame, template, roi, threshold)? {
                    return Ok((Some((m.center.x, m.center.y, m.confidence)), Some(frame)));
                }
                last_shot = Some(frame);
            }
            if Instant::now() >= deadline {
                return Ok((None, last_shot));
            }
            self.input.wait_ms(poll_ms)?;
        }
    }

    fn is_army_expand_visible(&self, frame: &FrameBuffer) -> Option<(i32, i32)> {
        self.vision
            .find_template(frame, TPL_ARMY_EXPAND_BTN, Some(ARMIES_EXPAND_ROI), 0.78)
            .ok()
            .flatten()
            .map(|m| (m.center.x, m.center.y))
    }

    fn get_march_counts(&self, frame: &FrameBuffer) -> Option<(u32, u32)> {
        if self.is_army_expand_visible(frame).is_none() {
            return Some((0, 0));
        }
        let anchor_templates = [
            "ui/march_slash_5.png",
            "ui/march_slash_2.png",
        ];
        let mut roi = Region {
            x: 1200,
            y: 130,
            width: 65,
            height: 35,
        };
        for tmpl in anchor_templates {
            if let Ok(Some(m)) = self.vision.find_template(frame, tmpl, None, 0.85)
                && let Some((sw, sh)) = self.vision.template_size(tmpl)
            {
                let pad_x = sw as i32;
                let pad_y = 4;
                let left = m.center.x - (sw as i32) / 2;
                let top = m.center.y - (sh as i32) / 2;
                let x1 = (left - pad_x).max(0);
                let y1 = (top - pad_y).max(0);
                let x2 = (left + sw as i32 + pad_y).min(frame.width as i32);
                let y2 = (top + sh as i32 + pad_y).min(frame.height as i32);
                if x2 > x1 && y2 > y1 {
                    roi = Region {
                        x: x1,
                        y: y1,
                        width: (x2 - x1) as u32,
                        height: (y2 - y1) as u32,
                    };
                }
                break;
            }
        }
        let variants = self
            .ocr
            .read_text_variants(frame, Some(roi), Some("0123456789/"))
            .ok()?;
        for v in variants {
            if let Some(counts) = parse_march_counts_text(&v.text) {
                return Some(counts);
            }
        }
        None
    }

    fn has_free_march_slot(&self, frame: &FrameBuffer) -> Option<bool> {
        let (cur, max) = self.get_march_counts(frame)?;
        Some(max == 0 || cur < max)
    }

    fn wait_for_free_march_slot(&self, ctx: &TaskContext, timeout_secs: u64) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(5));
        while Instant::now() < deadline {
            ctx.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device) {
                self.check_and_handle_captcha(Some(&frame))?;
                if self.has_free_march_slot(&frame) == Some(true) {
                    self.log("Đã có slot hành quân trống");
                    return Ok(true);
                }
            }
            self.input.wait_ms(2200)?;
        }
        self.log(&format!(
            "Hết thời gian chờ slot hành quân trống ({timeout_secs}s)"
        ));
        Ok(false)
    }

    fn dismiss_confirm_if_present(&self) -> Result<()> {
        let Ok(frame) = self.adb.screencap_frame(&self.device) else {
            return Ok(());
        };
        if let Some(m) =
            self.vision
                .find_template(&frame, "buttons/confirm_yes.png", None, 0.80)?
            && (200..950).contains(&m.center.x)
            && (200..550).contains(&m.center.y)
        {
            self.tap_template(m.center.x, m.center.y, "buttons/confirm_yes.png", false)?;
            self.input.wait_ms(400)?;
        }
        Ok(())
    }

    fn close_armies_modal(&self, ctx: &TaskContext) -> Result<()> {
        for _ in 0..3 {
            ctx.check_cancelled()?;
            let Ok(frame) = self.adb.screencap_frame(&self.device) else {
                return Ok(());
            };
            if self
                .vision
                .find_template(&frame, TPL_ARMIES_TITLE, None, 0.75)?
                .is_none()
            {
                return Ok(());
            }
            if let Some(m) =
                self.vision
                    .find_template(&frame, "buttons/close.png", None, 0.80)?
                && m.center.x > 950
                && m.center.y < 150
            {
                self.tap_template(m.center.x, m.center.y, "buttons/close.png", false)?;
            } else {
                self.input.tap_box(
                    ARMIES_DIALOG_CLOSE.x,
                    ARMIES_DIALOG_CLOSE.y,
                    Some((34, 34)),
                    true,
                )?;
            }
            self.input.wait_ms(400)?;
        }
        Ok(())
    }

    fn recall_all_armies(&mut self, ctx: &TaskContext) -> Result<u32> {
        let shot = self.adb.screencap_frame(&self.device)?;
        let Some((ex, ey)) = self.is_army_expand_visible(&shot) else {
            self.log("Không có đạo quân nào đang ở ngoài, bỏ qua thu hồi");
            return Ok(0);
        };
        self.log("Đang mở bảng Đội Quân để thu hồi quân đang farm...");
        self.tap_template(ex, ey, TPL_ARMY_EXPAND_BTN, true)?;

        let (title, _) =
            self.wait_for_template(ctx, TPL_ARMIES_TITLE, None, 4000, 0.78, 250)?;
        if title.is_none() {
            self.log("Không mở được bảng Đội Quân");
            return Ok(0);
        }

        let mut total_recalled = 0u32;
        let mut scrolled_once = false;
        for _ in 0..3 {
            ctx.check_cancelled()?;
            let Ok(modal) = self.adb.screencap_frame(&self.device) else {
                break;
            };
            let mut buttons = self.vision.find_all_templates(
                &modal,
                TPL_RECALL_ARMY_BTN,
                None,
                0.80,
            )?;
            buttons.sort_by_key(|m| m.center.y);

            if !buttons.is_empty() {
                for b in &buttons {
                    ctx.check_cancelled()?;
                    self.tap_template(b.center.x, b.center.y, TPL_RECALL_ARMY_BTN, false)?;
                    total_recalled += 1;
                    self.input.wait_ms(350)?;
                    self.dismiss_confirm_if_present()?;
                }
            }

            if !scrolled_once {
                scrolled_once = true;
                self.input.swipe_drag(
                    ARMIES_SCROLL_FROM.x,
                    ARMIES_SCROLL_FROM.y,
                    ARMIES_SCROLL_TO.x,
                    ARMIES_SCROLL_TO.y,
                    500,
                )?;
                self.input.wait_ms(400)?;
                continue;
            }
            if buttons.is_empty() {
                break;
            }
        }

        self.close_armies_modal(ctx)?;
        self.result.recalled_armies = total_recalled;
        self.log(&format!("Đã gửi lệnh thu hồi {total_recalled} đạo quân"));

        if let Ok(frame) = self.adb.screencap_frame(&self.device) {
            let free_now = self.has_free_march_slot(&frame);
            if free_now == Some(false) || (total_recalled > 0 && free_now != Some(true)) {
                self.log(&format!(
                    "Đang chờ quân thu hồi về thành (tối đa {}s)...",
                    self.config.recall_wait_timeout_secs
                ));
                let _ = self.wait_for_free_march_slot(ctx, self.config.recall_wait_timeout_secs)?;
            }
        }
        Ok(total_recalled)
    }

    fn goto_coordinates(&mut self, ctx: &TaskContext) -> Result<bool> {
        let tx = self.config.target.x;
        let ty = self.config.target.y;
        self.log(&format!("Di chuyển camera tới tọa độ X:{tx} Y:{ty}..."));
        self.verified_assist_pos = None;
        let poll_ms = if self.config.fast_mode { 140 } else { 180 };

        for attempt in 1..=2 {
            ctx.check_cancelled()?;
            self.input
                .tap_box(COORD_BAR_TAP.x, COORD_BAR_TAP.y, Some(COORD_BAR_BOX), false)?;
            self.input.wait_ms(220)?;
            let (search_match, _) = self.wait_for_template(
                ctx,
                TPL_COORD_SEARCH_BTN,
                None,
                2500,
                0.80,
                poll_ms,
            )?;
            if search_match.is_none() {
                self.log(&format!("Không mở được thanh tìm tọa độ (lần {attempt}/2)"));
                continue;
            }

            // Nhập X
            self.input
                .tap_box(COORD_INPUT_X.x, COORD_INPUT_X.y, Some(COORD_INPUT_BOX), false)?;
            self.input.wait_ms(320)?;
            self.adb.shell(
                &self.device,
                &format!("input keyevent 123 67 67 67 67 67; input text {tx}"),
            )?;
            self.input.wait_ms(200)?;
            self.input.tap_box(
                COORD_INPUT_OK.x,
                COORD_INPUT_OK.y,
                Some(COORD_INPUT_OK_BOX),
                false,
            )?;
            self.input.wait_ms(260)?;

            // Nhập Y
            self.input
                .tap_box(COORD_INPUT_Y.x, COORD_INPUT_Y.y, Some(COORD_INPUT_BOX), false)?;
            self.input.wait_ms(320)?;
            self.adb.shell(
                &self.device,
                &format!("input keyevent 123 67 67 67 67 67; input text {ty}"),
            )?;
            self.input.wait_ms(200)?;
            self.input.tap_box(
                COORD_INPUT_OK.x,
                COORD_INPUT_OK.y,
                Some(COORD_INPUT_OK_BOX),
                false,
            )?;
            self.input.wait_ms(260)?;

            // Bấm kính lúp xanh
            let shot = self.adb.screencap_frame(&self.device)?;
            if let Some(go) =
                self.vision
                    .find_template(&shot, TPL_COORD_SEARCH_BTN, None, 0.78)?
            {
                self.input.tap_box(
                    go.center.x,
                    go.center.y,
                    self.template_box(TPL_COORD_SEARCH_BTN),
                    false,
                )?;
            } else {
                self.input
                    .tap_box(COORD_SEARCH_GO.x, COORD_SEARCH_GO.y, Some((40, 40)), false)?;
            }
            self.input.wait_ms(1150)?;

            let mut after = self.adb.screencap_frame(&self.device)?;
            if self
                .vision
                .find_template(&after, TPL_COORD_SEARCH_BTN, None, 0.80)?
                .is_some()
            {
                self.input.wait_ms(550)?;
                after = self.adb.screencap_frame(&self.device)?;
            }
            if self
                .vision
                .find_template(&after, TPL_COORD_SEARCH_BTN, None, 0.80)?
                .is_none()
            {
                self.log(&format!("Đã bay tới tọa độ X:{tx} Y:{ty}"));
                return Ok(true);
            }
        }

        self.log(&format!("Không thể tìm tới tọa độ X:{tx} Y:{ty}"));
        Ok(false)
    }

    pub fn verify_popup_coordinates(
        &mut self,
        frame: &FrameBuffer,
        assist_center: (i32, i32),
    ) -> Option<bool> {
        let target_xy = (self.config.target.x, self.config.target.y);
        let (ax, ay) = assist_center;
        let (dx1, dy1, dx2, dy2) = TRANSFER_POPUP_COORD_REL;
        let x1 = (ax + dx1).max(0);
        let y1 = (ay + dy1).max(0);
        let x2 = (ax + dx2).min(frame.width as i32);
        let y2 = (ay + dy2).min(frame.height as i32);

        let mut popup_coords: Option<(u32, u32)> = None;
        if x2 > x1 && y2 > y1 {
            let roi = Region {
                x: x1,
                y: y1,
                width: (x2 - x1) as u32,
                height: (y2 - y1) as u32,
            };
            if let Ok(variants) =
                self.ocr
                    .read_text_variants(frame, Some(roi), Some("XY:0123456789 "))
            {
                for v in variants {
                    if let Some(c) = parse_coords_text(&v.text) {
                        if is_close_coord_ocr(c, target_xy) {
                            self.verified_assist_pos = Some((ax, ay));
                            return Some(true);
                        }
                        if popup_coords.is_none() {
                            popup_coords = Some(c);
                        }
                    }
                }
            }
        }

        let mut top_coords: Option<(u32, u32)> = None;
        if let Ok(variants) = self.ocr.read_text_variants(
            frame,
            Some(WORLD_MAP_TOP_COORD_ROI),
            Some("#XY:0123456789 "),
        ) {
            for v in variants {
                if let Some(c) = parse_coords_text(&v.text) {
                    if is_close_coord_ocr(c, target_xy) {
                        top_coords = Some(c);
                        break;
                    }
                    if top_coords.is_none() {
                        top_coords = Some(c);
                    }
                }
            }
        }

        if let Some(c) = popup_coords {
            if let Some(tc) = top_coords
                && is_close_coord_ocr(tc, target_xy)
                && ((target_xy.0 >= 100 && c.0 < 100) || (target_xy.1 >= 100 && c.1 < 100))
            {
                self.verified_assist_pos = Some((ax, ay));
                return Some(true);
            }
            self.log(&format!(
                "Cảnh báo: tọa độ popup là X:{} Y:{}, không khớp mục tiêu X:{} Y:{}",
                c.0, c.1, target_xy.0, target_xy.1
            ));
            return Some(false);
        }

        if let Some(tc) = top_coords {
            let matched = is_close_coord_ocr(tc, target_xy);
            if matched {
                self.verified_assist_pos = Some((ax, ay));
            }
            return Some(matched);
        }
        None
    }

    fn dismiss_city_popup_safely(&self, assist_x: i32) -> Result<()> {
        if assist_x < 640 {
            self.input.tap_in_region(SAFE_DISMISS_RIGHT_REGION)?;
        } else {
            self.input.tap_in_region(SAFE_DISMISS_POPUP_REGION)?;
        }
        self.input.wait_ms(250)
    }

    fn dismiss_stray_modals_on_map(&self, ctx: &TaskContext) -> Result<()> {
        for _ in 0..3 {
            ctx.check_cancelled()?;
            let Ok(frame) = self.adb.screencap_frame(&self.device) else {
                return Ok(());
            };
            if self.state_machine.dismiss_exit_dialog(&frame)? {
                continue;
            }
            if self
                .vision
                .find_template(&frame, TPL_ASSIST_TITLE, Some(ASSIST_TITLE_ROI), 0.75)?
                .is_some()
            {
                return Ok(());
            }
            if self
                .vision
                .find_template(&frame, TPL_ARMIES_TITLE, None, 0.75)?
                .is_some()
            {
                self.input.tap_box(
                    ARMIES_DIALOG_CLOSE.x,
                    ARMIES_DIALOG_CLOSE.y,
                    Some((34, 34)),
                    true,
                )?;
                self.input.wait_ms(250)?;
                continue;
            }
            if self.state_machine.handle_popup(&frame)? {
                self.input.wait_ms(250)?;
                continue;
            }
            break;
        }
        Ok(())
    }

    fn open_assist_dialog(
        &mut self,
        ctx: &TaskContext,
        needs_goto: bool,
        reuse_shot: Option<&FrameBuffer>,
    ) -> Result<(AssistOpenStatus, Option<FrameBuffer>)> {
        let poll_ms = if self.config.fast_mode { 120 } else { 160 };

        if let Some(pre) = reuse_shot {
            if self
                .vision
                .find_template(pre, TPL_ASSIST_TITLE, Some(ASSIST_TITLE_ROI), 0.78)?
                .is_some()
            {
                return Ok((AssistOpenStatus::Opened, Some(pre.clone())));
            }
            if self
                .vision
                .find_template(pre, "buttons/close.png", None, 0.80)?
                .is_some()
                || self
                    .vision
                    .find_template(pre, TPL_ARMIES_TITLE, None, 0.75)?
                    .is_some()
            {
                self.dismiss_stray_modals_on_map(ctx)?;
            }
        }

        if needs_goto && !self.goto_coordinates(ctx)? {
            return Ok((AssistOpenStatus::Blocked, None));
        }

        let mut assist_match: Option<(i32, i32, f32)> = None;
        for attempt in 0..2 {
            ctx.check_cancelled()?;
            self.input
                .tap_box(WORLD_MAP_CENTER.x, WORLD_MAP_CENTER.y, Some((24, 24)), true)?;
            let (m, popup_shot) = self.wait_for_template(
                ctx,
                TPL_ASSIST_BTN,
                Some(ASSIST_BTN_ROI),
                2800,
                0.80,
                poll_ms,
            )?;
            if let (Some((ax, ay, conf)), Some(pshot)) = (m, popup_shot) {
                let can_trust_locked = !needs_goto
                    && attempt == 0
                    && self
                        .verified_assist_pos
                        .is_some_and(|(vx, vy)| (ax - vx).abs() <= 20 && (ay - vy).abs() <= 20);
                if !can_trust_locked
                    && self.verify_popup_coordinates(&pshot, (ax, ay)) == Some(false)
                {
                    self.log("Popup mở nhầm tọa độ, đóng và tìm lại tọa độ acc chính...");
                    self.dismiss_city_popup_safely(ax)?;
                    self.verified_assist_pos = None;
                    if attempt == 0 && self.goto_coordinates(ctx)? {
                        continue;
                    }
                    return Ok((AssistOpenStatus::CoordMismatch, None));
                }
                assist_match = Some((ax, ay, conf));
                break;
            }

            self.dismiss_stray_modals_on_map(ctx)?;
            if attempt == 0 && !needs_goto {
                self.verified_assist_pos = None;
                if !self.goto_coordinates(ctx)? {
                    break;
                }
            } else {
                break;
            }
        }

        let Some(mut cur_assist) = assist_match else {
            self.log("Không thấy nút HỖ TRỢ tại thành mục tiêu (acc chính / khác LM)");
            return Ok((AssistOpenStatus::NoAssistButton, None));
        };

        for tap_idx in 0..2 {
            ctx.check_cancelled()?;
            if tap_idx > 0 {
                if let Ok(mut check_shot) = self.adb.screencap_frame(&self.device) {
                    if self
                        .vision
                        .find_template(&check_shot, TPL_ASSIST_TITLE, Some(ASSIST_TITLE_ROI), 0.78)?
                        .is_some()
                    {
                        return Ok((AssistOpenStatus::Opened, Some(check_shot)));
                    }
                    if self
                        .vision
                        .find_template(&check_shot, "buttons/close.png", None, 0.80)?
                        .is_some()
                    {
                        self.dismiss_stray_modals_on_map(ctx)?;
                        check_shot = self.adb.screencap_frame(&self.device)?;
                    }
                    if let Some(m) = self.vision.find_template(
                        &check_shot,
                        TPL_ASSIST_BTN,
                        Some(ASSIST_BTN_ROI),
                        0.80,
                    )? {
                        cur_assist = (m.center.x, m.center.y, m.confidence);
                    } else {
                        self.input.tap_box(
                            WORLD_MAP_CENTER.x,
                            WORLD_MAP_CENTER.y,
                            Some((24, 24)),
                            true,
                        )?;
                        let (re_btn, _) = self.wait_for_template(
                            ctx,
                            TPL_ASSIST_BTN,
                            Some(ASSIST_BTN_ROI),
                            2500,
                            0.80,
                            poll_ms,
                        )?;
                        if let Some(rb) = re_btn {
                            cur_assist = rb;
                        } else {
                            if let Ok(f) = self.adb.screencap_frame(&self.device)
                                && self.has_free_march_slot(&f) == Some(false)
                            {
                                return Ok((AssistOpenStatus::MarchFull, None));
                            }
                            break;
                        }
                    }
                }
            }

            self.tap_template(cur_assist.0, cur_assist.1, TPL_ASSIST_BTN, false)?;
            let (title_match, dialog_shot) = self.wait_for_template(
                ctx,
                TPL_ASSIST_TITLE,
                Some(ASSIST_TITLE_ROI),
                2800,
                0.78,
                poll_ms,
            )?;
            if title_match.is_some() && dialog_shot.is_some() {
                return Ok((AssistOpenStatus::Opened, dialog_shot));
            }
            if let Ok(f) = self.adb.screencap_frame(&self.device)
                && self.has_free_march_slot(&f) == Some(false)
            {
                self.log("Hàng đợi hành quân đang đầy, chưa thể mở hộp thoại vận chuyển");
                return Ok((AssistOpenStatus::MarchFull, None));
            }
        }

        self.dismiss_stray_modals_on_map(ctx)?;
        Ok((AssistOpenStatus::Blocked, None))
    }

    pub fn is_transport_enabled(&self, frame: &FrameBuffer) -> bool {
        compute_cyan_ratio(frame, TRANSFER_TRANSPORT_BTN_ROI) >= TRANSFER_BTN_CYAN_RATIO_MIN
    }

    fn is_valid_capacity(&self, parsed: Option<(u64, u64)>) -> bool {
        let Some((used, cap)) = parsed else {
            return false;
        };
        if cap == 0 || used > cap {
            return false;
        }
        if self.known_capacity > 0 && cap != self.known_capacity {
            return false;
        }
        true
    }

    /// Đọc `(đã chọn, sức chứa tối đa)` từ ô "Sức chứa vận chuyển" bằng Windows OCR đa chế độ.
    pub fn read_capacity(
        &mut self,
        frame: &FrameBuffer,
        retry_on_suspicious: bool,
    ) -> Option<(u64, u64)> {
        let variants = self
            .ocr
            .read_text_variants(frame, Some(TRANSFER_CAPACITY_ROI), Some("0123456789.,/"))
            .ok()?;

        let mut first_parsed: Option<(u64, u64)> = None;
        for v in &variants {
            let parsed = parse_capacity_text(&v.text);
            if let Some((used, cap)) = parsed {
                if used <= cap && self.known_capacity == 0 && cap >= 100_000 {
                    self.known_capacity = cap;
                }
                if self.is_valid_capacity(parsed) {
                    return parsed;
                }
                if first_parsed.is_none() {
                    first_parsed = parsed;
                }
            }
        }

        if retry_on_suspicious
            && let Some(roi_frame) = frame.crop(TRANSFER_CAPACITY_ROI)
        {
            let padded = WinOcrEngine::pad_frame(&roi_frame, 12, 8);
            if let Ok(padded_variants) =
                self.ocr
                    .read_text_variants(&padded, None, Some("0123456789.,/"))
            {
                for v in &padded_variants {
                    let parsed = parse_capacity_text(&v.text);
                    if self.is_valid_capacity(parsed) {
                        return parsed;
                    }
                    if let Some((used, cap)) = parsed
                        && used <= cap
                    {
                        if first_parsed == Some((used, cap)) {
                            self.known_capacity = cap;
                            return Some((used, cap));
                        }
                        if first_parsed.is_none() || first_parsed.is_some_and(|(u, c)| u > c) {
                            return Some((used, cap));
                        }
                    }
                }
            }
        }

        first_parsed
    }

    pub fn read_travel_time(&self, frame: &FrameBuffer) -> Option<u32> {
        for roi in [TRANSFER_TRAVEL_TIME_ROI, TRANSFER_TRANSPORT_BTN_ROI] {
            if let Ok(variants) = self
                .ocr
                .read_text_variants(frame, Some(roi), Some("0123456789:"))
            {
                for v in variants {
                    if let Some(secs) = parse_travel_time_text(&v.text) {
                        return Some(secs);
                    }
                }
            }
        }
        None
    }

    fn drag_slider(&self, resource: ResourceType) -> Result<()> {
        let y = transfer_slider_y(resource);
        let mut rng = rand::thread_rng();
        let sx1 = (TRANSFER_SLIDER_START_X + rng.gen_range(-2..=2)).max(0);
        let sy1 = (y + rng.gen_range(-2..=2)).max(0);
        let sx2 = (TRANSFER_SLIDER_END_X + rng.gen_range(-8..=15)).max(0);
        let sy2 = (y + rng.gen_range(-3..=3)).max(0);
        let dur = if self.config.fast_mode {
            rng.gen_range(360..=440)
        } else {
            rng.gen_range(480..=580)
        };
        self.input.swipe_drag(sx1, sy1, sx2, sy2, dur)?;
        self.input
            .wait_ms(if self.config.fast_mode { 180 } else { 250 })
    }

    fn close_assist_dialog(&self) -> Result<()> {
        self.input.tap_box(
            TRANSFER_DIALOG_CLOSE.x,
            TRANSFER_DIALOG_CLOSE.y,
            Some((34, 34)),
            false,
        )?;
        self.input
            .wait_ms(if self.config.fast_mode { 220 } else { 300 })
    }

    fn get_resource_trips_sent(&self, res: ResourceType) -> u32 {
        if let Some(sess) = &self.session_totals {
            *sess.resource_trips.get(&res).unwrap_or(&0)
        } else {
            *self.result.resource_trips.get(&res).unwrap_or(&0)
        }
    }

    fn is_resource_limit_reached(&self, res: ResourceType) -> bool {
        let limit = *self.config.resource_limits.get(&res).unwrap_or(&-1);
        if limit < 0 {
            return false;
        }
        if limit == 0 {
            return true;
        }
        self.get_resource_trips_sent(res) >= limit as u32
    }

    fn all_resource_limits_reached(&self) -> bool {
        !self.config.resources.is_empty()
            && self
                .config
                .resources
                .iter()
                .all(|r| self.is_resource_limit_reached(*r))
    }

    #[allow(clippy::type_complexity)]
    fn fill_sliders_and_check(
        &mut self,
        ctx: &TaskContext,
        initial_shot: FrameBuffer,
        start_idx: usize,
        mut rechecked_all: bool,
        exhausted_resources: &HashSet<ResourceType>,
    ) -> Result<(
        bool,
        usize,
        bool,
        Option<(u64, u64)>,
        FrameBuffer,
        Option<ResourceType>,
    )> {
        let mut latest_shot = initial_shot;
        let len = self.config.resources.len();
        let active_idx = start_idx.min(len);

        let sweep = |task: &mut Self, from_idx: usize, latest: &mut FrameBuffer| -> Result<(bool, usize, Option<(u64, u64)>, Option<ResourceType>)> {
            let mut next_idx = from_idx;
            let mut last_cap = None;
            let mut last_enabled = false;

            for idx in from_idx..len {
                ctx.check_cancelled()?;
                let res = task.config.resources[idx];
                if task.is_resource_limit_reached(res) || exhausted_resources.contains(&res) {
                    next_idx = (idx + 1).min(len);
                    continue;
                }
                task.log(&format!("Kéo thanh trượt {}...", res.label_vi()));
                task.drag_slider(res)?;
                let shot = task.adb.screencap_frame(&task.device)?;
                last_enabled = task.is_transport_enabled(&shot);
                last_cap = task.read_capacity(&shot, last_enabled);
                *latest = shot;

                if last_enabled {
                    if let Some((used, cap)) = last_cap {
                        let full_thresh = if cap < 1_000_000 {
                            cap
                        } else {
                            (cap as f64 * TRANSFER_FULL_RATIO) as u64
                        };
                        if used >= full_thresh {
                            return Ok((true, idx, last_cap, Some(res)));
                        }
                        next_idx = (idx + 1).min(len);
                        return Ok((true, next_idx, last_cap, Some(res)));
                    }
                    return Ok((true, idx, None, Some(res)));
                }
                next_idx = (idx + 1).min(len);
            }
            Ok((last_enabled, next_idx, last_cap, None))
        };

        let (mut enabled, mut next_idx, mut cap_info, mut selected_res) =
            sweep(self, active_idx, &mut latest_shot)?;

        let has_unchecked_earlier = (0..active_idx.min(len)).any(|i| {
            let r = self.config.resources[i];
            !self.is_resource_limit_reached(r) && !exhausted_resources.contains(&r)
        });

        if !enabled && has_unchecked_earlier && !rechecked_all {
            ctx.check_cancelled()?;
            self.log("Kiểm tra lại toàn bộ các loại tài nguyên chưa đạt giới hạn lần cuối...");
            rechecked_all = true;
            let res2 = sweep(self, 0, &mut latest_shot)?;
            enabled = res2.0;
            next_idx = res2.1;
            cap_info = res2.2;
            selected_res = res2.3;
        }

        Ok((
            enabled,
            next_idx,
            rechecked_all,
            cap_info,
            latest_shot,
            selected_res,
        ))
    }

    fn execute(&mut self, ctx: &TaskContext) -> Result<TaskOutcome> {
        let tx = self.config.target.x;
        let ty = self.config.target.y;
        self.log(&format!("═══ Bắt đầu chuyển RSS tới X:{tx} Y:{ty} ═══"));
        self.result = TransferResult::default();
        self.verified_assist_pos = None;
        self.known_capacity = 0;

        if self.all_resource_limits_reached() {
            self.result.stop_reason = "resource_limits_reached".into();
            self.log("Không có tài nguyên nào cần chuyển → bỏ qua");
            return Ok(TaskOutcome::Completed);
        }

        let on_log_clone = self.on_log.clone();
        let dev_clone = self.device.clone();
        let captcha_cb = move |msg: &str| {
            if let Some(cb) = &on_log_clone {
                cb(msg);
            }
            tracing::info!("[{}] {}", dev_clone, msg);
        };
        if let Err(e) = self.state_machine.ensure_world_map_with_captcha(&captcha_cb) {
            if matches!(e, CoreError::Cancelled) {
                self.result.stop_reason = "stopped".into();
                return Err(e);
            }
            self.result.stop_reason = "world_map_error".into();
            return Err(e);
        }

        if self.config.recall_armies && !self.config.dry_run {
            self.recall_all_armies(ctx)?;
        }

        let mut active_res_idx = 0usize;
        let mut rechecked_all = false;
        let mut exhausted_resources: HashSet<ResourceType> = HashSet::new();
        let mut needs_goto = true;
        let mut consecutive_blocked = 0u32;
        let mut open_recoveries = 0u32;
        let mut last_shot: Option<FrameBuffer> = None;

        loop {
            ctx.check_cancelled()?;
            if self.all_resource_limits_reached() {
                self.result.stop_reason = "resource_limits_reached".into();
                self.log("Đã chuyển đủ số chuyến tối đa cho tất cả tài nguyên");
                break;
            }

            if self.result.trips_sent == 0 || self.result.trips_sent.is_multiple_of(8) {
                self.check_and_handle_captcha(last_shot.as_ref())?;
            }

            if self.config.max_trips > 0 && self.result.trips_sent >= self.config.max_trips {
                self.result.stop_reason = "max_trips_reached".into();
                self.log(&format!(
                    "Đã đạt giới hạn {} chuyến/nhân vật",
                    self.config.max_trips
                ));
                break;
            }

            let (status, dialog_shot_opt) =
                self.open_assist_dialog(ctx, needs_goto, last_shot.as_ref())?;
            last_shot = None;

            let dialog_shot = match status {
                AssistOpenStatus::Opened => {
                    needs_goto = false;
                    open_recoveries = 0;
                    match dialog_shot_opt {
                        Some(s) => s,
                        None => continue,
                    }
                }
                AssistOpenStatus::MarchFull => {
                    needs_goto = false;
                    let wait_sec = ((self.result.travel_time_sec.max(6) as u64) * 2 + 45).max(60);
                    self.log(&format!(
                        "Hàng đợi hành quân đầy, chờ xe hàng quay về (timeout {wait_sec}s)..."
                    ));
                    if self.wait_for_free_march_slot(ctx, wait_sec)? {
                        continue;
                    }
                    self.result.stop_reason = "march_full_timeout".into();
                    break;
                }
                other => {
                    let can_retry = other == AssistOpenStatus::Blocked
                        || (other == AssistOpenStatus::NoAssistButton
                            && (self.result.trips_sent > 0
                                || self
                                    .adb
                                    .screencap_frame(&self.device)
                                    .ok()
                                    .and_then(|f| self.is_army_expand_visible(&f))
                                    .is_some()));

                    if can_retry && open_recoveries < 4 {
                        open_recoveries += 1;
                        self.log(&format!(
                            "Chưa mở được hộp thoại HỖ TRỢ ({other:?}, phục hồi {open_recoveries}/4)..."
                        ));
                        self.check_and_handle_captcha(None)?;
                        self.dismiss_stray_modals_on_map(ctx)?;
                        self.state_machine.ensure_world_map_with_captcha(&captcha_cb)?;
                        if let Ok(f) = self.adb.screencap_frame(&self.device) {
                            if self.has_free_march_slot(&f) == Some(false) {
                                let wait_sec =
                                    ((self.result.travel_time_sec.max(6) as u64) * 2 + 45).max(60);
                                if !self.wait_for_free_march_slot(ctx, wait_sec)? {
                                    self.result.stop_reason = "march_full_timeout".into();
                                    break;
                                }
                                needs_goto = false;
                                continue;
                            }
                            if self.is_army_expand_visible(&f).is_some() {
                                let pause_ms = ((self.result.travel_time_sec.max(7) as u64) * 500)
                                    .clamp(3500, 10_000);
                                self.input.wait_ms(pause_ms)?;
                            }
                        }
                        self.verified_assist_pos = None;
                        needs_goto = true;
                        continue;
                    }

                    self.result.stop_reason = match other {
                        AssistOpenStatus::NoAssistButton => "no_assist_button".into(),
                        AssistOpenStatus::CoordMismatch => "coord_mismatch".into(),
                        _ => "blocked".into(),
                    };
                    break;
                }
            };

            if self.result.travel_time_sec == 0
                && let Some(sec) = self.read_travel_time(&dialog_shot)
                && sec > 0
            {
                self.result.travel_time_sec = sec;
                self.log(&format!("Thời gian di chuyển 1 chiều: {sec}s"));
            }

            let (enabled, next_res_idx, new_rechecked, mut cap_info, latest_shot, selected_res) =
                self.fill_sliders_and_check(
                    ctx,
                    dialog_shot,
                    active_res_idx,
                    rechecked_all,
                    &exhausted_resources,
                )?;
            rechecked_all = new_rechecked;

            if !enabled {
                self.close_assist_dialog()?;
                if self.all_resource_limits_reached() {
                    self.result.stop_reason = "resource_limits_reached".into();
                    self.log("Đã đạt giới hạn chuyến cho toàn bộ tài nguyên → dừng");
                } else {
                    self.result.stop_reason = "out_of_rss".into();
                    self.log("Đã chuyển hết RSS trên mức Kho → dừng");
                }
                break;
            }

            if cap_info.is_none() {
                cap_info = self.read_capacity(&latest_shot, true);
            }
            let batch_amount = cap_info.map(|(used, _)| used).unwrap_or(0);

            if self.config.min_batch > 0 && cap_info.is_some() && batch_amount < self.config.min_batch
            {
                self.close_assist_dialog()?;
                if let Some(res) = selected_res {
                    exhausted_resources.insert(res);
                    active_res_idx = self
                        .config
                        .resources
                        .iter()
                        .position(|&r| r == res)
                        .map(|pos| (pos + 1).min(self.config.resources.len()))
                        .unwrap_or(next_res_idx);
                } else {
                    active_res_idx = next_res_idx;
                }

                let all_done = selected_res.is_none()
                    || self.config.resources.iter().all(|r| {
                        self.is_resource_limit_reached(*r) || exhausted_resources.contains(r)
                    });

                if all_done {
                    self.log(&format!(
                        "Lượng {} OCR được ({}) nhỏ hơn {} → thoát màn hỗ trợ, nhân vật hết RSS",
                        selected_res.map(|r| r.label_vi()).unwrap_or("RSS"),
                        format_thousands(batch_amount),
                        format_thousands(self.config.min_batch)
                    ));
                    self.result.stop_reason = if self.all_resource_limits_reached() {
                        "resource_limits_reached".into()
                    } else {
                        "out_of_rss".into()
                    };
                    break;
                }

                self.log(&format!(
                    "Lượng {} OCR được ({}) nhỏ hơn {} → thoát màn hỗ trợ để reset và chuyển sang loại tài nguyên tiếp theo",
                    selected_res.map(|r| r.label_vi()).unwrap_or("RSS"),
                    format_thousands(batch_amount),
                    format_thousands(self.config.min_batch)
                ));
                needs_goto = false;
                open_recoveries = 0;
                consecutive_blocked = 0;
                last_shot = None;
                continue;
            }

            if self.config.dry_run {
                let cap_str = cap_info
                    .map(|(u, c)| format!("{}/{}", format_thousands(u), format_thousands(c)))
                    .unwrap_or_else(|| "không rõ".into());
                self.log(&format!(
                    "[DRY-RUN] Sẵn sàng gửi ({}): sức chứa={cap_str}, nút Vận chuyển=CYAN",
                    selected_res.map(|r| r.label_vi()).unwrap_or("RSS")
                ));
                self.close_assist_dialog()?;
                self.result.stop_reason = "dry_run_ok".into();
                break;
            }

            self.input.tap_box(
                TRANSFER_TRANSPORT_BTN.x,
                TRANSFER_TRANSPORT_BTN.y,
                Some(TRANSFER_TRANSPORT_BTN_BOX),
                false,
            )?;
            self.input
                .wait_ms(if self.config.fast_mode { 240 } else { 300 })?;

            let mut after_send: Option<FrameBuffer> = None;
            let mut still_open = true;
            for extra_ms in [0u64, 220, 300] {
                if extra_ms > 0 {
                    self.input.wait_ms(extra_ms)?;
                }
                let frame = self.adb.screencap_frame(&self.device)?;
                still_open = self
                    .vision
                    .find_template(&frame, TPL_ASSIST_TITLE, Some(ASSIST_TITLE_ROI), 0.78)?
                    .is_some();
                after_send = Some(frame);
                if !still_open {
                    break;
                }
            }

            last_shot = after_send;
            if !still_open {
                active_res_idx = next_res_idx;
                self.result.trips_sent += 1;
                self.result.total_transferred += batch_amount;
                if let Some(res) = selected_res {
                    *self.result.resource_trips.entry(res).or_insert(0) += 1;
                    *self.result.resource_transferred.entry(res).or_insert(0) += batch_amount;
                }
                rechecked_all = false;
                consecutive_blocked = 0;

                let (log_trips, log_total) = if let Some(sess) = &mut self.session_totals {
                    sess.trips += 1;
                    sess.transferred += batch_amount;
                    if let Some(res) = selected_res {
                        *sess.resource_trips.entry(res).or_insert(0) += 1;
                        *sess.resource_transferred.entry(res).or_insert(0) += batch_amount;
                    }
                    (sess.trips, sess.transferred)
                } else {
                    (self.result.trips_sent, self.result.total_transferred)
                };

                let res_tag = match selected_res {
                    Some(r) => {
                        let sent = self.get_resource_trips_sent(r);
                        let lim = *self.config.resource_limits.get(&r).unwrap_or(&-1);
                        if lim > 0 {
                            format!(" [{} {sent}/{lim}]", r.label_vi())
                        } else {
                            format!(" [{} #{sent}]", r.label_vi())
                        }
                    }
                    None => String::new(),
                };
                self.log(&format!(
                    "✓ Chuyến #{log_trips}{res_tag}: đã gửi {} RSS (tổng: {})",
                    format_thousands(batch_amount),
                    format_thousands(log_total)
                ));
                self.emit_progress();
                continue;
            }

            self.close_assist_dialog()?;
            last_shot = None;
            if let Ok(f) = self.adb.screencap_frame(&self.device)
                && self.has_free_march_slot(&f) == Some(false)
            {
                let wait_sec = ((self.result.travel_time_sec.max(6) as u64) * 2 + 45).max(60);
                if self.wait_for_free_march_slot(ctx, wait_sec)? {
                    continue;
                }
                self.result.stop_reason = "march_full_timeout".into();
                break;
            }

            consecutive_blocked += 1;
            if consecutive_blocked >= 2 {
                self.log("Không thể bấm gửi dù hàng đợi còn trống (có thể bị giới hạn game)");
                self.result.stop_reason = "transfer_blocked".into();
                break;
            }
        }

        if ctx.check_cancelled().is_ok() {
            let _ = self.state_machine.ensure_home_screen();
        }
        Ok(TaskOutcome::Completed)
    }
}

impl Task for TransferRssTask {
    fn name(&self) -> &'static str {
        "transfer_rss"
    }

    fn run(&mut self, ctx: &TaskContext) -> Result<TaskOutcome> {
        ctx.check_cancelled()?;
        self.execute(ctx)
    }
}

pub fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::core::input::{AdbInputBackend, InputSimulator};
    use crate::core::vision::{ImageProcVisionEngine, WinOcrEngine};

    use super::*;

    #[test]
    fn parses_coords_capacity_time_and_march() {
        assert_eq!(parse_coords_text("X:696 Y:1021"), Some((696, 1021)));
        assert_eq!(parse_coords_text("#3060 X:695 Y:1023"), Some((695, 1023)));
        assert_eq!(parse_coords_text("696 1021"), Some((696, 1021)));
        assert_eq!(parse_coords_text("abc"), None);

        assert!(is_close_coord_ocr((696, 1021), (696, 1021)));
        assert!(is_close_coord_ocr((696, 1027), (696, 1021)));
        assert!(!is_close_coord_ocr((695, 1023), (696, 1021)));

        assert_eq!(parse_capacity_text("0/10.000.000"), Some((0, 10_000_000)));
        assert_eq!(
            parse_capacity_text("10,000,000/10,000,000"),
            Some((10_000_000, 10_000_000))
        );
        assert_eq!(
            parse_capacity_text("lO,OOO,OOO / 10,000,000"),
            Some((10_000_000, 10_000_000))
        );
        assert_eq!(parse_capacity_text("0/0"), None);

        assert_eq!(parse_travel_time_text("00:00:06"), Some(6));
        assert_eq!(parse_travel_time_text("00:02:15"), Some(135));
        assert_eq!(parse_travel_time_text("01:00:00"), Some(3600));
        assert_eq!(parse_travel_time_text("--"), None);

        assert_eq!(parse_march_counts_text("3/5"), Some((3, 5)));
        assert_eq!(parse_march_counts_text("35"), Some((3, 5)));
    }

    struct MockAdb {
        frames: Mutex<Vec<FrameBuffer>>,
        taps: Mutex<Vec<(i32, i32)>>,
        swipes: Mutex<Vec<(i32, i32, i32, i32, u32)>>,
        shells: Mutex<Vec<String>>,
    }

    impl MockAdb {
        fn new(frames: Vec<FrameBuffer>) -> Self {
            Self {
                frames: Mutex::new(frames),
                taps: Mutex::new(Vec::new()),
                swipes: Mutex::new(Vec::new()),
                shells: Mutex::new(Vec::new()),
            }
        }
    }

    impl AdbController for MockAdb {
        fn devices(&self) -> Result<Vec<String>> {
            Ok(vec!["mock:1".into()])
        }
        fn connect(&self, _addr: &str) -> Result<()> {
            Ok(())
        }
        fn disconnect(&self, _addr: &str) -> Result<()> {
            Ok(())
        }
        fn is_device_connected(&self, _device: &str) -> bool {
            true
        }
        fn reconnect(&self, _device: &str) -> Result<()> {
            Ok(())
        }
        fn shell(&self, _device: &str, cmd: &str) -> Result<String> {
            self.shells.lock().unwrap().push(cmd.to_string());
            Ok(String::new())
        }
        fn screencap_png(&self, _device: &str) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn screencap_raw(&self, _device: &str) -> Result<FrameBuffer> {
            let mut g = self.frames.lock().unwrap();
            if g.len() > 1 {
                Ok(g.remove(0))
            } else if let Some(last) = g.first() {
                Ok(last.clone())
            } else {
                Err(CoreError::Adb("no frames".into()))
            }
        }
        fn tap(&self, _device: &str, x: i32, y: i32) -> Result<()> {
            self.taps.lock().unwrap().push((x, y));
            Ok(())
        }
        fn swipe(
            &self,
            _device: &str,
            x1: i32,
            y1: i32,
            x2: i32,
            y2: i32,
            duration_ms: u32,
        ) -> Result<()> {
            self.swipes.lock().unwrap().push((x1, y1, x2, y2, duration_ms));
            Ok(())
        }
        fn input_text(&self, _device: &str, _text: &str) -> Result<()> {
            Ok(())
        }
        fn key_event(&self, _device: &str, _keycode: u32) -> Result<()> {
            Ok(())
        }
        fn start_app(&self, _device: &str, _package: &str) -> Result<()> {
            Ok(())
        }
        fn stop_app(&self, _device: &str, _package: &str) -> Result<()> {
            Ok(())
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_ocr_verifies_real_capacity_travel_and_city_coords() {
        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(WinOcrEngine::new());
        let assist_disabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();
        let city_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();

        let adb = Arc::new(MockAdb::new(vec![assist_disabled.clone()]));
        let stop = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
        let input = InputSimulator::new(backend, stop.clone(), true);
        let sm = Arc::new(GameStateMachine::new(
            adb.clone(),
            "mock:1",
            vision.clone(),
            ocr.clone(),
            input.clone(),
            stop.clone(),
        ));

        let mut task = TransferRssTask::new(
            TransferConfig {
                target: TargetCoords { x: 696, y: 1021 },
                ..Default::default()
            },
            adb,
            "mock:1",
            vision.clone(),
            ocr,
            input,
            sm,
        );

        assert_eq!(
            task.read_capacity(&assist_disabled, true),
            Some((0, 10_000_000))
        );
        assert_eq!(
            task.read_capacity(&assist_enabled, true),
            Some((10_000_000, 10_000_000))
        );

        let assist_match = vision
            .find_template(&city_popup, TPL_ASSIST_BTN, None, 0.80)
            .unwrap()
            .unwrap();
        let center = (assist_match.center.x, assist_match.center.y);
        assert_eq!(task.verify_popup_coordinates(&city_popup, center), Some(true));

        task.config.target = TargetCoords { x: 695, y: 1023 };
        assert_eq!(task.verify_popup_coordinates(&city_popup, center), Some(false));
    }

    #[test]
    fn stops_immediately_when_cancelled() {
        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(WinOcrEngine::new());
        let worldmap =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();
        let adb = Arc::new(MockAdb::new(vec![worldmap]));
        let stop = Arc::new(AtomicBool::new(true));
        let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
        let input = InputSimulator::new(backend, stop.clone(), true);
        let sm = Arc::new(GameStateMachine::new(
            adb.clone(),
            "mock:1",
            vision.clone(),
            ocr.clone(),
            input.clone(),
            stop.clone(),
        ));

        let mut task = TransferRssTask::new(
            TransferConfig::default(),
            adb,
            "mock:1",
            vision,
            ocr,
            input,
            sm,
        );
        let ctx = TaskContext::with_stop(stop);
        let res = task.run(&ctx);
        assert!(matches!(res, Err(CoreError::Cancelled)));
        assert!(task.input.stop.load(Ordering::SeqCst));
    }

    #[cfg(windows)]
    #[test]
    fn dry_run_completes_on_real_fixture_sequence() {
        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(WinOcrEngine::new());
        let worldmap =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();
        let coord_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/coord_popup.png").unwrap();
        let city_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();
        let assist_disabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();
        let home_tmpl =
            FrameBuffer::from_png_file("assets/templates/states/home_screen.png").unwrap();
        let mut home_frame = worldmap.clone();
        let hr = home_tmpl.to_rgb_bytes();
        for y in 0..home_tmpl.height as usize {
            for x in 0..home_tmpl.width as usize {
                let s = (y * home_tmpl.width as usize + x) * 3;
                let d = (y * home_frame.width as usize + x) * 3;
                home_frame.data[d..d + 3].copy_from_slice(&hr[s..s + 3]);
            }
        }

        let frames = vec![
            worldmap.clone(),      // ensure_world_map
            worldmap.clone(),      // initial check_and_handle_captcha
            coord_popup.clone(),   // wait_for_template(coord_search_btn)
            coord_popup,           // goto search go check
            worldmap,              // after search go -> closed
            city_popup,            // tap world center -> assist_btn
            assist_disabled,       // tap assist_btn -> assist_title
            assist_enabled,        // drag_slider(Food) -> enabled 10M/10M
            home_frame,            // ensure_home_screen -> immediate HomeScreen match
        ];
        let adb = Arc::new(MockAdb::new(frames));
        let stop = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
        let input = InputSimulator::new(backend, stop.clone(), true);
        let sm = Arc::new(GameStateMachine::new(
            adb.clone(),
            "mock:1",
            vision.clone(),
            ocr.clone(),
            input.clone(),
            stop.clone(),
        ));

        let mut task = TransferRssTask::new(
            TransferConfig {
                target: TargetCoords { x: 696, y: 1021 },
                recall_armies: false,
                fast_mode: true,
                dry_run: true,
                ..Default::default()
            },
            adb.clone(),
            "mock:1",
            vision,
            ocr,
            input,
            sm,
        );
        let ctx = TaskContext::with_stop(stop);
        let outcome = task.run(&ctx).unwrap();
        assert_eq!(outcome, TaskOutcome::Completed);
        assert_eq!(task.result.stop_reason, "dry_run_ok");
        assert!(!adb.swipes.lock().unwrap().is_empty());
    }

    #[test]
    fn stops_as_out_of_rss_when_batch_below_min_threshold() {
        use crate::core::vision::OcrResult;

        struct StubOcr {
            capacity_text: &'static str,
        }
        impl OcrEngine for StubOcr {
            fn read_text(&self, _frame: &FrameBuffer, roi: Option<Region>) -> Result<OcrResult> {
                let text = if roi == Some(TRANSFER_CAPACITY_ROI) {
                    self.capacity_text
                } else {
                    "X:696 Y:1021"
                };
                Ok(OcrResult {
                    text: text.to_string(),
                    confidence: 1.0,
                })
            }
        }

        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(StubOcr {
            capacity_text: "147.200/10.000.000",
        });
        let worldmap =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();
        let coord_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/coord_popup.png").unwrap();
        let city_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();
        let assist_disabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();
        let home_tmpl =
            FrameBuffer::from_png_file("assets/templates/states/home_screen.png").unwrap();
        let mut home_frame = worldmap.clone();
        let hr = home_tmpl.to_rgb_bytes();
        for y in 0..home_tmpl.height as usize {
            for x in 0..home_tmpl.width as usize {
                let s = (y * home_tmpl.width as usize + x) * 3;
                let d = (y * home_frame.width as usize + x) * 3;
                home_frame.data[d..d + 3].copy_from_slice(&hr[s..s + 3]);
            }
        }

        let frames = vec![
            worldmap.clone(),    // ensure_world_map
            worldmap.clone(),    // initial check_and_handle_captcha
            coord_popup.clone(), // wait_for_template(coord_search_btn)
            coord_popup,         // goto search go check
            worldmap,            // after search go -> closed
            city_popup,          // tap world center -> assist_btn
            assist_disabled,     // tap assist_btn -> assist_title
            assist_enabled,      // drag_slider -> cyan enabled, OCR reads 147.200/10.000.000
            home_frame,          // ensure_home_screen
        ];
        let adb = Arc::new(MockAdb::new(frames));
        let stop = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
        let input = InputSimulator::new(backend, stop.clone(), true);
        let sm = Arc::new(GameStateMachine::new(
            adb.clone(),
            "mock:1",
            vision.clone(),
            ocr.clone(),
            input.clone(),
            stop.clone(),
        ));

        let mut task = TransferRssTask::new(
            TransferConfig {
                target: TargetCoords { x: 696, y: 1021 },
                resources: vec![ResourceType::Wood],
                recall_armies: false,
                fast_mode: true,
                dry_run: false,
                ..Default::default()
            },
            adb.clone(),
            "mock:1",
            vision,
            ocr,
            input,
            sm,
        );
        assert_eq!(task.config.min_batch, 1_000_000);

        let ctx = TaskContext::with_stop(stop);
        let outcome = task.run(&ctx).unwrap();
        assert_eq!(outcome, TaskOutcome::Completed);
        assert_eq!(task.result.stop_reason, "out_of_rss");
        assert_eq!(task.result.trips_sent, 0);
        assert_eq!(task.result.total_transferred, 0);

        let taps = adb.taps.lock().unwrap();
        let tapped_transport = taps.iter().any(|&(x, y)| {
            (x - TRANSFER_TRANSPORT_BTN.x).abs() <= TRANSFER_TRANSPORT_BTN_BOX.0 / 2 + 2
                && (y - TRANSFER_TRANSPORT_BTN.y).abs() <= TRANSFER_TRANSPORT_BTN_BOX.1 / 2 + 2
        });
        assert!(!tapped_transport, "should not tap Transport button when < 1M: {taps:?}");

        let tapped_close = taps.iter().any(|&(x, y)| {
            (x - TRANSFER_DIALOG_CLOSE.x).abs() <= 20 && (y - TRANSFER_DIALOG_CLOSE.y).abs() <= 20
        });
        assert!(tapped_close, "should tap dialog close button when < 1M: {taps:?}");
    }

    #[test]
    fn skips_below_min_batch_resource_resets_dialog_and_transfers_next_resource() {
        use crate::core::vision::OcrResult;

        struct SeqOcr {
            capacities: Mutex<Vec<&'static str>>,
        }
        impl OcrEngine for SeqOcr {
            fn read_text(&self, _frame: &FrameBuffer, roi: Option<Region>) -> Result<OcrResult> {
                let text = if roi == Some(TRANSFER_CAPACITY_ROI) {
                    let mut g = self.capacities.lock().unwrap();
                    if g.len() > 1 {
                        g.remove(0)
                    } else {
                        g.first().copied().unwrap_or("0/10.000.000")
                    }
                } else {
                    "X:696 Y:1021"
                };
                Ok(OcrResult {
                    text: text.to_string(),
                    confidence: 1.0,
                })
            }
        }

        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(SeqOcr {
            capacities: Mutex::new(vec![
                "147.200/10.000.000",   // Food -> < 1M, skip & close dialog
                "5.000.000/10.000.000", // Wood -> >= 1M, transfer
                "0/10.000.000",         // Final check on Wood -> disabled
            ]),
        });
        let worldmap =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();
        let coord_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/coord_popup.png").unwrap();
        let city_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();
        let assist_disabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();
        let home_tmpl =
            FrameBuffer::from_png_file("assets/templates/states/home_screen.png").unwrap();
        let mut home_frame = worldmap.clone();
        let hr = home_tmpl.to_rgb_bytes();
        for y in 0..home_tmpl.height as usize {
            for x in 0..home_tmpl.width as usize {
                let s = (y * home_tmpl.width as usize + x) * 3;
                let d = (y * home_frame.width as usize + x) * 3;
                home_frame.data[d..d + 3].copy_from_slice(&hr[s..s + 3]);
            }
        }

        let frames = vec![
            worldmap.clone(),        // ensure_world_map
            worldmap.clone(),        // trip 1 check_and_handle_captcha
            coord_popup.clone(),     // goto: wait coord_search_btn
            coord_popup,             // goto: tap search go
            worldmap.clone(),        // goto: closed
            city_popup.clone(),      // trip 1: assist_btn
            assist_disabled.clone(), // trip 1: assist_title
            assist_enabled.clone(),  // trip 1: drag Food -> 147.200 < 1M -> close dialog
            worldmap.clone(),        // trip 2: check_and_handle_captcha (trips_sent == 0)
            city_popup.clone(),      // trip 2: assist_btn
            assist_disabled.clone(), // trip 2: assist_title
            assist_enabled,          // trip 2: drag Wood -> 5.000.000 >= 1M -> send
            worldmap,                // trip 2: after_send (dialog closed)
            city_popup,              // trip 3: assist_btn
            assist_disabled.clone(), // trip 3: assist_title
            assist_disabled,         // trip 3: recheck Wood -> disabled
            home_frame,              // ensure_home_screen
        ];
        let adb = Arc::new(MockAdb::new(frames));
        let stop = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
        let input = InputSimulator::new(backend, stop.clone(), true);
        let sm = Arc::new(GameStateMachine::new(
            adb.clone(),
            "mock:1",
            vision.clone(),
            ocr.clone(),
            input.clone(),
            stop.clone(),
        ));

        let mut task = TransferRssTask::new(
            TransferConfig {
                target: TargetCoords { x: 696, y: 1021 },
                resources: vec![ResourceType::Food, ResourceType::Wood],
                recall_armies: false,
                fast_mode: true,
                dry_run: false,
                ..Default::default()
            },
            adb.clone(),
            "mock:1",
            vision,
            ocr,
            input,
            sm,
        );
        let ctx = TaskContext::with_stop(stop);
        let outcome = task.run(&ctx).unwrap();
        assert_eq!(outcome, TaskOutcome::Completed);
        assert_eq!(task.result.stop_reason, "out_of_rss");
        assert_eq!(task.result.trips_sent, 1);
        assert_eq!(task.result.total_transferred, 5_000_000);
        assert_eq!(task.result.resource_trips.get(&ResourceType::Food), None);
        assert_eq!(task.result.resource_trips.get(&ResourceType::Wood), Some(&1));
        assert_eq!(
            task.result.resource_transferred.get(&ResourceType::Wood),
            Some(&5_000_000)
        );

        let food_y = transfer_slider_y(ResourceType::Food);
        let wood_y = transfer_slider_y(ResourceType::Wood);
        let swipes = adb.swipes.lock().unwrap();
        let food_swipes = swipes.iter().filter(|s| (s.1 - food_y).abs() <= 2).count();
        let wood_swipes = swipes.iter().filter(|s| (s.1 - wood_y).abs() <= 2).count();
        assert_eq!(food_swipes, 1, "Food should only be dragged once before skipping: {swipes:?}");
        assert_eq!(wood_swipes, 2, "Wood should be dragged for transfer and final recheck: {swipes:?}");

        let taps = adb.taps.lock().unwrap();
        let transport_taps = taps
            .iter()
            .filter(|&&(x, y)| {
                (x - TRANSFER_TRANSPORT_BTN.x).abs() <= TRANSFER_TRANSPORT_BTN_BOX.0 / 2 + 2
                    && (y - TRANSFER_TRANSPORT_BTN.y).abs() <= TRANSFER_TRANSPORT_BTN_BOX.1 / 2 + 2
            })
            .count();
        assert_eq!(transport_taps, 1, "Only Wood trip should press Transport: {taps:?}");

        let close_taps = taps
            .iter()
            .filter(|&&(x, y)| {
                (x - TRANSFER_DIALOG_CLOSE.x).abs() <= 20 && (y - TRANSFER_DIALOG_CLOSE.y).abs() <= 20
            })
            .count();
        assert_eq!(close_taps, 2, "Should close dialog after Food < 1M and after final empty check: {taps:?}");
    }

    #[test]
    fn drag_slider_overshoots_track_with_smooth_duration() {
        let vision = Arc::new(ImageProcVisionEngine::new("assets/templates").unwrap());
        let ocr = Arc::new(WinOcrEngine::new());
        let worldmap =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();

        for (fast_mode, dur_range) in [(true, 360..=440), (false, 480..=580)] {
            let adb = Arc::new(MockAdb::new(vec![worldmap.clone()]));
            let stop = Arc::new(AtomicBool::new(false));
            let backend = Arc::new(AdbInputBackend::new(adb.clone(), "mock:1"));
            let input = InputSimulator::new(backend, stop.clone(), fast_mode);
            let sm = Arc::new(GameStateMachine::new(
                adb.clone(),
                "mock:1",
                vision.clone(),
                ocr.clone(),
                input.clone(),
                stop,
            ));
            let task = TransferRssTask::new(
                TransferConfig {
                    fast_mode,
                    ..Default::default()
                },
                adb.clone(),
                "mock:1",
                vision.clone(),
                ocr.clone(),
                input,
                sm,
            );

            for res in ResourceType::ALL {
                task.drag_slider(res).unwrap();
            }

            let swipes = adb.swipes.lock().unwrap();
            assert_eq!(swipes.len(), ResourceType::ALL.len());
            for (res, &(x1, y1, x2, y2, dur)) in ResourceType::ALL.iter().zip(swipes.iter()) {
                let expected_y = transfer_slider_y(*res);
                assert!((592..=596).contains(&x1), "x1={x1} out of thumb range");
                assert!((992..=1015).contains(&x2), "x2={x2} did not overshoot track");
                assert!((expected_y - 2..=expected_y + 2).contains(&y1));
                assert!((expected_y - 3..=expected_y + 3).contains(&y2));
                assert!(dur_range.contains(&dur), "dur={dur} not in {dur_range:?}");
            }
        }
    }
}
