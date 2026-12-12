//! Các tác vụ tự động.

pub mod transfer_rss;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::error::{CoreError, Result};

/// Ngữ cảnh chung truyền vào mỗi tác vụ.
#[derive(Clone)]
pub struct TaskContext {
    pub stop: Arc<AtomicBool>,
}

impl TaskContext {
    pub fn new() -> Self {
        Self { stop: Arc::new(AtomicBool::new(false)) }
    }

    pub fn with_stop(stop: Arc<AtomicBool>) -> Self {
        Self { stop }
    }

    pub fn check_cancelled(&self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) { Err(CoreError::Cancelled) } else { Ok(()) }
    }
}

impl Default for TaskContext {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Completed,
    Stopped(String),
}

pub trait Task {
    fn name(&self) -> &'static str;
    fn run(&mut self, ctx: &TaskContext) -> Result<TaskOutcome>;
}
