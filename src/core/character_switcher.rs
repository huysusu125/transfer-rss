//! Chuyển nhân vật trong cùng một tài khoản Rise of Kingdoms.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::utils::constants::{
    CHAR_CARD_BOX, CHAR_GRID_LEFT_X, CHAR_GRID_RIGHT_X, CHAR_GRID_ROW_HEIGHT, CHAR_GRID_START_Y,
};

use super::adb::AdbController;
use super::error::{CoreError, Result};
use super::input::InputSimulator;
use super::state_machine::GameStateMachine;
use super::types::GameState;
use super::vision::VisionEngine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterInfo {
    pub index: usize,
    pub name: String,
}

pub struct CharacterSwitcher {
    pub adb: Arc<dyn AdbController>,
    pub device: String,
    pub vision: Arc<dyn VisionEngine>,
    pub input: InputSimulator,
    pub state_machine: Arc<GameStateMachine>,
    pub stop: Arc<AtomicBool>,
    pub total_characters: usize,
    pub switches_done: usize,
    pub round_finished: bool,
    pub current_index: Option<usize>,
    pending_target: Option<usize>,
}

impl CharacterSwitcher {
    pub fn new(
        adb: Arc<dyn AdbController>,
        device: impl Into<String>,
        vision: Arc<dyn VisionEngine>,
        input: InputSimulator,
        state_machine: Arc<GameStateMachine>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            adb,
            device: device.into(),
            vision,
            input,
            state_machine,
            stop,
            total_characters: 0,
            switches_done: 0,
            round_finished: false,
            current_index: None,
            pending_target: None,
        }
    }

    pub fn reset_round(&mut self) {
        self.switches_done = 0;
        self.round_finished = false;
        self.pending_target = None;
    }

    fn check_cancelled(&self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            Err(CoreError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn safe_tap_template(&self, template: &str, timeout_secs: u64, threshold: f32) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        while Instant::now() < deadline {
            self.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device)
                && let Some(m) = self.vision.find_template(&frame, template, None, threshold)?
            {
                let box_sz = self
                    .vision
                    .template_size(template)
                    .map(|(w, h)| (w as i32, h as i32));
                self.input.reaction_wait()?;
                self.input.tap_box(m.center.x, m.center.y, box_sz, true)?;
                return Ok(true);
            }
            self.input.wait_ms(450)?;
        }
        Ok(false)
    }

    pub fn open_character_list(&self) -> Result<bool> {
        self.check_cancelled()?;
        if let Ok(frame) = self.adb.screencap_frame(&self.device)
            && self.state_machine.is_captcha_visible(&frame)
        {
            self.state_machine.wait_until_captcha_cleared(&|_| {})?;
        }

        // 1. Avatar góc trên trái
        if !self.safe_tap_template("buttons/avatar.png", 5, 0.75)? {
            self.input.tap_box(45, 45, Some((50, 50)), true)?;
        }
        // 2. Cài đặt
        if !self.safe_tap_template("buttons/settings_menu.png", 5, 0.75)? {
            self.input.tap_box(55, 655, Some((60, 60)), true)?;
        }
        // 3. Nhân vật
        if !self.safe_tap_template("buttons/character_tab.png", 5, 0.75)? {
            self.input.tap_box(640, 100, Some((90, 60)), true)?;
        }

        self.input.wait_ms(400)?;
        if let Ok(frame) = self.adb.screencap_frame(&self.device) {
            let has_header = self
                .vision
                .find_template(&frame, "ui/star_character_header.png", None, 0.75)?
                .is_some();
            let has_active = self
                .vision
                .find_template(&frame, "ui/character_active.png", None, 0.80)?
                .is_some();
            return Ok(has_header || has_active);
        }
        Ok(false)
    }

    pub fn count_by_avatar(&mut self) -> Result<usize> {
        let frame = self.adb.screencap_frame(&self.device)?;
        let matches = self
            .vision
            .find_all_templates(&frame, "ui/card_avatar.png", None, 0.70)?;
        if !matches.is_empty() {
            self.total_characters = matches.len();
            return Ok(matches.len());
        }
        Ok(self.total_characters.max(1))
    }

    pub fn list_characters(&mut self) -> Result<Vec<CharacterInfo>> {
        if !self.open_character_list()? {
            return Err(CoreError::Task("Không mở được danh sách nhân vật".into()));
        }
        let total = self.count_by_avatar()?;
        let _ = self.state_machine.safe_press_back();
        Ok((0..total)
            .map(|i| CharacterInfo {
                index: i,
                name: format!("Nhân vật #{}", i + 1),
            })
            .collect())
    }

    pub fn get_active_character_index(&self) -> usize {
        let Ok(frame) = self.adb.screencap_frame(&self.device) else {
            return 0;
        };
        let Ok(Some(m)) = self
            .vision
            .find_template(&frame, "ui/character_active.png", None, 0.80)
        else {
            return 0;
        };
        Self::position_to_index(m.center.x, m.center.y)
    }

    pub fn read_active_slot(&mut self) -> Result<Option<usize>> {
        self.check_cancelled()?;
        if !self.open_character_list()? {
            self.current_index = None;
            return Ok(None);
        }
        let frame = self.adb.screencap_frame(&self.device)?;
        let idx = self
            .vision
            .find_template(&frame, "ui/character_active.png", None, 0.80)?
            .map(|m| Self::position_to_index(m.center.x, m.center.y));
        self.current_index = idx;
        let _ = self.state_machine.safe_press_back();
        Ok(idx)
    }

    pub fn index_to_position(index: usize) -> (i32, i32) {
        let col = (index % 2) as i32;
        let row = (index / 2) as i32;
        let x = if col == 0 {
            CHAR_GRID_LEFT_X
        } else {
            CHAR_GRID_RIGHT_X
        };
        let y = CHAR_GRID_START_Y + row * CHAR_GRID_ROW_HEIGHT;
        (x, y)
    }

    pub fn position_to_index(x: i32, y: i32) -> usize {
        let mid_x = (CHAR_GRID_LEFT_X + CHAR_GRID_RIGHT_X) / 2;
        let col = if x < mid_x { 0 } else { 1 };
        let row = ((y - CHAR_GRID_START_Y) as f32 / CHAR_GRID_ROW_HEIGHT as f32)
            .round()
            .max(0.0) as usize;
        row * 2 + col
    }

    fn wait_for_loading(&self, on_log: &dyn Fn(&str)) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            self.input.wait_ms(1800)?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device) {
                if self.state_machine.is_captcha_visible(&frame) {
                    self.state_machine.wait_until_captcha_cleared(on_log)?;
                    continue;
                }
                if self.state_machine.detect_state_from_frame(&frame) == GameState::HomeScreen {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn switch_and_confirm(&self, index: usize, on_log: &dyn Fn(&str)) -> Result<bool> {
        let (x, y) = Self::index_to_position(index);
        self.input.reaction_wait()?;
        self.input.tap_box(x, y, Some(CHAR_CARD_BOX), true)?;

        for _ in 0..3 {
            self.check_cancelled()?;
            if let Ok(frame) = self.adb.screencap_frame(&self.device)
                && let Some(confirm) = self.vision.find_template(
                    &frame,
                    "buttons/confirm_yes.png",
                    None,
                    0.80,
                )?
            {
                let cx = confirm.center.x;
                let cy = confirm.center.y;
                if (200..950).contains(&cx) && (200..550).contains(&cy) {
                    let box_sz = self
                        .vision
                        .template_size("buttons/confirm_yes.png")
                        .map(|(w, h)| (w as i32, h as i32));
                    self.input.reaction_wait()?;
                    self.input.tap_box(cx, cy, box_sz, true)?;
                    return self.wait_for_loading(on_log);
                }
            }
            self.input.wait_ms(500)?;
        }

        let _ = self.state_machine.safe_press_back();
        Ok(false)
    }

    pub fn switch_to(&mut self, character: &CharacterInfo, on_log: &dyn Fn(&str)) -> Result<()> {
        if !self.open_character_list()? {
            return Err(CoreError::Task("Không mở được danh sách nhân vật".into()));
        }
        if self.switch_and_confirm(character.index, on_log)? {
            self.current_index = Some(character.index);
            Ok(())
        } else {
            Err(CoreError::Task(format!(
                "Chuyển sang {} thất bại",
                character.name
            )))
        }
    }

    pub fn switch_to_next(&mut self, on_log: &dyn Fn(&str)) -> Result<bool> {
        self.check_cancelled()?;
        if !self.open_character_list()? {
            return Ok(false);
        }
        let total = self.count_by_avatar()?;
        if total <= 1 {
            self.round_finished = true;
            let _ = self.state_machine.safe_press_back();
            return Ok(false);
        }
        if self.switches_done >= total - 1 {
            self.round_finished = true;
            let _ = self.state_machine.safe_press_back();
            return Ok(false);
        }

        let active_idx = self.get_active_character_index();
        let next_idx = (active_idx + 1) % total;
        on_log(&format!(
            "Chuyển nhân vật #{} → #{} ({}/{})",
            active_idx + 1,
            next_idx + 1,
            self.switches_done + 1,
            total - 1
        ));
        self.pending_target = Some(next_idx);
        let ok = self.switch_and_confirm(next_idx, on_log)?;
        if ok {
            self.switches_done += 1;
            self.current_index = Some(next_idx);
        } else {
            self.current_index = None;
        }
        Ok(ok)
    }

    pub fn switch_to_next_with_retry(
        &mut self,
        retries: usize,
        on_log: &dyn Fn(&str),
    ) -> Result<bool> {
        self.pending_target = None;
        for attempt in 0..=retries {
            if self.switch_to_next(on_log)? {
                return Ok(true);
            }
            self.check_cancelled()?;
            if self.round_finished {
                return Ok(false);
            }
            if attempt >= retries {
                break;
            }
            on_log(&format!(
                "Chuyển nhân vật thất bại, thử lại ({}/{})...",
                attempt + 1,
                retries
            ));
            let target = self.pending_target;
            let _ = self.state_machine.ensure_home_screen();
            self.check_cancelled()?;
            if let Some(t) = target
                && self.read_active_slot()? == Some(t)
            {
                self.switches_done += 1;
                self.current_index = Some(t);
                return Ok(true);
            }
        }
        Ok(false)
    }
}
