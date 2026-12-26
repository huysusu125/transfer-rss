use std::collections::HashMap;

use chrono::{DateTime, Local};

use crate::config::{
    AppSettings, InstanceConfigMap, SavedResourceRow, SavedTransferOptions,
};
use crate::core::types::{InstanceInfo, ResourceType};
use crate::utils::constants::DEFAULT_MIN_TRANSFER_BATCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevelFilter {
    All,
    Info,
    Warn,
    Error,
}

impl LogLevelFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Tất cả",
            Self::Info => "Info",
            Self::Warn => "Warn",
            Self::Error => "Error",
        }
    }

    pub fn matches(self, level: LogLevel) -> bool {
        match self {
            Self::All => true,
            Self::Info => level == LogLevel::Info,
            Self::Warn => level == LogLevel::Warn,
            Self::Error => level == LogLevel::Error,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time: DateTime<Local>,
    pub level: LogLevel,
    pub instance: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceRunStatus {
    Idle,
    Queued,
    Running { char_index: usize, char_total: usize, trips: u32 },
    Done { trips: u32 },
    Error(String),
}

impl InstanceRunStatus {
    pub fn text(&self) -> String {
        match self {
            Self::Idle => "Chưa chạy".into(),
            Self::Queued => "Đang chờ lượt".into(),
            Self::Running { char_index, char_total, trips } => {
                format!("NV {char_index}/{char_total} · {trips} chuyến")
            }
            Self::Done { trips } => format!("Xong ({trips} chuyến)"),
            Self::Error(e) => format!("Lỗi: {e}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResourceRow {
    pub resource: ResourceType,
    pub enabled: bool,
    /// -1 = chuyển hết, 0 = bỏ qua.
    pub max_trips: i32,
}

#[derive(Debug, Clone)]
pub struct ProgressRow {
    pub instance: String,
    pub character: String,
    pub trips: u32,
    pub food: u64,
    pub wood: u64,
    pub stone: u64,
    pub gold: u64,
    pub status: String,
}

impl ProgressRow {
    pub fn total(&self) -> u64 {
        self.food + self.wood + self.stone + self.gold
    }
}

#[derive(Debug, Clone)]
pub struct TransferOptions {
    pub all_characters: bool,
    pub recall_armies: bool,
    pub fast_mode: bool,
    pub shutdown_after: bool,
    pub dry_run: bool,
    pub max_trips_per_char: u32,
    pub min_batch: u64,
    pub max_parallel: u32,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            all_characters: true,
            recall_armies: true,
            fast_mode: false,
            shutdown_after: false,
            dry_run: false,
            max_trips_per_char: 0,
            min_batch: DEFAULT_MIN_TRANSFER_BATCH,
            max_parallel: 1,
        }
    }
}

impl From<SavedTransferOptions> for TransferOptions {
    fn from(s: SavedTransferOptions) -> Self {
        Self {
            all_characters: s.all_characters,
            recall_armies: s.recall_armies,
            fast_mode: s.fast_mode,
            shutdown_after: s.shutdown_after,
            dry_run: s.dry_run,
            max_trips_per_char: s.max_trips_per_char,
            min_batch: s.min_batch,
            max_parallel: s.max_parallel.clamp(1, 8),
        }
    }
}

impl From<&TransferOptions> for SavedTransferOptions {
    fn from(o: &TransferOptions) -> Self {
        Self {
            all_characters: o.all_characters,
            recall_armies: o.recall_armies,
            fast_mode: o.fast_mode,
            shutdown_after: o.shutdown_after,
            dry_run: o.dry_run,
            max_trips_per_char: o.max_trips_per_char,
            min_batch: o.min_batch,
            max_parallel: o.max_parallel,
        }
    }
}

pub struct GuiState {
    pub settings: AppSettings,
    pub instance_configs: InstanceConfigMap,
    pub instances: Vec<InstanceInfo>,
    pub instance_statuses: HashMap<String, InstanceRunStatus>,
    pub instance_search: String,
    pub focused_instance: Option<String>,
    pub target_x: u32,
    pub target_y: u32,
    pub paste_coords_input: String,
    pub resource_rows: Vec<ResourceRow>,
    pub options: TransferOptions,
    pub progress_rows: Vec<ProgressRow>,
    pub is_running: bool,
    pub is_scanning: bool,
    pub show_settings: bool,
    pub logs: Vec<LogEntry>,
    pub log_level_filter: LogLevelFilter,
    pub log_instance_filter: Option<String>,
}

impl GuiState {
    pub fn new(settings: AppSettings, instance_configs: InstanceConfigMap) -> Self {
        let target_x = settings.target_coords.x;
        let target_y = settings.target_coords.y;

        let resource_rows = if !settings.resource_rows.is_empty() {
            let mut rows: Vec<ResourceRow> = settings
                .resource_rows
                .iter()
                .map(|r| ResourceRow {
                    resource: r.resource,
                    enabled: r.enabled,
                    max_trips: r.max_trips,
                })
                .collect();
            for res in ResourceType::ALL {
                if !rows.iter().any(|r| r.resource == res) {
                    rows.push(ResourceRow {
                        resource: res,
                        enabled: true,
                        max_trips: -1,
                    });
                }
            }
            rows
        } else {
            let mut rows = Vec::new();
            for &res in &settings.transfer_resources {
                if !rows.iter().any(|r: &ResourceRow| r.resource == res) {
                    rows.push(ResourceRow {
                        resource: res,
                        enabled: true,
                        max_trips: -1,
                    });
                }
            }
            for res in ResourceType::ALL {
                if !rows.iter().any(|r| r.resource == res) {
                    rows.push(ResourceRow {
                        resource: res,
                        enabled: false,
                        max_trips: -1,
                    });
                }
            }
            rows
        };

        let options = TransferOptions::from(settings.transfer_options);

        Self {
            settings,
            instance_configs,
            instances: Vec::new(),
            instance_statuses: HashMap::new(),
            instance_search: String::new(),
            focused_instance: None,
            target_x,
            target_y,
            paste_coords_input: String::new(),
            resource_rows,
            options,
            progress_rows: Vec::new(),
            is_running: false,
            is_scanning: false,
            show_settings: false,
            logs: Vec::new(),
            log_level_filter: LogLevelFilter::All,
            log_instance_filter: None,
        }
    }

    pub fn sync_to_settings(&mut self) {
        self.settings.target_coords.x = self.target_x;
        self.settings.target_coords.y = self.target_y;
        self.settings.transfer_resources = self
            .resource_rows
            .iter()
            .filter(|r| r.enabled && r.max_trips != 0)
            .map(|r| r.resource)
            .collect();
        self.settings.resource_rows = self
            .resource_rows
            .iter()
            .map(|r| SavedResourceRow {
                resource: r.resource,
                enabled: r.enabled,
                max_trips: r.max_trips,
            })
            .collect();
        self.settings.transfer_options = SavedTransferOptions::from(&self.options);
    }

    pub fn log(&mut self, level: LogLevel, message: impl Into<String>) {
        self.logs.push(LogEntry {
            time: Local::now(),
            level,
            instance: None,
            message: message.into(),
        });
    }

    pub fn log_for(&mut self, level: LogLevel, instance: &str, message: impl Into<String>) {
        self.logs.push(LogEntry {
            time: Local::now(),
            level,
            instance: Some(instance.to_string()),
            message: message.into(),
        });
    }
}

/// Phân tích chuỗi tọa độ: `"696 1021"`, `"696,1021"`, `"X:696 Y:1021"`, `"#1234 X:696 Y:1021"`.
pub fn parse_coords_input(raw: &str) -> Option<(u32, u32)> {
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_lowercase();
    let nums_after = |key: char| -> Option<u32> {
        let idx = lower.find(key)?;
        let digits: String = lower[idx + 1..]
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse().ok()
    };
    let (x, y) = if lower.contains('x') && lower.contains('y') {
        (nums_after('x')?, nums_after('y')?)
    } else {
        let parts: Vec<&str> = lower
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() != 2 {
            return None;
        }
        (parts[0].parse().ok()?, parts[1].parse().ok()?)
    };
    (x <= 2000 && y <= 2000).then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::parse_coords_input;

    #[test]
    fn parses_formats() {
        assert_eq!(parse_coords_input("696 1021"), Some((696, 1021)));
        assert_eq!(parse_coords_input("696,1021"), Some((696, 1021)));
        assert_eq!(parse_coords_input("X:696 Y:1021"), Some((696, 1021)));
        assert_eq!(parse_coords_input("#1234 X:696 Y:1021"), Some((696, 1021)));
    }

    #[test]
    fn rejects_invalid() {
        assert_eq!(parse_coords_input(""), None);
        assert_eq!(parse_coords_input("abc"), None);
        assert_eq!(parse_coords_input("3000 10"), None);
        assert_eq!(parse_coords_input("1 2 3"), None);
    }
}
