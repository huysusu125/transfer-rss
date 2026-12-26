//! Các struct cấu hình.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::core::types::ResourceType;
use crate::utils::constants::{
    DEFAULT_HEIGHT, DEFAULT_MIN_TRANSFER_BATCH, DEFAULT_WIDTH, ROK_PACKAGE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Default for Resolution {
    fn default() -> Self {
        Self { width: DEFAULT_WIDTH, height: DEFAULT_HEIGHT }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TargetCoords {
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedResourceRow {
    pub resource: ResourceType,
    pub enabled: bool,
    pub max_trips: i32,
}

impl Default for SavedResourceRow {
    fn default() -> Self {
        Self {
            resource: ResourceType::Food,
            enabled: true,
            max_trips: -1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTransferOptions {
    pub all_characters: bool,
    pub recall_armies: bool,
    pub fast_mode: bool,
    pub shutdown_after: bool,
    pub dry_run: bool,
    pub max_trips_per_char: u32,
    pub min_batch: u64,
    pub max_parallel: u32,
}

impl Default for SavedTransferOptions {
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

fn default_resources() -> Vec<ResourceType> {
    ResourceType::ALL.to_vec()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub mumu_path: String,
    pub adb_path: String,
    pub resolution: Resolution,
    pub game_package: String,
    pub log_level: String,
    pub target_coords: TargetCoords,
    pub transfer_resources: Vec<ResourceType>,
    pub resource_rows: Vec<SavedResourceRow>,
    pub transfer_options: SavedTransferOptions,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            mumu_path: String::new(),
            adb_path: "adb".to_string(),
            resolution: Resolution::default(),
            game_package: ROK_PACKAGE.to_string(),
            log_level: "info".to_string(),
            target_coords: TargetCoords::default(),
            transfer_resources: default_resources(),
            resource_rows: Vec::new(),
            transfer_options: SavedTransferOptions::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceConfig {
    pub selected: bool,
    pub character_switch_enabled: bool,
    pub transfer_resources: Vec<ResourceType>,
    pub target_x: u32,
    pub target_y: u32,
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            selected: true,
            character_switch_enabled: false,
            transfer_resources: default_resources(),
            target_x: 0,
            target_y: 0,
        }
    }
}

pub type InstanceConfigMap = HashMap<String, InstanceConfig>;
