//! Tầng bơm input (tap/swipe/text/keyevent) và mô phỏng thao tác người dùng.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rand::Rng;

use super::adb::AdbController;
use super::error::{CoreError, Result};
use super::types::Region;

#[derive(Debug, Clone, Copy)]
pub struct TimingConfig {
    pub min_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self { min_delay_ms: 140, max_delay_ms: 450 }
    }
}

pub trait InputBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn tap(&self, x: i32, y: i32) -> Result<()>;
    fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32) -> Result<()>;
    fn input_text(&self, text: &str) -> Result<()>;
    fn key_event(&self, keycode: u32) -> Result<()>;
}

/// Backend dùng `adb shell input ...`.
pub struct AdbInputBackend {
    adb: Arc<dyn AdbController>,
    device: String,
}

impl AdbInputBackend {
    pub fn new(adb: Arc<dyn AdbController>, device: impl Into<String>) -> Self {
        Self { adb, device: device.into() }
    }
}

impl InputBackend for AdbInputBackend {
    fn name(&self) -> &'static str {
        "adb"
    }
    fn tap(&self, x: i32, y: i32) -> Result<()> {
        self.adb.tap(&self.device, x, y)
    }
    fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32) -> Result<()> {
        self.adb.swipe(&self.device, x1, y1, x2, y2, duration_ms)
    }
    fn input_text(&self, text: &str) -> Result<()> {
        self.adb.input_text(&self.device, text)
    }
    fn key_event(&self, keycode: u32) -> Result<()> {
        self.adb.key_event(&self.device, keycode)
    }
}

/// Lớp mô phỏng thao tác có jitter tọa độ, delay ngẫu nhiên và kiểm tra dừng tức thì.
#[derive(Clone)]
pub struct InputSimulator {
    pub backend: Arc<dyn InputBackend>,
    pub stop: Arc<AtomicBool>,
    pub fast_mode: bool,
    pub timing: TimingConfig,
}

impl InputSimulator {
    pub fn new(
        backend: Arc<dyn InputBackend>,
        stop: Arc<AtomicBool>,
        fast_mode: bool,
    ) -> Self {
        let timing = if fast_mode {
            TimingConfig { min_delay_ms: 80, max_delay_ms: 220 }
        } else {
            TimingConfig { min_delay_ms: 140, max_delay_ms: 420 }
        };
        Self { backend, stop, fast_mode, timing }
    }

    pub fn check_cancelled(&self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            Err(CoreError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Ngủ có ngắt mỗi 30ms để phản hồi nút Dừng gần như ngay lập tức.
    pub fn wait_ms(&self, ms: u64) -> Result<()> {
        self.check_cancelled()?;
        if ms == 0 {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            self.check_cancelled()?;
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            let remaining = deadline - now;
            std::thread::sleep(remaining.min(Duration::from_millis(30)));
        }
    }

    pub fn reaction_wait(&self) -> Result<()> {
        let mut rng = rand::thread_rng();
        let ms = if self.fast_mode {
            rng.gen_range(50..=120)
        } else {
            rng.gen_range(80..=160)
        };
        self.wait_ms(ms)
    }

    fn post_action_wait(&self) -> Result<()> {
        let mut rng = rand::thread_rng();
        let lo = self.timing.min_delay_ms.min(self.timing.max_delay_ms);
        let hi = self.timing.min_delay_ms.max(self.timing.max_delay_ms);
        let ms = rng.gen_range(lo..=hi);
        self.wait_ms(ms)
    }

    pub fn tap_box(
        &self,
        x: i32,
        y: i32,
        box_size: Option<(i32, i32)>,
        post_delay: bool,
    ) -> Result<()> {
        self.check_cancelled()?;
        let (tx, ty) = if let Some((bw, bh)) = box_size {
            let mut rng = rand::thread_rng();
            let rx = (bw / 3).clamp(1, 14);
            let ry = (bh / 3).clamp(1, 10);
            (
                (x + rng.gen_range(-rx..=rx)).max(0),
                (y + rng.gen_range(-ry..=ry)).max(0),
            )
        } else {
            let mut rng = rand::thread_rng();
            (
                (x + rng.gen_range(-3..=3)).max(0),
                (y + rng.gen_range(-3..=3)).max(0),
            )
        };
        self.backend.tap(tx, ty)?;
        if post_delay {
            self.post_action_wait()?;
        }
        Ok(())
    }

    pub fn tap_in_region(&self, region: Region) -> Result<()> {
        self.check_cancelled()?;
        let mut rng = rand::thread_rng();
        let pad_x = (region.width as i32 / 6).max(1);
        let pad_y = (region.height as i32 / 6).max(1);
        let x1 = region.x + pad_x;
        let x2 = (region.x + region.width as i32 - pad_x).max(x1);
        let y1 = region.y + pad_y;
        let y2 = (region.y + region.height as i32 - pad_y).max(y1);
        let tx = rng.gen_range(x1..=x2).max(0);
        let ty = rng.gen_range(y1..=y2).max(0);
        self.backend.tap(tx, ty)?;
        self.post_action_wait()
    }

    pub fn swipe_drag(&self, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32) -> Result<()> {
        self.check_cancelled()?;
        self.backend.swipe(x1, y1, x2, y2, duration_ms)
    }

    pub fn key_event(&self, keycode: u32) -> Result<()> {
        self.check_cancelled()?;
        self.backend.key_event(keycode)?;
        self.post_action_wait()
    }
}
