//! Máy trạng thái của game Rise of Kingdoms.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::utils::constants::{EXIT_CANCEL_FALLBACK, TRANSFER_DIALOG_CLOSE};

use super::adb::AdbController;
use super::error::{CoreError, Result};
use super::input::InputSimulator;
use super::types::GameState;
use super::vision::{FrameBuffer, OcrEngine, VisionEngine};

pub const CAPTCHA_TITLE_TEMPLATE: &str = "ui/captcha_title.png";
pub const CAPTCHA_HANDLE_TEMPLATE: &str = "ui/captcha_slider_handle.png";
pub const CAPTCHA_REFRESH_TEMPLATE: &str = "ui/captcha_refresh.png";

pub struct GameStateMachine {
    pub adb: Arc<dyn AdbController>,
    pub device: String,
    pub vision: Arc<dyn VisionEngine>,
    pub ocr: Arc<dyn OcrEngine>,
    pub input: InputSimulator,
    pub stop: Arc<AtomicBool>,
}

impl GameStateMachine {
    pub fn new(
        adb: Arc<dyn AdbController>,
        device: impl Into<String>,
        vision: Arc<dyn VisionEngine>,
        ocr: Arc<dyn OcrEngine>,
        input: InputSimulator,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            adb,
            device: device.into(),
            vision,
            ocr,
            input,
            stop,
        }
    }

    pub fn check_cancelled(&self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            Err(CoreError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn is_captcha_visible(&self, frame: &FrameBuffer) -> bool {
        let has_title = self
            .vision
            .find_template(frame, CAPTCHA_TITLE_TEMPLATE, None, 0.80)
            .ok()
            .flatten()
            .is_some();
        if !has_title {
            return false;
        }
        let has_handle = self
            .vision
            .find_template(frame, CAPTCHA_HANDLE_TEMPLATE, None, 0.80)
            .ok()
            .flatten()
            .is_some();
        let has_refresh = self
            .vision
            .find_template(frame, CAPTCHA_REFRESH_TEMPLATE, None, 0.80)
            .ok()
            .flatten()
            .is_some();
        has_handle || has_refresh
    }

    /// Chờ cho đến khi người dùng giải xong CAPTCHA trên màn hình (KHÔNG tự động vượt CAPTCHA).
    pub fn wait_until_captcha_cleared(&self, on_detect: &dyn Fn(&str)) -> Result<()> {
        let mut notified = false;
        loop {
            self.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device) {
                if !self.is_captcha_visible(&frame) {
                    return Ok(());
                }
                if !notified {
                    on_detect("Phát hiện CAPTCHA! Tạm dừng, vui lòng xác minh thủ công trên giả lập...");
                    notified = true;
                }
            }
            self.input.wait_ms(2000)?;
        }
    }

    pub fn detect_state_from_frame(&self, frame: &FrameBuffer) -> GameState {
        if self.is_captcha_visible(frame) {
            return GameState::CaptchaVerify;
        }
        if self
            .vision
            .find_template(frame, "states/home_screen.png", None, 0.80)
            .ok()
            .flatten()
            .is_some()
        {
            return GameState::HomeScreen;
        }
        if self
            .vision
            .find_template(frame, "states/world_map.png", None, 0.80)
            .ok()
            .flatten()
            .is_some()
        {
            return GameState::WorldMap;
        }
        if self
            .vision
            .find_template(frame, "buttons/close.png", None, 0.80)
            .ok()
            .flatten()
            .is_some()
        {
            return GameState::Popup;
        }
        GameState::Unknown
    }

    pub fn detect_state(&self) -> Result<GameState> {
        self.check_cancelled()?;
        let frame = self.adb.screencap_frame(&self.device)?;
        Ok(self.detect_state_from_frame(&frame))
    }

    pub fn dismiss_exit_dialog(&self, frame: &FrameBuffer) -> Result<bool> {
        let found = self
            .vision
            .find_template(frame, "states/exit_game_dialog.png", None, 0.80)?
            .is_some();
        if !found {
            return Ok(false);
        }
        if let Some(cancel) =
            self.vision
                .find_template(frame, "buttons/exit_cancel.png", None, 0.75)?
        {
            let box_sz = self
                .vision
                .template_size("buttons/exit_cancel.png")
                .map(|(w, h)| (w as i32, h as i32));
            self.input
                .tap_box(cancel.center.x, cancel.center.y, box_sz, true)?;
        } else {
            self.input.tap_box(
                EXIT_CANCEL_FALLBACK.x,
                EXIT_CANCEL_FALLBACK.y,
                Some((120, 44)),
                true,
            )?;
        }
        self.input.wait_ms(600)?;
        Ok(true)
    }

    pub fn handle_popup(&self, frame: &FrameBuffer) -> Result<bool> {
        if let Some(m) = self
            .vision
            .find_template(frame, "buttons/close.png", None, 0.80)?
        {
            let box_sz = self
                .vision
                .template_size("buttons/close.png")
                .map(|(w, h)| (w as i32, h as i32));
            self.input
                .tap_box(m.center.x, m.center.y, box_sz.or(Some((34, 34))), true)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn safe_press_back(&self) -> Result<()> {
        self.check_cancelled()?;
        if let Ok(frame) = self.adb.screencap_frame(&self.device)
            && self.detect_state_from_frame(&frame) == GameState::HomeScreen
        {
            return Ok(());
        }
        self.input.key_event(4)?;
        self.input.wait_ms(450)?;
        if let Ok(frame) = self.adb.screencap_frame(&self.device) {
            let _ = self.dismiss_exit_dialog(&frame)?;
        }
        Ok(())
    }

    pub fn wait_for_state(&self, target: GameState, timeout_secs: u64) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        while Instant::now() < deadline {
            self.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device) {
                let st = self.detect_state_from_frame(&frame);
                if st == target {
                    return Ok(true);
                }
                if st == GameState::Popup {
                    let _ = self.handle_popup(&frame);
                }
            }
            self.input.wait_ms(700)?;
        }
        Ok(false)
    }

    pub fn ensure_world_map(&self) -> Result<()> {
        self.ensure_world_map_with_captcha(&|_| {})
    }

    pub fn ensure_world_map_with_captcha(&self, on_captcha: &dyn Fn(&str)) -> Result<()> {
        for _ in 0..6 {
            self.check_cancelled()?;
            let Ok(frame) = self.adb.screencap_frame(&self.device) else {
                self.input.wait_ms(800)?;
                continue;
            };
            let state = self.detect_state_from_frame(&frame);
            match state {
                GameState::WorldMap => return Ok(()),
                GameState::CaptchaVerify => {
                    self.wait_until_captcha_cleared(on_captcha)?;
                    continue;
                }
                GameState::HomeScreen => {
                    if let Some(m) = self.vision.find_template(
                        &frame,
                        "buttons/world_map.png",
                        None,
                        0.75,
                    )? {
                        let box_sz = self
                            .vision
                            .template_size("buttons/world_map.png")
                            .map(|(w, h)| (w as i32, h as i32));
                        self.input.reaction_wait()?;
                        self.input.tap_box(m.center.x, m.center.y, box_sz, true)?;
                    } else {
                        self.input.tap_box(62, 653, Some((56, 56)), true)?;
                    }
                    if self.wait_for_state(GameState::WorldMap, 8)? {
                        return Ok(());
                    }
                    continue;
                }
                _ => {}
            }

            if self.dismiss_exit_dialog(&frame)? {
                continue;
            }
            if self
                .vision
                .find_template(&frame, "transfer_rss/assist_title.png", None, 0.75)?
                .is_some()
                || self
                    .vision
                    .find_template(&frame, "transfer_rss/armies_title.png", None, 0.75)?
                    .is_some()
            {
                self.input.tap_box(
                    TRANSFER_DIALOG_CLOSE.x,
                    TRANSFER_DIALOG_CLOSE.y,
                    Some((34, 34)),
                    true,
                )?;
                self.input.wait_ms(400)?;
                continue;
            }
            if self.handle_popup(&frame)? {
                self.input.wait_ms(400)?;
                continue;
            }
            self.safe_press_back()?;
            self.input.wait_ms(500)?;
        }

        Err(CoreError::Task("Không thể chuyển ra Bản đồ thế giới (WORLD_MAP)".into()))
    }

    pub fn ensure_home_screen(&self) -> Result<()> {
        for _ in 0..7 {
            self.check_cancelled()?;
            let Ok(frame) = self.adb.screencap_frame(&self.device) else {
                self.input.wait_ms(600)?;
                continue;
            };
            if self.dismiss_exit_dialog(&frame)? {
                continue;
            }
            if self
                .vision
                .find_template(&frame, "transfer_rss/assist_title.png", None, 0.75)?
                .is_some()
                || self
                    .vision
                    .find_template(&frame, "transfer_rss/armies_title.png", None, 0.75)?
                    .is_some()
            {
                self.input.tap_box(
                    TRANSFER_DIALOG_CLOSE.x,
                    TRANSFER_DIALOG_CLOSE.y,
                    Some((34, 34)),
                    true,
                )?;
                self.input.wait_ms(350)?;
                continue;
            }
            if self.detect_state_from_frame(&frame) == GameState::HomeScreen {
                return Ok(());
            }
            if let Some(m) =
                self.vision
                    .find_template(&frame, "buttons/home.png", None, 0.78)?
            {
                let box_sz = self
                    .vision
                    .template_size("buttons/home.png")
                    .map(|(w, h)| (w as i32, h as i32));
                self.input.tap_box(m.center.x, m.center.y, box_sz, true)?;
                if self.wait_for_state(GameState::HomeScreen, 6)? {
                    return Ok(());
                }
                continue;
            }
            if self.handle_popup(&frame)? {
                self.input.wait_ms(350)?;
                continue;
            }
            self.safe_press_back()?;
            self.input.wait_ms(450)?;
        }

        Err(CoreError::Task("Không thể quay về Màn hình chính (HOME_SCREEN)".into()))
    }
}
